//! Rapport : aperçu Markdown, copie, export Markdown ou JSON.

use super::state_banners;
use crate::app::{App, VERSION};
use crate::model::Disk;
use crate::report::{self, Options};
use rusty_ui::{self as ui_kit, tokens as tk, ButtonKind, Text, Tone};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.label(Text::Caption.rich(app.lang.t("report.intro")).color(tk::TEXT_SECONDARY));
    if state_banners(app, ui) {
        return;
    }
    let disks: Vec<Disk> = app.entries.iter().filter_map(|e| e.result.as_ref().ok().cloned()).collect();
    if disks.is_empty() {
        ui_kit::banner(ui, Tone::Info, &app.lang.t("report.nothing"), None);
        return;
    }

    ui_kit::card(ui, |ui| {
        let value = if app.settings.include_serial { app.lang.t("report.yes") } else { app.lang.t("report.no") };
        let before = app.settings.include_serial;
        ui_kit::setting_row(ui, &app.lang.t("report.include_serial"), Some(&app.lang.t("report.include_serial_help")), |ui| {
            ui_kit::slider2(ui, &mut app.settings.include_serial, &value);
        });
        if before != app.settings.include_serial {
            app.save_settings();
        }
    });

    // PDF : réglage propre (numéro de série inclus par défaut) distinct du Markdown et du JSON.
    ui_kit::card(ui, |ui| {
        let value = if app.settings.pdf_include_serial { app.lang.t("report.yes") } else { app.lang.t("report.no") };
        let before = app.settings.pdf_include_serial;
        ui_kit::setting_row(ui, &app.lang.t("report.pdf_include_serial"), Some(&app.lang.t("report.pdf_include_serial_help")), |ui| {
            ui_kit::slider2(ui, &mut app.settings.pdf_include_serial, &value);
        });
        if before != app.settings.pdf_include_serial {
            app.save_settings();
        }
    });

    let opts = Options { include_serial: app.settings.include_serial };
    let md = report::markdown(&app.lang, &disks, opts, &app.smartctl_version, VERSION);
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M").to_string();

    ui.horizontal(|ui| {
        if ui_kit::button_icon(ui, ui_kit::icons::DOWNLOAD, &app.lang.t("report.export_pdf"), ButtonKind::Primary).clicked() {
            app.export_pdf();
        }
        if ui_kit::button_icon(ui, ui_kit::icons::DOWNLOAD, &app.lang.t("report.export_md"), ButtonKind::Secondary).clicked() {
            app.save_file(&format!("rusty_smart-{stamp}.md"), "Markdown", "md", md.as_bytes());
        }
        if ui_kit::button_icon(ui, ui_kit::icons::DOWNLOAD, &app.lang.t("report.export_json"), ButtonKind::Secondary).clicked() {
            let json = report::json(&disks, opts);
            app.save_file(&format!("rusty_smart-{stamp}.json"), "JSON", "json", json.as_bytes());
        }
        if ui_kit::button_icon(ui, ui_kit::icons::COPY, &app.lang.t("report.copy"), ButtonKind::Secondary).clicked() {
            ui.ctx().copy_text(md.clone());
            let title = app.lang.t("report.copied");
            app.toasts.push(Tone::Success, title, String::new());
        }
    });

    ui_kit::card(ui, |ui| {
        ui.label(Text::MonoSmall.rich(&md).color(tk::TEXT_PRIMARY));
    });
}
