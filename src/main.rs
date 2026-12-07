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
mod media;
mod model;
mod pdf;
mod privilege;
mod quick_check;
mod report;
mod smartctl;
mod ui;
mod windows_health;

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
    // Relance avec droits élevés : l'instance précédente se ferme juste après avoir
    // lancé celle-ci ; on attend qu'elle libère sa place (10 s au plus) au lieu de se
    // considérer comme un second lancement.
    let elevated_relaunch = args.iter().any(|a| a == privilege::ELEVATED_ARG);
    let mut attempts = if elevated_relaunch { 100 } else { 1 };
    let args_rx = loop {
        match instance::start(app::APP_ID, &args) {
            instance::Instance::Primary(rx) => break rx,
            instance::Instance::Secondary if attempts > 1 => {
                attempts -= 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            instance::Instance::Secondary => return Ok(()),
        }
    };
    update::mark_healthy_later(work_dir.clone());

    let lang = lang::load(&work_dir, &settings.common.language);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // Linux (Wayland) : identifiant = nom du lanceur du paquet (.desktop), pour que le dock et la barre des tâches affichent le logo du programme.
            .with_app_id("rusty_smart")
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
