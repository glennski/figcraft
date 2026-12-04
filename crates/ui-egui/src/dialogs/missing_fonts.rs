//! The Missing fonts window (#752): the fonts a file uses that aren't installed, whose text is
//! drawn in a fallback font. It opens by itself after the user opens a file that has any (once
//! the installed fonts are indexed and any import report is closed), and from Text ▸ Missing fonts.
//!
//! A family the font store has (Google Fonts, Noto) gets a Download button (#754): the first
//! one asks the user to turn downloading on, then `font.download` installs it on a thread of its
//! own, and once it's installed the file's text fits the real font and the family leaves the list.
//! Picking such a family from a font menu ([`fetch`]) opens the window on its download.
//!
//! Each missing family also has a dropdown of the installed families and a Replace button (RSB-113),
//! which runs `font.replace {family, with}`: the file's text then uses the replacement. The window
//! remembers what it replaced, so the family stays listed as missing (and downloadable) until the
//! window closes, and once it is installed *Use it again* puts it back on the layers it replaced.
//! The window can simply be closed: the family stays missing and nothing changes.

use std::collections::BTreeMap;

use egui::RichText;
use reissbrett_doc::NodeId;
use reissbrett_engine::fonts::{Download, Missing, allow_downloads, downloads, downloads_allowed, missing, source};
use serde_json::{Value, json};

use crate::FigApp;
use crate::i18n::{tr, trf, trn};
use crate::theme::{Tokens, regular};

#[derive(Clone, Debug)]
pub struct Shown {
    /// The document it lists: the window goes when that document closes.
    pub uid: u64,
    pub families: Vec<Missing>,
    /// Asked for before the installed fonts were indexed: the list comes once they are.
    pub indexing: bool,
    /// The family whose Download asks the user to turn downloading fonts on.
    pub consent: Option<String>,
    /// What this window replaced: the families it still lists as missing, though no text names
    /// them now.
    pub replaced: Vec<Replacement>,
    /// The replacement chosen in each family's dropdown (by lower-case family), not yet applied.
    pub choice: BTreeMap<String, String>,
}

/// A family this window replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub family: String,
    pub with: String,
    /// The layers that used it (`font.replace` returned them), for putting it back.
    pub layers: Vec<NodeId>,
}

impl Shown {
    pub fn new(uid: u64, families: Vec<Missing>, indexing: bool) -> Self {
        Self { uid, families, indexing, consent: None, replaced: Vec::new(), choice: BTreeMap::new() }
    }

    pub fn inspect(&self) -> Value {
        let mut v = json!({
            "families": self.families.iter().map(|m| json!({"family": m.family, "layers": m.layers, "source": m.source})).collect::<Vec<_>>(),
            "indexing": self.indexing,
            "consent": self.consent,
        });
        if !self.replaced.is_empty() {
            v["replaced"] =
                json!(self.replaced.iter().map(|r| json!({"family": r.family, "with": r.with, "layers": r.layers.len()})).collect::<Vec<_>>());
        }
        if !self.choice.is_empty() {
            v["choice"] = json!(self.choice);
        }
        v
    }
}

/// After the user opened a file, or imported pages into one (results with a `summary`; not a
/// placed image or SVG, a file that was open already, or Clear recent): look for missing fonts in
/// it once that can be told ([`show`]). Not in the browser, which has only its built-in fonts.
pub fn check_later(app: &mut FigApp, command: &str, result: Option<&Value>) {
    if !cfg!(target_arch = "wasm32")
        && matches!(command, "file.open" | "file.openRecent" | "file.import")
        && result.is_some_and(|r| r.get("summary").is_some())
        && let Ok(ds) = app.session.ds()
    {
        app.ui.font_checks.push(ds.uid);
    }
}

/// The window for document `uid`, listing what it misses (even nothing, when asked for).
fn list(app: &mut FigApp, uid: u64) -> Option<Vec<Missing>> {
    let ds = app.session.docs.iter().find(|d| d.uid == uid)?;
    let mut families = missing(&ds.doc);
    let before = app.ui.missing_fonts.take().filter(|m| m.uid == uid);
    let (consent, replaced, choice) = before.map(|m| (m.consent, m.replaced, m.choice)).unwrap_or_default();
    // A family this window replaced is missing still, though no text names it now.
    for r in &replaced {
        if !families.iter().any(|m| m.family.eq_ignore_ascii_case(&r.family)) {
            families.push(Missing { family: r.family.clone(), layers: r.layers.len(), source: source(&r.family) });
        }
    }
    app.ui.missing_fonts = Some(Shown { consent, replaced, choice, ..Shown::new(uid, families.clone(), false) });
    Some(families)
}

/// Text ▸ Missing fonts (`dialog.missingFonts`): the window for the file in front.
pub fn request(app: &mut FigApp) {
    let Ok(uid) = app.session.ds().map(|d| d.uid) else { return };
    if reissbrett_text::installed_fonts_known() {
        list(app, uid);
    } else {
        app.ui.missing_fonts = Some(Shown::new(uid, Vec::new(), true));
    }
}

pub fn show(app: &mut FigApp, ctx: &egui::Context) {
    finish_downloads(app, ctx);
    list_when_known(app);
    let Some(shown) = &app.ui.missing_fonts else { return };
    let t = Tokens::get(ctx);
    let mut open = true;
    let mut clicks = Clicks::default();
    crate::dialogs::window(tr("Missing fonts"), ctx).open(&mut open).show(ctx, |ui| clicks = body(ui, &t, shown));
    let close = !open || clicks.close;
    act(app, clicks);
    if close {
        app.ui.missing_fonts = None;
    }
}

/// Lists the fonts of a window that waits for the installed fonts to be indexed, and of a file
/// opened since, once they are; a window whose file closed goes.
fn list_when_known(app: &mut FigApp) {
    // Whether the installed fonts are indexed is asked only while a list waits for it.
    let waiting = app.ui.missing_fonts.as_ref().filter(|m| m.indexing).map(|m| m.uid);
    if (waiting.is_some() || !app.ui.font_checks.is_empty()) && reissbrett_text::installed_fonts_known() {
        if let Some(uid) = waiting {
            list(app, uid);
        }
        if !app.ui.font_checks.is_empty() && app.ui.import_report.is_none() && app.ui.missing_fonts.is_none() {
            let uid = app.ui.font_checks.remove(0);
            if list(app, uid).is_some_and(|f| f.is_empty()) {
                app.ui.missing_fonts = None;
            }
        }
    }
    if app.ui.missing_fonts.as_ref().is_some_and(|m| !app.session.docs.iter().any(|d| d.uid == m.uid)) {
        app.ui.missing_fonts = None;
    }
}

/// What the user clicked in the window this frame.
#[derive(Default)]
struct Clicks {
    /// The family whose Download (or Try again) was clicked.
    download: Option<String>,
    /// The family and the replacement picked in its dropdown.
    choose: Option<(String, String)>,
    /// The family whose Replace was clicked.
    replace: Option<String>,
    /// The family whose Use it again was clicked.
    restore: Option<String>,
    /// The answer to the consent prompt.
    consent: Option<bool>,
    close: bool,
}

fn body(ui: &mut egui::Ui, t: &Tokens, shown: &Shown) -> Clicks {
    let mut clicks = Clicks::default();
    ui.set_width(440.0);
    if shown.indexing {
        ui.label(tr("Checking the fonts installed on this computer…"));
    } else if shown.families.is_empty() {
        ui.label(tr("All the fonts this file uses are installed"));
    } else {
        ui.label(
            RichText::new(tr(
                "This file uses fonts that aren't installed on this computer. Their text is drawn in a fallback font until you install them.",
            ))
            .color(t.text_secondary)
            .font(regular(11.0)),
        );
        ui.add_space(6.0);
        let jobs = downloads();
        egui::ScrollArea::vertical().id_salt("missing_fonts").max_height(260.0).show(ui, |ui| {
            for m in &shown.families {
                let job = jobs.iter().find(|(f, _)| f.eq_ignore_ascii_case(&m.family)).map(|(_, d)| d);
                let replaced = shown.replaced.iter().find(|r| r.family.eq_ignore_ascii_case(&m.family));
                let choice = shown.choice.get(&m.family.to_lowercase()).map(String::as_str);
                let c = row(ui, t, m, job, replaced, choice);
                if c.download {
                    clicks.download = Some(m.family.clone());
                }
                if c.replace {
                    clicks.replace = Some(m.family.clone());
                }
                if c.restore {
                    clicks.restore = Some(m.family.clone());
                }
                if let Some(with) = c.choose {
                    clicks.choose = Some((m.family.clone(), with));
                }
            }
        });
    }
    if shown.consent.is_some() {
        clicks.consent = consent_prompt(ui, t);
    }
    ui.add_space(12.0);
    clicks.close = crate::widgets::button(ui, tr("Close"), true, true).clicked();
    clicks
}

/// The user picked `family` from a font menu: one the font store has that isn't installed
/// downloads as its Download button would, in the window for the file in front (its progress
/// shows there).
pub fn fetch(app: &mut FigApp, family: &str) {
    if !reissbrett_text::has_family(family) && source(family).is_some() {
        request(app);
        download(app, family.to_string());
    }
}

/// Download starts at once while downloading is on, else asks the user first.
fn download(app: &mut FigApp, family: String) {
    if downloads_allowed() {
        start(app, &family);
    } else if let Some(shown) = app.ui.missing_fonts.as_mut() {
        shown.consent = Some(family);
    }
}

/// Download (see [`download`]); the user's Allow turns downloading on (the only place that does)
/// and starts it.
fn act(app: &mut FigApp, clicks: Clicks) {
    if let Some(family) = clicks.download {
        download(app, family);
    }
    if let (Some((family, with)), Some(shown)) = (clicks.choose, app.ui.missing_fonts.as_mut()) {
        shown.choice.insert(family.to_lowercase(), with);
    }
    if let Some(family) = clicks.replace {
        replace(app, &family);
    }
    if let Some(family) = clicks.restore {
        restore(app, &family);
    }
    let Some(allow) = clicks.consent else { return };
    let Some(family) = app.ui.missing_fonts.as_mut().and_then(|m| m.consent.take()) else { return };
    if allow {
        match allow_downloads() {
            Ok(()) => start(app, &family),
            Err(e) => app.show_error(e),
        }
    }
}

/// What was clicked in a family's row.
#[derive(Default)]
struct RowClicks {
    /// Download (or Try again).
    download: bool,
    /// Replace, with what the dropdown has.
    replace: bool,
    /// Use it again.
    restore: bool,
    /// A family picked in the dropdown.
    choose: Option<String>,
}

/// One missing family: its name, where the file uses it, and for a family the font store has,
/// where it comes from and its Download button (its progress while it downloads, and why it
/// failed). Below, the dropdown of installed families to replace it with and the Replace button, or
/// what it was replaced with (and, once it is installed, Use it again).
fn row(ui: &mut egui::Ui, t: &Tokens, m: &Missing, job: Option<&Download>, replaced: Option<&Replacement>, choice: Option<&str>) -> RowClicks {
    let mut clicks = RowClicks::default();
    let back = replaced.is_some() && reissbrett_text::has_family(&m.family);
    ui.horizontal(|ui| {
        ui.label(RichText::new(&m.family).strong());
        let used = if m.layers == 0 { tr("only in a text style or variable").to_string() } else { trn("{n} text layers", m.layers, &[]) };
        ui.label(RichText::new(used).color(t.text_secondary));
        if !back && m.source.is_none() {
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if back {
                clicks.restore = crate::widgets::button(ui, &trf("Use {family} again", &[("family", &m.family)]), false, true).clicked();
                return;
            }
            match job {
                Some(Download::Running { done, total }) => {
                    let percent = if *total == 0 { 0 } else { done.saturating_mul(100) / total };
                    ui.label(RichText::new(trf("Downloading… {percent}%", &[("percent", &percent)])).color(t.text_secondary));
                }
                Some(Download::Installed) => {}
                Some(Download::Failed(_)) => clicks.download = crate::widgets::button(ui, tr("Try again"), false, true).clicked(),
                None => clicks.download = crate::widgets::button(ui, tr("Download"), false, true).clicked(),
            }
            if let Some(source) = &m.source {
                ui.label(RichText::new(source).color(t.text_tertiary).font(regular(11.0)));
            }
        });
    });
    if let Some(Download::Failed(error)) = job {
        ui.add(egui::Label::new(RichText::new(error).color(t.danger).font(regular(11.0))).wrap());
    }
    ui.horizontal(|ui| match replaced {
        Some(r) => {
            let said = if back { "Replaced with {with}. {family} is installed now." } else { "Replaced with {with}. It is still missing." };
            ui.label(RichText::new(trf(said, &[("with", &r.with), ("family", &m.family)])).color(t.text_secondary).font(regular(11.0)));
        }
        None => {
            ui.label(RichText::new(tr("Replace with")).color(t.text_secondary).font(regular(11.0)));
            let shown = choice.unwrap_or_else(|| tr("Choose a font"));
            let resp = crate::widgets::dropdown(ui, shown, 190.0, None);
            crate::a11y::combo(&resp, &trf("Replace with (for {family})", &[("family", &m.family)]), shown, crate::a11y::menu_open(&resp));
            // Only an installed family replaces: the picker also lists the store's, which download instead.
            let pick = crate::typography::font_picker(ui, &resp, choice, 260.0, |_| false);
            if let Some(f) = pick.and_then(|p| p.picked).filter(|f| reissbrett_text::has_family(f)) {
                clicks.choose = Some(f);
            }
            clicks.replace = crate::widgets::button(ui, tr("Replace"), false, choice.is_some()).clicked();
        }
    });
    clicks
}

/// Asks the user to turn downloading fonts on (the setting every Craft app shares): `Some(true)`
/// when they allow it, `Some(false)` for Not now.
pub(crate) fn consent_prompt(ui: &mut egui::Ui, t: &Tokens) -> Option<bool> {
    ui.add_space(10.0);
    crate::widgets::separator(ui);
    ui.add_space(6.0);
    ui.label(RichText::new(tr("Allow downloading fonts?")).strong());
    ui.add(
        egui::Label::new(
            RichText::new(tr(
                "Free fonts come from Google Fonts and Noto, through jsDelivr and GitHub. Each file is checked against the font index before it is installed into Reißbrett's font cache folder. Nothing is downloaded until you allow it.",
            ))
            .color(t.text_secondary)
            .font(regular(11.0)),
        )
        .wrap(),
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if crate::widgets::button(ui, tr("Allow and download"), true, true).clicked() {
            Some(true)
        } else if crate::widgets::button(ui, tr("Not now"), false, true).clicked() {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

/// Replace (RSB-113): `font.replace` with the replacement chosen for `family`; the window keeps the
/// family listed as missing, and what layers it replaced.
fn replace(app: &mut FigApp, family: &str) {
    let Some(shown) = app.ui.missing_fonts.as_ref() else { return };
    let (uid, Some(with)) = (shown.uid, shown.choice.get(&family.to_lowercase()).cloned()) else { return };
    let Some(result) = app.run("font.replace", json!({"family": family, "with": with})) else { return };
    let layers: Vec<NodeId> = result["layers"].as_array().into_iter().flatten().filter_map(Value::as_u64).map(NodeId).collect();
    if let Some(shown) = app.ui.missing_fonts.as_mut() {
        shown.choice.remove(&family.to_lowercase());
        shown.replaced.retain(|r| !r.family.eq_ignore_ascii_case(family));
        shown.replaced.push(Replacement { family: family.to_string(), with, layers });
    }
    list(app, uid);
}

/// Use it again: the layers `family` was replaced on use it once more (`font.replace` the other way,
/// on those layers only).
fn restore(app: &mut FigApp, family: &str) {
    let Some(shown) = app.ui.missing_fonts.as_ref() else { return };
    let uid = shown.uid;
    let Some(r) = shown.replaced.iter().find(|r| r.family.eq_ignore_ascii_case(family)).cloned() else { return };
    let ids: Vec<u64> = r.layers.iter().map(|i| i.0).collect();
    app.run("font.replace", json!({"family": r.with, "with": r.family, "ids": ids}));
    if let Some(shown) = app.ui.missing_fonts.as_mut() {
        shown.replaced.retain(|x| !x.family.eq_ignore_ascii_case(family));
    }
    list(app, uid);
}

fn start(app: &mut FigApp, family: &str) {
    app.run("font.download", json!({"family": family}));
}

/// A download that finished fits the open file's text to its font (`font.download` again) and
/// leaves the list; one under way repaints the window as it progresses.
fn finish_downloads(app: &mut FigApp, ctx: &egui::Context) {
    let jobs = downloads();
    for (family, _) in jobs.iter().filter(|(_, d)| *d == Download::Installed) {
        start(app, family);
        if let Some(uid) = app.ui.missing_fonts.as_ref().filter(|m| !m.indexing).map(|m| m.uid) {
            list(app, uid);
        }
    }
    if jobs.iter().any(|(_, d)| matches!(d, Download::Running { .. })) {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}
