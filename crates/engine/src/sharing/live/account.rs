//! The files of the account the page is signed in to (`docs/server-accounts.md`, "Desktop and web
//! clients"): the browser build served by a `reissbrett-server` with accounts lists them, makes new
//! ones, renames and removes them, and opens one as a live session that saves into the account as
//! you edit.
//!
//! The page tells the session which account it is signed in to ([`Session::sign_in_account`]); the
//! server's JSON API is asked through the link ([`NetRequest::AccountFiles`]), like any request to a
//! server, so `account.files.*` run in the background for the UI and are waited for elsewhere. A
//! file opens as a join of `figcraft://join?server=…&file=…&account=1`: the link signs itself in
//! with a ticket the page asks the server for at each connection. Such a session is saved on the
//! server with every confirmed edit, so its tab has nothing unsaved to ask about once the server
//! has everything, and no invite link to hand out.

use std::sync::Arc;

use super::join::start_join;
use super::types::{AccountFile, FilesReply, FilesReq, NetReply, NetRequest, SessionId, Status};
use super::{CommandSpec, EngineError, Result, Session, Value, bad, busy, json, req_string, spec, string};
use crate::online::server_host;

/// The account the page is signed in to, and what is known of its files (this run only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    /// The server's WebSocket address (`wss://host/`): the address the page came from.
    pub server: String,
    pub name: String,
    pub email: String,
    /// The files as the server last listed them, the last changed first; `None`: not asked yet.
    pub files: Option<Vec<AccountFile>>,
    /// Why the server couldn't be asked (or refused) last time.
    pub problem: Option<String>,
    /// The desktop app is connected to this account (`account.connect`): its files are the app's
    /// only list, each with a copy on this computer ([`Session::unified`]). Otherwise the page is
    /// signed in to it.
    pub desktop: bool,
    /// The server's address as the desktop's sign-in has it (`https://host[:port]`).
    pub origin: String,
    /// The account's id on the server (empty: not known yet).
    pub id: String,
    /// When the list was last asked of the server (seconds since 1970).
    pub listed: Option<u64>,
    /// The server couldn't be reached at the last request: `files` is the list kept from earlier.
    pub offline: bool,
}

/// A file id as servers make them (and nothing a link could be bent with).
pub(super) fn valid_id(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A name as shown: no control characters, at most 256 characters.
fn clean_name(s: &str) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(256).collect()
}

impl Session {
    /// The page is signed in to `name` (`email`) on the server at `server` (its WebSocket address,
    /// `ws://host/` or `wss://host/`).
    pub fn sign_in_account(&mut self, server: &str, name: &str, email: &str) {
        let (name, email) = (clean_name(name), clean_name(email));
        self.live.account = Some(Signed {
            server: server.trim().to_string(),
            name,
            email,
            files: None,
            problem: None,
            desktop: false,
            origin: String::new(),
            id: String::new(),
            listed: None,
            offline: false,
        });
    }

    /// The page is no longer signed in (its sessions on the account's files end).
    pub fn sign_out_account(&mut self) {
        let open: Vec<SessionId> = self.live.iter().filter(|l| l.account.is_some()).map(|l| l.id).collect();
        for id in open {
            self.live.end(id);
        }
        self.live.account = None;
    }

    /// The account the page is signed in to.
    pub fn account(&self) -> Option<&Signed> {
        self.live.account.as_ref()
    }

    /// Document `uid` is a file of the account, saved on the server as it is edited.
    pub fn account_doc(&self, uid: u64) -> bool {
        self.live.doc(uid).is_some_and(|l| l.account.is_some())
    }

    /// The live session open on the account's file `id`, if there is one.
    fn account_session(&self, id: &str) -> Option<&super::Live> {
        self.live.iter().find(|l| l.status.active() && l.account.as_deref() == Some(id))
    }

    /// Which account the server's files are asked about, or why none is.
    fn signed(&self, cmd: &str) -> Result<Signed> {
        self.live
            .account
            .clone()
            .ok_or_else(|| bad(cmd, "this page isn't signed in to a server account (open Reißbrett from a reissbrett-server that has accounts)"))
    }

    /// Ask the server `req` about the account's files for command `cmd`.
    pub(super) fn account_ask(&mut self, req: FilesReq) -> Result<FilesReply> {
        match self.net(NetRequest::AccountFiles(req))?.0 {
            NetReply::AccountFiles(Ok(reply)) => {
                if let Some(a) = self.live.account.as_mut() {
                    a.problem = None;
                    a.offline = false;
                }
                Ok(reply)
            }
            NetReply::AccountFiles(Err(why)) => {
                if let Some(a) = self.live.account.as_mut() {
                    a.problem = Some(why.clone());
                    // What the server turned down isn't it being out of reach.
                    a.offline = a.desktop && super::is_offline(&why);
                }
                Err(EngineError::Other(why))
            }
            _ => Err(EngineError::Other("the server answered something else".into())),
        }
    }

    /// The list as `account.files.list` gives it.
    fn account_json(&self) -> Value {
        let Some(a) = &self.live.account else { return Value::Null };
        // Not asked yet (nothing to show, not even a list kept from earlier): null, not empty.
        let files = a.files.as_ref().map(|_| self.unified_rows().into_iter().map(|r| json!(r)).collect::<Vec<_>>());
        json!({
            "server": a.server,
            "host": server_host(&a.server),
            "name": a.name,
            "email": a.email,
            "files": files,
            "problem": a.problem,
            "desktop": a.desktop,
            "online": !a.offline,
            "listedAt": a.listed,
        })
    }

    /// After a server's answer: the file `file` (as it is now) leads the list.
    pub(super) fn account_listed(&mut self, file: AccountFile) {
        if let Some(a) = self.live.account.as_mut() {
            let files = a.files.get_or_insert_with(Vec::new);
            files.retain(|f| f.id != file.id);
            files.insert(0, file);
        }
        self.unified_list_changed();
    }

    /// Session `id` is a file of the account and the server has everything it sent: it has
    /// nothing unsaved (the tab says so only while edits are on their way).
    pub(super) fn live_account_saved(&mut self, id: SessionId) {
        let Some(live) = self.live.sessions.get(&id).filter(|l| l.account.is_some() && l.status == Status::Live) else { return };
        let (Some(uid), Some(client), Some(synced)) = (live.doc_uid, live.client.as_ref(), live.synced.as_ref()) else { return };
        if client.pending() > 0 {
            return;
        }
        let synced = Arc::clone(synced);
        if let Some(ds) = self.docs.iter_mut().find(|d| d.uid == uid && !busy(d) && Arc::ptr_eq(&d.doc, &synced) && d.is_dirty()) {
            ds.mark_saved();
        }
    }
}

/// `account.status` when the page is signed in to an account (`None`: it isn't).
pub(crate) fn page_status(s: &Session) -> Option<Value> {
    // The desktop app's sign-in answers as it always did (`account.status` of the app).
    s.account().filter(|a| !a.desktop)?;
    let mut v = s.account_json();
    if let Some(o) = v.as_object_mut() {
        o.insert("signedIn".into(), json!(true));
        o.insert("connected".into(), json!(true));
        // The listing is `account.files.list`'s; here only how many.
        let n = o.get("files").and_then(Value::as_array).map(Vec::len);
        o.insert("files".into(), json!(n));
    }
    Some(v)
}

fn list(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.files.list";
    s.signed(CMD)?;
    let refresh = match p.get("refresh") {
        None => true,
        Some(v) => v.as_bool().ok_or_else(|| bad(CMD, "`refresh` must be true or false"))?,
    };
    if !refresh {
        return Ok(s.account_json());
    }
    match s.account_ask(FilesReq::List) {
        Ok(FilesReply::Files(files)) => {
            let files: Vec<AccountFile> =
                files.into_iter().filter(|f| valid_id(&f.id)).map(|f| AccountFile { name: clean_name(&f.name), ..f }).collect();
            if s.unified() {
                // The sign-in may have just learned the account's id (the copies are its own).
                crate::account::refresh_info(s);
                s.sync_signed_in();
                s.unified_listed(&files);
            }
            if let Some(a) = s.live.account.as_mut() {
                a.files = Some(files);
            }
        }
        // The server can't be reached: the list kept from earlier is what there is, and says so.
        Err(_) if s.account().is_some_and(|a| a.desktop && a.offline) => {}
        Err(e) => {
            // The server ended the sign-in (revoked, expired): the app isn't connected any more.
            if s.unified() && (e.to_string().contains("connect again") || e.to_string().contains("not connected")) {
                crate::account::refresh_info(s);
                s.sync_signed_in();
            }
            return Err(e);
        }
        Ok(_) => {}
    }
    Ok(s.account_json())
}

/// Start (or find) the session on the account's file `id`: the session, its status and its
/// document when it is open already.
fn join(s: &mut Session, cmd: &str, id: &str) -> Result<Value> {
    let signed = s.signed(cmd)?;
    if !valid_id(id) {
        return Err(bad(cmd, "`id` must be the id of one of your files (`account.files.list`)"));
    }
    let name = signed.files.iter().flatten().find(|f| f.id == id).map(|f| f.name.clone());
    // Open already: its tab comes to the front.
    if let Some((session, status, uid)) = s.account_session(id).map(|l| (l.id, l.status.id(), l.doc_uid)) {
        let document = uid.and_then(|u| s.docs.iter().position(|d| d.uid == u));
        if let Some(d) = document {
            s.active = d;
        }
        return Ok(json!({"session": session, "status": status, "document": document, "alreadyOpen": true, "id": id, "name": name}));
    }
    // A file made without the server is open from its copy; any other opens from its copy when
    // there is one (and works from it until the server answers), else from the server.
    if signed.desktop && s.live.unified.is_draft(id) {
        return s.unified_open_draft(id);
    }
    let link = format!("figcraft://join?server={}&file={id}&account=1", signed.server);
    if signed.desktop
        && let Some(opened) = s.unified_open(cmd, id, &link)?
    {
        return Ok(opened);
    }
    let session = start_join(s, cmd, &link, None, None, None)?;
    if let Some(l) = s.live.sessions.get_mut(&session) {
        l.account = Some(id.to_string());
    }
    Ok(json!({"session": session, "status": "connecting", "document": null, "alreadyOpen": false, "id": id, "name": name}))
}

fn open(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.files.open";
    let id = req_string(CMD, p, "id")?;
    join(s, CMD, id.trim())
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.files.create";
    s.signed(CMD)?;
    let to_open = match p.get("open") {
        None => true,
        Some(v) => v.as_bool().ok_or_else(|| bad(CMD, "`open` must be true or false"))?,
    };
    let name = string(p, "name").map(|n| clean_name(&n)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Untitled".to_string());
    let file = match s.account_ask(FilesReq::Create { name: name.clone() }) {
        Ok(FilesReply::File(file)) => file,
        Ok(_) => return Err(EngineError::Other("the server answered something else".into())),
        // The server can't be reached: the file is made here and goes up when it can.
        Err(EngineError::Other(why)) if s.unified() && super::is_offline(&why) => {
            let made = s.unified_draft(&name)?;
            return Ok(json!({"id": made["id"], "draft": true, "document": made["document"], "opened": null}));
        }
        Err(e) => return Err(e),
    };
    let file = AccountFile { name: clean_name(&file.name), ..file };
    if !valid_id(&file.id) {
        return Err(EngineError::Other("the server answered something that isn't a file".into()));
    }
    let id = file.id.clone();
    s.account_listed(file);
    let opened = if to_open { Some(join(s, CMD, &id)?) } else { None };
    Ok(json!({"id": id, "opened": opened}))
}

fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.files.rename";
    s.signed(CMD)?;
    let id = req_string(CMD, p, "id")?.trim().to_string();
    let name = clean_name(&req_string(CMD, p, "name")?);
    if !valid_id(&id) || name.is_empty() {
        return Err(bad(CMD, "give the file's `id` and its new `name`"));
    }
    // A file that isn't on the server yet is renamed here.
    if s.unified() && s.live.unified.is_draft(&id) {
        s.unified_rename_draft(&id, &name);
        return Ok(json!({"id": id, "name": name, "draft": true}));
    }
    let FilesReply::File(file) = s.account_ask(FilesReq::Rename { id: id.clone(), name })? else {
        return Err(EngineError::Other("the server answered something else".into()));
    };
    if let Some(a) = s.live.account.as_mut()
        && let Some(f) = a.files.iter_mut().flatten().find(|f| f.id == id)
    {
        f.name = clean_name(&file.name);
        f.updated = file.updated;
    }
    s.unified_list_changed();
    Ok(json!({"id": id, "name": clean_name(&file.name)}))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.files.delete";
    s.signed(CMD)?;
    let id = req_string(CMD, p, "id")?.trim().to_string();
    if !valid_id(&id) {
        return Err(bad(CMD, "`id` must be the id of one of your files (`account.files.list`)"));
    }
    // A file that isn't on the server yet is only here.
    if s.unified() && s.live.unified.is_draft(&id) {
        s.unified_forget(&id);
        return Ok(json!({"id": id, "removed": true, "draft": true}));
    }
    s.account_ask(FilesReq::Remove { id: id.clone() })?;
    // Its copy on this computer goes with it.
    if s.unified() {
        s.unified_forget(&id);
    }
    // The sessions open on it end here (their copies stay open), before the server's goodbye
    // reads as a failure.
    let open: Vec<SessionId> = s.live.iter().filter(|l| l.account.as_deref() == Some(id.as_str())).map(|l| l.id).collect();
    for session in open {
        s.live.end(session);
    }
    if let Some(a) = s.live.account.as_mut()
        && let Some(files) = a.files.as_mut()
    {
        files.retain(|f| f.id != id);
    }
    s.unified_list_changed();
    Ok(json!({"id": id, "removed": true}))
}

/// The account commands (`account.*`).
pub fn specs() -> Vec<CommandSpec> {
    let mut list = files_specs();
    list.extend(super::unified::specs());
    list
}

fn files_specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "account.files.list",
            "Your account's files",
            "{refresh? (default true; false: no network, the list as it was last asked, files null before that)} → {server, host, name, email, files: [{id, name, bytes, updated (seconds since 1970), session, document (the live session and open document it is in now, or null)}], problem}: asks the server for the files of the signed-in account, the last changed first. Runs without waiting in the app; the browser can't wait for the server, so there only the app's own home screen asks (`refresh: false` reads what it learned)",
            false,
            list
        ),
        spec!(
            "account.files.create",
            "New file in your account",
            "{name? (default Untitled), open? (default true)} → {id, opened}: makes an empty file in the account and, unless `open` is false, opens it as `account.files.open` does (`opened` is that result)",
            false,
            create
        ),
        spec!(
            "account.files.open",
            "Open file from your account",
            "{id (from `account.files.list`)} → {session, status: \"connecting\", document, alreadyOpen, id, name}: joins the file in a tab of its own; every edit is saved on the server as you make it (nothing to save, no download), others signed in as the same account see it live. A file that is open already comes to the front (alreadyOpen: true)",
            false,
            open
        ),
        spec!(
            "account.files.rename",
            "Rename file in your account",
            "{id, name} → {id, name}: renames the file in the account's list (the document inside keeps its own name)",
            false,
            rename
        ),
        spec!(
            "account.files.delete",
            "Delete file from your account",
            "{id} → {id, removed: true}: deletes the file from the server for good; sessions open on it end here (their copies stay open)",
            false,
            delete
        ),
    ]
}
