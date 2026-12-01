//! Pilotage de `smartctl` (smartmontools).
//!
//! - Windows : le binaire officiel 7.5 (`vendor/smartmontools`, GPL v2+) est intégré à
//!   l'exécutable et extrait dans `<données>/bin/` ; sa somme SHA-256 est contrôlée à
//!   chaque démarrage, un fichier modifié est réécrit. Le programme reste donc portable
//!   (un seul fichier à copier).
//! - Linux : `smartctl` du système (paquet `smartmontools`), cherché dans le PATH puis
//!   dans les dossiers `sbin` habituels.
//!
//! Toutes les commandes passent `--json=c` : la sortie est lue par `model`, jamais
//! analysée comme du texte (indépendant de la langue et de la version d'affichage).

use crate::model::{parse_disk, parse_scan, DeviceRef, Disk};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
const EMBEDDED: &[u8] = include_bytes!("../vendor/smartmontools/smartctl-nc.exe");
#[cfg(windows)]
const EMBEDDED_SHA256: &str = "3912249c3b329249aa512ce796fd1b64d7cbd8378b68ad2756b39163d9c30b47";

/// Bits du code de sortie de smartctl (voir `smartctl(8)`, section RETURN VALUES).
pub mod exit {
    /// Ligne de commande refusée.
    pub const COMMAND_LINE: i64 = 1 << 0;
    /// Appareil impossible à ouvrir (droits insuffisants, appareil absent, pont inconnu).
    pub const OPEN_FAILED: i64 = 1 << 1;
    /// Une commande SMART a échoué ou la réponse est incohérente.
    pub const COMMAND_FAILED: i64 = 1 << 2;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// smartctl introuvable (Linux sans le paquet smartmontools).
    NotFound,
    /// Extraction du binaire intégré impossible (dossier non inscriptible…).
    /// Windows seulement : sous Linux, smartctl vient du système.
    #[cfg_attr(not(windows), allow(dead_code))]
    Extract(String),
    /// Lancement impossible.
    Spawn(String),
    /// Sortie illisible.
    Output(String),
    /// Droits administrateur nécessaires pour ouvrir l'appareil.
    NeedsAdmin,
    /// Appareil impossible à ouvrir pour une autre raison (message de smartctl).
    Open(String),
    /// SSD derrière le pilote Intel RST VMD : commandes SMART directes refusées, et
    /// Windows n'a rien fourni non plus (droits administrateur ?).
    IntelRst,
    /// Disque lu par Windows (données limitées) : pas d'auto-test possible.
    WindowsOnly,
}

impl Error {
    /// Clé de langue et détail éventuel.
    pub fn key(&self) -> (&'static str, String) {
        match self {
            Error::NotFound => ("error.not_found", String::new()),
            Error::Extract(e) => ("error.extract", e.clone()),
            Error::Spawn(e) => ("error.spawn", e.clone()),
            Error::Output(e) => ("error.output", e.clone()),
            Error::NeedsAdmin => ("error.needs_admin", String::new()),
            Error::Open(e) => ("error.open", e.clone()),
            Error::IntelRst => ("error.intel_rst", String::new()),
            Error::WindowsOnly => ("error.windows_only", String::new()),
        }
    }
}

/// Modes essayés, dans l'ordre, quand le type annoncé par `--scan-open` ne donne aucune
/// donnée SMART. Ce type n'est pas fiable sous Windows : un SSD NVMe derrière un
/// contrôleur Intel RST / VMD ou un pilote de fabricant est annoncé « ata » ou « scsi », et
/// un disque USB « scsi ». Tous les modes sont donc essayés, quel que soit le type annoncé :
/// - `nvme` : SSD NVMe lu directement ;
/// - `auto` : détection de smartctl sur l'appareil lui-même ;
/// - `sat`, `ata`, `scsi` : SATA (direct ou traduit, cas de la plupart des boîtiers USB et
///   des disques USB natifs comme les Toshiba Canvio), SCSI / SAS ;
/// - puis les ponts USB connus de smartmontools.
pub const FALLBACK_TYPES: [&str; 10] = ["nvme", "auto", "sat", "ata", "scsi", "sat,12", "usbjmicron", "usbcypress", "usbsunplus", "usbprolific"];

/// La lecture a donné des données de santé exploitables.
pub fn has_smart_data(d: &Disk) -> bool {
    d.smart_passed.is_some() || !d.attributes.is_empty() || d.nvme.is_some()
}

/// Type d'auto-test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestKind {
    Short,
    Long,
}

/// Accès à smartctl.
#[derive(Clone, Debug)]
pub struct Smartctl {
    pub path: PathBuf,
}

impl Smartctl {
    /// Trouve (ou extrait) smartctl.
    pub fn locate(data_dir: &Path) -> Result<Self, Error> {
        #[cfg(windows)]
        {
            let path = extract_embedded(data_dir)?;
            Ok(Self { path })
        }
        #[cfg(not(windows))]
        {
            let _ = data_dir;
            find_in_system().map(|path| Self { path }).ok_or(Error::NotFound)
        }
    }

    /// Version de smartctl (affichée dans À propos et le rapport).
    pub fn version(&self) -> Option<String> {
        let v = self.run_json(&["--version"]).ok()?;
        let parts = v.get("smartctl")?.get("version")?.as_array()?;
        Some(parts.iter().filter_map(|p| p.as_u64()).map(|p| p.to_string()).collect::<Vec<_>>().join("."))
    }

    /// Appareils présents. Les erreurs d'ouverture sont gardées par appareil.
    pub fn scan(&self) -> Result<Vec<DeviceRef>, Error> {
        let json = self.run_json(&["--scan-open"])?;
        let devices = parse_scan(&json);
        for d in &devices {
            log::info!("Appareil {} : type « {} », {}", d.name, d.dev_type, d.open_error.as_deref().unwrap_or("ouvert"));
        }
        if devices.is_empty() {
            log::warn!("Aucun appareil trouvé par smartctl --scan-open");
        }
        Ok(devices)
    }

    /// Lecture complète d'un appareil (`-x` : informations, attributs, journaux). Pour un
    /// disque USB sans données SMART en mode automatique, les modes de
    /// `FALLBACK_TYPES` sont essayés ; le premier qui répond est gardé (le type
    /// retenu est dans `disk.device`, utilisé ensuite pour les auto-tests).
    pub fn read(&self, dev: &DeviceRef) -> Result<Disk, Error> {
        let first = self.read_as(dev, &dev.dev_type);
        match &first {
            Ok(d) if has_smart_data(d) => return first,
            Err(Error::NeedsAdmin) => return first,
            _ => {}
        }
        log::info!("{} : aucune donnée en mode « {} », essai des autres modes", dev.name, dev.dev_type);
        for t in FALLBACK_TYPES.iter().filter(|t| **t != dev.dev_type) {
            if let Ok(mut d) = self.read_as(dev, t) {
                if has_smart_data(&d) {
                    log::info!("{} lu en mode {t}", dev.name);
                    let mut found = dev.clone();
                    found.dev_type = t.to_string();
                    found.open_error = None;
                    d.device = Some(found);
                    return Ok(d);
                }
            }
        }
        // Windows : autre chemin vers un SSD NVMe (port SCSI du pilote, `\\.\ScsiN:`), que
        // certains pilotes (Intel RST, pilotes de fabricants) acceptent quand le disque
        // physique refuse les commandes NVMe. Le numéro du disque est essayé en premier.
        #[cfg(windows)]
        for path in nvme_paths(&dev.name) {
            if let Ok(mut d) = self.read_as(&DeviceRef { name: path.clone(), ..dev.clone() }, "nvme") {
                if has_smart_data(&d) {
                    log::info!("{} lu par {path} en mode nvme", dev.name);
                    let mut found = dev.clone();
                    found.name = path;
                    found.dev_type = "nvme".into();
                    found.protocol = "NVMe".into();
                    found.open_error = None;
                    d.device = Some(found);
                    return Ok(d);
                }
            }
        }
        first
    }

    fn read_as(&self, dev: &DeviceRef, dev_type: &str) -> Result<Disk, Error> {
        let dev_type = if dev_type.is_empty() { "auto" } else { dev_type };
        let json = self.run_json(&["-x", "-d", dev_type, &dev.name])?;
        let mut disk = parse_disk(&json);
        let status = disk.exit_status.unwrap_or(0);
        let text = disk.messages.iter().map(|m| m.text.clone()).collect::<Vec<_>>().join(" ");
        if status & (exit::COMMAND_LINE | exit::OPEN_FAILED) != 0 && disk.model.is_none() {
            // Journal : la cause reste lisible même si l'interface n'affiche que le résumé
            // (aucun numéro de série n'est écrit).
            log::warn!("{} (-d {dev_type}) : ouverture impossible, code {status}, « {text} »", dev.name);
            // smartctl ne donne parfois aucun message : le code de sortie sert de détail.
            let detail = if text.trim().is_empty() { format!("smartctl -d {dev_type} : code {status}") } else { text };
            return Err(if looks_like_permission(&detail) { Error::NeedsAdmin } else { Error::Open(detail) });
        }
        if status != 0 {
            log::info!("{} (-d {dev_type}) : code {status}, « {text} »", dev.name);
        }
        let mut used = dev.clone();
        used.dev_type = dev_type.to_string();
        disk.device = Some(used);
        Ok(disk)
    }

    /// Lance un auto-test (le disque le déroule seul, la lecture suivante en montre l'avancement).
    pub fn start_test(&self, dev: &DeviceRef, kind: TestKind) -> Result<(), Error> {
        // Disque lu par Windows : smartctl ne peut pas lui envoyer de commande.
        if dev.dev_type == "windows" {
            return Err(Error::WindowsOnly);
        }
        let t = match kind {
            TestKind::Short => "short",
            TestKind::Long => "long",
        };
        let json = self.run_json(&["-t", t, "-d", &dev.dev_type, &dev.name])?;
        let status = json.get("smartctl").and_then(|s| s.get("exit_status")).and_then(|v| v.as_i64()).unwrap_or(0);
        if status & (exit::COMMAND_LINE | exit::OPEN_FAILED | exit::COMMAND_FAILED) != 0 {
            let text = json
                .get("smartctl")
                .and_then(|s| s.get("messages"))
                .and_then(|m| m.as_array())
                .map(|m| m.iter().filter_map(|x| x.get("string")?.as_str()).collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            return Err(if looks_like_permission(&text) { Error::NeedsAdmin } else { Error::Open(text) });
        }
        Ok(())
    }

    fn run_json(&self, args: &[&str]) -> Result<serde_json::Value, Error> {
        let mut cmd = Command::new(&self.path);
        cmd.arg("--json=c").args(args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Pas de fenêtre console à chaque lecture.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let out = cmd.output().map_err(|e| Error::Spawn(e.to_string()))?;
        // Le code de sortie est un masque de bits : une sortie JSON est lue même si
        // le code est non nul (disque défaillant, avertissements…).
        serde_json::from_slice(&out.stdout).map_err(|e| {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Error::Output(format!("{e} {}", stderr.trim()).trim().to_string())
        })
    }
}

/// Chemins NVMe à essayer pour un disque Windows (`/dev/sda` → `/dev/nvme0` d'abord).
#[cfg_attr(not(windows), allow(dead_code))]
fn nvme_paths(name: &str) -> Vec<String> {
    let first = crate::windows_health::drive_index(name).filter(|n| *n < 8);
    let mut v: Vec<u32> = first.into_iter().collect();
    v.extend((0..4).filter(|n| Some(*n) != first));
    v.into_iter().map(|n| format!("/dev/nvme{n}")).collect()
}

/// Messages de smartctl indiquant un manque de droits (Windows et Linux).
/// Sous Windows, smartctl signale `Open failed, Error=5` (ERROR_ACCESS_DENIED).
pub fn looks_like_permission(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    let denied_code = t.match_indices("error=5").any(|(i, m)| !t[i + m.len()..].starts_with(|c: char| c.is_ascii_digit()));
    denied_code
        || ["permission denied", "access is denied", "operation not permitted", "administrator", "root"]
            .iter()
            .any(|k| t.contains(k))
}

#[cfg(windows)]
fn extract_embedded(data_dir: &Path) -> Result<PathBuf, Error> {
    use sha2::{Digest, Sha256};
    let dir = data_dir.join("bin");
    let path = dir.join("smartctl.exe");
    let up_to_date = std::fs::read(&path)
        .map(|bytes| hex::encode(Sha256::digest(&bytes)) == EMBEDDED_SHA256)
        .unwrap_or(false);
    if !up_to_date {
        std::fs::create_dir_all(&dir).map_err(|e| Error::Extract(e.to_string()))?;
        std::fs::write(&path, EMBEDDED).map_err(|e| Error::Extract(e.to_string()))?;
        log::info!("smartctl extrait dans {}", path.display());
    }
    Ok(path)
}

#[cfg(not(windows))]
fn find_in_system() -> Option<PathBuf> {
    let from_path = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).map(|d| d.join("smartctl")).collect::<Vec<_>>())
        .unwrap_or_default();
    from_path
        .into_iter()
        .chain(["/usr/sbin/smartctl", "/sbin/smartctl", "/usr/local/sbin/smartctl"].map(PathBuf::from))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_modes_cover_every_announced_type() {
        assert!(!has_smart_data(&Disk::default()));
        // SSD NVMe annoncé « ata » ou « scsi » (Intel RST / VMD) : nvme essayé en premier.
        assert_eq!(FALLBACK_TYPES[0], "nvme");
        for t in ["ata", "scsi", "sat", "auto"] {
            assert!(FALLBACK_TYPES.contains(&t), "{t}");
        }
    }

    #[test]
    fn nvme_paths_start_with_the_same_number() {
        assert_eq!(nvme_paths("/dev/sdb")[..2], ["/dev/nvme1".to_string(), "/dev/nvme0".to_string()]);
        assert_eq!(nvme_paths("/dev/sda").len(), 4);
    }

    #[test]
    fn permission_messages_are_recognized() {
        assert!(looks_like_permission("Smartctl open device: /dev/sda failed: Permission denied"));
        assert!(looks_like_permission("/dev/sda: Access is denied."));
        assert!(looks_like_permission(r"\\.\PhysicalDrive0: Open failed, Error=5"));
        assert!(!looks_like_permission(r"\\.\PhysicalDrive0: Open failed, Error=50"));
        assert!(!looks_like_permission("Unknown USB bridge [0x152d:0x0578]"));
    }

    #[cfg(windows)]
    #[test]
    fn embedded_binary_matches_its_checksum() {
        use sha2::{Digest, Sha256};
        assert_eq!(hex::encode(Sha256::digest(EMBEDDED)), EMBEDDED_SHA256);
    }

    #[test]
    fn error_keys_exist_for_every_variant() {
        for e in [Error::NotFound, Error::Extract(String::new()), Error::Spawn(String::new()),
                  Error::Output(String::new()), Error::NeedsAdmin, Error::Open(String::new()),
                  Error::IntelRst, Error::WindowsOnly] {
            assert!(e.key().0.starts_with("error."));
        }
    }
}
