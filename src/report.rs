//! Rapport des disques : Markdown lisible (à joindre à un ticket, à archiver) et JSON
//! complet (données brutes pour un autre outil).
//!
//! Le rapport ne contient que des informations sur le matériel ; le numéro de série,
//! qui identifie un appareil précis, n'y figure que si l'utilisateur le demande.

use crate::health::{assess, Assessment};
use crate::model::Disk;
use rusty_core::Lang;
use serde::Serialize;

/// Options du rapport.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub include_serial: bool,
}

/// Taille lisible en unités décimales (comme les fabricants de disques).
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1000.0 && unit + 1 < UNITS.len() {
        v /= 1000.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[unit]) }
}

/// Secteurs : (sains, total, défectueux). Défectueux = réalloués (attribut 5), en attente
/// (197) et incorrigibles (198). Disques ATA seulement : un SSD NVMe n'expose pas ses
/// secteurs, mais un pourcentage de réserve.
pub fn sectors(d: &Disk) -> Option<(u64, u64, u64)> {
    let total = d.total_sectors.filter(|t| *t > 0)?;
    if d.is_nvme() {
        return None;
    }
    let bad: u64 = [5u32, 197, 198]
        .iter()
        .filter_map(|id| d.attribute(*id))
        .filter_map(|a| a.raw)
        .map(|v| v.max(0) as u64)
        .sum();
    Some((total.saturating_sub(bad), total, bad))
}

/// Nombre avec séparateur de milliers (espace fine insécable).
pub fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{202F}');
        }
        out.push(c);
    }
    out
}

/// Texte d'une raison du bilan dans la langue active.
pub fn reason_text(lang: &Lang, r: &crate::health::Reason) -> String {
    let args: Vec<(&str, &str)> = r.args.iter().map(|(k, v)| (*k, v.as_str())).collect();
    lang.tf(r.key, &args)
}

pub fn markdown(lang: &Lang, disks: &[Disk], opts: Options, smartctl_version: &str, app_version: &str) -> String {
    let unknown = lang.t("details.unknown");
    let or_unknown = |v: Option<String>| v.unwrap_or_else(|| unknown.clone());
    let mut md = String::new();
    md.push_str(&format!("# {}\n\n", lang.t("report.title")));
    md.push_str(&format!(
        "{} : {} · Rusty Smart {app_version} · smartctl {smartctl_version}\n\n",
        lang.t("report.generated"),
        chrono::Local::now().format("%Y-%m-%d %H:%M")
    ));
    for d in disks {
        let a: Assessment = assess(d);
        md.push_str(&format!("## {}\n\n", d.title()));
        md.push_str(&format!("**{}** : {}\n\n", lang.t("report.verdict"), lang.t(a.level.key())));
        for r in &a.reasons {
            md.push_str(&format!("- {}\n", reason_text(lang, r)));
        }
        md.push('\n');
        md.push_str(&format!("| {} | {} |\n|---|---|\n", lang.t("report.field"), lang.t("report.value")));
        let mut row = |k: &str, v: String| md.push_str(&format!("| {} | {} |\n", lang.t(k), v.replace('|', "/")));
        row("details.device", or_unknown(d.device.as_ref().map(|x| format!("{} ({})", x.name, x.dev_type))));
        row("details.family", or_unknown(d.model_family.clone()));
        if opts.include_serial {
            row("details.serial", or_unknown(d.serial.clone()));
        }
        row("details.firmware", or_unknown(d.firmware.clone()));
        row("details.capacity", or_unknown(d.capacity_bytes.map(human_bytes)));
        row("details.kind", kind_text(lang, d));
        row("details.temperature", or_unknown(d.temperature_c.map(|t| format!("{t} °C"))));
        row("details.power_on", or_unknown(d.power_on_hours.map(|h| format!("{h} h"))));
        row("details.power_cycles", or_unknown(d.power_cycles.map(|c| c.to_string())));
        if let Some(n) = &d.nvme {
            row("details.wear", or_unknown(n.percentage_used.map(|p| format!("{p} %"))));
            row("details.spare", or_unknown(n.available_spare.map(|p| format!("{p} %"))));
            row("details.media_errors", or_unknown(n.media_errors.map(|c| c.to_string())));
            row("details.written", or_unknown(n.data_units_written.map(|u| human_bytes(u * 512_000))));
        }
        md.push('\n');
        if !d.attributes.is_empty() {
            md.push_str(&format!(
                "| ID | {} | {} | {} | {} | {} |\n|---|---|---|---|---|---|\n",
                lang.t("attr.name"), lang.t("attr.value"), lang.t("attr.worst"), lang.t("attr.threshold"), lang.t("attr.raw")
            ));
            for at in &d.attributes {
                md.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} |\n",
                    at.id,
                    attribute_label(lang, at.id, &at.name),
                    at.value.map(|v| v.to_string()).unwrap_or_default(),
                    at.worst.map(|v| v.to_string()).unwrap_or_default(),
                    at.thresh.map(|v| v.to_string()).unwrap_or_default(),
                    at.raw_string
                ));
            }
            md.push('\n');
        }
    }
    md
}

/// Type de disque lisible (SSD NVMe, SSD SATA, disque dur 7200 tr/min…).
pub fn kind_text(lang: &Lang, d: &Disk) -> String {
    match (d.is_nvme(), d.rotation_rpm) {
        (true, _) => lang.t("kind.nvme"),
        (false, Some(0)) => lang.t("kind.ssd"),
        (false, Some(rpm)) => lang.tf("kind.hdd", &[("rpm", &rpm.to_string())]),
        (false, None) => lang.t("details.unknown"),
    }
}

/// Nom traduit d'un attribut ATA connu, sinon le nom de smartctl.
pub fn attribute_label(lang: &Lang, id: u32, fallback: &str) -> String {
    let key = format!("attr.id_{id}");
    if lang.has(&key) { lang.t(&key) } else { fallback.replace('_', " ") }
}

#[derive(Serialize)]
struct JsonDisk<'a> {
    disk: &'a Disk,
    assessment: Assessment,
}

/// JSON complet : données lues et bilan, numéro de série retiré sauf demande.
pub fn json(disks: &[Disk], opts: Options) -> String {
    let cleaned: Vec<Disk> = disks
        .iter()
        .cloned()
        .map(|mut d| {
            if !opts.include_serial {
                d.serial = None;
            }
            d
        })
        .collect();
    let items: Vec<JsonDisk> = cleaned.iter().map(|d| JsonDisk { disk: d, assessment: assess(d) }).collect();
    serde_json::to_string_pretty(&items).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_disk;

    fn lang() -> Lang {
        Lang::load(crate::lang::PACKS, &std::env::temp_dir().join("rusty_smart_report_test"), "FR_fr")
    }

    fn disk() -> Disk {
        let path = format!("{}/tests/fixtures/ata_hdd.json", env!("CARGO_MANIFEST_DIR"));
        parse_disk(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
    }

    #[test]
    fn sectors_count_bad_ones() {
        let d = disk();
        assert_eq!(sectors(&d), Some((3_907_029_160, 3_907_029_168, 8)));
        assert_eq!(grouped(3_907_029_168), "3\u{202F}907\u{202F}029\u{202F}168");
        assert_eq!(grouped(512), "512");
    }

    #[test]
    fn sizes_use_decimal_units() {
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2_000_398_934_016), "2.0 TB");
    }

    #[test]
    fn markdown_hides_serial_by_default() {
        let md = markdown(&lang(), &[disk()], Options::default(), "7.5", "0.1.0");
        assert!(md.contains("WDC WD20EZRZ-00Z5HB0"));
        assert!(!md.contains("WD-WCC4M0000000"));
        assert!(md.contains("Secteurs réalloués"));
        let md = markdown(&lang(), &[disk()], Options { include_serial: true }, "7.5", "0.1.0");
        assert!(md.contains("WD-WCC4M0000000"));
    }

    #[test]
    fn json_contains_assessment_without_serial() {
        let j = json(&[disk()], Options::default());
        assert!(j.contains("\"assessment\""));
        assert!(!j.contains("WD-WCC4M0000000"));
    }
}
