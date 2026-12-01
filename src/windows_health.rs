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

use crate::model::{DeviceRef, DiskEvent, Disk, EventKind, NvmeHealth, WindowsExtra, WindowsSource};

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
    pub temp_max: Option<i64>,
    pub read_err_total: Option<u64>,
    pub read_err_corrected: Option<u64>,
    pub write_err_total: Option<u64>,
    pub write_err_corrected: Option<u64>,
    pub read_lat_max: Option<u64>,
    pub write_lat_max: Option<u64>,
    pub flush_lat_max: Option<u64>,
    pub manufactured: Option<String>,
    pub load_unload: Option<u64>,
    pub operational: Option<String>,
    pub predict_failure: Option<bool>,
    pub events: Vec<RawEvent>,
}

/// Entrées du journal système regroupées par fournisseur et numéro.
#[derive(Debug, Default, serde::Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct RawEvent {
    pub provider: String,
    pub id: u32,
    pub count: u32,
    pub last: String,
}

/// Compléments affichés (types d'erreurs connus seulement, regroupés).
pub fn extra(h: &WinHealth) -> WindowsExtra {
    let mut events: Vec<DiskEvent> = Vec::new();
    for e in &h.events {
        let Some(kind) = EventKind::of(&e.provider, e.id) else { continue };
        match events.iter_mut().find(|d| d.kind == kind) {
            Some(d) => {
                d.count += e.count;
                if e.last > d.last {
                    d.last = e.last.clone();
                }
            }
            None => events.push(DiskEvent { kind, count: e.count, last: e.last.clone() }),
        }
    }
    let text = |v: &Option<String>| v.clone().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    WindowsExtra {
        temperature_max_c: h.temp_max.filter(|t| *t > 0),
        read_errors_total: h.read_err_total,
        read_errors_corrected: h.read_err_corrected,
        read_errors_uncorrected: h.read_err,
        write_errors_total: h.write_err_total,
        write_errors_corrected: h.write_err_corrected,
        write_errors_uncorrected: h.write_err,
        read_latency_max_ms: h.read_lat_max,
        write_latency_max_ms: h.write_lat_max,
        flush_latency_max_ms: h.flush_lat_max,
        manufactured: text(&h.manufactured),
        load_unload_cycles: h.load_unload,
        operational: text(&h.operational),
        predict_failure: h.predict_failure,
        events,
    }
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
        windows: Some(extra(h)),
        ..Disk::default()
    }
}

/// Lit les valeurs de Windows pour le disque `index`. None : rien d'exploitable.
#[cfg(windows)]
pub fn query(index: u32) -> Option<WinHealth> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = format!(
        r#"[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference='SilentlyContinue'
$d = Get-PhysicalDisk | Where-Object {{ $_.DeviceId -eq '{index}' }} | Select-Object -First 1
if (-not $d) {{ exit 3 }}
$r = $d | Get-StorageReliabilityCounter
$rst = [bool](Get-CimInstance Win32_SCSIController | Where-Object {{ $_.DriverName -like 'iaStor*' }})
# Prédiction de panne du pilote, retrouvée par l'identifiant matériel du disque.
$pf = $null
$pnp = (Get-CimInstance Win32_DiskDrive | Where-Object {{ $_.Index -eq {index} }}).PNPDeviceID
if ($pnp) {{
  $st = Get-CimInstance -Namespace root\wmi -ClassName MSStorageDriver_FailurePredictStatus | Where-Object {{ $_.InstanceName -like ($pnp + '*') }} | Select-Object -First 1
  if ($st) {{ $pf = [bool]$st.PredictFailure }}
}}
# Journal système, 30 jours : erreurs et avertissements des pilotes de stockage. Les
# entrées « disk » ne comptent que si elles nomment ce disque (Harddisk{index}).
$since = (Get-Date).AddDays(-30)
$raw = Get-WinEvent -FilterHashtable @{{ LogName='System'; ProviderName=@('disk','stornvme','storahci','storport','iaStorVD','iaStorAC','iaStorA','Ntfs'); StartTime=$since }} -MaxEvents 1000
$raw = @($raw | Where-Object {{ $_.Level -le 3 -and ($_.ProviderName -ne 'disk' -or $_.Message -match 'Harddisk{index}\D') }})
$ev = @($raw | Group-Object ProviderName, Id | ForEach-Object {{ [pscustomobject]@{{ Provider=$_.Group[0].ProviderName; Id=$_.Group[0].Id; Count=$_.Count; Last=$_.Group[0].TimeCreated.ToString('yyyy-MM-dd HH:mm') }} }})
[pscustomobject]@{{ Name=$d.FriendlyName; Serial=$d.SerialNumber; Firmware=$d.FirmwareVersion; Size=[uint64]$d.Size;
  Bus=[string]$d.BusType; Media=[string]$d.MediaType; Health=[string]$d.HealthStatus; Operational=[string]$d.OperationalStatus;
  Temp=$r.Temperature; TempMax=$r.TemperatureMax; Wear=$r.Wear; Hours=$r.PowerOnHours; Cycles=$r.StartStopCycleCount;
  ReadErr=$r.ReadErrorsUncorrected; WriteErr=$r.WriteErrorsUncorrected;
  ReadErrTotal=$r.ReadErrorsTotal; ReadErrCorrected=$r.ReadErrorsCorrected; WriteErrTotal=$r.WriteErrorsTotal; WriteErrCorrected=$r.WriteErrorsCorrected;
  ReadLatMax=$r.ReadLatencyMax; WriteLatMax=$r.WriteLatencyMax; FlushLatMax=$r.FlushLatencyMax;
  Manufactured=[string]$r.ManufactureDate; LoadUnload=$r.LoadUnloadCycleCount;
  PredictFailure=$pf; Events=$ev; IntelRst=$rst }} | ConvertTo-Json -Compress -Depth 4"#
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
    fn windows_extras_and_journal_are_grouped() {
        let json = r#"{"Health":"Healthy","TempMax":61,"ReadErrTotal":12,"ReadErrCorrected":12,"ReadErr":0,"ReadLatMax":340,"Manufactured":" 2022 ","PredictFailure":false,
            "Events":[{"Provider":"disk","Id":7,"Count":2,"Last":"2026-11-20 10:00"},{"Provider":"stornvme","Id":129,"Count":1,"Last":"2026-11-28 09:12"},
                      {"Provider":"iaStorVD","Id":129,"Count":3,"Last":"2026-11-30 18:01"},{"Provider":"disk","Id":10,"Count":9,"Last":"2026-11-01 00:00"},{"Provider":"Ntfs","Id":137,"Count":1,"Last":"2026-11-27 18:58"}],"IntelRst":true}"#;
        let h: WinHealth = serde_json::from_str(json).unwrap();
        let x = extra(&h);
        assert_eq!(x.temperature_max_c, Some(61));
        assert_eq!((x.read_errors_total, x.read_errors_corrected, x.read_errors_uncorrected), (Some(12), Some(12), Some(0)));
        assert_eq!(x.read_latency_max_ms, Some(340));
        assert_eq!(x.manufactured.as_deref(), Some("2022"));
        assert_eq!(x.predict_failure, Some(false));
        // Deux pilotes, même type (réinitialisation) : regroupés, dernière date gardée ; disk 10 et Ntfs 137 ignorés.
        assert_eq!(x.events.len(), 2);
        let reset = x.events.iter().find(|e| e.kind == EventKind::Reset).unwrap();
        assert_eq!((reset.count, reset.last.as_str()), (4, "2026-11-30 18:01"));
        assert_eq!(x.events.iter().find(|e| e.kind == EventKind::BadBlock).unwrap().count, 2);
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
