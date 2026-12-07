//! Bilan de santé d'un disque : verdict simple (bon, à surveiller, critique, inconnu) et
//! raisons lisibles.
//!
//! Les règles reprennent les indicateurs reconnus comme annonciateurs de panne
//! (secteurs réalloués, en attente, incorrigibles ; usure et réserve NVMe ; verdict du
//! disque lui-même). Chaque raison est une clé de langue + ses variables, pour être
//! affichée dans la langue choisie et reprise telle quelle dans le rapport.

use crate::model::Disk;
use serde::Serialize;

/// Niveau du bilan, du meilleur au pire (l'ordre sert à garder le pire).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Level {
    Good,
    Unknown,
    Warning,
    Critical,
}

impl Level {
    /// Clé de langue du libellé.
    pub fn key(self) -> &'static str {
        match self {
            Level::Good => "health.good",
            Level::Unknown => "health.unknown",
            Level::Warning => "health.warning",
            Level::Critical => "health.critical",
        }
    }
}

/// Une raison du bilan : clé de langue et variables (`{count}`, `{value}`…).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reason {
    pub level: Level,
    pub key: &'static str,
    pub args: Vec<(&'static str, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Assessment {
    pub level: Level,
    pub reasons: Vec<Reason>,
}

/// Seuils de température (°C) au-delà desquels on signale une chaleur excessive.
/// Les disques à plateaux supportent moins bien la chaleur que les SSD.
pub const TEMP_WARN_HDD: i64 = 55;
pub const TEMP_WARN_SSD: i64 = 70;
/// Usure NVMe (%) à partir de laquelle on conseille de prévoir le remplacement.
pub const NVME_WEAR_WARN: i64 = 90;

/// Identifiants des attributs ATA surveillés.
pub mod attr {
    pub const REALLOCATED: u32 = 5;
    pub const REPORTED_UNCORRECTABLE: u32 = 187;
    pub const PENDING: u32 = 197;
    pub const OFFLINE_UNCORRECTABLE: u32 = 198;
    pub const UDMA_CRC: u32 = 199;
    /// Usure restante en % sur de nombreux SSD SATA (valeur normalisée).
    pub const SSD_LIFE_LEFT: [u32; 3] = [231, 233, 202];
}

pub fn assess(d: &Disk) -> Assessment {
    let mut reasons = Vec::new();
    let mut add = |level, key, args: Vec<(&'static str, String)>| reasons.push(Reason { level, key, args });

    if d.smart_available == Some(false) {
        add(Level::Unknown, "reason.smart_unavailable", vec![]);
    } else if d.smart_enabled == Some(false) {
        add(Level::Unknown, "reason.smart_disabled", vec![]);
    }

    match d.smart_passed {
        Some(false) => add(Level::Critical, "reason.self_assessment_failed", vec![]),
        Some(true) => {}
        None if d.attributes.is_empty() && d.nvme.is_none() => add(Level::Unknown, "reason.no_data", vec![]),
        None => {}
    }

    // ── Attributs ATA ───────────────────────────────────────────────────────────
    for a in &d.attributes {
        if a.when_failed == "now" {
            add(Level::Critical, "reason.attribute_failing", vec![("name", a.name.clone())]);
        } else if a.when_failed == "past" {
            add(Level::Warning, "reason.attribute_failed_past", vec![("name", a.name.clone())]);
        }
    }
    let raw = |id| d.attribute(id).and_then(|a| a.raw).filter(|v| *v > 0);
    if let Some(n) = raw(attr::REALLOCATED) {
        add(Level::Warning, "reason.reallocated", vec![("count", n.to_string())]);
    }
    if let Some(n) = raw(attr::PENDING) {
        add(Level::Critical, "reason.pending", vec![("count", n.to_string())]);
    }
    if let Some(n) = raw(attr::OFFLINE_UNCORRECTABLE) {
        add(Level::Critical, "reason.uncorrectable", vec![("count", n.to_string())]);
    }
    if let Some(n) = raw(attr::REPORTED_UNCORRECTABLE) {
        add(Level::Warning, "reason.reported_uncorrectable", vec![("count", n.to_string())]);
    }
    if let Some(n) = raw(attr::UDMA_CRC) {
        add(Level::Warning, "reason.crc_errors", vec![("count", n.to_string())]);
    }
    if let Some(left) = attr::SSD_LIFE_LEFT
        .iter()
        .find_map(|id| d.attribute(*id))
        .filter(|a| a.name.to_ascii_lowercase().contains("life") || a.name.to_ascii_lowercase().contains("wear"))
        .and_then(|a| a.value)
    {
        if left <= 100 - NVME_WEAR_WARN {
            add(Level::Warning, "reason.wear", vec![("value", (100 - left).to_string())]);
        }
    }

    // ── NVMe ────────────────────────────────────────────────────────────────────
    if let Some(n) = &d.nvme {
        if let Some(cw) = n.critical_warning.filter(|v| *v != 0) {
            add(Level::Critical, "reason.nvme_critical_warning", vec![("value", format!("0x{cw:02X}"))]);
        }
        if let (Some(spare), Some(th)) = (n.available_spare, n.available_spare_threshold) {
            if spare < th {
                add(Level::Critical, "reason.nvme_spare_low", vec![("value", spare.to_string()), ("threshold", th.to_string())]);
            }
        }
        if let Some(used) = n.percentage_used {
            if used >= 100 {
                add(Level::Critical, "reason.wear_out", vec![("value", used.to_string())]);
            } else if used >= NVME_WEAR_WARN {
                add(Level::Warning, "reason.wear", vec![("value", used.to_string())]);
            }
        }
        if let Some(e) = n.media_errors.filter(|v| *v > 0) {
            add(Level::Warning, "reason.nvme_media_errors", vec![("count", e.to_string())]);
        }
    }

    // ── Compléments de Windows ──────────────────────────────────────────────────
    if let Some(w) = &d.windows {
        if w.predict_failure == Some(true) {
            add(Level::Critical, "reason.windows_predict_failure", vec![]);
        }
        let count = |kinds: &[crate::model::EventKind]| w.events.iter().filter(|e| kinds.contains(&e.kind)).map(|e| e.count).sum::<u32>();
        use crate::model::EventKind as K;
        let media = count(&[K::BadBlock, K::Hardware, K::Paging]);
        if media > 0 {
            add(Level::Warning, "reason.windows_disk_errors", vec![("count", media.to_string())]);
        }
        let resets = count(&[K::Reset, K::Timeout, K::Controller, K::Retried]);
        if resets > 0 {
            add(Level::Warning, "reason.windows_resets", vec![("count", resets.to_string())]);
        }
        if count(&[K::FileSystem]) > 0 {
            add(Level::Warning, "reason.windows_filesystem", vec![]);
        }
    }

    // ── Température ─────────────────────────────────────────────────────────────
    if let Some(t) = d.temperature_c {
        let limit = if d.is_solid_state() == Some(true) { TEMP_WARN_SSD } else { TEMP_WARN_HDD };
        if t >= limit {
            add(Level::Warning, "reason.hot", vec![("value", t.to_string()), ("limit", limit.to_string())]);
        }
    }

    // ── Dernier auto-test ───────────────────────────────────────────────────────
    if let Some(last) = d.self_tests.first() {
        if last.passed == Some(false) {
            add(Level::Critical, "reason.self_test_failed", vec![("status", last.status.clone())]);
        }
    }

    // Disque sans données SMART mais mémoire relue (vérification directe) : le résultat de la
    // lecture donne le verdict ; « SMART indisponible » reste affiché comme simple information.
    if let Some(rc) = &d.read_check {
        for r in reasons.iter_mut().filter(|r| r.level == Level::Unknown) {
            r.level = Level::Good;
        }
        let zones = rc.zones.to_string();
        match rc.verdict() {
            crate::media::Verdict::Failing => reasons.push(Reason { level: Level::Critical, key: "reason.read_bad", args: vec![("count", rc.bad_sectors.to_string())] }),
            crate::media::Verdict::Degraded => reasons.push(Reason { level: Level::Warning, key: "reason.read_slow", args: vec![("count", rc.slow_blocks.to_string())] }),
            crate::media::Verdict::Good if rc.zones == 0 => reasons.push(Reason { level: Level::Good, key: "reason.read_full_ok", args: vec![] }),
            crate::media::Verdict::Good => reasons.push(Reason { level: Level::Good, key: "reason.read_ok", args: vec![("zones", zones)] }),
        }
    }

    let level = reasons.iter().map(|r| r.level).max().unwrap_or(Level::Good);
    // « Inconnu » seul ne doit pas masquer un verdict positif du disque.
    let level = if level == Level::Unknown && d.smart_passed == Some(true) { Level::Good } else { level };
    if reasons.is_empty() {
        reasons.push(Reason { level: Level::Good, key: "reason.all_good", args: vec![] });
    }
    Assessment { level, reasons }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{parse_disk, AtaAttribute, NvmeHealth};

    fn fixture(name: &str) -> Disk {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        parse_disk(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
    }

    fn keys(a: &Assessment) -> Vec<&str> {
        a.reasons.iter().map(|r| r.key).collect()
    }

    fn attr(id: u32, raw: i64) -> AtaAttribute {
        AtaAttribute {
            id,
            name: format!("attr_{id}"),
            value: Some(100),
            worst: Some(100),
            thresh: Some(0),
            raw: Some(raw),
            raw_string: raw.to_string(),
            prefailure: false,
            when_failed: String::new(),
        }
    }

    /// Sans SMART : « inconnu » ; mémoire relue : bon, à surveiller ou critique selon la lecture.
    #[test]
    fn read_check_replaces_unknown() {
        use crate::media::ReadCheck;
        let mut d = Disk { smart_available: Some(false), ..Default::default() };
        assert_eq!(assess(&d).level, Level::Unknown);
        d.read_check = Some(ReadCheck { zones: 64, bytes_read: 64 << 20, bad_sectors: 0, slow_blocks: 0, avg_speed: 40.0 });
        let a = assess(&d);
        assert_eq!(a.level, Level::Good);
        assert!(a.reasons.iter().any(|r| r.key == "reason.read_ok") && a.reasons.iter().any(|r| r.key == "reason.smart_unavailable"));
        d.read_check = Some(ReadCheck { zones: 64, bytes_read: 64 << 20, bad_sectors: 3, slow_blocks: 0, avg_speed: 40.0 });
        assert_eq!(assess(&d).level, Level::Critical);
        d.read_check = Some(ReadCheck { zones: 0, bytes_read: 200 << 20, bad_sectors: 0, slow_blocks: 50, avg_speed: 40.0 });
        assert_eq!(assess(&d).level, Level::Warning);
    }

    #[test]
    fn reallocated_sectors_are_a_warning() {
        let a = assess(&fixture("ata_hdd.json"));
        assert_eq!(a.level, Level::Warning);
        assert_eq!(keys(&a), vec!["reason.reallocated"]);
        assert_eq!(a.reasons[0].args, vec![("count", "8".to_string())]);
    }

    #[test]
    fn healthy_nvme_is_good() {
        let a = assess(&fixture("nvme.json"));
        assert_eq!(a.level, Level::Good);
        assert_eq!(keys(&a), vec!["reason.all_good"]);
    }

    #[test]
    fn pending_sectors_are_critical() {
        let d = Disk { smart_passed: Some(true), attributes: vec![attr(attr::PENDING, 3)], ..Disk::default() };
        assert_eq!(assess(&d).level, Level::Critical);
    }

    #[test]
    fn failed_self_assessment_is_critical() {
        let d = Disk { smart_passed: Some(false), ..Disk::default() };
        assert_eq!(assess(&d).level, Level::Critical);
    }

    #[test]
    fn worn_nvme_and_low_spare() {
        let mut d = fixture("nvme.json");
        d.nvme = Some(NvmeHealth { percentage_used: Some(95), ..NvmeHealth::default() });
        assert_eq!(assess(&d).level, Level::Warning);
        d.nvme = Some(NvmeHealth { available_spare: Some(5), available_spare_threshold: Some(10), ..NvmeHealth::default() });
        assert_eq!(assess(&d).level, Level::Critical);
    }

    #[test]
    fn hot_hdd_but_not_hot_ssd() {
        let hdd = Disk { smart_passed: Some(true), rotation_rpm: Some(7200), temperature_c: Some(58), ..Disk::default() };
        assert_eq!(assess(&hdd).level, Level::Warning);
        let ssd = Disk { rotation_rpm: Some(0), ..hdd };
        assert_eq!(assess(&ssd).level, Level::Good);
    }

    #[test]
    fn no_data_is_unknown() {
        let d = Disk::default();
        assert_eq!(assess(&d).level, Level::Unknown);
        assert_eq!(keys(&assess(&d)), vec!["reason.no_data"]);
    }
}
