//! Détail d'un disque : identité, bilan complet, compteurs NVMe ou attributs ATA.

use super::{info_row, level_style, quick_status, state_banners, verdict};
use crate::app::App;
use crate::health::assess;
use crate::report::{self, reason_text, Options};
use rusty_ui::{self as ui_kit, tokens as tk, Text};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    if state_banners(app, ui) {
        return;
    }
    let Some(entry) = app.entries.get(app.selected) else { return };
    let disk = match (&entry.result, app.quick.state(&entry.dev.name)) {
        (Ok(d), _) => d.clone(),
        // smartctl n'a rien pu lire, mais la mémoire a été vérifiée : bilan de la lecture.
        (Err(e), Some(crate::quick_check::State::Done(rc))) => {
            ui_kit::banner(ui, ui_kit::Tone::Info, &entry.dev.name, Some(&app.error_text(e)));
            let mut d = crate::quick_check::as_disk(rc);
            d.device = Some(entry.dev.clone());
            d
        }
        (Err(e), _) => {
            ui_kit::banner(ui, ui_kit::Tone::Warning, &entry.dev.name, Some(&app.error_text(e)));
            quick_status(app, ui, entry);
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
        }        quick_status(app, ui, entry);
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

    // ── Compléments de Windows ──────────────────────────────────────────────────
    if let Some(w) = &disk.windows {
        ui.label(Text::Overline.rich(lang.t("windows.title")).color(tk::TEXT_SECONDARY));
        ui_kit::card(ui, |ui| {
            egui::Grid::new("windows").num_columns(2).spacing([tk::SPACE_6, tk::SPACE_2]).show(ui, |ui| {
                let unknown = lang.t("windows.unknown");
                let n = |v: Option<u64>| v.map(|v| v.to_string()).unwrap_or_else(|| unknown.clone());
                if let Some(t) = w.temperature_max_c {
                    info_row(ui, &lang.t("windows.temp_max"), &format!("{t} °C"));
                }
                info_row(ui, &lang.t("windows.read_errors"), &lang.tf("windows.errors_line", &[("total", &n(w.read_errors_total)), ("corrected", &n(w.read_errors_corrected)), ("uncorrected", &n(w.read_errors_uncorrected))]));
                info_row(ui, &lang.t("windows.write_errors"), &lang.tf("windows.errors_line", &[("total", &n(w.write_errors_total)), ("corrected", &n(w.write_errors_corrected)), ("uncorrected", &n(w.write_errors_uncorrected))]));
                if w.read_latency_max_ms.is_some() || w.write_latency_max_ms.is_some() || w.flush_latency_max_ms.is_some() {
                    let ms = |v: Option<u64>| v.map(|v| format!("{v} ms")).unwrap_or_else(|| unknown.clone());
                    info_row(ui, &lang.t("windows.latency"), &lang.tf("windows.latency_line", &[("read", &ms(w.read_latency_max_ms)), ("write", &ms(w.write_latency_max_ms)), ("flush", &ms(w.flush_latency_max_ms))]));
                }
                if let Some(m) = &w.manufactured {
                    info_row(ui, &lang.t("windows.manufactured"), m);
                }
                if let Some(c) = w.load_unload_cycles {
                    info_row(ui, &lang.t("windows.load_unload"), &c.to_string());
                }
                if let Some(o) = &w.operational {
                    info_row(ui, &lang.t("windows.operational"), o);
                }
                let pf = match w.predict_failure {
                    Some(true) => lang.t("windows.predict_yes"),
                    Some(false) => lang.t("windows.predict_no"),
                    None => lang.t("windows.predict_none"),
                };
                info_row(ui, &lang.t("windows.predict"), &pf);
            });
            ui.add_space(tk::SPACE_2);
            ui.label(Text::Label.rich(lang.t("windows.events")).color(tk::TEXT_SECONDARY));
            if w.events.is_empty() {
                ui.label(Text::Body.rich(lang.t("windows.events_none")).color(tk::SUCCESS));
            }
            for e in &w.events {
                ui.label(Text::Body.rich(lang.tf("windows.event_line", &[("count", &e.count.to_string()), ("kind", &lang.t(e.kind.key())), ("last", &e.last)])).color(tk::WARNING));
            }
            ui.label(Text::Caption.rich(lang.t("windows.events_help")).color(tk::TEXT_MUTED));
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
