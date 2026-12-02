//! One list of files, the window's side (`docs/unified-files.md`): once the app is connected to a
//! server account, its files are the account's. This module keeps the list fresh, says when the
//! server goes away and comes back, uploads what was made meanwhile, and puts what the person
//! chooses to bring in (File ▸ Import, a new board, a template) in the account. Everything it does
//! is a command (`account.files.*`, `account.sync.*`); what shows is in `home/account.rs`.

use egui::Context;
use serde_json::{Value, json};

use crate::FigApp;
use crate::i18n::{tr, trf, trn};

const LIST: &str = "account.files.list";
const SYNC: &str = "account.sync.run";
const CREATE: &str = "account.files.create";
const IMPORT: &str = "account.files.import";

/// Seconds between asking the server for the list while it answers, and while it doesn't.
const ONLINE_EVERY: f64 = 45.0;
const OFFLINE_EVERY: f64 = 8.0;

/// What the window remembers between frames.
#[derive(Default)]
pub struct UnifiedUi {
    /// When (the app's clock) the list was last asked for.
    asked: Option<f64>,
    /// Whether the server answered at the last look (`None`: not looked yet).
    online: Option<bool>,
}

/// What a person is told when the server goes away.
pub fn offline_text() -> &'static str {
    tr("Offline — changes are kept and sent when you reconnect")
}

/// Called every frame from the background tick: write the copies, keep the list fresh, and say
/// when the connection changes.
pub fn tick(app: &mut FigApp, ctx: &Context, now: f64) {
    if !app.session.unified() {
        app.ui.unified = UnifiedUi::default();
        return;
    }
    if let Some(wait) = app.session.replica_tick(now) {
        crate::clock::repaint_in(ctx, wait.clamp(0.2, 60.0));
    }
    let offline = app.session.account().is_some_and(|a| a.offline);
    let every = if offline { OFFLINE_EVERY } else { ONLINE_EVERY };
    if app.ui.unified.asked.is_none_or(|t| now - t >= every) && !app.session.waiting_for(LIST) {
        app.ui.unified.asked = Some(now);
        app.run_background(ctx, LIST, json!({}), Box::new(|app, ctx, _| listed(app, ctx)));
    }
    crate::clock::repaint_in(ctx, every);
}

/// The list was asked for and answered (from the server, or from what was kept when it can't be
/// reached): say what changed, and upload what was made without the server.
fn listed(app: &mut FigApp, ctx: &Context) {
    let Some(a) = app.session.account() else { return };
    let online = !a.offline;
    match app.ui.unified.online.replace(online) {
        Some(true) if !online => app.toast(offline_text()),
        Some(false) if online => app.toast(tr("Back online: your changes are being sent")),
        _ => {}
    }
    let drafts = app.session.unified_rows().iter().any(|r| r.draft);
    if online && drafts && !app.session.waiting_for(SYNC) {
        app.run_background(
            ctx,
            SYNC,
            json!({}),
            Box::new(|app, _, r| {
                let n = r["uploaded"].as_array().map_or(0, Vec::len);
                if n > 0 {
                    app.toast(trn("{n} files made while you were offline are now in your account", n, &[]));
                }
            }),
        );
    }
}

/// A new, empty file of the account (File ▸ New, New file on the home screen): made on the server
/// and opened, or, without the server, kept here until it can be uploaded.
pub fn new_file(app: &mut FigApp, ctx: &Context) {
    let home = app.ui.home;
    let done: crate::Done = Box::new(move |app, _, r| {
        if r["draft"] == true {
            // The file was made here: its tab is the one to show (a command that ran in the background
            // leaves the tab that was in front in front).
            show_tab(app, &r);
            app.ui.home = false;
        } else if let Some(session) = r["opened"]["session"].as_u64().filter(|_| home) {
            app.ui.live.home_join = Some(session);
        }
    });
    app.run_background(ctx, CREATE, json!({"name": tr("Untitled")}), done);
}

/// A file just made on this computer (a board, one from a template) goes in the account too.
pub fn keep_open_file(app: &mut FigApp, ctx: &Context) {
    app.run_background(ctx, IMPORT, json!({"tab": true}), Box::new(|_, _, _| {}));
}

/// Put the file `params` names (`file.open`'s: a path, or a name and contents) in the account.
pub fn import(app: &mut FigApp, ctx: &Context, params: Value) {
    let name =
        params["path"].as_str().map(|p| std::path::Path::new(p).file_name().map_or_else(|| p.to_string(), |f| f.to_string_lossy().into_owned()));
    let name = name.or_else(|| params["name"].as_str().map(str::to_string)).unwrap_or_default();
    let done: crate::Done = Box::new(move |app, _, r| {
        app.ui.home = false;
        show_tab(app, &r);
        if r["draft"] == true {
            app.toast(trf("{name} is kept on this computer and goes to your account when you are back online", &[("name", &name)]));
        } else {
            app.toast(trf("{name} is in your account", &[("name", &name)]));
        }
    });
    app.run_background(ctx, IMPORT, params, done);
}

/// How a tab's file is kept, for what Save says.
pub fn save_words(app: &FigApp, uid: u64) -> Option<&'static str> {
    if app.session.account_doc(uid) {
        let live = app.session.live_of(uid);
        let sent = live.status == reissbrett_engine::live::Status::Live && live.client().is_some_and(|c| c.pending() == 0);
        Some(if sent { tr("Saved to your account as you work") } else { tr("Saved on this computer: it is sent to your account when you reconnect") })
    } else if app.session.draft_doc(uid) {
        Some(tr("Saved on this computer: it goes to your account when you are back online"))
    } else {
        None
    }
}

/// Bring the tab a command's result names (`document`, an index) to the front.
fn show_tab(app: &mut FigApp, result: &Value) {
    if let Some(i) = result["document"].as_u64().and_then(|i| usize::try_from(i).ok()).filter(|i| *i < app.session.docs.len()) {
        app.run("doc.switch", json!({"index": i}));
    }
}
