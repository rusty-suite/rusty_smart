//! Cartes mémoire : état d'une carte CompactFlash, SD ou d'une clé USB qui ne transmet pas
//! de données SMART, vérifié par une relecture complète de la mémoire (voir `crate::media`).
//!
//! Le test ne fait que **lire** : aucune donnée de la carte n'est modifiée.

use crate::app::App;
use crate::media::{Media, ScanError, ScanJob, ScanReport, Verdict};
use crate::report::human_bytes;
use rusty_ui::{self as ui_kit, tokens as tk, ButtonKind, Text, Tone};

/// Secteurs illisibles affichés (les suivants sont seulement comptés).
const BAD_SHOWN: usize = 20;

/// État de la page, gardé par l'application (le test continue si l'on change de page).
#[derive(Default)]
pub struct MediaPage {
    /// Supports trouvés (`None` : pas encore cherchés).
    list: Option<Vec<Media>>,
    job: Option<ScanJob>,
    /// Dernier résultat, avec le support testé.
    last: Option<(Media, Result<ScanReport, ScanError>)>,
}

impl MediaPage {
    /// Un test tourne : l'interface doit se redessiner régulièrement.
    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    /// Relit l'avancement du test (appelé à chaque image, quelle que soit la page).
    pub fn poll(&mut self) {
        if let Some(job) = &mut self.job {
            if let Some(result) = job.poll() {
                let media = job.media.clone();
                self.job = None;
                self.last = Some((media, result));
            }
        }
    }

    fn refresh(&mut self) {
        self.list = Some(crate::media::list());
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let lang = app.lang.clone();
    ui.label(Text::Caption.rich(lang.t("media.intro")).color(tk::TEXT_SECONDARY));
    if app.media.list.is_none() {
        app.media.refresh();
    }

    // La lecture directe d'un support demande les droits d'administration.
    if !app.elevated {
        ui_kit::banner(ui, Tone::Warning, &lang.t("admin.title"), Some(&lang.t("media.admin_text")));
        if ui_kit::button_icon(ui, ui_kit::icons::SHIELD, &lang.t("admin.relaunch"), ButtonKind::Primary).clicked() {
            let ctx = ui.ctx().clone();
            app.relaunch_elevated(&ctx);
        }
    }

    running_card(app, ui);
    result_card(app, ui);

    ui.horizontal(|ui| {
        ui.label(Text::Overline.rich(lang.t("media.devices")).color(tk::TEXT_SECONDARY));
        if ui_kit::icon_button(ui, ui_kit::icons::REFRESH, &lang.t("media.refresh")).clicked() {
            app.media.refresh();
        }
    });
    let list = app.media.list.clone().unwrap_or_default();
    if list.is_empty() {
        ui_kit::banner(ui, Tone::Info, &lang.t("media.none"), Some(&lang.t("media.none_text")));
        return;
    }
    let busy = app.media.running();
    let mut start = None;
    ui_kit::card(ui, |ui| {
        for (i, m) in list.iter().enumerate() {
            if i > 0 {
                ui_kit::row_separator(ui);
            }
            let title = if m.model.is_empty() { lang.t("media.unnamed") } else { m.model.clone() };
            let help = if m.size == 0 {
                format!("{} · {} · {}", m.path, m.bus, lang.t("media.empty_reader"))
            } else {
                format!("{} · {} · {}", m.path, m.bus, human_bytes(m.size))
            };
            ui_kit::setting_row(ui, &title, Some(&help), |ui| {
                if ui_kit::button_enabled(ui, !busy && m.size > 0, &lang.t("media.start"), ButtonKind::Secondary).clicked() {
                    start = Some(m.clone());
                }
            });
        }
    });
    if let Some(m) = start {
        app.media.last = None;
        app.media.job = Some(ScanJob::start(m));
    }
}

/// Avancement du test en cours, avec le bouton d'arrêt.
fn running_card(app: &mut App, ui: &mut egui::Ui) {
    let lang = app.lang.clone();
    let Some(job) = &app.media.job else { return };
    let p = &job.progress;
    let fraction = if p.total > 0 { p.done as f32 / p.total as f32 } else { 0.0 };
    let label = lang.tf("media.running", &[("device", &job.media.path), ("done", &human_bytes(p.done)), ("total", &human_bytes(p.total))]);
    ui_kit::progress_bar(ui, "media_progress", fraction, &label, &format!("{:.0} %", fraction * 100.0), &[]);
    let counters = lang.tf(
        "media.counters",
        &[("speed", &format!("{:.1}", p.speed)), ("bad", &p.bad_sectors.to_string()), ("slow", &p.slow_blocks.to_string())],
    );
    ui.label(Text::Caption.rich(counters).color(if p.bad_sectors > 0 { tk::DANGER } else { tk::TEXT_SECONDARY }));
    let stopping = job.stopping();
    if ui_kit::button_enabled(ui, !stopping, &lang.t("media.stop"), ButtonKind::Secondary).clicked() {
        job.stop();
    }
}

/// Verdict et chiffres du dernier test.
fn result_card(app: &App, ui: &mut egui::Ui) {
    let lang = &app.lang;
    let Some((media, result)) = &app.media.last else { return };
    let r = match result {
        Ok(r) => r,
        Err(ScanError::NeedsAdmin) => {
            ui_kit::banner(ui, Tone::Error, &lang.t("media.err_admin"), Some(&lang.t("media.admin_text")));
            return;
        }
        Err(ScanError::Open(detail)) => {
            ui_kit::banner(ui, Tone::Error, &lang.t("media.err_open"), (!detail.is_empty()).then_some(detail.as_str()));
            return;
        }
    };
    let verdict = r.verdict();
    let tone = match verdict {
        Verdict::Good => Tone::Success,
        Verdict::Degraded => Tone::Warning,
        Verdict::Failing => Tone::Error,
    };
    let help_key = match verdict {
        Verdict::Good => "media.verdict_good_text",
        Verdict::Degraded => "media.verdict_degraded_text",
        Verdict::Failing => "media.verdict_failing_text",
    };
    let title = format!("{} — {}", media.path, lang.t(verdict.key()));
    let mut help = lang.t(help_key);
    if r.cancelled {
        help = format!("{} {}", lang.t("media.cancelled"), help);
    }
    ui_kit::banner(ui, tone, &title, Some(&help));
    ui_kit::card(ui, |ui| {
        egui::Grid::new("media_result").num_columns(2).spacing([tk::SPACE_6, tk::SPACE_2]).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| super::info_row(ui, &lang.t(k), &v);
            row(ui, "media.read", format!("{} / {}", human_bytes(r.read), human_bytes(r.size)));
            row(ui, "media.duration", lang.tf("media.seconds", &[("n", &format!("{:.0}", r.seconds))]));
            row(ui, "media.speed", lang.tf("media.speed_value", &[("min", &format!("{:.1}", r.min_speed)), ("avg", &format!("{:.1}", r.avg_speed)), ("max", &format!("{:.1}", r.max_speed))]));
            row(ui, "media.bad", r.bad_sectors.to_string());
            row(ui, "media.slow", r.slow_blocks.to_string());
        });
        if !r.bad_offsets.is_empty() {
            ui_kit::row_separator(ui);
            ui.label(Text::Label.rich(lang.t("media.bad_list")).color(tk::TEXT_SECONDARY));
            // Numéro de secteur (LBA) : la position que donnent les outils de réparation.
            let mut shown: Vec<String> = r.bad_offsets.iter().take(BAD_SHOWN).map(|o| (o / r.sector).to_string()).collect();
            if r.bad_sectors as usize > BAD_SHOWN {
                shown.push("…".into());
            }
            ui.label(Text::Mono.rich(shown.join(", ")).color(tk::DANGER));
        }
    });
}
