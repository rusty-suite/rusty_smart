#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

// =============================================================================
// Rusty Smart : point d'entrée
//
// État SMART de tous les disques (SATA, NVMe, USB selon le pont) avec smartctl.
// Avant l'interface : dossier de données portable, journal, réglages, contrôle de la
// dernière mise à jour (retour arrière automatique) et instance unique.
// =============================================================================

mod app;
mod health;
mod lang;
mod model;
mod privilege;
mod report;
mod smartctl;
mod ui;

use rusty_core::{instance, journal, settings, update};

/// Dossier de données : `rusty_smart-data` à côté de l'exécutable (repli sur le
/// dossier de configuration de l'utilisateur s'il n'est pas inscriptible).
fn data_dir() -> std::path::PathBuf {
    rusty_core::paths::data_dir(app::APP_ID)
}

fn main() -> eframe::Result<()> {
    let work_dir = data_dir();
    journal::init(app::APP_ID, app::VERSION, &work_dir);
    rusty_core::lang::install_local(lang::PACKS, &work_dir, app::VERSION);

    let settings: app::Settings = settings::load(&work_dir);
    let rolled_back = match update::startup(&work_dir, app::VERSION) {
        update::Startup::Relaunched => return Ok(()),
        update::Startup::RolledBack(v) => Some(v),
        update::Startup::Normal => None,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--demo <dossier>` : sorties JSON de smartctl au lieu des vrais disques.
    let demo = args.iter().position(|a| a == "--demo").and_then(|i| args.get(i + 1)).map(std::path::PathBuf::from);
    let args_rx = match instance::start(app::APP_ID, &args) {
        instance::Instance::Secondary => return Ok(()),
        instance::Instance::Primary(rx) => rx,
    };
    update::mark_healthy_later(work_dir.clone());

    let lang = lang::load(&work_dir, &settings.common.language);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 560.0])
            .with_min_inner_size([720.0, 440.0])
            .with_title(app::APP_NAME)
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/img/logo-app-256.png")).unwrap_or_default()),
        // Centrée, 560 pt de haut : la fenêtre reste au-dessus de la barre des tâches
        // sur un écran 1080p à 150 % (le centrage ignore la barre des tâches).
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        app::APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, lang, work_dir, settings, args_rx, rolled_back, demo)))),
    )
}
