//! Vue d'ensemble : une carte par disque avec son verdict et la raison principale.

use super::{level_style, quick_status, state_banners, verdict};
use crate::app::{App, Section};
use crate::health::assess;
use crate::report::{human_bytes, kind_text, reason_text};
use rusty_ui::{self as ui_kit, tokens as tk, ButtonKind, Text};

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    ui.label(Text::Caption.rich(app.lang.t("overview.intro")).color(tk::TEXT_SECONDARY));
    if state_banners(app, ui) {
        return;
    }
    let mut open: Option<usize> = None;
    for (idx, entry) in app.entries.iter().enumerate() {
        ui_kit::card(ui, |ui| match &entry.result {
            Ok(disk) => {
                let a = assess(disk);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(Text::Heading.rich(disk.title()).color(tk::TEXT_PRIMARY));
                        let mut meta = vec![kind_text(&app.lang, disk)];
                        if let Some(c) = disk.capacity_bytes {
                            meta.push(human_bytes(c));
                        }
                        meta.push(entry.dev.name.clone());
                        if disk.windows_source.is_some() {
                            meta.push(app.lang.t("limited.short"));
                        }
                        ui.label(Text::Caption.rich(meta.join(" · ")).color(tk::TEXT_SECONDARY));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui_kit::button(ui, &app.lang.t("overview.open"), ButtonKind::Secondary).clicked() {
                            open = Some(idx);
                        }
                        verdict(ui, app, a.level);
                    });
                });
                // Raisons du bilan, la plus grave en premier.
                let mut reasons = a.reasons.clone();
                reasons.sort_by(|x, y| y.level.cmp(&x.level));
                for r in reasons.iter().take(3) {
                    let (color, icon) = level_style(r.level);
                    ui.horizontal(|ui| {
                        ui.label(ui_kit::icons::rich(icon, 12.0).color(color));
                        ui.label(Text::Caption.rich(reason_text(&app.lang, r)).color(tk::TEXT_PRIMARY));
                    });
                }
                let mut facts = Vec::new();
                if let Some(t) = disk.temperature_c {
                    facts.push(app.lang.tf("overview.temperature", &[("value", &t.to_string())]));
                }
                // Secteurs sains sur le total (disques ATA) ou réserve (SSD NVMe).
                if let Some((ok, total, bad)) = crate::report::sectors(disk) {
                    let (ok, total, bad_s) = (crate::report::grouped(ok), crate::report::grouped(total), crate::report::grouped(bad));
                    let args = [("healthy", ok.as_str()), ("total", total.as_str()), ("bad", bad_s.as_str())];
                    facts.push(app.lang.tf(if bad > 0 { "overview.sectors_bad" } else { "overview.sectors" }, &args));
                } else if let Some(n) = &disk.nvme {
                    if let (Some(v), Some(t)) = (n.available_spare, n.available_spare_threshold) {
                        facts.push(app.lang.tf("overview.spare", &[("value", &v.to_string()), ("threshold", &t.to_string())]));
                    }
                }
                if let Some(h) = disk.power_on_hours {
                    facts.push(app.lang.tf("overview.power_on", &[("hours", &h.to_string()), ("years", &format!("{:.1}", h as f64 / 8766.0))]));
                }
                if let Some(t) = &disk.running_test {
                    facts.push(app.lang.tf("overview.test_running", &[("progress", &t.progress.unwrap_or(0).to_string())]));
                }
                if !facts.is_empty() {
                    ui.label(Text::Caption.rich(facts.join(" · ")).color(tk::TEXT_SECONDARY));
                }
                quick_status(app, ui, entry);
            }
            Err(e) => {
                // smartctl n'a rien pu lire ; la vérification de la mémoire donne quand même
                // un verdict quand elle a pu se faire.
                let checked = match app.quick.state(&entry.dev.name) {
                    Some(crate::quick_check::State::Done(rc)) => Some(assess(&crate::quick_check::as_disk(rc))),
                    _ => None,
                };
                ui.horizontal(|ui| {
                    ui.label(Text::Heading.rich(&entry.dev.name).color(tk::TEXT_PRIMARY));
                    if let Some(a) = &checked {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| verdict(ui, app, a.level));
                    }
                });
                let level = checked.as_ref().map_or(crate::health::Level::Unknown, |a| a.level);
                let (color, icon) = level_style(level);
                ui.horizontal(|ui| {
                    ui.label(ui_kit::icons::rich(icon, 12.0).color(color));
                    ui.label(Text::Caption.rich(app.error_text(e)).color(tk::TEXT_SECONDARY));
                });
                for r in checked.iter().flat_map(|a| a.reasons.iter()).filter(|r| matches!(r.key, "reason.read_ok" | "reason.read_full_ok" | "reason.read_slow" | "reason.read_bad")) {
                    let (color, icon) = level_style(r.level);
                    ui.horizontal(|ui| {
                        ui.label(ui_kit::icons::rich(icon, 12.0).color(color));
                        ui.label(Text::Caption.rich(reason_text(&app.lang, r)).color(tk::TEXT_PRIMARY));
                    });
                }
                quick_status(app, ui, entry);
            }
        });
    }
    if let Some(idx) = open {
        app.selected = idx;
        app.section = Section::Details;
    }
}
