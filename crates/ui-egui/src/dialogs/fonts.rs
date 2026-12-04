//! The Fonts window (RSB-112), Text ▸ Fonts: the families installed on this computer and where each
//! comes from (Installed), the font store to search and download from (Font store), and the user's
//! own font files to add (Add fonts). Everything it changes goes through the engine's `font.*`
//! commands (`font.add`, `font.forget`, `font.remove`, `font.download`), so the CLI and MCP do the
//! same; what it shows it reads through the engine's `fonts::manager`. Downloaded fonts are removed
//! from Reißbrett's font cache; the user's own fonts stay where they are and are only taken off the
//! list.
//!
//! Downloading is the user's decision, in this window as in Missing fonts: the first Download asks
//! to turn it on (the setting every Craft app shares), and nothing is requested before that.

use std::collections::BTreeSet;

use egui::{Id, RichText};
use reissbrett_engine::fonts::manager::{self, Found, Info, Installed, Origin};
use reissbrett_engine::fonts::{Download, allow_downloads, downloads, downloads_allowed};
use reissbrett_text::fontfile::{Embedding, EmbeddingRights};
use serde_json::{Value, json};

use crate::FigApp;
use crate::dialogs::{tab_strip, window};
use crate::i18n::{tr, trf, trn};
use crate::theme::{Tokens, regular, semibold};
use crate::{a11y, widgets};

/// The most families the font store list shows at once; the search narrows it.
const SHOWN: usize = 100;
const WIDTH: f32 = 520.0;
const LIST_H: f32 = 220.0;
const ROW_H: f32 = 22.0;

/// The Fonts window's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Installed,
    Store,
    Add,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Installed, Tab::Store, Tab::Add];

    pub fn id(self) -> &'static str {
        match self {
            Tab::Installed => "installed",
            Tab::Store => "store",
            Tab::Add => "add",
        }
    }

    fn parse(s: &str) -> Self {
        Self::ALL.into_iter().find(|t| t.id() == s).unwrap_or_default()
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Installed => tr("Installed"),
            Tab::Store => tr("Font store"),
            Tab::Add => tr("Add fonts"),
        }
    }
}

/// The Fonts window's state.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub tab: Tab,
    /// The Installed tab's search.
    pub query: String,
    /// The Font store tab's search.
    pub store_query: String,
    all: Vec<Installed>,
    found: Vec<Found>,
    total: usize,
    /// The family whose details the Installed tab shows.
    selected: Option<String>,
    info: Option<Info>,
    /// The family waiting for the user to confirm its removal.
    confirm_remove: Option<String>,
    /// The family whose Download asks the user to turn downloading on.
    consent: Option<String>,
    /// What the last Add fonts did, one line per file: (text, a warning).
    added: Vec<(String, bool)>,
    /// Families downloading as of the last frame: when this changes, the lists are read again.
    running: BTreeSet<String>,
    /// The lists are read again in the next frame.
    stale: bool,
    store_stale: bool,
}

impl Shown {
    pub fn new(tab: Tab) -> Self {
        Self { tab, stale: true, store_stale: true, ..Self::default() }
    }

    pub fn inspect(&self) -> Value {
        json!({
            "tab": self.tab.id(),
            "installed": self.all.iter().filter(|f| matches(&f.family, &self.query)).map(|f| json!({
                "family": f.family, "sources": f.origins.iter().map(|o| o.name()).collect::<Vec<_>>(), "removable": f.removable(),
            })).collect::<Vec<_>>(),
            "store": self.found.iter().map(|f| json!({"family": f.family, "source": f.source, "installed": f.installed})).collect::<Vec<_>>(),
            "storeTotal": self.total,
            "selected": self.selected,
            "confirmRemove": self.confirm_remove,
            "consent": self.consent,
            "added": self.added.iter().map(|(t, warn)| json!({"text": t, "warning": warn})).collect::<Vec<_>>(),
        })
    }
}

fn matches(family: &str, query: &str) -> bool {
    family.to_lowercase().contains(&query.trim().to_lowercase())
}

/// `dialog.fonts` (Text ▸ Fonts, `font.manager`): open the window on `tab`.
pub fn request(app: &mut FigApp, tab: &str) {
    let tab = Tab::parse(tab);
    match app.ui.fonts.as_mut() {
        Some(shown) => shown.tab = tab,
        None => app.ui.fonts = Some(Shown::new(tab)),
    }
}

/// What the user did in the window this frame.
enum Action {
    Close,
    Select(String),
    ConfirmRemove(String),
    Remove(String),
    CancelRemove,
    /// Stop using the font files and folders the user added (the paths `font.add` was given).
    Forget(Vec<String>),
    Download(String),
    Consent(bool),
    PickFiles,
    PickFolder,
}

pub fn show(app: &mut FigApp, ctx: &egui::Context) {
    let Some(mut shown) = app.ui.fonts.take() else { return };
    refresh(&mut shown, ctx);
    let t = Tokens::get(ctx);
    let mut open = true;
    let mut action = None;
    window(tr("Fonts"), ctx).id(Id::unique("fonts_window")).open(&mut open).show(ctx, |ui| action = body(ui, &t, &mut shown));
    let close = !open || matches!(action, Some(Action::Close));
    if !close {
        app.ui.fonts = Some(shown);
    }
    if let Some(action) = action.filter(|_| !close) {
        act(app, action);
    }
}

/// Read the lists again when something changed them, and keep the window repainting while a
/// download runs.
fn refresh(shown: &mut Shown, ctx: &egui::Context) {
    let jobs = downloads();
    let running: BTreeSet<String> = jobs.iter().filter(|(_, d)| matches!(d, Download::Running { .. })).map(|(f, _)| f.to_lowercase()).collect();
    if running != shown.running {
        // A download ended (the family is installed now) or began.
        shown.running = running;
        shown.stale = true;
        shown.store_stale = true;
    }
    if !shown.running.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    // The system's fonts are indexed in the background: the list waits for them.
    if shown.stale && reissbrett_text::installed_fonts_known() {
        shown.all = manager::installed("");
        shown.info = shown.selected.as_deref().and_then(|f| manager::info(f).ok());
        if shown.info.is_none() {
            shown.selected = None;
        }
        shown.stale = false;
    }
    if shown.store_stale {
        (shown.total, shown.found) = manager::search(&shown.store_query, SHOWN);
        shown.store_stale = false;
    }
}

fn body(ui: &mut egui::Ui, t: &Tokens, shown: &mut Shown) -> Option<Action> {
    ui.set_width(WIDTH);
    let mut tab = shown.tab;
    tab_strip(ui, t, &Tab::ALL, Tab::label, &mut tab);
    shown.tab = tab;
    ui.add_space(10.0);
    let mut action = match tab {
        Tab::Installed => installed_tab(ui, t, shown),
        Tab::Store => store_tab(ui, t, shown),
        Tab::Add => add_tab(ui, t, shown),
    };
    if shown.consent.is_some()
        && let Some(allow) = crate::dialogs::missing_fonts::consent_prompt(ui, t)
    {
        action = Some(Action::Consent(allow));
    }
    ui.add_space(12.0);
    if widgets::button(ui, tr("Close"), true, true).clicked() {
        action = Some(Action::Close);
    }
    action
}

/// A search field named for screen readers; whether its text changed.
fn search_field(ui: &mut egui::Ui, id: &str, text: &mut String, name: &str) -> bool {
    let resp = widgets::text_input(ui, Id::unique(id), text, WIDTH, tr("Search"));
    a11y::text(&resp, name, text);
    resp.changed()
}

fn origin_label(o: Origin) -> &'static str {
    match o {
        Origin::Own => tr("Added by you"),
        Origin::Store => tr("Downloaded"),
        Origin::System => tr("System"),
        Origin::BuiltIn => tr("Built in"),
        Origin::Session => tr("This session only"),
    }
}

fn origins_text(origins: &[Origin]) -> String {
    origins.iter().map(|o| origin_label(*o)).collect::<Vec<_>>().join(", ")
}

fn installed_tab(ui: &mut egui::Ui, t: &Tokens, shown: &mut Shown) -> Option<Action> {
    let mut action = None;
    search_field(ui, "fonts_installed_search", &mut shown.query, tr("Search installed fonts"));
    ui.add_space(6.0);
    if shown.stale {
        ui.label(tr("Checking the fonts installed on this computer…"));
        return action;
    }
    let rows: Vec<&Installed> = shown.all.iter().filter(|f| matches(&f.family, &shown.query)).collect();
    if rows.is_empty() {
        ui.label(RichText::new(tr("No installed font matches")).color(t.text_secondary));
    }
    egui::ScrollArea::vertical().id_salt("fonts_installed").max_height(LIST_H).auto_shrink([false, true]).show_rows(
        ui,
        ROW_H,
        rows.len(),
        |ui, range| {
            for f in rows.iter().skip(range.start).take(range.len()) {
                let on = shown.selected.as_deref() == Some(f.family.as_str());
                let text = format!("{}  ·  {}", f.family, origins_text(&f.origins));
                if ui.selectable_label(on, text).clicked() {
                    action = Some(Action::Select(f.family.clone()));
                }
            }
        },
    );
    if let Some(info) = &shown.info {
        ui.add_space(8.0);
        widgets::separator(ui);
        ui.add_space(6.0);
        let row = shown.all.iter().find(|f| f.family == info.family);
        if let Some(a) = details(ui, t, info, shown.confirm_remove.as_deref(), row) {
            action = Some(a);
        }
    }
    action
}

/// What the font manager knows about the selected family, Remove for a downloaded one and Stop using
/// for one the user added.
fn details(ui: &mut egui::Ui, t: &Tokens, info: &Info, confirm: Option<&str>, row: Option<&Installed>) -> Option<Action> {
    let mut action = None;
    ui.label(RichText::new(&info.family).font(semibold(12.0)));
    let styles = trn("{n} styles", info.styles.len(), &[]);
    let mut line = format!("{}  ·  {styles}", origins_text(&info.origins));
    if let Some(license) = &info.license {
        line.push_str(&format!("  ·  {}", trf("License: {license}", &[("license", license)])));
    }
    ui.label(RichText::new(line).color(t.text_secondary).font(regular(11.0)));
    if let Some(rights) = &info.rights {
        let (text, warn) = embedding_text(rights);
        let color = if warn { t.danger } else { t.text_secondary };
        ui.add(egui::Label::new(RichText::new(text).color(color).font(regular(11.0))).wrap());
    }
    if !info.files.is_empty() {
        let names: Vec<&str> = info.files.iter().map(|f| f.name.as_str()).collect();
        let more = if info.more_files { "…" } else { "" };
        ui.add(egui::Label::new(RichText::new(format!("{}{more}", names.join(", "))).color(t.text_tertiary).font(regular(11.0))).wrap());
    }
    ui.add_space(6.0);
    let removable = row.is_some_and(Installed::removable);
    if let Some(row) = row.filter(|r| r.forgettable()) {
        let paths: Vec<String> = row.user_paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        ui.add(egui::Label::new(RichText::new(paths.join(", ")).color(t.text_tertiary).font(regular(11.0))).wrap());
        if widgets::button(ui, &trf("Stop using {family}", &[("family", &info.family)]), false, true).clicked() {
            action = Some(Action::Forget(paths));
        }
        ui.label(
            RichText::new(tr("The font files stay where they are; only the list of added fonts changes."))
                .color(t.text_secondary)
                .font(regular(11.0)),
        );
    }
    if !removable {
        if !row.is_some_and(Installed::forgettable) {
            ui.label(RichText::new(tr("System and built-in fonts can't be removed here.")).color(t.text_secondary).font(regular(11.0)));
        }
    } else if confirm == Some(info.family.as_str()) {
        ui.label(
            RichText::new(trf("Remove {family} from this computer? Text that uses it is drawn in another font.", &[("family", &info.family)]))
                .font(regular(11.0)),
        );
        ui.horizontal(|ui| {
            if widgets::button(ui, tr("Remove"), true, true).clicked() {
                action = Some(Action::Remove(info.family.clone()));
            }
            if widgets::button(ui, tr("Cancel"), false, true).clicked() {
                action = Some(Action::CancelRemove);
            }
        });
    } else if widgets::button(ui, tr("Remove…"), false, true).clicked() {
        action = Some(Action::ConfirmRemove(info.family.clone()));
    }
    action
}

/// What a font's licence flags say about the PDF and SVG exports that carry its glyphs, and
/// whether that is a warning (said in words, not only in colour).
fn embedding_text(r: &EmbeddingRights) -> (&'static str, bool) {
    match r.embedding {
        Embedding::Restricted => (tr("The licence forbids embedding this font: a PDF or SVG export that carries its glyphs may break it."), true),
        Embedding::PreviewPrint => (tr("The licence allows embedding this font to view and print only."), true),
        _ if r.bitmap_only => (tr("The licence allows embedding only bitmaps of this font's glyphs."), true),
        _ if r.no_subsetting => (tr("The licence allows embedding the whole font only, not a subset of its glyphs."), true),
        Embedding::Allowed => (tr("The licence allows embedding this font in exports."), false),
        Embedding::Unflagged => (tr("This font has no licence flags: nothing in the file forbids embedding it."), false),
    }
}

fn store_tab(ui: &mut egui::Ui, t: &Tokens, shown: &mut Shown) -> Option<Action> {
    let mut action = None;
    if search_field(ui, "fonts_store_search", &mut shown.store_query, tr("Search the font store")) {
        shown.store_stale = true;
    }
    ui.add_space(4.0);
    if !downloads_allowed() {
        ui.add(
            egui::Label::new(
                RichText::new(tr("Downloading fonts is off until you allow it. Download asks first.")).color(t.text_secondary).font(regular(11.0)),
            )
            .wrap(),
        );
    }
    ui.add_space(4.0);
    if shown.found.is_empty() {
        ui.label(RichText::new(tr("No font in the store matches")).color(t.text_secondary));
    }
    let jobs = downloads();
    egui::ScrollArea::vertical().id_salt("fonts_store").max_height(LIST_H + 40.0).auto_shrink([false, true]).show(ui, |ui| {
        for f in &shown.found {
            let job = jobs.iter().find(|(name, _)| name.eq_ignore_ascii_case(&f.family)).map(|(_, d)| d);
            if store_row(ui, t, f, job) {
                action = Some(Action::Download(f.family.clone()));
            }
        }
    });
    if shown.total > shown.found.len() {
        let (shown_n, total) = (shown.found.len(), shown.total);
        ui.label(
            RichText::new(trf("Showing {shown} of {total} fonts; search to narrow the list.", &[("shown", &shown_n), ("total", &total)]))
                .color(t.text_secondary)
                .font(regular(11.0)),
        );
    }
    action
}

/// One family of the font store: its name, source, licence and size, and what can be done with it.
/// Returns whether Download (or Try again) was clicked.
fn store_row(ui: &mut egui::Ui, t: &Tokens, f: &Found, job: Option<&Download>) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(&f.family).strong());
        let size = trf("{mb} MB", &[("mb", &(f.bytes.div_ceil(1 << 20)))]);
        ui.label(RichText::new(format!("{}  ·  {}  ·  {size}", f.source, f.license)).color(t.text_secondary).font(regular(11.0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match job {
            Some(Download::Running { done, total }) => {
                let percent = if *total == 0 { 0 } else { done.saturating_mul(100) / total };
                let text = trf("Downloading… {percent}%", &[("percent", &percent)]);
                let resp = ui.label(RichText::new(&text).color(t.text_secondary));
                a11y::live_status(&resp, &text);
            }
            Some(Download::Failed(_)) => clicked = widgets::button(ui, tr("Try again"), false, true).clicked(),
            _ if f.installed => {
                ui.label(RichText::new(tr("Installed")).color(t.text_secondary));
            }
            _ => clicked = widgets::button(ui, &trf("Download {family}", &[("family", &f.family)]), false, true).clicked(),
        });
    });
    if let Some(Download::Failed(error)) = job {
        ui.add(egui::Label::new(RichText::new(error).color(t.danger).font(regular(11.0))).wrap());
    }
    clicked
}

fn add_tab(ui: &mut egui::Ui, t: &Tokens, shown: &Shown) -> Option<Action> {
    let mut action = None;
    ui.add(
        egui::Label::new(
            RichText::new(tr(
                "Use font files (.ttf, .otf, .ttc, .otc) or a folder of them from this computer. They are not copied: Reißbrett remembers where they are. Check a font's license before you put it in an export: a PDF or SVG carries its glyphs.",
            ))
            .color(t.text_secondary)
            .font(regular(11.0)),
        )
        .wrap(),
    );
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if widgets::button(ui, tr("Choose a font file…"), true, true).clicked() {
            action = Some(Action::PickFiles);
        }
        if widgets::button(ui, tr("Choose a folder…"), false, true).clicked() {
            action = Some(Action::PickFolder);
        }
    });
    if !shown.added.is_empty() {
        ui.add_space(8.0);
        egui::ScrollArea::vertical().id_salt("fonts_added").max_height(LIST_H).auto_shrink([false, true]).show(ui, |ui| {
            for (text, warn) in &shown.added {
                let color = if *warn { t.danger } else { t.text_secondary };
                let resp = ui.add(egui::Label::new(RichText::new(text).color(color).font(regular(11.0))).wrap());
                a11y::live_status(&resp, text);
            }
        });
    }
    action
}

fn act(app: &mut FigApp, action: Action) {
    match action {
        Action::Close => {}
        Action::Select(family) => {
            if let Some(s) = app.ui.fonts.as_mut() {
                s.confirm_remove = None;
                s.info = manager::info(&family).ok();
                s.selected = s.info.as_ref().map(|i| i.family.clone());
            }
        }
        Action::ConfirmRemove(family) => set(app, |s| s.confirm_remove = Some(family)),
        Action::CancelRemove => set(app, |s| s.confirm_remove = None),
        Action::Remove(family) => {
            set(app, |s| s.confirm_remove = None);
            if app.run("font.remove", json!({"family": family})).is_some() {
                app.toast(trf("Removed {family}", &[("family", &family)]));
                set(app, |s| s.stale = true);
            }
        }
        Action::Forget(paths) => {
            let mut gone = false;
            for path in paths {
                gone |= app.run("font.forget", json!({"path": path})).is_some();
            }
            if gone {
                app.toast(tr("Stopped using the added fonts").to_string());
                set(app, |s| {
                    s.info = None;
                    s.selected = None;
                    s.stale = true;
                });
            }
        }
        Action::Download(family) => {
            if downloads_allowed() {
                app.run("font.download", json!({"family": family}));
            } else {
                set(app, |s| s.consent = Some(family));
            }
        }
        Action::Consent(allow) => {
            let Some(family) = app.ui.fonts.as_mut().and_then(|s| s.consent.take()) else { return };
            if !allow {
                return;
            }
            match allow_downloads() {
                Ok(()) => {
                    app.run("font.download", json!({"family": family}));
                }
                Err(e) => app.show_error(e),
            }
        }
        Action::PickFiles => app.pick_file(tr("Add a font file"), &["ttf", "otf", "ttc", "otc"], false, add),
        Action::PickFolder => app.pick_folder(tr("Add a folder of fonts"), |app, dir| add(app, json!({"path": dir.to_string_lossy()}))),
    }
}

fn set(app: &mut FigApp, f: impl FnOnce(&mut Shown)) {
    if let Some(s) = app.ui.fonts.as_mut() {
        f(s);
    }
}

/// `font.add` with what the picker gave, and what it did, line by line.
fn add(app: &mut FigApp, params: Value) {
    let result = app.run("font.add", params);
    let Some(r) = result else { return };
    let mut lines = Vec::new();
    for f in r["files"].as_array().into_iter().flatten() {
        let file = f["file"].as_str().unwrap_or_default();
        let families = f["families"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        match f["state"].as_str() {
            Some("added") => {
                lines.push((trf("Added {file}: {families}", &[("file", &file), ("families", &families)]), false));
                if let Some(rights) =
                    f["licence"].as_object().filter(|l| matches!(l.get("embedding").and_then(Value::as_str), Some("restricted" | "preview-print")))
                {
                    let level = rights.get("embedding").and_then(Value::as_str).unwrap_or_default();
                    let text = if level == "restricted" {
                        trf("{families}: the license forbids embedding it in exports", &[("families", &families)])
                    } else {
                        trf("{families}: the license allows embedding it to view and print only", &[("families", &families)])
                    };
                    lines.push((text, true));
                }
            }
            Some("unchanged") => lines.push((trf("{file} is added already", &[("file", &file)]), false)),
            _ => {
                let why = f["reason"].as_str().unwrap_or_default();
                lines.push((trf("Skipped {file}: {why}", &[("file", &file), ("why", &why)]), true));
            }
        }
    }
    set(app, |s| {
        s.added = lines;
        s.stale = true;
    });
}
