//! État de Rusty Smart, tâches de fond (lecture des disques, auto-tests) et châssis de
//! la charte (menu latéral, barre d'outils, barre d'état, fenêtres communes).

use crate::lang::{self, Lang};
use crate::model::{DeviceRef, Disk};
use crate::smartctl::{Error, Smartctl, TestKind};
use rusty_core::settings::CommonSettings;
use rusty_core::update::{self, Release, UpdateStatus};
use rusty_ui::rusty_logo::{Logo, LogoAnim};
use rusty_ui::{self as ui_kit, Tone};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Identifiant (dossier portable, journal, dépôt, mises à jour).
pub const APP_ID: &str = "rusty_smart";
pub const APP_NAME: &str = "Rusty Smart";
pub const LICENSE: &str = env!("CARGO_PKG_LICENSE");
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
pub const AUTHORS: &str = env!("CARGO_PKG_AUTHORS");
/// Pendant un auto-test, l'état est relu à cet intervalle (secondes).
const TEST_POLL_SECONDS: f64 = 30.0;

/// Agent HTTP générique (jamais d'information personnelle).
pub fn user_agent() -> String {
    format!("{APP_ID}/{VERSION}")
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub common: CommonSettings,
    /// Inclure le numéro de série dans les rapports (désactivé par défaut).
    #[serde(default)]
    pub include_serial: bool,
    /// Inclure le numéro de série dans le PDF (activé par défaut : contrairement au
    /// Markdown ou au JSON, le PDF est d'abord destiné à l'utilisateur lui-même).
    #[serde(default = "default_true")]
    pub pdf_include_serial: bool,
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings { common: CommonSettings::default(), include_serial: false, pdf_include_serial: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Overview,
    Details,
    SelfTest,
    /// Cartes mémoire et supports amovibles sans SMART : test de lecture direct.
    Media,
    Report,
}

/// Sections du menu : (section, clé de langue, icône).
pub const SECTIONS: [(Section, &str, &str); 5] = [
    (Section::Overview, "nav.overview", ui_kit::icons::SHIELD),
    (Section::Details, "nav.details", ui_kit::icons::INFO),
    (Section::SelfTest, "nav.selftest", ui_kit::icons::PULSE),
    (Section::Media, "nav.media", ui_kit::icons::phosphor::SIM_CARD),
    (Section::Report, "nav.report", ui_kit::icons::LOG),
];

/// Un appareil et ce que sa lecture a donné.
#[derive(Clone, Debug)]
pub struct Entry {
    pub dev: DeviceRef,
    pub result: Result<Disk, Error>,
}

/// Résultat d'une lecture complète (fil séparé).
pub struct Refresh {
    pub smartctl: Result<Smartctl, Error>,
    pub version: String,
    pub entries: Vec<Entry>,
    pub scan_error: Option<Error>,
}

/// Mode démonstration (`--demo <dossier>`) : les disques viennent de sorties JSON de
/// smartctl enregistrées (`smartctl -x --json`), sans lire de vrai disque. Sert aux
/// captures d'écran, à la documentation et à l'analyse d'un rapport reçu.
pub fn read_demo(dir: PathBuf) -> Refresh {
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|it| it.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| p.extension().is_some_and(|x| x == "json") && p.file_stem().is_some_and(|n| n != "scan"));
    files.sort();
    let entries = files
        .iter()
        .filter_map(|p| serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(p).ok()?).ok())
        .map(|json| {
            let disk = crate::model::parse_disk(&json);
            let dev = disk.device.clone().unwrap_or(DeviceRef {
                name: disk.title(),
                dev_type: String::new(),
                protocol: String::new(),
                open_error: None,
            });
            Entry { dev, result: Ok(disk) }
        })
        .collect();
    Refresh { smartctl: Err(Error::NotFound), version: "demo".into(), entries, scan_error: None }
}

/// Pilote Intel RST (VMD ou RAID) présent : explique un disque illisible.
fn intel_rst_present() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = "[bool](Get-CimInstance Win32_SCSIController | Where-Object { $_.DriverName -like 'iaStor*' })";
        std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().eq_ignore_ascii_case("true"))
    }
    #[cfg(not(windows))]
    false
}

/// Lecture de tous les disques (exécutée hors du fil de l'interface).
fn read_all(data_dir: PathBuf) -> Refresh {
    let sc = match Smartctl::locate(&data_dir) {
        Ok(sc) => sc,
        Err(e) => return Refresh { smartctl: Err(e), version: String::new(), entries: vec![], scan_error: None },
    };
    let version = sc.version().unwrap_or_default();
    let (devices, scan_error) = match sc.scan() {
        Ok(d) => (d, None),
        Err(e) => (vec![], Some(e)),
    };
    let entries = devices
        .into_iter()
        .map(|dev| {
            let result = match &dev.open_error {
                Some(e) if crate::smartctl::looks_like_permission(e) => Err(Error::NeedsAdmin),
                // Pont USB non reconnu : la lecture essaie elle-même les modes USB connus.
                _ => sc.read(&dev),
            };
            let result = match result {
                // smartctl n'a rien pu lire (pilote qui bloque, comme Intel RST VMD) :
                // données limitées de Windows, sinon explication claire.
                Err(e) if e != Error::NeedsAdmin => match crate::windows_health::drive_index(&dev.name).and_then(crate::windows_health::query) {
                    Some(h) => Ok(crate::windows_health::to_disk(&h, &dev)),
                    None if intel_rst_present() => Err(Error::IntelRst),
                    None => Err(e),
                },
                other => other,
            };
            // Le mode qui a fonctionné sert ensuite aux auto-tests.
            let dev = match &result {
                Ok(d) => d.device.clone().unwrap_or(dev),
                Err(_) => dev,
            };
            Entry { dev, result }
        })
        .collect();
    Refresh { smartctl: Ok(sc), version, entries, scan_error }
}

pub struct App {
    pub lang: Lang,
    pub work_dir: PathBuf,
    pub settings: Settings,
    pub logo: Logo,
    pub toasts: ui_kit::Toasts,
    pub zones: ui_kit::Zones,
    pub show_language: bool,
    pub show_about: bool,
    pub show_settings: bool,
    pub show_update: bool,
    pub online: Option<bool>,
    net_rx: Option<Receiver<bool>>,
    lang_rx: Option<Receiver<Result<usize, String>>>,
    pub update: Option<Release>,
    update_rx: Option<Receiver<UpdateStatus>>,
    /// « Vérifier maintenant » en cours (Paramètres).
    check_now_rx: Option<Receiver<UpdateStatus>>,
    /// Dernier résultat de la vérification manuelle (clé de langue du kit), affiché dans Paramètres.
    update_note: Option<&'static str>,
    /// Export PDF en tâche de fond : chemin enregistré ou message d'erreur.
    export_rx: Option<Receiver<Result<PathBuf, String>>>,
    /// Logo temporaire de la barre d'outils pour les tâches sans rapport avec la lecture des
    /// disques (lancement d'auto-test, export PDF, vérification des mises à jour) : « en
    /// cours », puis point vert ou rouge visible `FINAL_HOLD_SECS` (charte, 04).
    pub activity: Logo,
    /// Horloge de l'interface au début de l'image courante (secondes).
    now: f64,
    pub install_rx: Option<Receiver<Result<(), String>>>,
    args_rx: Receiver<Vec<String>>,

    pub section: Section,
    /// Disque choisi (index dans `entries`).
    pub selected: usize,
    /// Le programme a les droits administrateur / root.
    pub elevated: bool,
    pub smartctl: Option<Smartctl>,
    pub smartctl_version: String,
    /// Erreur bloquante (smartctl introuvable, recherche impossible).
    pub setup_error: Option<Error>,
    pub entries: Vec<Entry>,
    /// Page « Cartes mémoire » (liste des supports, test de lecture en cours, résultat).
    pub media: crate::ui::media::MediaPage,
    /// Vérification rapide de la mémoire des disques sans données SMART.
    pub quick: crate::quick_check::QuickChecks,
    /// Au moins une lecture terminée (distingue « aucun disque » de « pas encore lu »).
    pub loaded: bool,
    refresh_rx: Option<Receiver<Refresh>>,
    /// Dossier du mode démonstration (`--demo`).
    pub demo: Option<PathBuf>,
    test_rx: Option<Receiver<Result<(), Error>>>,
    last_refresh: f64,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        lang: Lang,
        work_dir: PathBuf,
        settings: Settings,
        args_rx: Receiver<Vec<String>>,
        rolled_back: Option<String>,
        demo: Option<PathBuf>,
    ) -> Self {
        ui_kit::install(&cc.egui_ctx);
        let tr = lang.clone();
        ui_kit::set_texts(&cc.egui_ctx, ui_kit::KitTexts::from_lookup(|k| tr.t(k)));
        let mut logo = Logo::new(LogoAnim::Scan);
        logo.play_launch(0.0);
        let mut app = Self {
            lang,
            work_dir,
            settings,
            logo,
            toasts: ui_kit::Toasts::default(),
            zones: ui_kit::Zones::default(),
            show_language: false,
            show_about: false,
            show_settings: false,
            show_update: false,
            online: None,
            net_rx: Some(rusty_core::net::check_in_background(user_agent())),
            lang_rx: None,
            update: None,
            update_rx: None,
            check_now_rx: None,
            update_note: None,
            export_rx: None,
            activity: Logo::new(LogoAnim::Scan),
            now: 0.0,
            install_rx: None,
            args_rx,
            section: Section::Overview,
            selected: 0,
            elevated: crate::privilege::is_elevated(),
            smartctl: None,
            smartctl_version: String::new(),
            setup_error: None,
            entries: vec![],
            media: Default::default(),
            quick: Default::default(),
            loaded: false,
            refresh_rx: None,
            demo,
            test_rx: None,
            last_refresh: 0.0,
        };
        if let Some(v) = rolled_back {
            let text = app.lang.tf("kit.update_restored_text", &[("version", &v)]);
            app.toasts.push(Tone::Warning, app.lang.t("kit.update_restored"), text);
        }
        app.start_refresh(0.0);
        app
    }

    pub fn busy(&self) -> bool {
        self.refresh_rx.is_some() || self.test_rx.is_some()
    }

    /// Relit tous les disques en arrière-plan.
    pub fn start_refresh(&mut self, now: f64) {
        if self.refresh_rx.is_some() {
            return;
        }
        let dir = self.work_dir.clone();
        let demo = self.demo.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(match demo {
                Some(d) => read_demo(d),
                None => read_all(dir),
            });
        });
        self.refresh_rx = Some(rx);
        self.last_refresh = now;
        // Disques relus (carte changée…) : les vérifications de la mémoire sont refaites.
        self.quick.clear();
        self.logo.start(now);
    }

    /// Disque choisi, s'il a pu être lu.
    pub fn selected_disk(&self) -> Option<&Disk> {
        self.entries.get(self.selected).and_then(|e| e.result.as_ref().ok())
    }

    /// Disques inclus dans l'export PDF : le disque choisi dans Détails et Auto-tests,
    /// tous les disques lisibles dans la Vue d'ensemble et le Rapport.
    pub fn pdf_targets(&self) -> Vec<Disk> {
        match self.section {
            Section::Details | Section::SelfTest => self.selected_disk().cloned().into_iter().collect(),
            // Le test des cartes mémoire n'entre pas dans le rapport SMART.
            Section::Media => vec![],
            Section::Overview | Section::Report => self.entries.iter().filter_map(|e| e.result.as_ref().ok().cloned()).collect(),
        }
    }

    /// Demande un emplacement puis écrit le rapport PDF (lecture seule côté disque : seul
    /// le fichier choisi par l'utilisateur est écrit).
    pub fn export_pdf(&mut self) {
        let disks = self.pdf_targets();
        if disks.is_empty() {
            return;
        }
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let opts = crate::report::Options { include_serial: self.settings.pdf_include_serial };
        // L'emplacement est demandé d'abord ; la mise en page et l'écriture se font en tâche
        // de fond pour qu'un « en cours » reste visible.
        let Some(path) = rfd::FileDialog::new().set_file_name(crate::pdf::file_name(&disks, &date)).add_filter("PDF", &["pdf"]).save_file() else { return };
        let (lang, smartctl_version) = (self.lang.clone(), self.smartctl_version.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::pdf::render(&lang, &disks, opts, &date, &smartctl_version, VERSION)
                .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
                .map(|()| path);
            let _ = tx.send(result);
        });
        self.export_rx = Some(rx);
        self.activity.start(self.now);
    }

    /// Boîte « Enregistrer sous » puis écriture ; le résultat s'affiche en notification.
    pub fn save_file(&mut self, name: &str, filter: &str, ext: &str, content: &[u8]) {
        let Some(path) = rfd::FileDialog::new().set_file_name(name).add_filter(filter, &[ext]).save_file() else { return };
        match std::fs::write(&path, content) {
            Ok(()) => {
                let title = self.lang.t("report.saved");
                self.toasts.push(Tone::Success, title, path.display().to_string());
            }
            Err(e) => {
                let title = self.lang.t("report.save_failed");
                self.toasts.push(Tone::Error, title, e.to_string());
            }
        }
    }

    /// Un auto-test tourne sur au moins un disque.
    pub fn any_test_running(&self) -> bool {
        self.entries.iter().any(|e| e.result.as_ref().is_ok_and(|d| d.running_test.is_some()))
    }

    /// Lecture refusée faute de droits, et programme non élevé.
    pub fn needs_admin(&self) -> bool {
        !self.elevated
            && (self.entries.iter().any(|e| matches!(e.result, Err(Error::NeedsAdmin)))
                || (self.loaded && self.entries.is_empty() && self.setup_error.is_none())
                // La vérification directe de la mémoire (disques sans SMART) lit le disque brut.
                || self.entries.iter().any(crate::quick_check::needs_check))
    }

    pub fn start_test(&mut self, kind: TestKind) {
        let (Some(sc), Some(entry)) = (self.smartctl.clone(), self.entries.get(self.selected)) else { return };
        let dev = entry.dev.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(sc.start_test(&dev, kind));
        });
        self.test_rx = Some(rx);
        self.activity.start(self.now);
    }

    pub fn relaunch_elevated(&mut self, ctx: &egui::Context) {
        match crate::privilege::relaunch_elevated() {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(_) => {
                let title = self.lang.t("admin.refused");
                self.toasts.push(Tone::Warning, title, String::new());
            }
        }
    }

    pub fn save_settings(&self) {
        if let Err(e) = rusty_core::settings::save(&self.work_dir, &self.settings) {
            log::warn!("Réglages non enregistrés : {e}");
        }
    }

    pub fn reload_language(&mut self, ctx: &egui::Context) {
        self.lang = lang::load(&self.work_dir, &self.settings.common.language);
        let tr = self.lang.clone();
        ui_kit::set_texts(ctx, ui_kit::KitTexts::from_lookup(|k| tr.t(k)));
    }

    /// Texte d'une erreur dans la langue active.
    pub fn error_text(&self, e: &Error) -> String {
        let (key, detail) = e.key();
        let text = self.lang.t(key);
        if detail.is_empty() { text } else { format!("{text} ({detail})") }
    }

    fn poll_work(&mut self, now: f64) {
        if let Some(r) = self.refresh_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.refresh_rx = None;
            self.loaded = true;
            let ok = r.smartctl.is_ok() && r.scan_error.is_none();
            match r.smartctl {
                Ok(sc) => {
                    self.smartctl = Some(sc);
                    self.setup_error = r.scan_error;
                }
                Err(_) if self.demo.is_some() => self.setup_error = None,
                Err(e) => self.setup_error = Some(e),
            }
            self.smartctl_version = r.version;
            self.entries = r.entries;
            self.selected = self.selected.min(self.entries.len().saturating_sub(1));
            self.logo.finish(ok, now);
        }
        if let Some(result) = self.test_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.test_rx = None;
            self.activity.finish(result.is_ok(), now);
            match result {
                Ok(()) => {
                    let title = self.lang.t("selftest.started");
                    self.toasts.push(Tone::Info, title, self.lang.t("selftest.started_text"));
                    self.start_refresh(now);
                }
                Err(e) => {
                    let text = self.error_text(&e);
                    self.toasts.push(Tone::Error, self.lang.t("selftest.failed"), text);
                }
            }
        }
        // Avancement d'un auto-test : relecture régulière.
        if self.any_test_running() && now - self.last_refresh > TEST_POLL_SECONDS {
            self.start_refresh(now);
        }
    }

    /// « Vérifier maintenant » : ignore le délai de 24 h, en tâche de fond.
    fn start_check_now(&mut self) {
        if self.check_now_rx.is_some() {
            return;
        }
        let dir = self.work_dir.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(update::check_now(&dir, APP_ID, APP_ID, VERSION, &user_agent()));
        });
        self.check_now_rx = Some(rx);
        self.update_note = None;
        self.activity.start(self.now);
    }

    /// Résultat d'une vérification. Au démarrage (`manual` faux) tout reste discret ; à la
    /// demande de l'utilisateur, le résultat est toujours dit.
    fn apply_update_status(&mut self, status: UpdateStatus, manual: bool) {
        let ok = !matches!(status, UpdateStatus::Failed(_) | UpdateStatus::RateLimited);
        if manual {
            self.activity.finish(ok, self.now);
        }
        match status {
            UpdateStatus::Available(release) => {
                self.update = Some(release);
                if manual {
                    self.show_update = true;
                }
            }
            UpdateStatus::UpToDate => {
                if manual {
                    self.update_note = Some("kit.update_up_to_date");
                }
            }
            UpdateStatus::RateLimited => {
                let title = self.lang.t("kit.update_rate_limited");
                self.toasts.push(Tone::Info, title, String::new());
                if manual {
                    self.update_note = Some("kit.update_rate_limited");
                }
            }
            UpdateStatus::Failed(e) => {
                log::warn!("Vérification des mises à jour impossible : {e}");
                if manual {
                    let title = self.lang.t("kit.update_failed");
                    self.toasts.push(Tone::Warning, title, e);
                }
            }
        }
    }

    /// Réseau, langues distantes, mise à jour, second lancement.
    fn poll_kit(&mut self, ctx: &egui::Context) {
        if let Some(online) = self.net_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.net_rx = None;
            self.online = Some(online);
            if online {
                let (dir, ua) = (self.work_dir.clone(), user_agent());
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(rusty_core::lang::refresh_remote(APP_ID, lang::PACKS, &dir, &ua));
                });
                self.lang_rx = Some(rx);
                if self.settings.common.check_updates {
                    let (tx, rx) = mpsc::channel();
                    let dir = self.work_dir.clone();
                    // Au plus une fois par 24 h (réglé par le kit), sans API GitHub.
                    std::thread::spawn(move || {
                        let _ = tx.send(update::check_throttled(&dir, APP_ID, APP_ID, VERSION, &user_agent()));
                    });
                    self.update_rx = Some(rx);
                }
            }
        }
        if let Some(Ok(n)) = self.lang_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.lang_rx = None;
            if n > 0 {
                self.reload_language(ctx);
            }
        }
        if let Some(status) = self.update_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.update_rx = None;
            self.apply_update_status(status, false);
        }
        if let Some(status) = self.check_now_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.check_now_rx = None;
            self.apply_update_status(status, true);
        }
        if let Some(result) = self.export_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.export_rx = None;
            self.activity.finish(result.is_ok(), self.now);
            match result {
                Ok(path) => {
                    let title = self.lang.t("report.saved");
                    self.toasts.push(Tone::Success, title, path.display().to_string());
                }
                Err(e) => {
                    log::warn!("Export PDF impossible : {e}");
                    let title = self.lang.t("report.save_failed");
                    self.toasts.push(Tone::Error, title, e);
                }
            }
        }
        if let Some(result) = self.install_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.install_rx = None;
            match result {
                Ok(()) => {
                    if let Ok(exe) = std::env::current_exe() {
                        let _ = std::process::Command::new(exe).spawn();
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(e) => {
                    self.show_update = false;
                    self.toasts.push(Tone::Error, self.lang.t("kit.update_failed"), e);
                }
            }
        }
        // Second lancement : ramène la fenêtre ouverte au premier plan.
        if self.args_rx.try_iter().count() > 0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn start_install(&mut self) {
        let Some(release) = self.update.clone() else { return };
        let (dir, ua) = (self.work_dir.clone(), user_agent());
        let checksum_text = self.lang.t("kit.update_checksum");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = update::install(&release, VERSION, &dir, &ua).map_err(|e| match e {
                update::UpdateError::Checksum => checksum_text,
                other => other.to_string(),
            });
            let _ = tx.send(r);
        });
        self.install_rx = Some(rx);
    }

    fn app_info(&self) -> ui_kit::AppInfo {
        ui_kit::AppInfo { name: APP_NAME.into(), description: self.lang.t("app.description"), version: VERSION.into() }
    }

    fn kit_windows(&mut self, ctx: &egui::Context) {
        let lang = self.lang.clone();
        let tr = |k: &str| lang.t(k);
        let langs: Vec<(String, String)> = rusty_core::lang::STEMS
            .iter()
            .map(|s| (s.to_string(), rusty_core::lang::language_name(lang::PACKS, s)))
            .collect();
        let folder = self.work_dir.join("lang").display().to_string();
        if let Some(stem) = ui_kit::language_window(ctx, &mut self.show_language, &tr, &lang.stem, &langs, &folder) {
            self.settings.common.language = stem;
            self.save_settings();
            self.reload_language(ctx);
        }
        let mut info = self.app_info();
        if !self.smartctl_version.is_empty() {
            info.description = format!("{}\nsmartctl {} (smartmontools, GPL v2+)", info.description, self.smartctl_version);
        }
        ui_kit::about_window(ctx, &mut self.show_about, &tr, &info, LICENSE, REPOSITORY, AUTHORS);
        // Fenêtre Paramètres (rouage) : réglage « Rechercher les mises à jour », enregistré
        // avec les autres paramètres et lu au démarrage (voir `check_updates`).
        let mut show_settings = self.show_settings;
        let mut check_updates = self.settings.common.check_updates;
        let mut check_now = false;
        let checking = self.check_now_rx.is_some();
        let note = self.update_note.map(|k| lang.t(k));
        ui_kit::dialog(
            ctx,
            "settings",
            ui_kit::icons::GEAR,
            &lang.t("kit.settings"),
            &mut show_settings,
            |ui| {
                ui_kit::update_toggle_row(
                    ui,
                    &mut check_updates,
                    &lang.t("kit.check_updates"),
                    &lang.t("kit.check_updates_help"),
                    &lang.t("kit.update_on"),
                    &lang.t("kit.update_off"),
                );
                ui.horizontal(|ui| {
                    if ui_kit::button_enabled(ui, !checking, &lang.t("kit.update_check_now"), ui_kit::ButtonKind::Secondary).clicked() {
                        check_now = true;
                    }
                    if let Some(n) = &note {
                        ui.label(ui_kit::Text::Caption.rich(n).color(ui_kit::tokens::TEXT_SECONDARY));
                    }
                });
            },
            |_| {},
        );
        self.show_settings = show_settings;
        if check_now {
            self.start_check_now();
        }
        if check_updates != self.settings.common.check_updates {
            self.settings.common.check_updates = check_updates;
            self.save_settings();
        }
        if let Some(v) = self.update.as_ref().map(|r| r.version.clone()) {
            let installing = self.install_rx.is_some();
            if ui_kit::update_window(ctx, &mut self.show_update, &tr, &v, installing) == ui_kit::UpdateChoice::Install && !installing {
                self.start_install();
            }
        }
    }

    /// Libellés des disques pour la liste de la barre d'outils.
    pub fn disk_labels(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|e| match &e.result {
                Ok(d) => format!("{} ({})", d.title(), e.dev.name),
                Err(_) => e.dev.name.clone(),
            })
            .collect()
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now = ctx.input(|i| i.time);
        self.now = now;
        self.zones.begin_frame(ctx);
        self.poll_kit(ctx);
        self.poll_work(now);

        // ── Châssis : barre d'état, menu latéral, barre d'outils ─────────────────
        let languages = self.lang.tf("kit.languages_count", &[("count", &rusty_core::lang::STEMS.len().to_string())]);
        let update_version = self.update.as_ref().map(|r| r.version.clone());
        let mut action = ui_kit::status_bar(
            ctx,
            &ui_kit::StatusInfo { online: self.online, languages: &languages, update: update_version.as_deref(), version: VERSION },
        );
        let info = self.app_info();
        let labels: Vec<String> = SECTIONS.iter().map(|(_, key, _)| self.lang.t(key)).collect();
        let items: Vec<ui_kit::SidebarItem> =
            SECTIONS.iter().zip(&labels).map(|((_, _, icon), label)| ui_kit::SidebarItem { icon, label }).collect();
        let mut selected = SECTIONS.iter().position(|(s, _, _)| *s == self.section).unwrap_or(0);
        let collapsed_before = self.settings.common.sidebar_collapsed;
        let a = ui_kit::sidebar(ctx, &mut self.logo, &info, &items, &mut selected, &mut self.settings.common.sidebar_collapsed);
        if a != ui_kit::ChromeAction::None {
            action = a;
        }
        self.section = SECTIONS[selected.min(SECTIONS.len() - 1)].0;
        if self.settings.common.sidebar_collapsed != collapsed_before {
            self.save_settings();
        }
        let title = labels[selected.min(labels.len() - 1)].clone();
        let disk_labels = self.disk_labels();
        let show_select = matches!(self.section, Section::Details | Section::SelfTest) && disk_labels.len() > 1;
        let mut disk_idx = self.selected;
        let mut refresh = false;
        let mut export = false;
        let can_export = !self.pdf_targets().is_empty();
        let export_tip = self.lang.t("toolbar.export_pdf");
        let refresh_tip = self.lang.t("toolbar.refresh");
        let busy = self.busy();
        let mut activity = self.activity.clone();
        let activity_visible = activity.showing(now);
        let a = ui_kit::toolbar(ctx, &title, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if ui_kit::icon_button(ui, ui_kit::icons::REFRESH, &refresh_tip).clicked() {
                    refresh = true;
                }
            });
            ui.add_enabled_ui(can_export, |ui| {
                if ui_kit::icon_button(ui, ui_kit::icons::DOWNLOAD, &export_tip).clicked() {
                    export = true;
                }
            });
            // Statut des tâches courtes : visible pendant le traitement et 1 s après la fin.
            if activity_visible {
                ui_kit::rusty_logo::ui::logo(ui, &mut activity, 16.0);
            }
            if show_select {
                ui_kit::select(ui, "disk_select", &mut disk_idx, &disk_labels);
            }
        });
        if a != ui_kit::ChromeAction::None {
            action = a;
        }
        self.activity = activity;
        self.selected = disk_idx;
        // Ctrl+E (exporter) et Ctrl+P (imprimer = PDF) ; Ctrl+Entrée est l'action principale
        // de la page Rapport (charte, section 03).
        let shortcut = ctx.input(|i| {
            let ctrl = i.modifiers.command;
            ctrl && (i.key_pressed(egui::Key::E) || i.key_pressed(egui::Key::P) || (self.section == Section::Report && i.key_pressed(egui::Key::Enter)))
        });
        if (export || shortcut) && can_export {
            self.export_pdf();
        }
        if refresh || ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.start_refresh(now);
        }
        match action {
            ui_kit::ChromeAction::Settings => self.show_settings = true,
            ui_kit::ChromeAction::About => self.show_about = true,
            ui_kit::ChromeAction::Language => self.show_language = true,
            ui_kit::ChromeAction::Update => self.show_update = true,
            ui_kit::ChromeAction::None => {}
        }

        self.media.poll();
        if !self.busy() {
            self.quick.poll(&mut self.entries, self.elevated, ctx);
        }
        ui_kit::content(ctx, false, |ui| match self.section {
            Section::Overview => crate::ui::overview::show(self, ui),
            Section::Details => crate::ui::details::show(self, ui),
            Section::SelfTest => crate::ui::selftest::show(self, ui),
            Section::Media => crate::ui::media::show(self, ui),
            Section::Report => crate::ui::report_page::show(self, ui),
        });

        self.kit_windows(ctx);
        self.toasts.show(ctx);
        self.zones.end_frame(ctx);
        if self.busy() || self.any_test_running() || self.media.running() || self.quick.running() || self.activity.showing(now) {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}
