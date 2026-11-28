//! Auto-tests : lancement d'un test court ou long et journal des tests du disque.
//!
//! Le disque déroule le test seul, en tâche de fond, même si le programme est fermé ;
//! l'avancement est relu automatiquement tant qu'un test tourne.

use super::state_banners;
use crate::app::App;
use crate::smartctl::TestKind;
use rusty_ui::{self as ui_kit, tokens as tk, ButtonKind, Text, Tone};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.label(Text::Caption.rich(app.lang.t("selftest.intro")).color(tk::TEXT_SECONDARY));
    if state_banners(app, ui) {
        return;
    }
    let Some(disk) = app.selected_disk().cloned() else {
        ui_kit::banner(ui, Tone::Info, &app.lang.t("selftest.unavailable"), None);
        return;
    };
    let lang = app.lang.clone();
    ui.label(Text::Heading.rich(disk.title()).color(tk::TEXT_PRIMARY));

    if let Some(t) = &disk.running_test {
        let progress = t.progress.unwrap_or(0);
        let label = lang.tf("selftest.running", &[("progress", &progress.to_string())]);
        ui_kit::progress_bar(ui, "selftest_progress", progress as f32 / 100.0, &label, &format!("{progress} %"), &[]);
        ui.label(Text::Caption.rich(&t.description).color(tk::TEXT_SECONDARY));
    } else {
        ui_kit::card(ui, |ui| {
            let minutes = |m: Option<u64>| m.map(|m| lang.tf("selftest.minutes", &[("n", &m.to_string())])).unwrap_or_default();
            let busy = app.busy();
            let mut start = None;
            ui_kit::setting_row(ui, &lang.t("selftest.short"), Some(&format!("{} {}", lang.t("selftest.short_help"), minutes(disk.short_test_minutes))), |ui| {
                if ui_kit::button_enabled(ui, !busy, &lang.t("selftest.start"), ButtonKind::Secondary).clicked() {
                    start = Some(TestKind::Short);
                }
            });
            ui_kit::row_separator(ui);
            ui_kit::setting_row(ui, &lang.t("selftest.long"), Some(&format!("{} {}", lang.t("selftest.long_help"), minutes(disk.long_test_minutes))), |ui| {
                if ui_kit::button_enabled(ui, !busy, &lang.t("selftest.start"), ButtonKind::Secondary).clicked() {
                    start = Some(TestKind::Long);
                }
            });
            if let Some(kind) = start {
                app.start_test(kind);
            }
        });
    }

    ui.label(Text::Overline.rich(lang.t("selftest.log")).color(tk::TEXT_SECONDARY));
    if disk.self_tests.is_empty() {
        ui.label(Text::Caption.rich(lang.t("selftest.log_empty")).color(tk::TEXT_SECONDARY));
        return;
    }
    ui_kit::card(ui, |ui| {
        egui::Grid::new("selftests").num_columns(3).striped(true).spacing([tk::SPACE_6, tk::SPACE_2]).show(ui, |ui| {
            for h in ["selftest.col_type", "selftest.col_result", "selftest.col_hours"] {
                ui.label(Text::Label.rich(lang.t(h)).color(tk::TEXT_SECONDARY));
            }
            ui.end_row();
            for t in &disk.self_tests {
                let (color, icon) = match t.passed {
                    Some(true) => (tk::SUCCESS, ui_kit::icons::CHECK),
                    Some(false) => (tk::DANGER, ui_kit::icons::ERROR),
                    None => (tk::TEXT_MUTED, ui_kit::icons::INFO),
                };
                ui.label(Text::Body.rich(&t.kind).color(tk::TEXT_PRIMARY));
                ui.horizontal(|ui| {
                    ui.label(ui_kit::icons::rich(icon, 12.0).color(color));
                    ui.label(Text::Body.rich(&t.status).color(tk::TEXT_PRIMARY));
                });
                ui.label(Text::Mono.rich(t.hours.map(|h| h.to_string()).unwrap_or_default()).color(tk::TEXT_SECONDARY));
                ui.end_row();
            }
        });
    });
}
