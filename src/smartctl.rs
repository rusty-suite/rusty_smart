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
        }
    }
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
        Ok(parse_scan(&json))
    }

    /// Lecture complète d'un appareil (`-x` : informations, attributs, journaux).
    pub fn read(&self, dev: &DeviceRef) -> Result<Disk, Error> {
        let json = self.run_json(&["-x", "-d", &dev.dev_type, &dev.name])?;
        let mut disk = parse_disk(&json);
        let status = disk.exit_status.unwrap_or(0);
        if status & (exit::COMMAND_LINE | exit::OPEN_FAILED) != 0 && disk.model.is_none() {
            let text = disk.messages.iter().map(|m| m.text.clone()).collect::<Vec<_>>().join(" ");
            return Err(if looks_like_permission(&text) { Error::NeedsAdmin } else { Error::Open(text) });
        }
        if disk.device.is_none() {
            disk.device = Some(dev.clone());
        }
        Ok(disk)
    }

    /// Lance un auto-test (le disque le déroule seul, la lecture suivante en montre l'avancement).
    pub fn start_test(&self, dev: &DeviceRef, kind: TestKind) -> Result<(), Error> {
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
                  Error::Output(String::new()), Error::NeedsAdmin, Error::Open(String::new())] {
            assert!(e.key().0.starts_with("error."));
        }
    }
}
