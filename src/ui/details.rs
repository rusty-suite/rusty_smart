//! Détail d'un disque : identité, bilan complet, compteurs NVMe ou attributs ATA.

use super::{info_row, level_style, state_banners, verdict};
use crate::app::App;
use crate::health::assess;
use crate::report::{self, reason_text, Options};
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
    if let Some(src) = disk.windows_source {
        ui_kit::banner(ui, ui_kit::Tone::Info, &lang.t("limited.title"), Some(&lang.t(limited_key(src))));
    }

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
            // Le numéro de série est toujours affiché ici : l'écran est celui de l'utilisateur.
            for (k, v) in report::identity_rows(&lang, &disk, Options { include_serial: true }) {
                info_row(ui, &k, &v);
            }
        });
    });

    // ── NVMe ────────────────────────────────────────────────────────────────────
    if disk.nvme.is_some() {
        ui.label(Text::Overline.rich(lang.t("details.nvme_health")).color(tk::TEXT_SECONDARY));
        ui_kit::card(ui, |ui| {
            egui::Grid::new("nvme").num_columns(2).spacing([tk::SPACE_6, tk::SPACE_2]).show(ui, |ui| {
                for (k, v) in report::nvme_rows(&lang, &disk) {
                    info_row(ui, &k, &v);
                }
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
                    let name = report::attribute_name_with_status(&lang, at);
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

/// Explication des données limitées selon leur cause.
pub fn limited_key(src: crate::model::WindowsSource) -> &'static str {
    match src {
        crate::model::WindowsSource::IntelRst => "limited.intel_rst",
        crate::model::WindowsSource::Other => "limited.other",
    }
}
