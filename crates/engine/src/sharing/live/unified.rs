//! One list of files (`docs/unified-files.md`): once the desktop app is connected to a server
//! account, the account's files are the app's files. Each one also exists here, as a local copy
//! (a replica, [`crate::replica`]) that is kept as the file is edited, so it opens without the
//! server and what is done to it meanwhile is sent when the server is back.
//!
//! Nothing here is a second sync: the copy is the state the live session already keeps. A file
//! that is open is its session's (the server confirms every edit, and the tab has nothing to save);
//! the copy on disk is that session's confirmed document, the document as it is here when it
//! differs, and the client the app is in the file's session. Opening a file from its copy opens the
//! tab at once and joins the session as that client: when the server answers, what was done here
//! meanwhile goes on top of what the server has, the way two people's edits merge
//! (`live_merge_offline_work`). Files made without the server are drafts: they are uploaded as new
//! files as soon as the server can be reached.

use std::collections::BTreeMap;
use std::sync::Arc;

use reissbrett_collab::{Replica, message};
use reissbrett_doc::Document;
use serde::Serialize;
use serde_json::{Value, json};

use super::types::{AccountFile, FilesReply, FilesReq, SessionId, Status};
use super::{CommandSpec, EngineError, Live, Result, Resume, Session, Signed, Stranded, bad, spec, string};
use crate::DocState;
use crate::replica::{self, Data, Meta, Part, ReplicaStore, Scope, Who};

/// Copies are written at most this often (seconds) while a file changes.
const WRITE_GAP: f64 = 3.0;
/// A copy of a file that hasn't been opened for this long (seconds) is removed, unless it holds
/// changes the server doesn't have: 90 days.
const KEEP_FOR: u64 = 90 * 24 * 3600;
/// At most this many copies are kept per account; the ones opened longest ago go first.
const MAX_COPIES: usize = 200;
/// At most this much disk (bytes) is used by one account's copies; the ones opened longest ago go
/// first.
const MAX_BYTES: u64 = 4 << 30;

/// What to say about a server that can't be reached (a request that failed on the way there, not
/// one the server turned down): these words are the ones the network link uses.
pub fn is_offline(why: &str) -> bool {
    why.contains("couldn't reach") || why.contains("didn't answer in time") || why.contains("no answer from")
}

/// How a file of the account stands with the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncState {
    /// The server has everything.
    Synced,
    /// Changes are on their way, or the file is being opened.
    Syncing,
    /// The server can't be reached: the file works from its copy here, and what is done to it is
    /// kept and sent when the server is back.
    Offline,
    /// This computer has changes the server doesn't, and the file isn't open: they are sent when it
    /// is opened with the server there.
    Waiting,
    /// A file made here, without the server: it is uploaded when the server can be reached.
    NotUploaded,
}

impl SyncState {
    pub fn id(self) -> &'static str {
        match self {
            SyncState::Synced => "synced",
            SyncState::Syncing => "syncing",
            SyncState::Offline => "offline",
            SyncState::Waiting => "waiting",
            SyncState::NotUploaded => "notUploaded",
        }
    }
}

/// A file made here that the server doesn't have yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub id: String,
    pub name: String,
    /// The tab it is open in, if it is.
    pub uid: Option<u64>,
}

/// What was last written of a session's file.
struct Written {
    stamp: (u64, u64, usize, bool),
    at: f64,
}

/// The app's local copies of the account's files and what is known about them.
#[derive(Default)]
pub struct Unified {
    store: Option<Arc<dyn ReplicaStore>>,
    scope: Option<Scope>,
    /// What each copy is, by file id (the drafts too).
    metas: BTreeMap<String, Meta>,
    written: BTreeMap<SessionId, Written>,
    drafts: Vec<Draft>,
    /// The copies were removed on purpose: the sign-out that follows writes nothing.
    discard: bool,
    /// The file `account.files.import` opened to put in the account, while it waits for the server.
    importing: Option<(String, u64)>,
    jobs: Vec<std::thread::JoinHandle<()>>,
    made: u64,
}

impl Unified {
    /// `id` names a file made here that the server doesn't have.
    pub(super) fn is_draft(&self, id: &str) -> bool {
        self.drafts.iter().any(|d| d.id == id)
    }

    /// Tab `uid` is a file made without the server.
    pub(super) fn is_draft_tab(&self, uid: u64) -> bool {
        self.drafts.iter().any(|d| d.uid == Some(uid))
    }
}

/// One row of the one list of files.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    /// When it last changed on the server (seconds since 1970; 0: never listed).
    pub updated: u64,
    pub state: SyncState,
    /// There is a copy of it on this computer.
    pub local: bool,
    pub draft: bool,
    /// When the server last confirmed everything this computer has of it (0: never or not now).
    pub synced: u64,
    pub session: Option<SessionId>,
    pub document: Option<usize>,
}

fn now() -> u64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The WebSocket address of the server whose origin is `origin` (`https://host` is `wss://host/`).
pub(crate) fn ws_address(origin: &str) -> String {
    let (scheme, rest) = origin.split_once("://").unwrap_or(("https", origin));
    format!("{}://{}/", if scheme == "http" { "ws" } else { "wss" }, rest.trim_end_matches('/'))
}

impl Session {
    /// Keep local copies of the account's files with `store`.
    pub fn install_replicas(&mut self, store: Arc<dyn ReplicaStore>) {
        self.live.unified.store = Some(store);
        self.unified_attach();
    }

    /// The app is connected to a server account: its files are the app's files.
    pub fn unified(&self) -> bool {
        self.live.account.as_ref().is_some_and(|a| a.desktop)
    }

    /// Tab `uid` is kept as a copy on this computer (a file of the connected account, or one made
    /// without the server) and the app has somewhere to keep it: its work is safe there, so it is not
    /// also a recovery copy.
    pub fn kept_as_copy(&self, uid: u64) -> bool {
        self.live.unified.scope.is_some() && (self.account_doc(uid) || self.draft_doc(uid))
    }

    /// Tab `uid` is a file made without the server, kept on this computer until it can be uploaded.
    pub fn draft_doc(&self, uid: u64) -> bool {
        self.live.unified.is_draft_tab(uid)
    }

    /// The store and whose files it keeps, once both are known.
    fn unified_store(&self) -> Option<(Arc<dyn ReplicaStore>, Scope)> {
        let u = &self.live.unified;
        Some((u.store.clone()?, u.scope.clone()?))
    }

    /// The sign-in changed (`account.connect`, `.disconnect`, `.status`): follow it.
    pub(crate) fn sync_signed_in(&mut self) {
        let info = self.live.server_account.info.clone();
        let desktop = self.live.account.as_ref().is_some_and(|a| a.desktop);
        match info {
            Some(i) => {
                let server = ws_address(&i.server);
                let same = |a: &&mut Signed| a.desktop && a.server == server && (a.id.is_empty() || i.id.is_empty() || a.id == i.id);
                if let Some(a) = self.live.account.as_mut().filter(same) {
                    a.name = i.name;
                    a.email = i.email;
                    // The account's id came after the sign-in: the copies are found now.
                    if a.id.is_empty() && !i.id.is_empty() {
                        a.id = i.id;
                        self.unified_attach();
                    }
                    return;
                }
                self.live.account = Some(Signed {
                    server,
                    name: i.name,
                    email: i.email,
                    files: None,
                    problem: None,
                    desktop: true,
                    origin: i.server,
                    id: i.id,
                    listed: None,
                    offline: false,
                });
                self.unified_attach();
            }
            None if desktop => {
                // Signed out and the copies removed: what is open is not written down again.
                if !std::mem::take(&mut self.live.unified.discard) {
                    self.replica_flush();
                }
                self.sign_out_account();
                self.unified_attach();
            }
            None => {}
        }
    }

    /// The account became known (or changed): which copies there are, the list as it was last
    /// asked, and what is too old to keep.
    fn unified_attach(&mut self) {
        let u = &mut self.live.unified;
        u.scope = None;
        u.metas.clear();
        u.drafts.retain(|d| d.uid.is_some());
        u.written.clear();
        let (Some(store), Some(a)) = (u.store.clone(), self.live.account.as_ref().filter(|a| a.desktop && !a.id.is_empty())) else { return };
        let scope = Scope { server: a.origin.clone(), account: a.id.clone() };
        for id in store.files(&scope) {
            if let Some(m) = store.get(&scope, &id, Part::Meta).and_then(|b| Meta::parse(&b)) {
                if m.draft && !self.live.unified.is_draft(&id) {
                    self.live.unified.drafts.push(Draft { id: id.clone(), name: m.name.clone(), uid: None });
                }
                self.live.unified.metas.insert(id, m);
            }
        }
        self.live.unified.scope = Some(scope.clone());
        // The list as it was last asked: shown at once, greyed until the server answers.
        let cached = store.get(&scope, "", Part::List).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let (Some(v), Some(a)) = (cached, self.live.account.as_mut().filter(|a| a.files.is_none())) {
            let file = |f: &Value| {
                Some(AccountFile {
                    id: f["id"].as_str()?.to_string(),
                    name: f["name"].as_str()?.to_string(),
                    bytes: f["bytes"].as_u64()?,
                    updated: f["updated"].as_u64()?,
                })
            };
            a.files = v["files"].as_array().map(|l| l.iter().filter_map(file).filter(|f| super::account::valid_id(&f.id)).collect());
            a.listed = v["listed"].as_u64();
            a.offline = true;
        }
        self.unified_evict();
    }

    /// Keep `files` as the list for when the server can't be asked.
    fn unified_keep_list(&self, files: &[AccountFile]) {
        let Some((store, scope)) = self.unified_store() else { return };
        let at = self.live.account.as_ref().and_then(|a| a.listed).unwrap_or_else(now);
        let list = json!({"listed": at, "files": files.iter().map(|f| json!({"id": f.id, "name": f.name, "bytes": f.bytes, "updated": f.updated})).collect::<Vec<_>>()});
        if let Err(e) = store.put(&scope, "", Part::List, list.to_string().as_bytes()) {
            log::warn!("local copies: couldn't keep the list of files: {e}");
        }
    }

    /// The list changed by what the server just did (a file made, renamed, deleted): kept as it is.
    pub(super) fn unified_list_changed(&self) {
        if let Some(files) = self.live.account.as_ref().filter(|a| a.desktop && a.listed.is_some()).and_then(|a| a.files.as_deref()) {
            self.unified_keep_list(files);
        }
    }

    /// The list just came from the server: keep it for when it can't be asked, and let go of the
    /// copies of files the account no longer has (unless they hold changes).
    pub(crate) fn unified_listed(&mut self, files: &[AccountFile]) {
        if let Some(a) = self.live.account.as_mut() {
            a.listed = Some(now());
            a.offline = false;
        }
        let Some((store, scope)) = self.unified_store() else { return };
        self.unified_keep_list(files);
        let open: Vec<String> = self.live.iter().filter(|l| l.status.active()).filter_map(|l| l.account.clone()).collect();
        let gone: Vec<String> = self
            .live
            .unified
            .metas
            .iter()
            .filter(|(id, m)| !m.draft && !m.unsent && !open.contains(id) && !files.iter().any(|f| &f.id == *id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            store.remove(&scope, &id);
            self.live.unified.metas.remove(&id);
        }
        // What the list says about the files that have copies.
        for f in files {
            if let Some(m) = self.live.unified.metas.get_mut(&f.id) {
                (m.bytes, m.updated, m.name) = (f.bytes, f.updated, f.name.clone());
            }
        }
    }

    /// Remove the copies that are too old, or too many, or take too much: never one that holds
    /// changes the server doesn't have, never a draft, never one that is open.
    fn unified_evict(&mut self) {
        let Some((store, scope)) = self.unified_store() else { return };
        let open: Vec<String> = self.live.iter().filter(|l| l.status.active()).filter_map(|l| l.account.clone()).collect();
        let at = now();
        let mut keep: Vec<(&String, &Meta)> = self.live.unified.metas.iter().filter(|(id, m)| !m.draft && !m.unsent && !open.contains(id)).collect();
        // Newest first, so what is cut is what was opened longest ago.
        keep.sort_by_key(|(_, m)| std::cmp::Reverse(m.opened));
        let (mut count, mut bytes) = (self.live.unified.metas.len() - keep.len(), 0u64);
        let mut cut = Vec::new();
        for (id, m) in keep {
            let size = store.size(&scope, id);
            if at.saturating_sub(m.opened) > KEEP_FOR || count >= MAX_COPIES || bytes.saturating_add(size) > MAX_BYTES {
                cut.push(id.clone());
            } else {
                count += 1;
                bytes += size;
            }
        }
        for id in cut {
            store.remove(&scope, &id);
            self.live.unified.metas.remove(&id);
        }
    }

    /// The files that hold changes the server doesn't have: their names. Counted from what is
    /// open (changes still on their way) and from the copies on disk.
    pub fn unified_unsent(&self) -> Vec<String> {
        let mut out: Vec<(String, String)> = Vec::new();
        // A file that is open says for itself (its copy on disk may be a moment behind).
        let mut open: Vec<String> = Vec::new();
        for l in self.live.iter().filter(|l| l.account.is_some()) {
            let Some(snap) = self.replica_snapshot(l) else { continue };
            open.push(snap.id.clone());
            if snap.dirty {
                out.push((snap.id, snap.name));
            }
        }
        for (id, m) in &self.live.unified.metas {
            if (m.unsent || m.draft) && !open.contains(id) && !out.iter().any(|(i, _)| i == id) {
                out.push((id.clone(), m.name.clone()));
            }
        }
        for d in &self.live.unified.drafts {
            if !out.iter().any(|(i, _)| *i == d.id) {
                out.push((d.id.clone(), d.name.clone()));
            }
        }
        out.into_iter().map(|(_, n)| n).collect()
    }

    /// How the file `id` stands, given its session (if open) and its copy.
    fn row_state(&self, session: Option<&Live>, meta: Option<&Meta>, offline: bool) -> SyncState {
        match session {
            Some(l) => match &l.status {
                Status::Live => match self.replica_snapshot(l) {
                    Some(s) if s.dirty => SyncState::Syncing,
                    _ => SyncState::Synced,
                },
                Status::Connecting => SyncState::Syncing,
                _ => SyncState::Offline,
            },
            None if meta.is_some_and(|m| m.unsent) => SyncState::Waiting,
            None if offline => SyncState::Offline,
            None => SyncState::Synced,
        }
    }

    /// The one list of files: the account's (as last listed, cached when the server can't be
    /// asked) and the drafts, each with how it stands.
    pub fn unified_rows(&self) -> Vec<Row> {
        let Some(a) = self.live.account.as_ref() else { return Vec::new() };
        let doc_of = |l: &Live| l.doc_uid.and_then(|u| self.docs.iter().position(|d| d.uid == u));
        let mut rows: Vec<Row> = a
            .files
            .iter()
            .flatten()
            .map(|f| {
                let session = self.live.iter().find(|l| l.status.active() && l.account.as_deref() == Some(f.id.as_str()));
                let meta = self.live.unified.metas.get(&f.id);
                Row {
                    id: f.id.clone(),
                    name: f.name.clone(),
                    bytes: f.bytes,
                    updated: f.updated,
                    state: self.row_state(session, meta, a.offline),
                    local: meta.is_some(),
                    draft: false,
                    synced: meta.map_or(0, |m| m.synced),
                    session: session.map(|l| l.id),
                    document: session.and_then(doc_of),
                }
            })
            .collect();
        for d in &self.live.unified.drafts {
            let doc = d.uid.and_then(|u| self.docs.iter().position(|x| x.uid == u));
            rows.insert(
                0,
                Row {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    bytes: 0,
                    updated: 0,
                    state: SyncState::NotUploaded,
                    local: true,
                    draft: true,
                    synced: 0,
                    session: None,
                    document: doc,
                },
            );
        }
        rows
    }

    // ---- writing the copies -------------------------------------------------------------------

    /// What a copy of session `l`'s file holds now (`None`: nothing to keep yet).
    fn replica_snapshot(&self, l: &Live) -> Option<Snapshot> {
        let id = l.account.clone()?;
        let ds = self.docs.iter().find(|d| Some(d.uid) == l.doc_uid)?;
        let local = ds.document_itself().clone();
        let name = self
            .live
            .account
            .as_ref()
            .and_then(|a| a.files.iter().flatten().find(|f| f.id == id))
            .map_or_else(|| ds.doc.name.clone(), |f| f.name.clone());
        let (who, base, dirty, seq, pending) = match (&l.client, &l.stranded) {
            (Some(c), _) => {
                let dirty = c.pending() > 0 || !l.synced.as_ref().is_some_and(|s| Arc::ptr_eq(s, &local));
                (Some(Who::from(c.resume())), c.confirmed().document().clone(), dirty, c.seq(), c.pending())
            }
            (None, Some(s)) => {
                let changed = reissbrett_collab::diff(&s.confirmed, &local).map_or(true, |d| !d.changes.is_empty());
                (Some(Who::from(s.resume)).filter(|w| w.client != 0), s.confirmed.document().clone(), changed, 0, 0)
            }
            _ => return None,
        };
        let stamp = (ds.revision, seq, pending, dirty);
        Some(Snapshot { id, name, who, base, local: dirty.then(|| (*local).clone()), dirty, stamp })
    }

    /// Keep the copies of the open files up to date: each file that changed since its last copy is
    /// written (at most every few seconds, on a thread of its own). Called from the app's frame
    /// loop with its clock (seconds); the time until it should be called again (`None`: nothing
    /// is waiting).
    pub fn replica_tick(&mut self, at: f64) -> Option<f64> {
        self.replica_write(at, false)
    }

    /// Write every copy that isn't current now and wait until everything is on disk: before the
    /// app quits or the account is signed out.
    pub fn replica_flush(&mut self) {
        self.replica_write(f64::MAX / 4.0, true);
        for job in std::mem::take(&mut self.live.unified.jobs) {
            let _ = job.join();
        }
    }

    fn replica_write(&mut self, at: f64, force: bool) -> Option<f64> {
        self.unified_closed_tabs();
        self.live.unified.jobs.retain(|j| !j.is_finished());
        let (store, scope) = self.unified_store()?;
        let mut next: Option<f64> = None;
        let mut want = |gap: f64| next = Some(next.map_or(gap, |n| n.min(gap)));
        let sessions: Vec<SessionId> = self.live.iter().filter(|l| l.account.is_some()).map(|l| l.id).collect();
        let mut jobs: Vec<(String, Meta, Data)> = Vec::new();
        for sid in sessions {
            let Some(l) = self.live.get(sid) else { continue };
            let Some(snap) = self.replica_snapshot(l) else { continue };
            let done = self.live.unified.written.get(&sid);
            if done.is_some_and(|w| w.stamp == snap.stamp) {
                continue;
            }
            if let Some(w) = done.filter(|w| !force && at < w.at + WRITE_GAP) {
                want(w.at + WRITE_GAP - at);
                continue;
            }
            let connected = matches!(l.status, Status::Live);
            let old = self.live.unified.metas.get(&snap.id).cloned().unwrap_or_default();
            let meta = Meta {
                version: replica::VERSION,
                name: snap.name.clone(),
                draft: false,
                opened: if old.opened == 0 { now() } else { old.opened },
                synced: if !snap.dirty && connected {
                    now()
                } else if snap.dirty {
                    0
                } else {
                    old.synced
                },
                bytes: old.bytes,
                updated: old.updated,
                unsent: snap.dirty,
            };
            self.live.unified.written.insert(sid, Written { stamp: snap.stamp, at: if force { 0.0 } else { at } });
            self.live.unified.metas.insert(snap.id.clone(), meta.clone());
            jobs.push((snap.id, meta, Data { who: snap.who, base: Some(snap.base), local: snap.local }));
        }
        // Drafts that are open.
        for d in self.live.unified.drafts.clone() {
            let Some(ds) = d.uid.and_then(|u| self.docs.iter().find(|x| x.uid == u)) else { continue };
            let key = u64::MAX - d.uid.unwrap_or(0);
            let stamp = (ds.revision, 0, 0, true);
            let done = self.live.unified.written.get(&key);
            if done.is_some_and(|w| w.stamp == stamp) {
                continue;
            }
            if let Some(w) = done.filter(|w| !force && at < w.at + WRITE_GAP) {
                want(w.at + WRITE_GAP - at);
                continue;
            }
            self.live.unified.written.insert(key, Written { stamp, at: if force { 0.0 } else { at } });
            let old = self.live.unified.metas.get(&d.id).cloned().unwrap_or_default();
            let meta = Meta { version: replica::VERSION, name: d.name.clone(), draft: true, opened: now(), unsent: true, ..old };
            self.live.unified.metas.insert(d.id.clone(), meta.clone());
            jobs.push((d.id.clone(), meta, Data { who: None, base: None, local: Some((**ds.document_itself()).clone()) }));
        }
        for (id, meta, data) in jobs {
            let (store, scope) = (store.clone(), scope.clone());
            let job = move || {
                let put = |part: Part, bytes: &[u8]| {
                    if let Err(e) = store.put(&scope, &id, part, bytes) {
                        log::warn!("local copies: couldn't keep a copy: {e}");
                    }
                };
                // A copy that holds changes says so before its content is written, and one that
                // doesn't says so after: the note never promises more than the copy has.
                if meta.unsent {
                    put(Part::Meta, &meta.to_bytes());
                }
                match replica::encode(&data) {
                    Ok(bytes) => put(Part::Data, &bytes),
                    Err(e) => log::warn!("local copies: couldn't write a copy: {e}"),
                }
                if !meta.unsent {
                    put(Part::Meta, &meta.to_bytes());
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            match std::thread::Builder::new().name("local-copy".into()).spawn(job) {
                Ok(h) => self.live.unified.jobs.push(h),
                // The next change tries again (the stamp only counts as copied once it is written).
                Err(e) => log::warn!("local copies: couldn't start a thread: {e}"),
            }
            #[cfg(target_arch = "wasm32")]
            job();
        }
        next
    }

    // ---- opening a file from its copy ----------------------------------------------------------

    /// Open the account's file `id` from its copy on this computer, if there is one: its tab opens
    /// at once, and the session joins as the client the app was, keeping on trying while the server
    /// is out of reach. `None`: no usable copy (the file opens from the server as any file does).
    pub(super) fn unified_open(&mut self, cmd: &str, id: &str, link: &str) -> Result<Option<Value>> {
        let Some((store, scope)) = self.unified_store() else { return Ok(None) };
        let Some(data) = store.get(&scope, id, Part::Data).and_then(|b| replica::decode(&b)) else { return Ok(None) };
        let Some(base) = data.base else { return Ok(None) };
        let mut doc = data.local.unwrap_or_else(|| base.clone());
        if let Some(w) = data.who {
            doc.set_client_id(w.client);
        }
        let ds = DocState::new(doc, None);
        let uid = ds.uid;
        let resume: Option<Resume> = data.who.map(Into::into);
        let name = super::display_name(&self.prefs);
        let (sid, ()) = self.live.start(cmd, Some(link), |l, sid| {
            l.join_resuming(sid, link, &name, resume.map(|r| Resume { seq: u64::MAX, ..r })).map_err(|e| bad(cmd, e))
        })?;
        let tab = self.tab();
        self.docs.push(ds);
        self.active = self.docs.len() - 1;
        let stranded = Stranded {
            link: link.to_string(),
            confirmed: Box::new(Replica::new(base)),
            resume: resume.unwrap_or(Resume { session: 0, client_id: 0, seq: 0, secret: 0 }),
        };
        self.live.open(Live {
            id: sid,
            status: Status::Connecting,
            tab: Some(uid),
            doc_uid: Some(uid),
            account: Some(id.to_string()),
            stranded: Some(stranded),
            ..Live::default()
        });
        let _ = tab;
        if let Some(m) = self.live.unified.metas.get_mut(id) {
            m.opened = now();
        }
        Ok(Some(json!({"session": sid, "status": "connecting", "document": self.active, "alreadyOpen": false, "id": id, "fromCopy": true})))
    }

    // ---- files made here -----------------------------------------------------------------------

    /// A new file made without the server: a draft in a tab of its own, kept on this computer and
    /// uploaded when the server can be reached.
    pub(super) fn unified_draft(&mut self, name: &str) -> Result<Value> {
        let (store, scope) = self.unified_store().ok_or_else(|| {
            EngineError::Other("the server can't be reached, and this app has no place on this computer to keep a file until it can".into())
        })?;
        let _ = (&store, &scope);
        let mut doc = Document::new(name);
        doc.repair();
        let ds = DocState::new(doc, None);
        let uid = ds.uid;
        self.docs.push(ds);
        self.active = self.docs.len() - 1;
        let id = self.draft_id();
        self.live.unified.drafts.insert(0, Draft { id: id.clone(), name: name.to_string(), uid: Some(uid) });
        self.replica_flush();
        self.message =
            Some(format!("The server can't be reached: “{name}” is kept on this computer and is uploaded to your account when you are back online"));
        Ok(json!({"id": id, "draft": true, "document": self.active}))
    }

    fn draft_id(&mut self) -> String {
        self.live.unified.made += 1;
        let nanos = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        format!("draft-{:x}{:x}", nanos, self.live.unified.made)
    }

    /// The draft `id`'s tab comes to the front, or it opens from its copy.
    pub(super) fn unified_open_draft(&mut self, id: &str) -> Result<Value> {
        let Some(d) = self.live.unified.drafts.iter().find(|d| d.id == id).cloned() else {
            return Err(bad("account.files.open", "no such file"));
        };
        if let Some(i) = d.uid.and_then(|u| self.docs.iter().position(|x| x.uid == u)) {
            self.active = i;
            return Ok(json!({"session": null, "status": "off", "document": i, "alreadyOpen": true, "id": id, "name": d.name, "draft": true}));
        }
        let (store, scope) = self.unified_store().ok_or_else(|| bad("account.files.open", "the local copy of this file isn't available"))?;
        let data = store
            .get(&scope, id, Part::Data)
            .and_then(|b| replica::decode(&b))
            .and_then(|d| d.local)
            .ok_or_else(|| EngineError::Other("the copy of this file on this computer can't be read".into()))?;
        let ds = DocState::new(data, None);
        let uid = ds.uid;
        self.docs.push(ds);
        self.active = self.docs.len() - 1;
        if let Some(d) = self.live.unified.drafts.iter_mut().find(|d| d.id == id) {
            d.uid = Some(uid);
        }
        Ok(json!({"session": null, "status": "off", "document": self.active, "alreadyOpen": false, "id": id, "name": d.name, "draft": true}))
    }

    /// The tab `uid` becomes a file of the account (File ▸ Import, a draft whose server is back):
    /// uploaded as a new file, then joined, so the tab is the account's file from here on. Without
    /// the server it becomes a draft. The tab's own file on disk, if it has one, is left as it is.
    pub(super) fn unified_promote(&mut self, cmd: &str, uid: u64, name: &str) -> Result<Value> {
        let doc = self.docs.iter().find(|d| d.uid == uid).map(|d| d.document_itself().clone()).ok_or_else(|| bad(cmd, "that file isn't open"))?;
        let upload = Replica::new((*doc).clone())
            .snapshot()
            .and_then(|s| message::encode(&s))
            .map_err(|e| EngineError::Other(format!("the file can't be sent: {e}")))?;
        let asked = self.account_ask(FilesReq::Import { name: name.to_string(), bytes: upload });
        let file = match asked {
            Ok(FilesReply::File(f)) => f,
            Ok(_) => return Err(EngineError::Other("the server answered something else".into())),
            Err(EngineError::Other(why)) if is_offline(&why) => return self.unified_make_draft(uid, name),
            Err(e) => return Err(e),
        };
        let id = file.id.clone();
        self.account_listed(file);
        if let Some(d) = self.live.unified.drafts.iter().position(|d| d.uid == Some(uid)) {
            let d = self.live.unified.drafts.remove(d);
            self.unified_forget(&d.id);
        }
        self.unified_adopt(cmd, uid, &id, (*doc).clone())
    }

    /// Tab `uid` becomes draft: kept on this computer until the server is there.
    fn unified_make_draft(&mut self, uid: u64, name: &str) -> Result<Value> {
        if self.unified_store().is_none() {
            return Err(EngineError::Other(
                "the server can't be reached, and this app has no place on this computer to keep a file until it can".into(),
            ));
        }
        let id = self.draft_id();
        self.live.unified.drafts.insert(0, Draft { id: id.clone(), name: name.to_string(), uid: Some(uid) });
        if let Some(ds) = self.docs.iter_mut().find(|d| d.uid == uid) {
            ds.path = None;
        }
        self.replica_flush();
        self.message =
            Some(format!("The server can't be reached: “{name}” is kept on this computer and is uploaded to your account when you are back online"));
        Ok(json!({"id": id, "draft": true, "document": self.docs.iter().position(|d| d.uid == uid)}))
    }

    /// Tab `uid`, uploaded as `file` (whose document is `uploaded`, as sent), joins the file's
    /// session: the tab goes on being the file. What changed in it since the upload merges in
    /// when the server welcomes it.
    fn unified_adopt(&mut self, cmd: &str, uid: u64, file: &str, uploaded: Document) -> Result<Value> {
        let signed = self.account().ok_or_else(|| bad(cmd, "this app isn't connected to a server account"))?.server.clone();
        let link = format!("figcraft://join?server={signed}&file={file}&account=1");
        let name = super::display_name(&self.prefs);
        let (sid, ()) = self.live.start(cmd, Some(&link), |l, sid| l.join_resuming(sid, &link, &name, None).map_err(|e| bad(cmd, e)))?;
        if let Some(ds) = self.docs.iter_mut().find(|d| d.uid == uid) {
            ds.path = None;
        }
        let stranded = Stranded {
            link: link.clone(),
            confirmed: Box::new(Replica::new(uploaded)),
            resume: Resume { session: 0, client_id: 0, seq: 0, secret: 0 },
        };
        self.live.open(Live {
            id: sid,
            status: Status::Connecting,
            tab: Some(uid),
            doc_uid: Some(uid),
            account: Some(file.to_string()),
            stranded: Some(stranded),
            ..Live::default()
        });
        Ok(json!({"id": file, "session": sid, "status": "connecting", "document": self.docs.iter().position(|d| d.uid == uid)}))
    }

    /// Draft `id` is called `name` now.
    pub(super) fn unified_rename_draft(&mut self, id: &str, name: &str) {
        let Some(d) = self.live.unified.drafts.iter_mut().find(|d| d.id == id) else { return };
        d.name = name.to_string();
        let key = d.uid.map(|u| u64::MAX - u);
        if let Some(m) = self.live.unified.metas.get_mut(id) {
            m.name = name.to_string();
        }
        match key.filter(|k| self.live.unified.written.contains_key(k)) {
            // Open: written again with the next tick.
            Some(k) => {
                self.live.unified.written.remove(&k);
            }
            None => {
                if let (Some((store, scope)), Some(m)) = (self.unified_store(), self.live.unified.metas.get(id))
                    && let Err(e) = store.put(&scope, id, Part::Meta, &m.to_bytes())
                {
                    log::warn!("local copies: couldn't keep a file's new name: {e}");
                }
            }
        }
    }

    /// Forget the copy of file `id` (it was deleted, or became a file of the account).
    pub(super) fn unified_forget(&mut self, id: &str) {
        if let Some((store, scope)) = self.unified_store() {
            store.remove(&scope, id);
        }
        self.live.unified.metas.remove(id);
        self.live.unified.drafts.retain(|d| d.id != id);
    }

    /// Forget every copy of the account's files (signing out and removing them).
    pub(crate) fn unified_forget_all(&mut self) {
        if let Some((store, scope)) = self.unified_store() {
            store.remove_all(&scope);
        }
        self.live.unified.metas.clear();
        self.live.unified.drafts.clear();
        self.live.unified.written.clear();
        self.live.unified.discard = true;
    }

    /// A draft's tab was closed: it goes on as a copy on disk.
    pub(crate) fn unified_closed_tabs(&mut self) {
        let open: Vec<u64> = self.docs.iter().map(|d| d.uid).collect();
        for d in &mut self.live.unified.drafts {
            if d.uid.is_some_and(|u| !open.contains(&u)) {
                d.uid = None;
            }
        }
    }
}

/// What a copy of a session's file holds at one moment.
struct Snapshot {
    id: String,
    name: String,
    who: Option<Who>,
    base: Document,
    local: Option<Document>,
    dirty: bool,
    stamp: (u64, u64, usize, bool),
}

// ---- commands ----------------------------------------------------------------------------------

fn rows_json(s: &Session) -> Vec<Value> {
    s.unified_rows().into_iter().map(|r| json!(r)).collect()
}

/// `account.sync.status`.
fn status(s: &mut Session, _p: &Value) -> Result<Value> {
    let Some(a) = s.account().cloned().filter(|a| a.desktop) else {
        return Ok(json!({"connected": false, "online": false, "files": [], "unsent": 0, "drafts": 0}));
    };
    let unsent = s.unified_unsent();
    Ok(json!({
        "connected": true,
        "online": !a.offline,
        "listedAt": a.listed,
        "stale": a.offline,
        "problem": a.problem,
        "copies": s.live.unified.scope.is_some(),
        "files": rows_json(s),
        "unsent": unsent.len(),
        "unsentFiles": unsent,
        "drafts": s.live.unified.drafts.len(),
    }))
}

/// `account.sync.run`: upload the drafts that can go now, and ask for the list.
fn run(s: &mut Session, _p: &Value) -> Result<Value> {
    const CMD: &str = "account.sync.run";
    if !s.unified() {
        return Err(bad(CMD, "this app isn't connected to a server account"));
    }
    let mut uploaded = Vec::new();
    for d in s.live.unified.drafts.clone() {
        let (id, name) = (d.id.clone(), d.name.clone());
        // Open: its tab is the file; closed: its copy is read, opened and uploaded.
        let uid = match d.uid.filter(|u| s.docs.iter().any(|x| x.uid == *u)) {
            Some(u) => u,
            None => {
                let opened = s.unified_open_draft(&id)?;
                let tab = opened["document"].as_u64().and_then(|i| s.docs.get(i as usize)).map(|d| d.uid);
                tab.ok_or_else(|| EngineError::Other("the draft couldn't be opened".into()))?
            }
        };
        let r = s.unified_promote(CMD, uid, &name);
        match r {
            Ok(v) if v["draft"] == true => {
                // Still can't be reached: the others won't either.
                return Ok(json!({"uploaded": uploaded, "offline": true}));
            }
            Ok(v) => uploaded.push(json!({"draft": id, "id": v["id"], "name": name})),
            Err(EngineError::Waiting) => return Err(EngineError::Waiting),
            Err(e) => return Ok(json!({"uploaded": uploaded, "failed": {"draft": id, "name": name, "why": e.to_string()}})),
        }
    }
    Ok(json!({"uploaded": uploaded, "offline": s.account().is_some_and(|a| a.offline)}))
}

/// `account.files.import`.
fn import(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "account.files.import";
    if !s.unified() {
        return Err(bad(CMD, "this app isn't connected to a server account"));
    }
    let uid = import_tab(s, p)?;
    let name = string(p, "as")
        .or_else(|| s.docs.iter().find(|d| d.uid == uid).map(|d| d.doc.name.clone()))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Untitled".to_string());
    let r = s.unified_promote(CMD, uid, &name);
    if !matches!(r, Err(EngineError::Waiting)) {
        s.live.unified.importing = None;
    }
    r
}

/// The tab `account.files.import` puts in the account: the open file (`tab: true`), or the file
/// opened as any file is. A command that waits for the server runs again from its start, so what
/// it opened is found again and not opened twice.
fn import_tab(s: &mut Session, p: &Value) -> Result<u64> {
    const CMD: &str = "account.files.import";
    if p.get("tab").and_then(Value::as_bool) == Some(true) {
        let uid = s.ds().map_err(|_| bad(CMD, "no file is open"))?.uid;
        if s.account_doc(uid) || s.live.unified.is_draft_tab(uid) {
            return Err(bad(CMD, "this file is in your account already"));
        }
        return Ok(uid);
    }
    let key = string(p, "path").or_else(|| string(p, "name").map(|n| format!("data:{n}:{}", string(p, "data").map_or(0, |d| d.len()))));
    let Some(key) = key else {
        return Err(bad(CMD, "pass the file's `path` (or its base64 `data` and its `name`), or `tab: true` for the open file"));
    };
    let again = s.live.unified.importing.as_ref().filter(|(k, u)| *k == key && s.docs.iter().any(|d| d.uid == *u)).map(|(_, u)| *u);
    if let Some(uid) = again {
        return Ok(uid);
    }
    let before: Vec<u64> = s.docs.iter().map(|d| d.uid).collect();
    crate::cmd::file::open(s, p)?;
    let opened = s.docs.iter().map(|d| d.uid).find(|u| !before.contains(u)).or_else(|| s.ds().ok().map(|d| d.uid));
    let uid = opened.ok_or_else(|| bad(CMD, "the file didn't open"))?;
    s.live.unified.importing = Some((key, uid));
    Ok(uid)
}

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "account.sync.status",
            "Sync status of your account's files",
            "{} → {connected, online (the server could be asked at the last try), listedAt (seconds since 1970 when the list was last asked; null: never), stale (the list is the one kept from earlier: the server can't be reached), problem, copies (this computer keeps copies of the files), files: [{id, name, bytes, updated, state: synced | syncing | offline | waiting | notUploaded, local (there is a copy on this computer), draft, synced (seconds since 1970 the server last had everything, 0: not known), session, document}], unsent (how many files hold changes the server doesn't have), unsentFiles (their names), drafts}: how each file of the connected account stands. Nothing is asked of the network",
            false,
            status
        ),
        spec!(
            "account.sync.run",
            "Upload files made without the server",
            "{} → {uploaded: [{draft, id, name}], offline?, failed?}: the files made while the server couldn't be reached (state `notUploaded`) are uploaded to the account as new files, and the tabs they are open in become the files. Runs without waiting in the app; the app asks for it whenever the server is reached again",
            false,
            run
        ),
        spec!(
            "account.files.import",
            "Put a file from this computer in your account",
            "{path (a .figcraft, .fig, .sketch, .jam, .svg, .penpot or image file) | data + name (the file as base64, and its name) | tab: true (the open file, which has no home yet: a new board or a file from a template), as? (the name in your list; default the file's)} →{id, session, status: \"connecting\", document}: the file is opened as any file is, uploaded as a new file of the account and its tab goes on as that file (saved on the server as you edit). Without the server it is kept on this computer as a file `notUploaded` and uploaded when the server is back → {id, draft: true}. The file on disk is not changed",
            false,
            import
        ),
    ]
}
