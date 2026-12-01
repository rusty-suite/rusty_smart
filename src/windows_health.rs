//! Santé d'un disque fournie par Windows lui-même, quand smartctl ne peut pas le lire.
//!
//! Cas typique : SSD NVMe derrière le pilote Intel RST VMD (`iaStorVD`), qui refuse les
//! commandes directes de smartctl (NVMe comme ATA). Windows garde pourtant ses propres
//! compteurs (« Storage Reliability Counters ») : état de santé, température, usure,
//! heures de fonctionnement, erreurs non corrigées. Les attributs SMART détaillés et les
//! auto-tests restent indisponibles ; l'interface l'indique.
//!
//! Lecture seule (`Get-PhysicalDisk`, `Get-StorageReliabilityCounter`) ; les compteurs
//! demandent les droits administrateur, comme smartctl.

use crate::model::{DeviceRef, Disk, NvmeHealth, WindowsSource};

/// Valeurs renvoyées par PowerShell (champs absents = inconnus).
#[derive(Debug, Default, serde::Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct WinHealth {
    pub name: Option<String>,
    pub serial: Option<String>,
    pub firmware: Option<String>,
    pub size: Option<u64>,
    pub bus: Option<String>,
    pub media: Option<String>,
    pub health: Option<String>,
    pub temp: Option<i64>,
    pub wear: Option<i64>,
    pub hours: Option<u64>,
    pub cycles: Option<u64>,
    pub read_err: Option<u64>,
    pub write_err: Option<u64>,
    pub intel_rst: bool,
}

/// Numéro du disque Windows (`\\.\PhysicalDriveN`) d'un nom smartctl : `/dev/sda` = 0,
/// `/dev/sdb` = 1, `/dev/sdaa` = 26 ; `/dev/pdN` = N.
pub fn drive_index(name: &str) -> Option<u32> {
    if let Some(n) = name.strip_prefix("/dev/pd") {
        return n.parse().ok();
    }
    let letters = name.strip_prefix("/dev/sd")?;
    if letters.is_empty() || !letters.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    // Même numérotation que smartctl : a..z, puis aa..zz.
    let mut n: u32 = 0;
    for b in letters.bytes() {
        n = n * 26 + u32::from(b - b'a' + 1);
    }
    Some(n - 1)
}

/// Disque construit à partir des valeurs de Windows.
pub fn to_disk(h: &WinHealth, dev: &DeviceRef) -> Disk {
    let ssd = h.media.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("SSD"));
    let nvme = h.bus.as_deref().is_some_and(|b| b.eq_ignore_ascii_case("NVMe"))
        || h.name.as_deref().is_some_and(|n| n.to_ascii_uppercase().contains("NVME"));
    let uncorrected = match (h.read_err, h.write_err) {
        (None, None) => None,
        (r, w) => Some(r.unwrap_or(0) + w.unwrap_or(0)),
    };
    let mut used = dev.clone();
    used.dev_type = "windows".into();
    used.open_error = None;
    if nvme {
        used.protocol = "NVMe".into();
    }
    Disk {
        device: Some(used),
        model: h.name.clone().filter(|s| !s.trim().is_empty()),
        serial: h.serial.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        firmware: h.firmware.clone().filter(|s| !s.trim().is_empty()),
        capacity_bytes: h.size.filter(|s| *s > 0),
        rotation_rpm: ssd.then_some(0),
        // « Healthy » / « Unhealthy » ; « Warning » et inconnu : pas de verdict tranché.
        smart_passed: match h.health.as_deref() {
            Some(s) if s.eq_ignore_ascii_case("Healthy") => Some(true),
            Some(s) if s.eq_ignore_ascii_case("Unhealthy") => Some(false),
            _ => None,
        },
        // 0 °C : capteur non transmis par le pilote.
        temperature_c: h.temp.filter(|t| *t > 0),
        power_on_hours: h.hours,
        power_cycles: h.cycles,
        nvme: (nvme || ssd).then(|| NvmeHealth { percentage_used: h.wear, media_errors: uncorrected, ..NvmeHealth::default() }),
        windows_source: Some(if h.intel_rst { WindowsSource::IntelRst } else { WindowsSource::Other }),
        ..Disk::default()
    }
}

/// Lit les valeurs de Windows pour le disque `index`. None : rien d'exploitable.
#[cfg(windows)]
pub fn query(index: u32) -> Option<WinHealth> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = format!(
        r#"$ErrorActionPreference='SilentlyContinue'
$d = Get-PhysicalDisk | Where-Object {{ $_.DeviceId -eq '{index}' }} | Select-Object -First 1
if (-not $d) {{ exit 3 }}
$r = $d | Get-StorageReliabilityCounter
$rst = [bool](Get-CimInstance Win32_SCSIController | Where-Object {{ $_.DriverName -like 'iaStor*' }})
[pscustomobject]@{{ Name=$d.FriendlyName; Serial=$d.SerialNumber; Firmware=$d.FirmwareVersion; Size=[uint64]$d.Size;
  Bus=[string]$d.BusType; Media=[string]$d.MediaType; Health=[string]$d.HealthStatus;
  Temp=$r.Temperature; Wear=$r.Wear; Hours=$r.PowerOnHours; Cycles=$r.StartStopCycleCount;
  ReadErr=$r.ReadErrorsUncorrected; WriteErr=$r.WriteErrorsUncorrected; IntelRst=$rst }} | ConvertTo-Json -Compress"#
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        log::warn!("Disque {index} : Windows ne donne aucune information (code {:?})", out.status.code());
        return None;
    }
    let h: WinHealth = serde_json::from_slice(&out.stdout).map_err(|e| log::warn!("Réponse de Windows illisible : {e}")).ok()?;
    // Sans aucune valeur de santé, l'affichage n'apporterait rien de plus que l'erreur.
    let useful = h.health.is_some() || h.temp.is_some() || h.wear.is_some() || h.hours.is_some();
    log::info!(
        "Disque {index} lu par Windows : bus {}, santé {}, compteurs {}, Intel RST {}",
        h.bus.as_deref().unwrap_or("?"),
        h.health.as_deref().unwrap_or("?"),
        if h.temp.is_some() || h.wear.is_some() || h.hours.is_some() { "oui" } else { "non" },
        if h.intel_rst { "oui" } else { "non" }
    );
    useful.then_some(h)
}

#[cfg(not(windows))]
pub fn query(_index: u32) -> Option<WinHealth> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_names_map_to_windows_numbers() {
        assert_eq!(drive_index("/dev/sda"), Some(0));
        assert_eq!(drive_index("/dev/sdc"), Some(2));
        assert_eq!(drive_index("/dev/sdaa"), Some(26));
        assert_eq!(drive_index("/dev/pd3"), Some(3));
        assert_eq!(drive_index("/dev/nvme0"), None);
        assert_eq!(drive_index("/dev/sd1"), None);
    }

    #[test]
    fn windows_values_become_a_disk() {
        let json = r#"{"Name":"NVMe KBG40ZNV1T02 KIOXIA","Serial":" X ","Firmware":"1","Size":1024209543168,"Bus":"RAID","Media":"SSD","Health":"Healthy","Temp":38,"Wear":3,"Hours":4100,"Cycles":900,"ReadErr":0,"WriteErr":null,"IntelRst":true}"#;
        let h: WinHealth = serde_json::from_str(json).unwrap();
        let dev = DeviceRef { name: "/dev/sda".into(), dev_type: "ata".into(), protocol: String::new(), open_error: None };
        let d = to_disk(&h, &dev);
        assert_eq!(d.smart_passed, Some(true));
        assert_eq!(d.temperature_c, Some(38));
        assert_eq!(d.power_on_hours, Some(4100));
        assert_eq!(d.serial.as_deref(), Some("X"));
        assert_eq!(d.nvme.as_ref().and_then(|n| n.percentage_used), Some(3));
        assert_eq!(d.nvme.as_ref().and_then(|n| n.media_errors), Some(0));
        assert_eq!(d.windows_source, Some(WindowsSource::IntelRst));
        assert!(d.is_nvme());
        assert_eq!(d.device.unwrap().dev_type, "windows");
        // Température 0 : capteur absent.
        let h0 = WinHealth { temp: Some(0), ..WinHealth::default() };
        assert_eq!(to_disk(&h0, &DeviceRef::default()).temperature_c, None);
    }
}
