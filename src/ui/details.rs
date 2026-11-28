//! Détail d'un disque : identité, bilan complet, compteurs NVMe ou attributs ATA.

use super::{info_row, level_style, state_banners, verdict};
use crate::app::App;
use crate::health::assess;
use crate::report::{attribute_label, human_bytes, kind_text, reason_text};
use rusty_ui::{self as ui_kit, tokens as tk, Text};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    if state_banners(app, ui) {
        return;
    }
    let Some(entry) = app.entries.get(app.selected) else { return };
    let disk = match &entry.result {
        Ok(d) => d.clone(),
        Err(e) => {
            ui_kit::banner(ui, ui_kit::Tone::Warning, &entry.dev.name, Some(&app.error_text(e)));
            return;
        }
    };
    let lang = app.lang.clone();
    let unknown = lang.t("details.unknown");
    let opt = |v: Option<String>| v.unwrap_or_else(|| unknown.clone());

    // ── Bilan ───────────────────────────────────────────────────────────────────
    let a = assess(&disk);
    ui_kit::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(Text::Heading.rich(disk.title()).color(tk::TEXT_PRIMARY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| verdict(ui, app, a.level));
        });
        for r in &a.reasons {
            let (color, icon) = level_style(r.level);
            ui.horizontal(|ui| {
                ui.label(ui_kit::icons::rich(icon, 14.0).color(color));
                ui.label(Text::Body.rich(reason_text(&lang, r)).color(tk::TEXT_PRIMARY));
            });
        }
    });

    // ── Identité et usage ───────────────────────────────────────────────────────
    ui.label(Text::Overline.rich(lang.t("details.identity")).color(tk::TEXT_SECONDARY));
    ui_kit::card(ui, |ui| {
        egui::Grid::new("identity").num_columns(2).spacing([tk::SPACE_6, tk::SPACE_2]).show(ui, |ui| {
            info_row(ui, &lang.t("details.device"), &opt(disk.device.as_ref().map(|d| format!("{} ({}, {})", d.name, d.protocol, d.dev_type))));
            info_row(ui, &lang.t("details.family"), &opt(disk.model_family.clone()));
            info_row(ui, &lang.t("details.serial"), &opt(disk.serial.clone()));
            info_row(ui, &lang.t("details.firmware"), &opt(disk.firmware.clone()));
            info_row(ui, &lang.t("details.capacity"), &opt(disk.capacity_bytes.map(human_bytes)));
            if let Some((ok, total, _)) = crate::report::sectors(&disk) {
                let (ok, total) = (crate::report::grouped(ok), crate::report::grouped(total));
                let text = lang.tf("details.sectors_value", &[("healthy", &ok), ("total", &total)]);
                info_row(ui, &lang.t("details.sectors"), &text);
            }
            info_row(ui, &lang.t("details.kind"), &kind_text(&lang, &disk));
            if let Some(f) = &disk.form_factor {
                info_row(ui, &lang.t("details.form_factor"), f);
            }
            if let Some(s) = &disk.interface_speed {
                info_row(ui, &lang.t("details.interface"), s);
            }
            info_row(ui, &lang.t("details.temperature"), &opt(disk.temperature_c.map(|t| format!("{t} °C"))));
            info_row(ui, &lang.t("details.power_on"), &opt(disk.power_on_hours.map(|h| format!("{h} h"))));
            info_row(ui, &lang.t("details.power_cycles"), &opt(disk.power_cycles.map(|c| c.to_string())));
        });
    });

    // ── NVMe ────────────────────────────────────────────────────────────────────
    if let Some(n) = &disk.nvme {
        ui.label(Text::Overline.rich(lang.t("details.nvme_health")).color(tk::TEXT_SECONDARY));
        ui_kit::card(ui, |ui| {
            egui::Grid::new("nvme").num_columns(2).spacing([tk::SPACE_6, tk::SPACE_2]).show(ui, |ui| {
                info_row(ui, &lang.t("details.wear"), &opt(n.percentage_used.map(|p| format!("{p} %"))));
                info_row(ui, &lang.t("details.spare"), &opt(n.available_spare.map(|p| {
                    let th = n.available_spare_threshold.map(|t| format!(" ({} {t} %)", lang.t("details.threshold"))).unwrap_or_default();
                    format!("{p} %{th}")
                })));
                info_row(ui, &lang.t("details.written"), &opt(n.data_units_written.map(|u| human_bytes(u * 512_000))));
                info_row(ui, &lang.t("details.read"), &opt(n.data_units_read.map(|u| human_bytes(u * 512_000))));
                info_row(ui, &lang.t("details.media_errors"), &opt(n.media_errors.map(|c| c.to_string())));
                info_row(ui, &lang.t("details.error_log"), &opt(n.error_log_entries.map(|c| c.to_string())));
                info_row(ui, &lang.t("details.unsafe_shutdowns"), &opt(n.unsafe_shutdowns.map(|c| c.to_string())));
            });
        });
    }

    // ── Attributs ATA ───────────────────────────────────────────────────────────
    if !disk.attributes.is_empty() {
        ui.label(Text::Overline.rich(lang.t("details.attributes")).color(tk::TEXT_SECONDARY));
        ui.label(Text::Caption.rich(lang.t("details.attributes_help")).color(tk::TEXT_SECONDARY));
        ui_kit::card(ui, |ui| {
            egui::Grid::new("attributes").num_columns(6).striped(true).spacing([tk::SPACE_4, tk::SPACE_2]).show(ui, |ui| {
                for h in ["ID", &lang.t("attr.name"), &lang.t("attr.value"), &lang.t("attr.worst"), &lang.t("attr.threshold"), &lang.t("attr.raw")] {
                    ui.label(Text::Label.rich(h).color(tk::TEXT_SECONDARY));
                }
                ui.end_row();
                for at in &disk.attributes {
                    // Sous le seuil maintenant ou par le passé : ligne colorée et marquée.
                    let color = match at.when_failed.as_str() {
                        "now" => tk::DANGER,
                        "past" => tk::WARNING,
                        _ => tk::TEXT_PRIMARY,
                    };
                    ui.label(Text::Mono.rich(at.id.to_string()).color(color));
                    let mut name = attribute_label(&lang, at.id, &at.name);
                    if !at.when_failed.is_empty() {
                        name = format!("{name} ({})", lang.t(&format!("attr.failed_{}", if at.when_failed == "now" { "now" } else { "past" })));
                    }
                    ui.label(Text::Body.rich(name).color(color)).on_hover_text(&at.name);
                    for v in [at.value, at.worst, at.thresh] {
                        ui.label(Text::Mono.rich(v.map(|v| v.to_string()).unwrap_or_default()).color(color));
                    }
                    ui.label(Text::Mono.rich(&at.raw_string).color(color));
                    ui.end_row();
                }
            });
        });
    }

    // ── Messages de smartctl ────────────────────────────────────────────────────
    if !disk.messages.is_empty() {
        ui.label(Text::Overline.rich(lang.t("details.messages")).color(tk::TEXT_SECONDARY));
        ui_kit::card(ui, |ui| {
            for m in &disk.messages {
                ui.label(Text::MonoSmall.rich(&m.text).color(tk::TEXT_SECONDARY));
            }
        });
    }
}
