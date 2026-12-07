//! Écrans de Rusty Smart et éléments partagés (pastille de verdict, messages d'état).

pub mod details;
pub mod media;
pub mod overview;
pub mod report_page;
pub mod selftest;

use crate::app::App;
use crate::health::Level;
use rusty_ui::{self as ui_kit, tokens as tk, ButtonKind, Text, Tone};

/// Couleur et icône d'un niveau (l'icône double la couleur : jamais la couleur seule).
pub fn level_style(level: Level) -> (egui::Color32, &'static str) {
    match level {
        Level::Good => (tk::SUCCESS, ui_kit::icons::CHECK),
        Level::Warning => (tk::WARNING, ui_kit::icons::WARNING),
        Level::Critical => (tk::DANGER, ui_kit::icons::ERROR),
        Level::Unknown => (tk::TEXT_MUTED, ui_kit::icons::INFO),
    }
}

/// Pastille « icône + verdict » colorée.
pub fn verdict(ui: &mut egui::Ui, app: &App, level: Level) {
    let (color, icon) = level_style(level);
    let text = Text::BodyStrong.rich(app.lang.t(level.key())).color(color);
    let icon = ui_kit::icons::rich(icon, 16.0).color(color);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tk::SPACE_1;
        // Dans une zone alignée à droite, l'ordre d'ajout est inversé : l'icône doit
        // toujours précéder le texte à l'écran.
        if ui.layout().prefer_right_to_left() {
            ui.label(text);
            ui.label(icon);
        } else {
            ui.label(icon);
            ui.label(text);
        }
    });
}

/// Messages d'état communs à tous les écrans : droits, smartctl absent, lecture en
/// cours, aucun disque. Renvoie `true` si l'écran n'a rien d'autre à montrer.
pub fn state_banners(app: &mut App, ui: &mut egui::Ui) -> bool {
    if let Some(e) = app.setup_error.clone() {
        let text = app.error_text(&e);
        let hint = (e == crate::smartctl::Error::NotFound).then(|| app.lang.t("error.not_found_hint"));
        ui_kit::banner(ui, Tone::Error, &text, hint.as_deref());
        return true;
    }
    if app.needs_admin() {
        ui_kit::banner(ui, Tone::Warning, &app.lang.t("admin.title"), Some(&app.lang.t("admin.text")));
        if ui_kit::button_icon(ui, ui_kit::icons::SHIELD, &app.lang.t("admin.relaunch"), ButtonKind::Primary).clicked() {
            let ctx = ui.ctx().clone();
            app.relaunch_elevated(&ctx);
        }
    }
    if !app.loaded {
        ui_kit::banner(ui, Tone::Info, &app.lang.t("overview.scanning"), None);
        return true;
    }
    if app.entries.is_empty() {
        if !app.needs_admin() {
            ui_kit::banner(ui, Tone::Info, &app.lang.t("overview.no_disk"), Some(&app.lang.t("overview.no_disk_text")));
        }
        return true;
    }
    false
}

/// État de la vérification de la mémoire d'un disque sans SMART (en cours, droits
/// nécessaires, lecture impossible). Rien une fois le résultat connu : il figure alors dans
/// le bilan.
pub fn quick_status(app: &App, ui: &mut egui::Ui, entry: &crate::app::Entry) {
    use crate::quick_check::State;
    if !crate::quick_check::needs_check(entry) {
        return;
    }
    let key = match app.quick.state(&entry.dev.name) {
        Some(State::Done(_)) => return,
        Some(State::Running) => "quick.running",
        Some(State::Failed(crate::media::ScanError::Open(_))) => "quick.failed",
        Some(State::Failed(crate::media::ScanError::NeedsAdmin)) => "quick.needs_admin",
        None if !app.elevated => "quick.needs_admin",
        None => "quick.pending",
    };
    ui.horizontal(|ui| {
        if key == "quick.running" {
            ui.spinner();
        } else {
            ui.label(ui_kit::icons::rich(ui_kit::icons::phosphor::INFO, 12.0).color(tk::TEXT_MUTED));
        }
        ui.label(Text::Caption.rich(app.lang.t(key)).color(tk::TEXT_SECONDARY));
    });
}

/// Ligne « libellé : valeur » d'une grille d'informations.
pub fn info_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(Text::Label.rich(label).color(tk::TEXT_SECONDARY));
    ui.label(Text::Body.rich(value).color(tk::TEXT_PRIMARY));
    ui.end_row();
}
