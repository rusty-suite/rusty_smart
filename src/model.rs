//! Modèle d'un disque, construit depuis la sortie JSON de `smartctl` (`--json`).
//!
//! La lecture est tolérante : chaque champ est facultatif, car `smartctl` ne renvoie que
//! ce que le disque, le pont USB et le pilote savent fournir. Un champ absent reste
//! `None` et s'affiche « inconnu », jamais d'erreur.

use serde::Serialize;
use serde_json::Value;

/// Un appareil trouvé par `smartctl --scan-open`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DeviceRef {
    /// Nom passé à smartctl (ex. `/dev/sda`, `/dev/nvme0`).
    pub name: String,
    /// Type de pilote smartctl (ex. `sat`, `nvme`, `ata`, `scsi`, `sntjmicron`).
    pub dev_type: String,
    /// Protocole annoncé (ex. `ATA`, `NVMe`, `SCSI`).
    pub protocol: String,
    /// Erreur d'ouverture signalée pendant la recherche (droits, pont non reconnu…).
    pub open_error: Option<String>,
}

/// Attribut SMART d'un disque ATA/SATA.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AtaAttribute {
    pub id: u32,
    /// Nom donné par smartctl (anglais, ex. `Reallocated_Sector_Ct`).
    pub name: String,
    /// Valeur normalisée actuelle, la pire, et le seuil du fabricant.
    pub value: Option<i64>,
    pub worst: Option<i64>,
    pub thresh: Option<i64>,
    /// Valeur brute (compteur réel : secteurs, heures, degrés…).
    pub raw: Option<i64>,
    pub raw_string: String,
    /// Attribut de pré-défaillance (une valeur sous le seuil annonce une panne).
    pub prefailure: bool,
    /// `now` : sous le seuil maintenant ; `past` : l'a été ; vide sinon.
    pub when_failed: String,
}

/// Journal de santé NVMe (SMART / Health Information, page 02h).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NvmeHealth {
    pub critical_warning: Option<u64>,
    pub available_spare: Option<i64>,
    pub available_spare_threshold: Option<i64>,
    /// Usure estimée par le fabricant, en % (peut dépasser 100).
    pub percentage_used: Option<i64>,
    /// Unités de 512 000 octets.
    pub data_units_read: Option<u64>,
    pub data_units_written: Option<u64>,
    pub unsafe_shutdowns: Option<u64>,
    pub media_errors: Option<u64>,
    pub error_log_entries: Option<u64>,
}

/// Une entrée du journal des auto-tests.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SelfTestEntry {
    pub kind: String,
    pub status: String,
    pub passed: Option<bool>,
    pub hours: Option<u64>,
}

/// Auto-test en cours (pourcentage restant ou accompli selon le protocole).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunningTest {
    pub description: String,
    /// Avancement 0..=100.
    pub progress: Option<u8>,
}

/// Message de smartctl (avertissement, erreur de lecture…).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Message {
    pub text: String,
    pub severity: String,
}

/// Tout ce que l'on sait d'un disque.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Disk {
    pub device: Option<DeviceRef>,
    pub model_family: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    pub capacity_bytes: Option<u64>,
    /// Nombre de secteurs logiques adressables (`user_capacity.blocks`).
    pub total_sectors: Option<u64>,
    /// Vitesse de rotation (tr/min) ; `Some(0)` = SSD.
    pub rotation_rpm: Option<u64>,
    pub form_factor: Option<String>,
    pub interface_speed: Option<String>,
    pub smart_available: Option<bool>,
    pub smart_enabled: Option<bool>,
    /// Verdict global du disque lui-même (`smart_status.passed`).
    pub smart_passed: Option<bool>,
    pub temperature_c: Option<i64>,
    pub power_on_hours: Option<u64>,
    pub power_cycles: Option<u64>,
    pub attributes: Vec<AtaAttribute>,
    pub nvme: Option<NvmeHealth>,
    pub self_tests: Vec<SelfTestEntry>,
    pub running_test: Option<RunningTest>,
    /// Durées conseillées des auto-tests court et long, en minutes.
    pub short_test_minutes: Option<u64>,
    pub long_test_minutes: Option<u64>,
    pub messages: Vec<Message>,
    /// Code de sortie de smartctl (masque de bits, voir `smartctl(8)`).
    pub exit_status: Option<i64>,
    /// Données limitées fournies par Windows (smartctl n'a pas pu lire le disque) :
    /// pas d'attributs détaillés ni d'auto-tests. Voir `windows_health`.
    pub windows_source: Option<WindowsSource>,
    /// Vérification de la mémoire par lecture directe (disque sans données SMART : cartes
    /// SD / CompactFlash, clés, boîtiers USB) : remplace le verdict « inconnu ».
    pub read_check: Option<crate::media::ReadCheck>,
    /// Compléments fournis par Windows (compteurs, prédiction de panne, journal système).
    pub windows: Option<WindowsExtra>,
}

/// Compléments de santé fournis par Windows (`Get-StorageReliabilityCounter`,
/// `MSStorageDriver_FailurePredictStatus`, journal « Système »).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WindowsExtra {
    pub temperature_max_c: Option<i64>,
    pub read_errors_total: Option<u64>,
    pub read_errors_corrected: Option<u64>,
    pub read_errors_uncorrected: Option<u64>,
    pub write_errors_total: Option<u64>,
    pub write_errors_corrected: Option<u64>,
    pub write_errors_uncorrected: Option<u64>,
    /// Latences maximales observées, en millisecondes.
    pub read_latency_max_ms: Option<u64>,
    pub write_latency_max_ms: Option<u64>,
    pub flush_latency_max_ms: Option<u64>,
    pub manufactured: Option<String>,
    pub load_unload_cycles: Option<u64>,
    /// État de fonctionnement selon Windows (« OK », « Degraded »…).
    pub operational: Option<String>,
    /// Prédiction de panne du pilote (None = non fournie).
    pub predict_failure: Option<bool>,
    /// Erreurs de disque du journal système, 30 derniers jours, regroupées par type.
    pub events: Vec<DiskEvent>,
}

/// Erreurs d'un même type dans le journal système.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DiskEvent {
    pub kind: EventKind,
    pub count: u32,
    /// Dernière occurrence (`AAAA-MM-JJ HH:MM`).
    pub last: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum EventKind {
    /// disk 7 : bloc défectueux.
    BadBlock,
    /// disk 11 : erreur du contrôleur.
    Controller,
    /// disk 51 : erreur pendant une pagination.
    Paging,
    /// disk 153 : opération répétée.
    Retried,
    /// disk 154 : erreur matérielle.
    Hardware,
    /// 129 (stornvme, storahci, iaStor) : réinitialisation du périphérique.
    Reset,
    /// 9 : délai dépassé.
    Timeout,
    /// Ntfs 55 / 98 : système de fichiers endommagé (vérification du disque nécessaire).
    FileSystem,
}

impl EventKind {
    pub fn key(self) -> &'static str {
        match self {
            EventKind::BadBlock => "windows.ev_bad_block",
            EventKind::Controller => "windows.ev_controller",
            EventKind::Paging => "windows.ev_paging",
            EventKind::Retried => "windows.ev_retried",
            EventKind::Hardware => "windows.ev_hardware",
            EventKind::Reset => "windows.ev_reset",
            EventKind::Timeout => "windows.ev_timeout",
            EventKind::FileSystem => "windows.ev_filesystem",
        }
    }

    /// Type d'une entrée du journal (fournisseur, numéro) ; None = sans rapport avec la santé.
    pub fn of(provider: &str, id: u32) -> Option<EventKind> {
        let p = provider.to_ascii_lowercase();
        match (p.as_str(), id) {
            ("disk", 7) => Some(EventKind::BadBlock),
            ("disk", 11) => Some(EventKind::Controller),
            ("disk", 51) => Some(EventKind::Paging),
            ("disk", 153) => Some(EventKind::Retried),
            ("disk", 154) => Some(EventKind::Hardware),
            // 137 (gestionnaire de transactions) est courant et bénin : non compté.
            ("ntfs", 55 | 98) => Some(EventKind::FileSystem),
            (_, 129) if p != "ntfs" => Some(EventKind::Reset),
            (_, 9) if p != "ntfs" && p != "disk" => Some(EventKind::Timeout),
            _ => None,
        }
    }
}

/// Pourquoi les données viennent de Windows et non de smartctl.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum WindowsSource {
    /// SSD derrière le pilote Intel RST VMD, qui bloque les commandes SMART directes.
    IntelRst,
    /// Autre pilote qui refuse smartctl.
    Other,
}

impl Disk {
    /// Nom lisible : modèle, sinon nom de l'appareil.
    pub fn title(&self) -> String {
        self.model
            .clone()
            .or_else(|| self.device.as_ref().map(|d| d.name.clone()))
            .unwrap_or_default()
    }

    pub fn is_nvme(&self) -> bool {
        self.nvme.is_some()
            || self.device.as_ref().is_some_and(|d| d.protocol.eq_ignore_ascii_case("nvme"))
    }

    /// `true` pour un SSD (rotation 0 ou NVMe), `false` pour un disque à plateaux.
    pub fn is_solid_state(&self) -> Option<bool> {
        if self.is_nvme() {
            return Some(true);
        }
        self.rotation_rpm.map(|r| r == 0)
    }

    pub fn attribute(&self, id: u32) -> Option<&AtaAttribute> {
        self.attributes.iter().find(|a| a.id == id)
    }
}

// ─── Lecture du JSON ──────────────────────────────────────────────────────────

fn s(v: &Value, path: &[&str]) -> Option<String> {
    get(v, path).and_then(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty())
}
fn i(v: &Value, path: &[&str]) -> Option<i64> {
    get(v, path).and_then(Value::as_i64)
}
fn u(v: &Value, path: &[&str]) -> Option<u64> {
    get(v, path).and_then(Value::as_u64)
}
fn b(v: &Value, path: &[&str]) -> Option<bool> {
    get(v, path).and_then(Value::as_bool)
}
fn get<'a>(v: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter().try_fold(v, |cur, key| cur.get(key))
}

/// Appareils de `smartctl --scan-open --json`.
pub fn parse_scan(json: &Value) -> Vec<DeviceRef> {
    json.get("devices")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(parse_device).collect())
        .unwrap_or_default()
}

fn parse_device(v: &Value) -> Option<DeviceRef> {
    Some(DeviceRef {
        name: s(v, &["name"])?,
        dev_type: s(v, &["type"]).unwrap_or_default(),
        protocol: s(v, &["protocol"]).unwrap_or_default(),
        open_error: s(v, &["open_error"]),
    })
}

/// Disque complet depuis `smartctl -x --json`.
pub fn parse_disk(json: &Value) -> Disk {
    let mut d = Disk {
        device: json.get("device").and_then(parse_device),
        model_family: s(json, &["model_family"]),
        model: s(json, &["model_name"]).or_else(|| s(json, &["scsi_model_name"])),
        serial: s(json, &["serial_number"]),
        firmware: s(json, &["firmware_version"]).or_else(|| s(json, &["scsi_revision"])),
        capacity_bytes: u(json, &["user_capacity", "bytes"]).or_else(|| u(json, &["nvme_total_capacity"])),
        total_sectors: u(json, &["user_capacity", "blocks"]),
        rotation_rpm: u(json, &["rotation_rate"]),
        form_factor: s(json, &["form_factor", "name"]),
        interface_speed: s(json, &["interface_speed", "current", "string"]),
        smart_available: b(json, &["smart_support", "available"]),
        smart_enabled: b(json, &["smart_support", "enabled"]),
        smart_passed: b(json, &["smart_status", "passed"]),
        temperature_c: i(json, &["temperature", "current"]),
        power_on_hours: u(json, &["power_on_time", "hours"]),
        power_cycles: u(json, &["power_cycle_count"]),
        short_test_minutes: u(json, &["ata_smart_data", "self_test", "polling_minutes", "short"]),
        long_test_minutes: u(json, &["ata_smart_data", "self_test", "polling_minutes", "extended"]),
        exit_status: i(json, &["smartctl", "exit_status"]),
        ..Disk::default()
    };

    if let Some(table) = get(json, &["ata_smart_attributes", "table"]).and_then(Value::as_array) {
        d.attributes = table
            .iter()
            .filter_map(|a| {
                Some(AtaAttribute {
                    id: u(a, &["id"])? as u32,
                    name: s(a, &["name"]).unwrap_or_default(),
                    value: i(a, &["value"]),
                    worst: i(a, &["worst"]),
                    thresh: i(a, &["thresh"]),
                    raw: i(a, &["raw", "value"]),
                    raw_string: s(a, &["raw", "string"]).unwrap_or_default(),
                    prefailure: b(a, &["flags", "prefailure"]).unwrap_or(false),
                    when_failed: s(a, &["when_failed"]).unwrap_or_default(),
                })
            })
            .collect();
    }

    if let Some(log) = json.get("nvme_smart_health_information_log") {
        d.nvme = Some(NvmeHealth {
            critical_warning: u(log, &["critical_warning"]),
            available_spare: i(log, &["available_spare"]),
            available_spare_threshold: i(log, &["available_spare_threshold"]),
            percentage_used: i(log, &["percentage_used"]),
            data_units_read: u(log, &["data_units_read"]),
            data_units_written: u(log, &["data_units_written"]),
            unsafe_shutdowns: u(log, &["unsafe_shutdowns"]),
            media_errors: u(log, &["media_errors"]),
            error_log_entries: u(log, &["num_err_log_entries"]),
        });
        // Certains ponts ne remplissent pas les champs génériques : repli sur le journal NVMe.
        d.temperature_c = d.temperature_c.or_else(|| i(log, &["temperature"]));
        d.power_on_hours = d.power_on_hours.or_else(|| u(log, &["power_on_hours"]));
        d.power_cycles = d.power_cycles.or_else(|| u(log, &["power_cycles"]));
    }

    d.self_tests = parse_self_tests(json);
    d.running_test = parse_running_test(json);

    if let Some(msgs) = get(json, &["smartctl", "messages"]).and_then(Value::as_array) {
        d.messages = msgs
            .iter()
            .filter_map(|m| {
                Some(Message {
                    text: s(m, &["string"])?,
                    severity: s(m, &["severity"]).unwrap_or_else(|| "information".into()),
                })
            })
            .collect();
    }
    d
}

fn parse_self_tests(json: &Value) -> Vec<SelfTestEntry> {
    let ata = get(json, &["ata_smart_self_test_log", "standard", "table"])
        .or_else(|| get(json, &["ata_smart_self_test_log", "extended", "table"]))
        .and_then(Value::as_array);
    if let Some(table) = ata {
        return table
            .iter()
            .map(|t| SelfTestEntry {
                kind: s(t, &["type", "string"]).unwrap_or_default(),
                status: s(t, &["status", "string"]).unwrap_or_default(),
                passed: b(t, &["status", "passed"]),
                hours: u(t, &["lifetime_hours"]),
            })
            .collect();
    }
    get(json, &["nvme_self_test_log", "table"])
        .and_then(Value::as_array)
        .map(|table| {
            table
                .iter()
                .map(|t| SelfTestEntry {
                    kind: s(t, &["self_test_code", "string"]).unwrap_or_default(),
                    status: s(t, &["self_test_result", "string"]).unwrap_or_default(),
                    passed: i(t, &["self_test_result", "value"]).map(|v| v == 0),
                    hours: u(t, &["power_on_hours"]),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_running_test(json: &Value) -> Option<RunningTest> {
    // ATA : status.value 0xF? = test en cours, remaining_percent = reste à faire.
    if let Some(st) = get(json, &["ata_smart_data", "self_test", "status"]) {
        let value = u(st, &["value"]).unwrap_or(0);
        if value >> 4 == 0x0F {
            let remaining = u(st, &["remaining_percent"]).unwrap_or(100).min(100) as u8;
            return Some(RunningTest {
                description: s(st, &["string"]).unwrap_or_default(),
                progress: Some(100 - remaining),
            });
        }
    }
    // NVMe : opération en cours non nulle, pourcentage accompli.
    let log = json.get("nvme_self_test_log")?;
    let op = u(log, &["current_self_test_operation", "value"]).unwrap_or(0);
    (op != 0).then(|| RunningTest {
        description: s(log, &["current_self_test_operation", "string"]).unwrap_or_default(),
        progress: u(log, &["current_self_test_completion_percent"]).map(|p| p.min(100) as u8),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn scan_lists_devices_and_open_errors() {
        let devices = parse_scan(&fixture("scan.json"));
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].name, "/dev/sda");
        assert_eq!(devices[1].protocol, "NVMe");
        assert!(devices[2].open_error.is_some());
    }

    #[test]
    fn ata_disk_is_read() {
        let d = parse_disk(&fixture("ata_hdd.json"));
        assert_eq!(d.model.as_deref(), Some("WDC WD20EZRZ-00Z5HB0"));
        assert_eq!(d.rotation_rpm, Some(5400));
        assert_eq!(d.is_solid_state(), Some(false));
        assert_eq!(d.smart_passed, Some(true));
        assert_eq!(d.temperature_c, Some(34));
        assert_eq!(d.attribute(5).and_then(|a| a.raw), Some(8));
        assert_eq!(d.self_tests.len(), 2);
        assert_eq!(d.long_test_minutes, Some(250));
        assert!(d.running_test.is_none());
    }

    #[test]
    fn nvme_disk_is_read() {
        let d = parse_disk(&fixture("nvme.json"));
        assert!(d.is_nvme());
        let n = d.nvme.as_ref().unwrap();
        assert_eq!(n.percentage_used, Some(3));
        assert_eq!(d.power_on_hours, Some(4321));
        assert_eq!(d.running_test.as_ref().and_then(|t| t.progress), Some(40));
    }

    #[test]
    fn missing_fields_stay_unknown() {
        let d = parse_disk(&serde_json::json!({"device": {"name": "/dev/sdb"}}));
        assert_eq!(d.title(), "/dev/sdb");
        assert_eq!(d.smart_passed, None);
        assert_eq!(d.is_solid_state(), None);
    }
}
