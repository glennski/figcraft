//! A server account (`docs/server-accounts.md`): the app connects to a `figcraft-server` with an
//! email and password, or in the system browser, and keeps only a refresh token on this computer.
//!
//! The engine holds no credentials. The network link does the sign-in ([`AccountReq`] through
//! [`Session::net`](crate::Session)) and keeps the tokens; what the engine keeps is what may be shown
//! ([`AccountInfo`]) and why the last attempt failed, for the app's Preferences and for
//! `account.status`.
//!
//! `account.connect` with an email and password signs in at once. Without them it is the browser
//! flow, which waits for a person at the browser for minutes: the app starts it in the background
//! (the Connect button, [`Session::start_background`](crate::Session)); any other caller only asks
//! the app to show where to start it (a UI request, which the control channel drops), so a script
//! never opens a browser or blocks the window.

use serde::Serialize;
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::live::{NetReply, NetRequest};
use crate::params::{req_string, string};
use crate::{EngineError, Result, Session, bad, spec};

/// What a session without the network says about accounts.
pub const NO_ACCOUNT: &str = "a server account needs the desktop app or the MCP server";

/// A secret that never prints: `Debug` leaves it out and nothing serialises it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Self {
        Secret(s.into())
    }

    /// The secret itself, for the one place that sends it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// A request about the server account ([`NetRequest::Account`]).
#[derive(Clone, Debug)]
pub enum AccountReq {
    /// Sign in at `server` (as typed: the link normalises it) with an email and password.
    Password { server: String, email: String, password: Secret },
    /// Sign in at `server` in the system browser; waits until the person has confirmed there,
    /// declined, or the flow times out.
    Browser { server: String },
    /// Who is signed in. With `refresh`, ask the server too (name, email, how many files).
    Status { refresh: bool },
    /// Sign out: the server forgets the session, this computer forgets the tokens, and a browser
    /// flow still waiting is given up.
    Disconnect,
}

impl AccountReq {
    /// The server a request names, if it does.
    pub(crate) fn server(&self) -> Option<&str> {
        match self {
            AccountReq::Password { server, .. } | AccountReq::Browser { server } => Some(server),
            AccountReq::Status { .. } | AccountReq::Disconnect => None,
        }
    }
}

/// Who is signed in, as the link knows it. No token, ever.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    /// The server's address (`https://host[:port]`).
    pub server: String,
    /// The account's id on that server (empty until the server has told: a sign-in kept from an
    /// older version). Names the folder of this account's local copies; never shown.
    #[serde(skip)]
    pub id: String,
    pub name: String,
    pub email: String,
    /// How many files the account has, once the server was asked.
    pub files: Option<usize>,
    /// The server is reached over plain `http`: the password and the files travel unencrypted.
    pub plain_http: bool,
}

/// What the engine shows of the account: who, and why the last try failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountView {
    pub info: Option<AccountInfo>,
    /// Why the last connect, disconnect or refresh failed; cleared by the next one that works.
    pub problem: Option<String>,
}

fn info_json(s: &Session) -> Value {
    let v = &s.live.server_account;
    let info = v.info.as_ref();
    json!({
        "connected": info.is_some(),
        "signedIn": info.is_some(),
        "server": info.map(|i| i.server.as_str()),
        "name": info.map(|i| i.name.as_str()),
        "email": info.map(|i| i.email.as_str()),
        "files": info.and_then(|i| i.files),
        "plainHttp": info.is_some_and(|i| i.plain_http),
        "connecting": s.waiting_for("account.connect"),
        "unified": s.unified(),
        "problem": v.problem,
    })
}

/// The link's answer to an account request: the view follows it.
fn settle(s: &mut Session, reply: NetReply) -> Result<()> {
    match reply {
        NetReply::Account(Ok(info)) => {
            s.live.server_account = AccountView { info, problem: None };
            s.sync_signed_in();
            Ok(())
        }
        NetReply::Account(Err(why)) => {
            // A failure can still have ended the sign-in (the server no longer honours it).
            resync(s);
            s.live.server_account.problem = Some(why.clone());
            s.sync_signed_in();
            Err(EngineError::Other(why))
        }
        _ => Err(EngineError::Other("the server answered something else".into())),
    }
}

/// What this computer remembers of the sign-in (a restored one, or one a failure ended): nothing is
/// asked of a server.
fn resync(s: &mut Session) {
    if crate::file_access::network_refused().is_none()
        && let Some(link) = s.live.link()
        && let NetReply::Account(Ok(info)) = link.request(NetRequest::Account(AccountReq::Status { refresh: false }))
    {
        s.live.server_account.info = info;
    }
}

/// Take in again who this computer remembers is signed in (nothing is asked of a server): the
/// account's id may have become known since.
pub(crate) fn refresh_info(s: &mut Session) {
    resync(s);
}

fn connect(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.connect";
    let url = req_string(CMD, p, "url")?;
    let url = url.trim();
    if url.is_empty() {
        return Err(bad(CMD, "`url` is the server's address (https://figcraft.example.com)"));
    }
    let (email, password) = (string(p, "email").map(|e| e.trim().to_string()), string(p, "password"));
    let req = match (email, password) {
        (Some(email), Some(password)) if !email.is_empty() && !password.is_empty() => {
            AccountReq::Password { server: url.to_string(), email, password: Secret::new(password) }
        }
        (None, None) if s.in_background() => AccountReq::Browser { server: url.to_string() },
        (None, None) => {
            // The browser flow waits for a person: the window starts it, never a script.
            s.request_ui("dialog.account", json!({"url": url}));
            let mut r = info_json(s);
            r["requested"] = json!("ui");
            return Ok(r);
        }
        _ => return Err(bad(CMD, "`email` and `password` go together (without them the browser opens to confirm)")),
    };
    let (reply, _) = s.net(NetRequest::Account(req))?;
    settle(s, reply)?;
    Ok(info_json(s))
}

fn disconnect(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.disconnect";
    let flag = |key: &str| match p.get(key) {
        None => Ok(false),
        Some(v) => v.as_bool().ok_or_else(|| bad(CMD, format!("`{key}` must be true or false"))),
    };
    let (remove, confirm, discard) = (flag("removeLocalCopies")?, flag("confirm")?, flag("discardUnsent")?);
    let unsent = s.unified_unsent();
    if remove {
        if !confirm {
            return Err(bad(CMD, "removing the copies of your files from this computer can't be undone: pass `confirm: true` to do it"));
        }
        if !unsent.is_empty() && !discard {
            return Err(EngineError::Disabled(
                CMD.into(),
                format!(
                    "{} hold changes that haven't reached your account ({}): sign out without removing the copies to keep them, or pass `discardUnsent: true` to lose them",
                    unsent.len(),
                    unsent.join(", ")
                ),
            ));
        }
    }
    // What is open is written down first: signing out ends the sessions, not the work.
    s.replica_flush();
    if remove {
        s.unified_forget_all();
    }
    if s.live.available() {
        let (reply, _) = s.net(NetRequest::Account(AccountReq::Disconnect))?;
        settle(s, reply)?;
    } else {
        s.live.server_account = AccountView::default();
    }
    s.sync_signed_in();
    let mut out = info_json(s);
    out["unsent"] = json!(if remove { 0 } else { unsent.len() });
    out["copiesKept"] = json!(!remove);
    Ok(out)
}

fn status(s: &mut Session, p: &Value) -> Result<Value> {
    // The browser build is signed in by the page's own session: that account, nothing to ask.
    if let Some(page) = crate::live::page_status(s) {
        return Ok(page);
    }
    let refresh = match p.get("refresh") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("account.status", "`refresh` must be true or false"))?,
    };
    if refresh {
        let (reply, _) = s.net(NetRequest::Account(AccountReq::Status { refresh }))?;
        settle(s, reply)?;
    } else {
        resync(s);
        s.sync_signed_in();
    }
    Ok(info_json(s))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "account.connect",
            "Connect server account",
            "{url (the server: host, host:port or http(s)://…), email?, password? (both: sign in with them; neither: the app opens the browser to confirm, which only the Connect button in Preferences starts, so any other caller gets requested: \"ui\": the app shows Preferences at the account when a person asked, the control channel and MCP open nothing)} → {connected, server, name, email, files, plainHttp (the password and files travel unencrypted), connecting, problem, requested?}: connects the app to a figcraft-server account (docs/server-accounts.md). Only a refresh token is kept on this computer (the settings folder, readable by you alone); the password is never kept and no result, log or summary carries a token or a password",
            false,
            connect
        ),
        spec!(
            "account.disconnect",
            "Disconnect server account",
            "{removeLocalCopies? (also remove the copies of the account's files kept on this computer), confirm? (required with removeLocalCopies: it can't be undone), discardUnsent? (removeLocalCopies is refused while files hold changes the server doesn't have, unless this is true)} → {connected: false, …, unsent (files that still hold changes the server doesn't have: they stay on this computer and are sent when you sign in to the same account again), copiesKept}: signs out (the server forgets this session), forgets the tokens kept on this computer and gives up a browser sign-in that is still waiting. The account's files stay on this computer as copies unless removeLocalCopies says otherwise; open files stay open as unsaved copies",
            false,
            disconnect
        ),
        spec!(
            "account.status",
            "Server account status",
            "{refresh? (true: ask the server too, which also renews an expired sign-in; default false: what this computer knows, no network)} → {connected, signedIn (the same), server, name, email, files (null until the server was asked), plainHttp, connecting, problem}: no token or password. The browser build served by a figcraft-server with accounts is signed in by its page instead: there the answer is {signedIn: true, connected: true, server (its WebSocket address), host, name, email, files (how many were listed, or null: not asked yet), problem (why the server couldn't be asked last time, or null)}, and `signedIn: false` when it isn't signed in to any",
            false,
            status
        ),
    ]
}
