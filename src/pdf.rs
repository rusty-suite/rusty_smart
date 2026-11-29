//! Export PDF du rapport, dans la langue active.
//!
//! Même approche que rusty_netmac : les pages sont dessinées en SVG (source unique, palette
//! claire pour l'impression) puis converties en PDF vectoriel par `svg2pdf`. Comme `svg2pdf`
//! ne produit qu'une page par appel, chaque page SVG devient un « chunk » réinséré dans un
//! document `pdf-writer` : cela donne un PDF multi-page (tableau d'attributs long).
//! La police Inter est intégrée, le rendu est identique sur toutes les machines.
//!
//! Lecture seule : ce module ne fait que mettre en forme des données déjà lues.

use crate::health::{assess, Level};
use crate::model::Disk;
use crate::report::{self, Options};
use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref};
use rusty_core::Lang;
use std::collections::HashMap;
use std::sync::Arc;

const FONT_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
const FONT_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

// ── Mise en page (points PDF, A4 portrait) ──────────────────────────────────────
const PAGE_W: f32 = 595.0;
const PAGE_H: f32 = 842.0;
const MARGIN: f32 = 40.0;
const CONTENT_W: f32 = PAGE_W - 2.0 * MARGIN;
/// Début du contenu sous l'en-tête courant.
const TOP: f32 = 62.0;
/// Limite basse du contenu, au-dessus du pied de page.
const BOTTOM: f32 = PAGE_H - 50.0;
const ROW_H: f32 = 15.0;
/// Largeur moyenne d'un caractère Inter, en fraction du corps (estimation suffisante pour
/// couper les lignes : aucune mesure de police n'est disponible hors du moteur de rendu).
const CHAR_W: f32 = 0.55;

// ── Palette claire d'impression ─────────────────────────────────────────────────
const INK: &str = "#111827";
const MUTED: &str = "#6B7280";
const RULE: &str = "#E5E7EB";
const ZEBRA: &str = "#F3F4F6";
const OK: &str = "#15803D";
const WARN: &str = "#B45309";
const BAD: &str = "#B91C1C";

fn level_color(level: Level) -> &'static str {
    match level {
        Level::Good => OK,
        Level::Warning => WARN,
        Level::Critical => BAD,
        Level::Unknown => MUTED,
    }
}

fn xml(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        // Espace fine insécable des milliers : remplacée pour ne dépendre d'aucun glyphe rare.
        .map(|c| if c == '\u{202F}' { ' ' } else { c })
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Coupe `s` pour tenir dans `max_w` (ajoute « … »).
fn fit(s: &str, max_w: f32, size: f32) -> String {
    let max_chars = (max_w / (size * CHAR_W)).floor() as usize;
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max_chars.saturating_sub(1)).collect::<String>())
    }
}

/// Retour à la ligne simple, mot par mot ; un mot trop long est coupé.
fn wrap(s: &str, max_w: f32, size: f32) -> Vec<String> {
    let max_chars = ((max_w / (size * CHAR_W)).floor() as usize).max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in s.split_whitespace() {
        let mut word = word.to_string();
        while word.chars().count() > max_chars {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            lines.push(word.chars().take(max_chars).collect());
            word = word.chars().skip(max_chars).collect();
        }
        let extra = usize::from(!line.is_empty());
        if line.chars().count() + extra + word.chars().count() > max_chars {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

#[derive(Clone, Copy, PartialEq)]
enum Anchor {
    Start,
    End,
}

/// Pages en cours de dessin : un curseur vertical et des fragments SVG par page.
struct Doc {
    pages: Vec<String>,
    y: f32,
}

impl Doc {
    fn new() -> Self {
        Doc { pages: vec![String::new()], y: TOP }
    }

    fn page(&mut self) -> &mut String {
        self.pages.last_mut().expect("au moins une page")
    }

    fn new_page(&mut self) {
        self.pages.push(String::new());
        self.y = TOP;
    }

    /// Passe à la page suivante si `h` ne tient plus.
    fn ensure(&mut self, h: f32) {
        if self.y + h > BOTTOM {
            self.new_page();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, x: f32, y: f32, size: f32, weight: u16, color: &str, anchor: Anchor, s: &str) {
        let anchor = if anchor == Anchor::End { " text-anchor=\"end\"" } else { "" };
        self.page().push_str(&format!(
            "<text x=\"{x:.1}\" y=\"{y:.1}\" font-size=\"{size}\" font-weight=\"{weight}\" fill=\"{color}\"{anchor}>{}</text>\n",
            xml(s)
        ));
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: &str) {
        self.page().push_str(&format!("<rect x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" fill=\"{color}\"/>\n"));
    }

    fn dot(&mut self, x: f32, y: f32, color: &str) {
        self.page().push_str(&format!("<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"3\" fill=\"{color}\"/>\n"));
    }

    fn section(&mut self, title: &str) {
        self.ensure(40.0);
        self.y += 12.0;
        self.text(MARGIN, self.y, 10.5, 600, MUTED, Anchor::Start, &title.to_uppercase());
        self.y += 6.0;
        self.rect(MARGIN, self.y, CONTENT_W, 0.8, RULE);
        self.y += 6.0;
    }

    fn key_value(&mut self, label: &str, value: &str) {
        let value_x = MARGIN + 150.0;
        let lines = wrap(value, CONTENT_W - 150.0, 10.0);
        self.ensure(ROW_H * lines.len().max(1) as f32);
        self.y += 11.0;
        self.text(MARGIN, self.y, 10.0, 400, MUTED, Anchor::Start, label);
        for (i, l) in lines.iter().enumerate() {
            if i > 0 {
                self.y += 13.0;
            }
            self.text(value_x, self.y, 10.0, 400, INK, Anchor::Start, l);
        }
        self.y += 4.0;
    }

    /// Une ligne de tableau : `cols` donne (largeur, ancrage) de chaque colonne.
    fn table_row(&mut self, cols: &[(f32, Anchor)], cells: &[String], color: &str, weight: u16, zebra: bool) {
        if zebra {
            self.rect(MARGIN, self.y, CONTENT_W, ROW_H, ZEBRA);
        }
        let base = self.y + 10.5;
        let pad = 4.0;
        let mut x = MARGIN;
        for ((w, anchor), cell) in cols.iter().zip(cells) {
            let tx = if *anchor == Anchor::End { x + w - pad } else { x + pad };
            self.text(tx, base, 9.0, weight, color, *anchor, &fit(cell, w - 2.0 * pad, 9.0));
            x += w;
        }
        self.y += ROW_H;
    }

    /// Tableau à colonnes fixes ; l'en-tête est répété à chaque nouvelle page.
    fn table(&mut self, cols: &[(f32, Anchor)], head: &[String], rows: &[(Vec<String>, &str)]) {
        self.ensure(ROW_H * 2.0);
        self.table_row(cols, head, MUTED, 600, false);
        for (i, (cells, color)) in rows.iter().enumerate() {
            if self.y + ROW_H > BOTTOM {
                self.new_page();
                self.table_row(cols, head, MUTED, 600, false);
            }
            self.table_row(cols, cells, color, 400, i % 2 == 1);
        }
    }
}

/// Dessine toutes les pages SVG (une chaîne complète par page). L'en-tête et le pied de
/// page sont ajoutés à la fin, quand le nombre total de pages est connu.
pub fn pages_svg(lang: &Lang, disks: &[Disk], opts: Options, date: &str, smartctl_version: &str, app_version: &str) -> Vec<String> {
    let mut doc = Doc::new();
    for (i, d) in disks.iter().enumerate() {
        if i > 0 {
            doc.new_page();
        }
        draw_disk(&mut doc, lang, d, opts);
    }
    let total = doc.pages.len();
    let footer = format!("{} : {date} · Rusty Smart {app_version} · smartctl {smartctl_version}", lang.t("report.generated"));
    let title = lang.t("report.title");
    let mut out = Vec::with_capacity(total);
    for (n, body) in std::mem::take(&mut doc.pages).into_iter().enumerate() {
        let mut p = Doc { pages: vec![body], y: 0.0 };
        p.text(MARGIN, 34.0, 10.0, 600, MUTED, Anchor::Start, &format!("Rusty Smart · {title}"));
        p.rect(MARGIN, 42.0, CONTENT_W, 0.8, RULE);
        p.rect(MARGIN, PAGE_H - 38.0, CONTENT_W, 0.8, RULE);
        p.text(MARGIN, PAGE_H - 24.0, 8.0, 400, MUTED, Anchor::Start, &fit(&footer, CONTENT_W - 80.0, 8.0));
        let page_no = lang.tf("report.page", &[("n", &(n + 1).to_string()), ("total", &total.to_string())]);
        p.text(PAGE_W - MARGIN, PAGE_H - 24.0, 8.0, 400, MUTED, Anchor::End, &page_no);
        let body = p.pages.pop().unwrap_or_default();
        out.push(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{PAGE_W}\" height=\"{PAGE_H}\" viewBox=\"0 0 {PAGE_W} {PAGE_H}\" font-family=\"Inter\">\n<rect width=\"{PAGE_W}\" height=\"{PAGE_H}\" fill=\"#FFFFFF\"/>\n{body}</svg>\n"
        ));
    }
    out
}

fn draw_disk(doc: &mut Doc, lang: &Lang, d: &Disk, opts: Options) {
    let a = assess(d);
    // Titre et verdict (couleur + libellé : jamais la couleur seule).
    doc.y += 18.0;
    doc.text(MARGIN, doc.y, 17.0, 600, INK, Anchor::Start, &fit(&d.title(), CONTENT_W - 150.0, 17.0));
    doc.text(PAGE_W - MARGIN, doc.y, 12.0, 600, level_color(a.level), Anchor::End, &lang.t(a.level.key()));
    doc.y += 4.0;
    doc.section(&lang.t("report.verdict"));
    let mut reasons = a.reasons.clone();
    reasons.sort_by(|x, y| y.level.cmp(&x.level));
    for r in &reasons {
        let lines = wrap(&report::reason_text(lang, r), CONTENT_W - 16.0, 10.0);
        doc.ensure(13.0 * lines.len().max(1) as f32 + 4.0);
        doc.y += 11.0;
        doc.dot(MARGIN + 4.0, doc.y - 3.5, level_color(r.level));
        for (i, l) in lines.iter().enumerate() {
            if i > 0 {
                doc.y += 13.0;
            }
            doc.text(MARGIN + 16.0, doc.y, 10.0, 400, INK, Anchor::Start, l);
        }
        doc.y += 4.0;
    }

    doc.section(&lang.t("details.identity"));
    for (k, v) in report::identity_rows(lang, d, opts) {
        doc.key_value(&k, &v);
    }

    if d.nvme.is_some() {
        doc.section(&lang.t("details.nvme_health"));
        for (k, v) in report::nvme_rows(lang, d) {
            doc.key_value(&k, &v);
        }
    }

    if !d.attributes.is_empty() {
        doc.section(&lang.t("details.attributes"));
        let cols = [
            (30.0, Anchor::End),
            (225.0, Anchor::Start),
            (50.0, Anchor::End),
            (50.0, Anchor::End),
            (60.0, Anchor::End),
            (CONTENT_W - 415.0, Anchor::End),
        ];
        let head: Vec<String> = ["ID", &lang.t("attr.name"), &lang.t("attr.value"), &lang.t("attr.worst"), &lang.t("attr.threshold"), &lang.t("attr.raw")]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rows: Vec<(Vec<String>, &str)> = d
            .attributes
            .iter()
            .map(|at| {
                let num = |v: Option<i64>| v.map(|v| v.to_string()).unwrap_or_default();
                let color = match at.when_failed.as_str() {
                    "now" => BAD,
                    "past" => WARN,
                    _ => INK,
                };
                (
                    vec![at.id.to_string(), report::attribute_name_with_status(lang, at), num(at.value), num(at.worst), num(at.thresh), at.raw_string.clone()],
                    color,
                )
            })
            .collect();
        doc.table(&cols, &head, &rows);
    }

    doc.section(&lang.t("selftest.log"));
    if d.self_tests.is_empty() {
        doc.ensure(ROW_H);
        doc.y += 11.0;
        doc.text(MARGIN, doc.y, 10.0, 400, MUTED, Anchor::Start, &lang.t("selftest.log_empty"));
        doc.y += 4.0;
    } else {
        let cols = [(170.0, Anchor::Start), (CONTENT_W - 270.0, Anchor::Start), (100.0, Anchor::End)];
        let head = vec![lang.t("selftest.col_type"), lang.t("selftest.col_result"), lang.t("selftest.col_hours")];
        let rows: Vec<(Vec<String>, &str)> = d
            .self_tests
            .iter()
            .map(|t| {
                let color = match t.passed {
                    Some(true) => OK,
                    Some(false) => BAD,
                    None => INK,
                };
                (vec![t.kind.clone(), t.status.clone(), t.hours.map(|h| h.to_string()).unwrap_or_default()], color)
            })
            .collect();
        doc.table(&cols, &head, &rows);
    }
}

/// Convertit les pages SVG en un seul PDF multi-page.
pub fn to_pdf(svg_pages: &[String]) -> Result<Vec<u8>, String> {
    let mut options = svg2pdf::usvg::Options::default();
    {
        let db = Arc::make_mut(&mut options.fontdb);
        db.load_font_data(FONT_REGULAR.to_vec());
        db.load_font_data(FONT_SEMIBOLD.to_vec());
    }
    let mut alloc = Ref::new(1);
    let catalog_id = alloc.bump();
    let tree_id = alloc.bump();
    let mut pdf = Pdf::new();
    let mut page_ids = Vec::new();
    let name = Name(b"S1");
    for svg in svg_pages {
        let tree = svg2pdf::usvg::Tree::from_str(svg, &options).map_err(|e| e.to_string())?;
        let (chunk, svg_id) = svg2pdf::to_chunk(&tree, svg2pdf::ConversionOptions::default()).map_err(|e| format!("{e:?}"))?;
        // Renumérotation : chaque chunk part de 1, il doit s'insérer sans collision.
        let mut map = HashMap::new();
        let chunk = chunk.renumber(|old| *map.entry(old).or_insert_with(|| alloc.bump()));
        let svg_id = *map.get(&svg_id).ok_or("objet SVG introuvable")?;
        let page_id = alloc.bump();
        let content_id = alloc.bump();
        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, PAGE_W, PAGE_H));
        page.parent(tree_id);
        page.contents(content_id);
        page.resources().x_objects().pair(name, svg_id);
        page.finish();
        // L'objet SVG mesure 1 pt x 1 pt : on l'étire à la page entière.
        let mut content = Content::new();
        content.transform([PAGE_W, 0.0, 0.0, PAGE_H, 0.0, 0.0]).x_object(name);
        pdf.stream(content_id, &content.finish());
        pdf.extend(&chunk);
        page_ids.push(page_id);
    }
    pdf.catalog(catalog_id).pages(tree_id);
    pdf.pages(tree_id).kids(page_ids.iter().copied()).count(page_ids.len() as i32);
    Ok(pdf.finish())
}

/// Rapport PDF complet des disques donnés.
pub fn render(lang: &Lang, disks: &[Disk], opts: Options, date: &str, smartctl_version: &str, app_version: &str) -> Result<Vec<u8>, String> {
    to_pdf(&pages_svg(lang, disks, opts, date, smartctl_version, app_version))
}

/// Nom de fichier proposé : `<modèle>-<date>.pdf` (ou `rusty_smart-<date>.pdf` pour
/// plusieurs disques), limité aux caractères sûrs sur tous les systèmes de fichiers.
pub fn file_name(disks: &[Disk], date: &str) -> String {
    let base = match disks {
        [one] => one.title(),
        _ => "rusty_smart".to_string(),
    };
    let mut clean = String::new();
    for c in base.chars() {
        let c = if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' };
        if c != '_' || !clean.ends_with('_') {
            clean.push(c);
        }
    }
    let clean = clean.trim_matches(|c| c == '_' || c == '.');
    let clean = if clean.is_empty() { "rusty_smart" } else { clean };
    format!("{clean}-{date}.pdf")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::parse_disk;

    fn lang() -> Lang {
        Lang::load(crate::lang::PACKS, &std::env::temp_dir().join("rusty_smart_pdf_test"), "FR_fr")
    }

    fn fixture(name: &str) -> Disk {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        parse_disk(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
    }

    /// Nombre de pages d'un PDF : objets `/Type /Page` (hors `/Type /Pages`).
    fn page_count(pdf: &[u8]) -> usize {
        let text = String::from_utf8_lossy(pdf);
        text.matches("/Type /Page").count() - text.matches("/Type /Pages").count()
    }

    fn make(disks: &[Disk], opts: Options) -> (Vec<String>, Vec<u8>) {
        let svgs = pages_svg(&lang(), disks, opts, "2026-11-29", "7.5", "0.3.0");
        let pdf = to_pdf(&svgs).expect("conversion PDF");
        (svgs, pdf)
    }

    #[test]
    fn ata_report_is_a_valid_pdf() {
        let (svgs, pdf) = make(&[fixture("ata_hdd.json")], Options { include_serial: true });
        assert!(pdf.starts_with(b"%PDF"));
        assert_eq!(page_count(&pdf), svgs.len());
        assert!(svgs[0].contains("WDC WD20EZRZ-00Z5HB0"));
        assert!(svgs[0].contains("WD-WCC4M0000000"));
        assert!(svgs[0].contains("Secteurs"));
    }

    #[test]
    fn serial_is_left_out_when_unchecked() {
        let (svgs, _) = make(&[fixture("ata_hdd.json")], Options { include_serial: false });
        assert!(svgs.iter().all(|s| !s.contains("WD-WCC4M0000000")));
    }

    #[test]
    fn nvme_report_is_a_valid_pdf() {
        let (svgs, pdf) = make(&[fixture("nvme.json")], Options::default());
        assert!(pdf.starts_with(b"%PDF"));
        assert_eq!(page_count(&pdf), svgs.len());
        assert!(svgs[0].contains(&lang().t("details.nvme_health").to_uppercase()));
    }

    #[test]
    fn long_attribute_table_makes_several_pages() {
        let mut d = fixture("ata_hdd.json");
        let base = d.attributes.clone();
        for _ in 0..6 {
            d.attributes.extend(base.clone());
        }
        let (svgs, pdf) = make(&[d], Options::default());
        assert!(svgs.len() > 1);
        assert_eq!(page_count(&pdf), svgs.len());
        // Chaque page porte son numéro sur le total.
        assert!(svgs[1].contains(&format!("2 / {}", svgs.len())));
    }

    #[test]
    fn each_disk_starts_on_its_own_page() {
        let (svgs, pdf) = make(&[fixture("ata_hdd.json"), fixture("nvme.json")], Options::default());
        assert!(svgs.len() >= 2);
        assert_eq!(page_count(&pdf), svgs.len());
    }

    #[test]
    fn file_name_is_sanitized() {
        let mut d = fixture("ata_hdd.json");
        d.model = Some("WDC WD20/EZRZ: <test>".into());
        assert_eq!(file_name(&[d], "2026-11-29"), "WDC_WD20_EZRZ_test-2026-11-29.pdf");
        assert_eq!(file_name(&[], "2026-11-29"), "rusty_smart-2026-11-29.pdf");
    }

    #[test]
    fn wrap_and_fit_respect_width() {
        assert!(wrap("un deux trois quatre cinq six sept huit", 60.0, 10.0).len() > 1);
        assert!(fit("abcdefghijklmnopqrstuvwxyz", 50.0, 10.0).ends_with('…'));
        assert_eq!(fit("abc", 50.0, 10.0), "abc");
    }
}
