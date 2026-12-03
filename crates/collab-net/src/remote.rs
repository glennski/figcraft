//! A file of a server account, open live in a session without a window: what the command line
//! (`reissbrett-cli files render|export|run`) works on. It joins the file the way an app does, so
//! every edit is saved on the server as it is made and anyone with the file open sees it at once.

use std::sync::Arc;
use std::time::{Duration, Instant};

use reissbrett_doc::Document;
use reissbrett_engine::Session;
use serde_json::{Value, json};

use crate::NetLink;
use crate::account::Accounts;

/// How long opening a file waits for the live session to be up.
const JOIN: Duration = Duration::from_secs(30);
/// How long [`Remote::settle`] keeps the connection going so the last edits are on their way.
const SETTLE: Duration = Duration::from_millis(1500);

/// A file of the account, open in a session of its own.
pub struct Remote {
    /// The session the file is open in (its front document is the file).
    pub session: Session,
    /// The file's id on the server.
    pub id: String,
    /// The file's name on the server.
    pub name: String,
}

/// The id and name of the account's file `wanted` names: an id, else an exact name only one file has.
pub fn resolve(accounts: &Accounts, wanted: &str) -> Result<(String, String), String> {
    let files = accounts.files()?;
    if let Some(f) = files.iter().find(|f| f.id == wanted) {
        return Ok((f.id.clone(), f.name.clone()));
    }
    let named: Vec<_> = files.iter().filter(|f| f.name == wanted).collect();
    match named.as_slice() {
        [f] => Ok((f.id.clone(), f.name.clone())),
        [] => Err(format!("no file `{wanted}` in this account (the list of files has them)")),
        _ => Err(format!("more than one file is named `{wanted}`: give its id")),
    }
}

impl Remote {
    /// Opens the account's file `wanted` (id or exact name) and waits until it is live.
    pub fn open(accounts: Accounts, wanted: &str) -> Result<Remote, String> {
        let (id, name) = resolve(&accounts, wanted)?;
        let mut session = Session::empty();
        session.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_accounts(accounts)));
        let failed = |e: reissbrett_engine::EngineError| format!("can't open `{name}`: {e}");
        session.execute("account.status", &json!({"refresh": false})).map_err(failed)?;
        let opened = session.execute("account.files.open", &json!({"id": id})).map_err(failed)?;
        let live = opened.get("session").and_then(Value::as_u64).ok_or_else(|| format!("can't open `{name}`: the join didn't start"))?;
        let mut remote = Remote { session, id, name };
        let started = Instant::now();
        loop {
            remote.pump();
            let peers = remote.session.execute("collab.peers", &json!({})).map_err(|e| format!("can't open `{}`: {e}", remote.name))?;
            let mine = peers
                .get("sessions")
                .and_then(Value::as_array)
                .and_then(|s| s.iter().find(|x| x.get("session").and_then(Value::as_u64) == Some(live)));
            match mine.and_then(|s| s.get("status").and_then(Value::as_str)) {
                Some("live") => return Ok(remote),
                Some("failed") => {
                    let why = mine.and_then(|s| s.get("reason")).and_then(Value::as_str).unwrap_or("the server refused");
                    return Err(format!("can't open `{}`: {why}", remote.name));
                }
                _ if started.elapsed() > JOIN => return Err(format!("can't open `{}` in time: try again", remote.name)),
                _ => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }

    /// One round of what arrived from the server and what is to be sent to it.
    pub fn pump(&mut self) {
        self.session.live_poll();
        self.session.live_sync();
        self.session.ui_requests.clear();
    }

    /// The file as it is now.
    pub fn doc(&self) -> Result<Arc<Document>, String> {
        Ok(self.session.ds().map_err(|e| e.to_string())?.doc.clone())
    }

    /// Keeps the connection going a moment so the last edits reach the server before the program
    /// ends.
    pub fn settle(&mut self) {
        let until = Instant::now() + SETTLE;
        while Instant::now() < until {
            self.pump();
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}
