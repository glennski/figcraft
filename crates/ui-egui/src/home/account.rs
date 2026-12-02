//! Home ▸ Your files: the files of the account the browser build is signed in to
//! (`docs/server-accounts.md`; `account.files.*`). Shown when a `reissbrett-server` with accounts
//! serves the page. A row opens its file, which saves into the account as you edit (nothing to
//! save, nothing to download); New file makes an empty one on the server and opens it; a row's menu
//! renames or deletes (confirmed). Everything is a command, so a script or an agent does the same;
//! the list is asked for in the background each time the section shows again after a gap, and
//! says so while it waits or when the server can't be reached.

use egui::{Align2, CornerRadius, Rect, RichText, Sense, Ui, pos2, vec2};
use reissbrett_engine::live::{Row, Signed, SyncState, utc_date};
use serde_json::{Value, json};

use crate::FigApp;
use crate::a11y::{self, Tip};
use crate::home::{FileRow, file_row};
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{Tokens, regular, semibold};
use crate::widgets;

const LIST: &str = "account.files.list";
const CREATE: &str = "account.files.create";
const OPEN: &str = "account.files.open";
const RENAME: &str = "account.files.rename";
const DELETE: &str = "account.files.delete";

/// A row's height.
const ROW: f32 = 36.0;

/// UI-only state of the section.
#[derive(Default)]
pub struct AccountUi {
    /// The frame the section last drew in: it asks the server when it shows again after a gap.
    drawn: Option<u64>,
    /// Rename… was chosen for this file (id) and the name being typed.
    pub rename: Option<(String, String)>,
    focus_rename: bool,
    /// Delete… was chosen for this file: (id, name), until confirmed or cancelled.
    pub remove: Option<(String, String)>,
    /// The section came to the front once since signing in (it is where a signed-in page starts).
    pub shown: bool,
}

/// `bytes` as a person reads a file size.
fn size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        trf("{n} bytes", &[("n", &bytes.to_string())])
    } else if b < KB * KB {
        trf("{n} KB", &[("n", &format!("{:.0}", b / KB))])
    } else {
        trf("{n} MB", &[("n", &format!("{:.1}", b / (KB * KB)))])
    }
}

/// What a row says after the file's name: its size and when it changed.
fn detail(f: &Value) -> String {
    let date = utc_date(f["updated"].as_u64().unwrap_or_default());
    let day = date.get(..10).unwrap_or(&date);
    trf("{size} · Changed {date}", &[("size", &size(f["bytes"].as_u64().unwrap_or_default())), ("date", &day)])
}

/// How the file stands with the server, in words (the mark before the name is not the only sign).
fn state_words(s: SyncState) -> &'static str {
    match s {
        SyncState::Synced => tr("Synced"),
        SyncState::Syncing => tr("Syncing…"),
        SyncState::Offline => tr("Offline"),
        SyncState::Waiting => tr("Changes waiting to be sent"),
        SyncState::NotUploaded => tr("Not uploaded yet"),
    }
}

/// What a row of the app's own list says after the file's name: its size, when it changed and how
/// it stands with the server; offline, when the server last had everything.
fn detail_of(r: &Row) -> String {
    let v = json!({"bytes": r.bytes, "updated": r.updated});
    match r.state {
        SyncState::NotUploaded => tr("Not uploaded yet: kept on this computer until you are back online").to_string(),
        SyncState::Offline if r.synced > 0 => {
            trf("{details} · Offline, last synced {when}", &[("details", &detail(&v)), ("when", &utc_date(r.synced))])
        }
        state => trf("{details} · {state}", &[("details", &detail(&v)), ("state", &state_words(state))]),
    }
}

/// The mark before a file's name for how it stands with the server, and its colour.
fn state_mark(s: SyncState, t: &Tokens) -> (Icon, egui::Color32) {
    match s {
        SyncState::Synced => (Icon::Check, t.success),
        SyncState::Syncing | SyncState::Waiting => (Icon::Clock, t.text_secondary),
        SyncState::Offline => (Icon::LiveDisconnected, t.warning),
        SyncState::NotUploaded => (Icon::Page, t.icon_secondary),
    }
}

/// The page is signed in to an account: its files are the section to show.
pub fn available(app: &FigApp) -> bool {
    app.session.account().is_some()
}

/// Ask the server for the files (in the background).
fn refresh(app: &mut FigApp, ctx: &egui::Context) {
    if available(app) && !app.session.waiting_for(LIST) {
        app.run_background(ctx, LIST, json!({}), Box::new(|_, _, _| {}));
    }
}

/// Open the account's file `id`; its tab shows once the file arrives.
fn open(app: &mut FigApp, id: &str) {
    let Some(r) = app.run(OPEN, json!({"id": id})) else { return };
    // Its tab is there already (it was open, opens from the copy kept here, or is a draft).
    if (r["alreadyOpen"] == true || r["fromCopy"] == true || r["draft"] == true) && !r["document"].is_null() {
        app.ui.home = false;
    } else {
        app.ui.live.home_join = r["session"].as_u64();
    }
}

/// A new, empty file: made on the server and opened.
fn create(app: &mut FigApp, ctx: &egui::Context) {
    if app.session.unified() {
        return crate::unified::new_file(app, ctx);
    }
    let done: crate::Done = Box::new(|app, _, r| {
        if let Some(session) = r["opened"]["session"].as_u64() {
            app.ui.live.home_join = Some(session);
        }
    });
    app.run_background(ctx, CREATE, json!({"name": tr("Untitled")}), done);
}

/// The section, in `main`.
pub fn section(app: &mut FigApp, ui: &mut Ui, main: Rect, t: &Tokens) {
    let ctx = ui.ctx().clone();
    // Shown again after something else was: ask the server.
    let frame = ctx.cumulative_frame_nr();
    if app.ui.home_view.account.drawn.replace(frame).is_none_or(|d| d.saturating_add(1) < frame) {
        refresh(app, &ctx);
    }
    ui.painter().text(main.min, Align2::LEFT_TOP, tr("Your files"), semibold(18.0), t.text);
    let Some(who) = app.session.account().cloned() else { return };
    let body = Rect::from_min_max(pos2(main.min.x, main.min.y + 40.0), pos2(main.min.x + main.width().min(720.0), main.max.y));
    ui.scope_builder(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        ui.spacing_mut().item_spacing.y = 6.0;
        let host = reissbrett_engine::online::server_host(&who.server).to_string();
        let args: [(&str, &dyn std::fmt::Display); 2] = [("name", &who.name), ("server", &host)];
        let intro = if who.desktop {
            trf("Signed in as {name} on {server}. Your files are saved to your account as you work, and each is kept on this computer too: they open without the server, and what you change is sent when it is back.", &args)
        } else {
            trf("Signed in as {name} on {server}. Your files are saved to your account as you work: there is nothing to save or download.", &args)
        };
        widgets::label(ui, &intro, t.text_secondary);
        let creating = app.session.waiting_for(CREATE);
        ui.horizontal(|ui| {
            if widgets::button(ui, tr("New file"), true, !creating).clicked() {
                create(app, &ctx);
            }
            if who.desktop && widgets::button(ui, tr("Import a file from this computer…"), false, true).clicked() {
                app.import_to_account_dialog();
            }
        });
        status(app, ui, t);
        if let Some(session) = app.ui.live.home_join {
            crate::live::join_status(app, ui, t, session);
        }
        let rows = app.session.unified_rows();
        if rows.is_empty() && who.files.is_some() && who.problem.is_none() {
            ui.add_space(8.0);
            widgets::label(ui, tr("No files in your account yet. Choose New file to make one."), t.text_secondary);
        }
        ui.add_space(6.0);
        let busy = app.session.waiting_for(RENAME) || app.session.waiting_for(DELETE);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for r in &rows {
                row(app, ui, t, r, &who, busy);
            }
        });
    });
}

/// What the server is being asked, or why it couldn't say. A status: screen readers announce it
/// when it changes.
fn status(app: &mut FigApp, ui: &mut Ui, t: &Tokens) {
    let working = [(LIST, tr("Loading your files…")), (CREATE, tr("Making the file…")), (RENAME, tr("Renaming…")), (DELETE, tr("Deleting…"))];
    if let Some((_, text)) = working.iter().find(|(c, _)| app.session.waiting_for(c)) {
        let resp = ui.label(RichText::new(*text).font(regular(12.0)).color(t.text_secondary));
        return a11y::status(&resp, text, "");
    }
    // The desktop app can't reach the server: the list is the one kept, and what is done goes on.
    if let Some(a) = app.session.account().filter(|a| a.desktop && a.offline) {
        let last = a.listed.map(|at| trf("The files are as they were at {when}.", &[("when", &utc_date(at))]));
        let mut again = false;
        ui.horizontal_wrapped(|ui| {
            let text = crate::unified::offline_text();
            let resp = ui.label(RichText::new(text).font(regular(12.0)).color(t.warning));
            a11y::live_status(&resp, text);
            if let Some(last) = last {
                ui.label(RichText::new(last).font(regular(12.0)).color(t.text_secondary));
            }
            again = widgets::button(ui, tr("Try again"), false, true).clicked();
        });
        if again {
            refresh(app, &ui.ctx().clone());
        }
        return;
    }
    let Some(why) = app.session.account().and_then(|a| a.problem.clone()) else { return };
    let mut again = false;
    ui.horizontal(|ui| {
        let text = trf("Couldn't reach your account's files: {why}", &[("why", &why)]);
        let resp = ui.label(RichText::new(&text).font(regular(12.0)).color(t.danger));
        a11y::status(&resp, &text, "");
        again = widgets::button(ui, tr("Try again"), false, true).clicked();
    });
    if again {
        refresh(app, &ui.ctx().clone());
    }
}

/// One file: its name and details; a click opens it, the button at its end has its menu.
fn row(app: &mut FigApp, ui: &mut Ui, t: &Tokens, f: &Row, who: &Signed, busy: bool) {
    let (id, name) = (f.id.clone(), f.name.clone());
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let more = Rect::from_center_size(pos2(r.max.x - 18.0, r.center().y), vec2(24.0, 24.0));
    // A file that was never opened here can't be opened while the server is away.
    let out_of_reach = who.desktop && who.offline && !f.local && f.session.is_none();
    let details = if who.desktop {
        if out_of_reach { trf("{details} · Not on this computer yet", &[("details", &detail_of(f))]) } else { detail_of(f) }
    } else {
        detail(&json!({"bytes": f.bytes, "updated": f.updated}))
    };
    a11y::button(&resp, &format!("{name}, {details}"));
    let open_already = app.session.live.iter().any(|l| l.account.as_deref() == Some(id.as_str()) && l.status.active());
    let (mark, tint) = match (who.desktop, open_already) {
        (true, _) => state_mark(f.state, t),
        (false, true) => (Icon::LiveShared, t.success),
        (false, false) => (Icon::LivePrivate, t.icon_secondary),
    };
    let ink = if out_of_reach { t.text_tertiary } else { t.text };
    let shown = FileRow { mark: Some((mark, tint)), name: &name, ink, detail: &details, detail_size: 11.0, detail_ink: t.text_secondary };
    file_row(ui, t, r.with_max_x(more.min.x - 4.0), &resp, &shown);
    crate::home::focus_ring(ui, t, r, &resp, 5);
    // The menu button takes its own clicks.
    let label = trf("Actions for {name}", &[("name", &name)]);
    let mresp = ui.interact(more, ui.scope_id().with(("account_more", &id)), Sense::click()).tip(&label);
    a11y::menu_button(&mresp, &label, a11y::menu_open(&mresp));
    if mresp.hovered() {
        ui.painter().rect_filled(more, CornerRadius::same(5), t.pressed);
    }
    icons::paint(ui.painter(), crate::widgets::icon_glyph_rect(more), Icon::Dots, t.icon);
    crate::right::menu_popup(&mresp).width(240.0).show(|ui| {
        if crate::right::menu_item(ui, tr("Open"), "") {
            open(app, &id);
            ui.close();
        }
        widgets::separator(ui);
        if crate::right::menu_item(ui, tr("Rename…"), "") && !busy {
            app.ui.home_view.account.rename = Some((id.clone(), name.clone()));
            app.ui.home_view.account.focus_rename = true;
            ui.close();
        }
        if crate::right::menu_item(ui, tr("Delete…"), "") && !busy {
            app.ui.home_view.account.remove = Some((id.clone(), name.clone()));
            ui.close();
        }
    });
    if resp.clicked() {
        if out_of_reach {
            app.toast(tr("This file isn't on this computer yet: open it once while you are online"));
        } else {
            open(app, &id);
        }
    }
}

/// Escape closes the section's dialogs.
pub fn dialog_keys(app: &mut FigApp, ctx: &egui::Context) {
    let a = &mut app.ui.home_view.account;
    if (a.remove.is_some() || a.rename.is_some()) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        a.remove = None;
        a.rename = None;
    }
}

/// The confirmation of Delete…, and Rename….
pub fn dialogs(app: &mut FigApp, ctx: &egui::Context) {
    dialog_keys(app, ctx);
    let t = Tokens::get(ctx);
    if let Some((id, name)) = app.ui.home_view.account.remove.take() {
        let (mut open, mut cancel, mut go) = (true, false, false);
        crate::dialogs::window(tr("Delete file"), ctx).id(egui::Id::unique("Delete account file")).open(&mut open).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            widgets::label(ui, &trf("Delete {name} from your account?", &[("name", &name)]), t.text);
            widgets::label(
                ui,
                tr("The file is deleted from the server for good: nobody can open it again, and this can't be undone. Copies that are open stay with whoever has them."),
                t.danger,
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                go = widgets::button(ui, tr("Delete"), true, true).clicked();
                cancel = widgets::button(ui, tr("Cancel"), false, true).clicked();
            });
        });
        if go {
            let said = trf("{name} was deleted", &[("name", &name)]);
            app.run_background(ctx, DELETE, json!({"id": id}), Box::new(move |app, _, _| app.toast(said)));
        } else if open && !cancel {
            app.ui.home_view.account.remove = Some((id, name));
        }
    }
    if let Some((id, mut name)) = app.ui.home_view.account.rename.take() {
        let (mut open, mut cancel, mut go) = (true, false, false);
        let focus = std::mem::take(&mut app.ui.home_view.account.focus_rename);
        crate::dialogs::window(tr("Rename file"), ctx).id(egui::Id::unique("Rename account file")).open(&mut open).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
            widgets::label(ui, tr("The name in your list of files. The document inside keeps its own name."), t.text_secondary);
            let resp = widgets::text_input(ui, egui::Id::unique("account_rename"), &mut name, 380.0, tr("File name"));
            a11y::text(&resp, tr("File name"), &name);
            if focus {
                resp.request_focus();
            }
            go = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                go |= widgets::button(ui, tr("Rename"), true, !name.trim().is_empty()).clicked();
                cancel = widgets::button(ui, tr("Cancel"), false, true).clicked();
            });
        });
        if go && !name.trim().is_empty() {
            app.run_background(ctx, RENAME, json!({"id": id, "name": name.trim()}), Box::new(|_, _, _| {}));
        } else if open && !cancel {
            app.ui.home_view.account.rename = Some((id, name));
        }
    }
}

/// The section's state for `ui.inspect`.
pub fn inspect(app: &FigApp) -> Value {
    let Some(a) = app.session.account() else { return json!({"signedIn": false}) };
    let files: Option<Vec<Value>> = a.files.as_ref().map(|_| {
        app.session
            .unified_rows()
            .iter()
            .map(|r| {
                let details = if a.desktop { detail_of(r) } else { detail(&json!({"bytes": r.bytes, "updated": r.updated})) };
                json!({"id": r.id, "name": r.name, "detail": details, "state": r.state.id(), "local": r.local})
            })
            .collect()
    });
    json!({
        "signedIn": true,
        "open": app.ui.home_view.section == crate::home::Section::Account,
        "name": a.name,
        "files": files,
        "problem": a.problem,
        "offline": a.desktop && a.offline,
        "loading": app.session.waiting_for(LIST),
        "confirmDelete": app.ui.home_view.account.remove.as_ref().map(|r| &r.1),
        "rename": app.ui.home_view.account.rename.as_ref().map(|r| &r.1),
    })
}
