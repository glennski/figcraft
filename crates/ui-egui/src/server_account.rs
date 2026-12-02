//! Preferences ▸ Server account: connect the app to a `reissbrett-server` account (the commands
//! `account.connect`, `account.disconnect` and `account.status`; this panel only reads the
//! engine's view of the account and runs them).
//!
//! The way in is the browser (one confirmation there), with email and password folded away under
//! it. A plain `http://` address is said to be unencrypted in words. The state line is a polite live
//! region: signing in, signing out and a failure are announced where the keyboard isn't.

use egui::{Context, Id, Ui};
use serde_json::json;

use crate::FigApp;
use crate::a11y;
use crate::i18n::{tr, tr_noop, trf, trn};
use crate::theme::Tokens;
use crate::widgets;

/// The browser sign-in is a background command of this id: its waiting is the "connecting" state.
const CONNECT: &str = "account.connect";

/// What the person has typed so far. The password is kept only until it is sent.
#[derive(Default)]
pub struct AccountForm {
    pub url: String,
    pub email: String,
    pub(crate) password: String,
    /// "Use email and password instead" is open.
    pub(crate) password_open: bool,
    /// The sign-in that is waiting was started in the browser (not with a password).
    browser: bool,
    /// What the person is being asked before the app signs out.
    pub(crate) confirm: Option<SignOut>,
}

/// What signing out is asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignOut {
    /// Disconnect, with files that hold changes the server doesn't have.
    Disconnect,
    /// Disconnect and remove the copies of the account's files from this computer.
    RemoveCopies,
}

impl std::fmt::Debug for AccountForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountForm").field("url", &self.url).field("email", &self.email).finish_non_exhaustive()
    }
}

impl AccountForm {
    /// `account.connect` without a password asked the window to show where to start: the address
    /// it was given is in the field.
    pub fn requested(&mut self, url: &str) {
        self.url = url.trim().to_string();
    }
}

/// Whether the address as typed names plain `http` (a bare host is `https`, except this machine).
fn plain_http(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("ws://")
}

/// Who is signed in, for the state line.
fn who(name: &str, email: &str) -> String {
    match (name.is_empty(), email.is_empty()) {
        (false, false) => format!("{name} ({email})"),
        (false, true) => name.to_string(),
        _ => email.to_string(),
    }
}

/// The section, drawn inside Preferences.
pub fn section(app: &mut FigApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let t = Tokens::get(&ctx);
    let view = app.session.live.server_account.clone();
    let connecting = app.session.waiting_for(CONNECT);
    ui.label(tr("Server account"));

    let line = match (&view.info, connecting, &view.problem) {
        (Some(i), ..) => trf("Signed in as {who} on {server}", &[("who", &who(&i.name, &i.email)), ("server", &i.server)]),
        (None, true, _) if app.ui.account.browser => tr("Waiting for you to confirm in the browser…").to_string(),
        (None, true, _) => tr("Signing in…").to_string(),
        (None, false, Some(why)) => trf("Couldn't connect: {problem}", &[("problem", why)]),
        (None, false, None) => tr("Not connected").to_string(),
    };
    let colour = if view.problem.is_some() && view.info.is_none() { t.danger } else { t.text_secondary };
    let resp = ui.add(egui::Label::new(egui::RichText::new(&line).font(crate::theme::regular(11.0)).color(colour)).wrap());
    a11y::live_status(&resp, &line);

    if let Some(info) = &view.info {
        if info.plain_http {
            widgets::label(ui, tr(PLAIN_HTTP), t.warning);
        }
        sign_out(app, ui, &ctx, &t);
        return;
    }

    ui.horizontal(|ui| {
        ui.label(tr("Server address"));
        if let Some(url) = widgets::text_field_named(ui, Id::unique("account_url"), &app.ui.account.url, 220.0, tr("Server address")) {
            app.ui.account.url = url.trim().to_string();
        }
    });
    if plain_http(&app.ui.account.url) {
        widgets::label(ui, tr(PLAIN_HTTP), t.warning);
    }
    let url = app.ui.account.url.clone();
    ui.horizontal(|ui| {
        if widgets::button(ui, tr("Connect with browser"), true, !url.is_empty() && !connecting).clicked() {
            app.ui.account.browser = true;
            app.run_background(&ctx, CONNECT, json!({"url": url}), Box::new(|_, _, _| {}));
        }
        if connecting && widgets::button(ui, tr("Cancel"), false, true).clicked() {
            // The wait is over here; the link gives up its listener with a disconnect.
            app.cancel_background(CONNECT);
            app.run_background(&ctx, "account.disconnect", json!({}), Box::new(|_, _, _| {}));
        }
    });

    let open = app.ui.account.password_open;
    if widgets::disclosure(ui, tr("Use email and password instead"), open) {
        app.ui.account.password_open = !open;
    }
    if !app.ui.account.password_open {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(tr("Email"));
        if let Some(email) = widgets::text_field_named(ui, Id::unique("account_email"), &app.ui.account.email, 220.0, tr("Email")) {
            app.ui.account.email = email.trim().to_string();
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr("Password"));
        // The field shows dots, to people and to screen readers.
        if let Some(pw) = widgets::secret_field_named(ui, Id::unique("account_password"), &app.ui.account.password, 220.0, tr("Password")) {
            app.ui.account.password = pw;
        }
    });
    let ready = !url.is_empty() && !app.ui.account.email.is_empty() && !app.ui.account.password.is_empty() && !connecting;
    if widgets::button(ui, tr("Sign in"), false, ready).clicked() {
        sign_in(app, &ctx);
    }
}

const PLAIN_HTTP: &str =
    tr_noop("Warning: this address uses plain http. Your password and your files travel unencrypted; use https:// if the server has it.");

/// Send the typed email and password; the password leaves the form with them.
fn sign_in(app: &mut FigApp, ctx: &Context) {
    let form = &mut app.ui.account;
    form.browser = false;
    let params = json!({"url": form.url, "email": form.email, "password": std::mem::take(&mut form.password)});
    app.run_background(ctx, CONNECT, params, Box::new(|_, _, _| {}));
}

/// Disconnect, and what comes with it. The account's files stay on this computer as copies (what
/// was done to them and not sent yet is sent when you sign in to the account again); removing the
/// copies is a second, explicit step, and one that would lose changes the server doesn't have says
/// which files, and asks for another yes.
fn sign_out(app: &mut FigApp, ui: &mut Ui, ctx: &Context, t: &Tokens) {
    let unified = app.session.unified();
    let unsent = if unified { app.session.unified_unsent() } else { Vec::new() };
    let names = unsent.join(", ");
    let disconnect = |app: &mut FigApp, remove: bool, discard: bool| {
        let params = if remove { json!({"removeLocalCopies": true, "confirm": true, "discardUnsent": discard}) } else { json!({}) };
        let done: crate::Done = Box::new(move |app, _, r| {
            let kept = r["unsent"].as_u64().unwrap_or(0) as usize;
            if remove {
                app.toast(tr("Signed out. The copies of your files were removed from this computer"));
            } else if kept > 0 {
                app.toast(trn("{n} files still have changes that haven't reached your account: they stay on this computer", kept, &[]));
            }
        });
        app.ui.account.confirm = None;
        app.run_background(ctx, "account.disconnect", params, done);
    };
    match app.ui.account.confirm {
        None => {
            ui.horizontal(|ui| {
                if widgets::button(ui, tr("Disconnect"), false, true).clicked() {
                    if unsent.is_empty() {
                        disconnect(app, false, false);
                    } else {
                        app.ui.account.confirm = Some(SignOut::Disconnect);
                    }
                }
                if unified && widgets::button(ui, tr("Sign out and remove local copies…"), false, true).clicked() {
                    app.ui.account.confirm = Some(SignOut::RemoveCopies);
                }
            });
        }
        Some(SignOut::Disconnect) => {
            widgets::label(
                ui,
                &trn(
                    "{n} files have changes that haven't reached your account. They stay on this computer and are sent when you open them signed in to this account again",
                    unsent.len(),
                    &[],
                ),
                t.warning,
            );
            widgets::label(ui, &names, t.text_secondary);
            ui.horizontal(|ui| {
                if widgets::button(ui, tr("Disconnect anyway"), true, true).clicked() {
                    disconnect(app, false, false);
                }
                if widgets::button(ui, tr("Cancel"), false, true).clicked() {
                    app.ui.account.confirm = None;
                }
            });
        }
        Some(SignOut::RemoveCopies) => {
            widgets::label(
                ui,
                tr("This removes the copies of your account's files from this computer. The files stay in your account. It can't be undone."),
                t.text,
            );
            if !unsent.is_empty() {
                widgets::label(ui, &trn("{n} files have changes that haven't reached your account, and would be lost", unsent.len(), &[]), t.danger);
                widgets::label(ui, &names, t.text_secondary);
            }
            ui.horizontal(|ui| {
                let label = if unsent.is_empty() { tr("Remove copies") } else { tr("Remove copies and lose these changes") };
                if widgets::button(ui, label, true, true).clicked() {
                    disconnect(app, true, !unsent.is_empty());
                }
                if widgets::button(ui, tr("Cancel"), false, true).clicked() {
                    app.ui.account.confirm = None;
                }
            });
        }
    }
}
