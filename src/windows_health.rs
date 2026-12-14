//! Santé d'un disque fournie par Windows lui-même, quand smartctl ne peut pas le lire.
//!
//! Cas typique : SSD NVMe derrière le pilote Intel RST VMD (`iaStorVD`), qui refuse les
//! commandes directes de smartctl (NVMe comme ATA). Windows garde pourtant ses propres
//! compteurs (« Storage Reliability Counters ») : état de santé, température, usure,
//! heures de fonctionnement, erreurs non corrigées. Les attributs SMART détaillés et les
//! auto-tests restent indisponibles ; l'interface l'indique.
//!
//! Lecture seule, par l'API de Windows : WMI (disques physiques, compteurs de fiabilité,
//! prédiction de panne du pilote) et journal système (`EvtQuery`). Aucun programme
//! externe n'est lancé (un ancien passage par PowerShell faisait réagir les antivirus).
//! Les compteurs demandent les droits administrateur, comme smartctl.

use crate::model::{DeviceRef, DiskEvent, Disk, EventKind, NvmeHealth, WindowsExtra, WindowsSource};

/// Valeurs lues dans Windows (champs absents = inconnus).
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
    let h = native::read(index)?;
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

/// Pilote Intel RST (VMD ou RAID) présent sur un contrôleur de stockage (WMI) : explique
/// un disque que smartctl ne peut pas lire.
#[cfg(windows)]
pub fn intel_rst_present() -> bool {
    native::intel_rst()
}

#[cfg(not(windows))]
pub fn intel_rst_present() -> bool {
    false
}

/// Noms lisibles des valeurs numériques de WMI (mêmes noms que ceux de Windows).
// Fonctions pures testées partout, appelées seulement sous Windows : compilées pour
// Windows et pour les tests (sous Linux, leur analyse fait planter rustc 1.94).
#[cfg(any(windows, test))]
pub fn bus_name(v: u16) -> String {
    match v {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        15 => "File Backed Virtual",
        16 => "Storage Spaces",
        17 => "NVMe",
        _ => "Unknown",
    }
    .to_string()
}

// Fonctions pures testées partout, appelées seulement sous Windows : compilées pour
// Windows et pour les tests (sous Linux, leur analyse fait planter rustc 1.94).
#[cfg(any(windows, test))]
pub fn media_name(v: u16) -> String {
    match v {
        3 => "HDD",
        4 => "SSD",
        5 => "SCM",
        _ => "Unspecified",
    }
    .to_string()
}

pub fn health_name(v: u16) -> String {
    match v {
        0 => "Healthy",
        1 => "Warning",
        2 => "Unhealthy",
        _ => "Unknown",
    }
    .to_string()
}

pub fn operational_name(v: u16) -> String {
    match v {
        2 => "OK".into(),
        3 => "Degraded".into(),
        5 => "Predictive Failure".into(),
        6 => "Error".into(),
        10 => "Stopped".into(),
        11 => "In Service".into(),
        12 => "No Contact".into(),
        13 => "Lost Communication".into(),
        0xD00D => "Starting".into(),
        0xD00E => "Stopping".into(),
        0xD012 => "Failed Media".into(),
        0xD013 => "Split".into(),
        0xD014 => "Stale Metadata".into(),
        0xD015 => "IO Error".into(),
        0xD016 => "Unrecognized Metadata".into(),
        n => n.to_string(),
    }
}

/// Fournisseurs du journal système suivis (pilotes de stockage, NTFS).
// Fonctions pures testées partout, appelées seulement sous Windows : compilées pour
// Windows et pour les tests (sous Linux, leur analyse fait planter rustc 1.94).
#[cfg(any(windows, test))]
pub const EVENT_PROVIDERS: &[&str] = &["disk", "stornvme", "storahci", "storport", "iaStorVD", "iaStorAC", "iaStorA", "Ntfs"];

/// Une entrée « disk » ne compte que si elle nomme ce disque (`Harddisk<index>` suivi
/// d'autre chose qu'un chiffre : Harddisk1 ne doit pas compter pour Harddisk10).
pub fn names_disk(xml: &str, index: u32) -> bool {
    let tag = format!("Harddisk{index}");
    xml.match_indices(&tag).any(|(i, _)| !xml[i + tag.len()..].chars().next().is_some_and(|c| c.is_ascii_digit()))
}

/// Champs d'une entrée du journal (XML rendu par Windows) : fournisseur, numéro, date.
pub fn event_fields(xml: &str) -> Option<(String, u32, String)> {
    let attr = |tag: &str, name: &str| -> Option<String> {
        let start = xml.find(&format!("<{tag} "))?;
        let rest = &xml[start..];
        let end = rest.find('>')?;
        let a = rest[..end].find(&format!("{name}='")).map(|i| (i, '\'')).or_else(|| rest[..end].find(&format!("{name}=\"")).map(|i| (i, '"')))?;
        let v = &rest[a.0 + name.len() + 2..end];
        Some(v[..v.find(a.1)?].to_string())
    };
    let provider = attr("Provider", "Name")?;
    let id = {
        let s = xml.find("<EventID")?;
        let r = &xml[s..];
        let a = r.find('>')? + 1;
        r[a..a + r[a..].find('<')?].trim().parse().ok()?
    };
    let when = attr("TimeCreated", "SystemTime")?;
    Some((provider, id, when))
}

/// Date du journal (UTC, ISO 8601) en heure locale « AAAA-MM-JJ HH:MM ».
// Fonctions pures testées partout, appelées seulement sous Windows : compilées pour
// Windows et pour les tests (sous Linux, leur analyse fait planter rustc 1.94).
#[cfg(any(windows, test))]
pub fn local_time(iso: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(iso)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|_| iso.chars().take(16).collect::<String>().replace('T', " "))
}

/// Entrées regroupées par fournisseur et numéro (la plus récente d'abord en entrée).
pub fn group_events(entries: &[(String, u32, String)]) -> Vec<RawEvent> {
    let mut out: Vec<RawEvent> = Vec::new();
    for (provider, id, when) in entries {
        match out.iter_mut().find(|e| e.provider == *provider && e.id == *id) {
            Some(e) => {
                e.count += 1;
                if *when > e.last {
                    e.last = when.clone();
                }
            }
            None => out.push(RawEvent { provider: provider.clone(), id: *id, count: 1, last: when.clone() }),
        }
    }
    out
}

/// Accès à Windows (WMI par COM, journal par l'API Evt).
#[cfg(windows)]
mod native {
    use super::*;
    use serde::Deserialize;
    use std::collections::HashMap;
    use wmi::{COMLibrary, WMIConnection};

    /// COM pour ce fil : initialisé ici, ou déjà initialisé par l'appelant.
    fn com() -> Option<COMLibrary> {
        // SAFETY : `assume_initialized` seulement si COM est déjà prêt sur ce fil
        // (CoInitializeEx refusé pour un autre mode).
        COMLibrary::new().ok().or_else(|| Some(unsafe { COMLibrary::assume_initialized() }))
    }

    fn connect(namespace: &str) -> Option<WMIConnection> {
        WMIConnection::with_namespace_path(namespace, com()?).map_err(|e| log::warn!("WMI {namespace} : {e}")).ok()
    }

    #[derive(Deserialize, Debug)]
    #[serde(rename_all = "PascalCase")]
    struct PhysicalDisk {
        #[serde(rename = "__Path")]
        path: String,
        friendly_name: Option<String>,
        serial_number: Option<String>,
        firmware_version: Option<String>,
        size: Option<u64>,
        bus_type: Option<u16>,
        media_type: Option<u16>,
        health_status: Option<u16>,
        operational_status: Option<Vec<u16>>,
    }

    #[derive(Deserialize, Debug, Default)]
    #[serde(rename_all = "PascalCase", default)]
    struct Counter {
        temperature: Option<i64>,
        temperature_max: Option<i64>,
        wear: Option<i64>,
        power_on_hours: Option<u64>,
        start_stop_cycle_count: Option<u64>,
        read_errors_uncorrected: Option<u64>,
        write_errors_uncorrected: Option<u64>,
        read_errors_total: Option<u64>,
        read_errors_corrected: Option<u64>,
        write_errors_total: Option<u64>,
        write_errors_corrected: Option<u64>,
        read_latency_max: Option<u64>,
        write_latency_max: Option<u64>,
        flush_latency_max: Option<u64>,
        manufacture_date: Option<String>,
        load_unload_cycle_count: Option<u64>,
    }

    pub fn read(index: u32) -> Option<WinHealth> {
        let storage = connect(r"root\Microsoft\Windows\Storage")?;
        let disks: Vec<PhysicalDisk> = storage.raw_query(format!("SELECT * FROM MSFT_PhysicalDisk WHERE DeviceId = '{index}'")).map_err(|e| log::warn!("Disque {index} : {e}")).ok()?;
        let d = disks.into_iter().next()?;
        // Compteurs de fiabilité : demandent les droits administrateur (sinon absents).
        let counter: Counter = storage
            .raw_query::<Counter>(format!("ASSOCIATORS OF {{{}}} WHERE AssocClass = MSFT_PhysicalDiskToStorageReliabilityCounter", d.path))
            .ok()
            .and_then(|v| v.into_iter().next())
            .unwrap_or_default();
        Some(WinHealth {
            name: d.friendly_name,
            serial: d.serial_number,
            firmware: d.firmware_version,
            size: d.size,
            bus: d.bus_type.map(bus_name),
            media: d.media_type.map(media_name),
            health: d.health_status.map(health_name),
            operational: d.operational_status.map(|v| v.into_iter().map(operational_name).collect::<Vec<_>>().join(", ")),
            temp: counter.temperature,
            temp_max: counter.temperature_max,
            wear: counter.wear,
            hours: counter.power_on_hours,
            cycles: counter.start_stop_cycle_count,
            read_err: counter.read_errors_uncorrected,
            write_err: counter.write_errors_uncorrected,
            read_err_total: counter.read_errors_total,
            read_err_corrected: counter.read_errors_corrected,
            write_err_total: counter.write_errors_total,
            write_err_corrected: counter.write_errors_corrected,
            read_lat_max: counter.read_latency_max,
            write_lat_max: counter.write_latency_max,
            flush_lat_max: counter.flush_latency_max,
            manufactured: counter.manufacture_date,
            load_unload: counter.load_unload_cycle_count,
            intel_rst: intel_rst(),
            predict_failure: predict_failure(index),
            events: events(index),
        })
    }

    pub fn intel_rst() -> bool {
        let Some(c) = connect(r"root\cimv2") else { return false };
        c.raw_query::<HashMap<String, wmi::Variant>>("SELECT DriverName FROM Win32_SCSIController WHERE DriverName LIKE 'iaStor%'").is_ok_and(|v| !v.is_empty())
    }

    /// Prédiction de panne du pilote, retrouvée par l'identifiant matériel du disque.
    fn predict_failure(index: u32) -> Option<bool> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Drive {
            #[serde(rename = "PNPDeviceID")]
            pnp: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Status {
            instance_name: String,
            predict_failure: bool,
        }
        let pnp = connect(r"root\cimv2")?.raw_query::<Drive>(format!("SELECT PNPDeviceID FROM Win32_DiskDrive WHERE Index = {index}")).ok()?.into_iter().next()?.pnp?.to_lowercase();
        let all = connect(r"root\wmi")?.raw_query::<Status>("SELECT InstanceName, PredictFailure FROM MSStorageDriver_FailurePredictStatus").ok()?;
        all.into_iter().find(|s| s.instance_name.to_lowercase().starts_with(&pnp)).map(|s| s.predict_failure)
    }

    /// Journal système, 30 jours : erreurs et avertissements des pilotes de stockage.
    fn events(index: u32) -> Vec<RawEvent> {
        use windows_sys::Win32::System::EventLog::{EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender, EvtRenderEventXml};
        let providers = EVENT_PROVIDERS.iter().map(|p| format!("@Name='{p}'")).collect::<Vec<_>>().join(" or ");
        // 30 jours en millisecondes ; niveaux 1 à 3 (critique, erreur, avertissement).
        let xpath = format!("*[System[Provider[{providers}] and (Level=1 or Level=2 or Level=3) and TimeCreated[timediff(@SystemTime) <= 2592000000]]]");
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (channel, query) = (wide("System"), wide(&xpath));
        let mut entries = Vec::new();
        // SAFETY : poignées Evt fermées après usage ; tampons de rendu dimensionnés par
        // l'appel précédent (taille renvoyée en octets).
        unsafe {
            let q = EvtQuery(0, channel.as_ptr(), query.as_ptr(), EvtQueryChannelPath | EvtQueryReverseDirection);
            if q == 0 {
                return Vec::new();
            }
            let mut batch = [0isize; 64];
            'read: while entries.len() < 1000 {
                let mut got = 0u32;
                if EvtNext(q, batch.len() as u32, batch.as_mut_ptr(), 0, 0, &mut got) == 0 || got == 0 {
                    break;
                }
                for &h in &batch[..got as usize] {
                    let (mut used, mut props) = (0u32, 0u32);
                    EvtRender(0, h, EvtRenderEventXml, 0, std::ptr::null_mut(), &mut used, &mut props);
                    let mut buf = vec![0u16; used as usize / 2 + 1];
                    let ok = EvtRender(0, h, EvtRenderEventXml, (buf.len() * 2) as u32, buf.as_mut_ptr().cast(), &mut used, &mut props) != 0;
                    EvtClose(h);
                    if !ok {
                        continue;
                    }
                    let xml = String::from_utf16_lossy(&buf[..(used as usize / 2).saturating_sub(1)]);
                    if let Some((provider, id, when)) = event_fields(&xml) {
                        if provider != "disk" || names_disk(&xml, index) {
                            entries.push((provider, id, local_time(&when)));
                        }
                    }
                    if entries.len() >= 1000 {
                        break 'read;
                    }
                }
            }
            EvtClose(q);
        }
        group_events(&entries)
    }
}

#[cfg(not(windows))]
pub fn query(_index: u32) -> Option<WinHealth> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_entries_are_read_and_matched_to_the_right_disk() {
        let xml = "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='disk'/><EventID Qualifiers='49156'>7</EventID><Level>2</Level><TimeCreated SystemTime='2026-11-20T09:00:00.1234567Z'/></System><EventData><Data>\\Device\\Harddisk1\\DR1</Data></EventData></Event>";
        let (p, id, when) = event_fields(xml).unwrap();
        assert_eq!((p.as_str(), id), ("disk", 7));
        assert!(when.starts_with("2026-11-20T09:00"));
        assert!(names_disk(xml, 1));
        assert!(!names_disk(xml, 10) && !names_disk(xml, 0));
        assert!(!names_disk("Harddisk10\\DR10", 1));
        let g = group_events(&[("disk".into(), 7, "2026-11-20 10:00".into()), ("disk".into(), 7, "2026-11-21 08:00".into()), ("Ntfs".into(), 137, "x".into())]);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].count, g[0].last.as_str()), (2, "2026-11-21 08:00"));
    }

    /// Lecture réelle du disque 0 (sans droits : compteurs absents). Affiche ce que
    /// Windows renvoie ; `cargo test real_windows_disk -- --ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_windows_disk() {
        // Hors administrateur : relance de ce même test en administrateur (une demande
        // UAC), qui écrit ce qu'il lit dans un fichier ; les compteurs y sont présents.
        let out = std::env::temp_dir().join("rusty_smart_real_disk.txt");
        if !rusty_core::elevate::is_elevated() && std::env::var("RUSTY_SMART_ELEVATED_TEST").is_ok() {
            let _ = std::fs::remove_file(&out);
            let args = ["windows_health::tests::real_windows_disk", "--ignored", "--exact", "--nocapture"].map(String::from);
            let r = rusty_core::elevate::run_elevated_and_wait(&args);
            eprintln!("élevé : {r:?}\n{}", std::fs::read_to_string(&out).unwrap_or_default());
            return;
        }
        let h = native::read(0).expect("disque 0");
        if rusty_core::elevate::is_elevated() {
            let _ = std::fs::write(&out, format!("{h:#?}"));
        }
        eprintln!("{h:#?}");
        assert!(h.name.is_some() && h.health.is_some() && h.bus.is_some());
        eprintln!("Intel RST : {}", intel_rst_present());
    }

    #[test]
    fn wmi_numbers_get_windows_names() {
        assert_eq!(bus_name(17), "NVMe");
        assert_eq!(media_name(4), "SSD");
        assert_eq!(health_name(0), "Healthy");
        assert_eq!(operational_name(2), "OK");
    }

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
