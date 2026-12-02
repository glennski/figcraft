//! The local copies of the connected account's files (`docs/unified-files.md`): what a copy holds
//! and refuses to hold, which copies are kept and which go, what the list says when the server can't
//! be asked, and what a draft is. The real server and the real folder are in
//! `reissbrett-server`'s `unified_files_tests`; here the link is scripted.

use std::sync::{Arc, Mutex};

use reissbrett_doc::Document;
use serde_json::json;

use crate::account::{AccountInfo, AccountReq};
use crate::live::{AccountFile, Event, FilesReply, FilesReq, LiveLink, Presence, SessionInfo};
use crate::replica::{self, Data, MemoryReplicas, Meta, Part, ReplicaStore, Scope, Who};
use crate::{EngineError, Session};

const ORIGIN: &str = "https://reissbrett.test";

fn ada() -> AccountInfo {
    AccountInfo { server: ORIGIN.into(), id: "acct-ada".into(), name: "Ada".into(), email: "ada@example.com".into(), files: None, plain_http: false }
}

fn scope() -> Scope {
    Scope { server: ORIGIN.into(), account: "acct-ada".into() }
}

fn file(id: &str, name: &str) -> AccountFile {
    AccountFile { id: id.into(), name: name.into(), bytes: 100, updated: 1_800_000_000 }
}

/// What the scripted server has and whether it can be reached.
#[derive(Default)]
struct Wire {
    files: Vec<AccountFile>,
    unreachable: bool,
    joined: Vec<String>,
    resumed: Vec<Option<crate::live::Resume>>,
}

struct Link(Arc<Mutex<Wire>>);

impl LiveLink for Link {
    fn host(&mut self, _: u64, _: crate::live::HostOptions) -> Result<SessionInfo, String> {
        Err("not in this test".into())
    }
    fn join(&mut self, _: u64, link: &str, _: &str) -> Result<(), String> {
        self.0.lock().unwrap().joined.push(link.to_string());
        Ok(())
    }
    fn join_resuming(&mut self, session: u64, link: &str, name: &str, resume: Option<crate::live::Resume>) -> Result<(), String> {
        self.0.lock().unwrap().resumed.push(resume);
        self.join(session, link, name)
    }
    fn account(&mut self, req: AccountReq) -> Result<Option<AccountInfo>, String> {
        match req {
            AccountReq::Disconnect => Ok(None),
            _ => Ok(Some(ada())),
        }
    }
    fn account_files(&mut self, req: FilesReq) -> Result<FilesReply, String> {
        let w = self.0.lock().unwrap();
        if w.unreachable {
            return Err("couldn't reach reissbrett.test: connection refused".into());
        }
        match req {
            FilesReq::List => Ok(FilesReply::Files(w.files.clone())),
            FilesReq::Create { name } => Ok(FilesReply::File(file("made", &name))),
            FilesReq::Import { name, .. } => Ok(FilesReply::File(file("imported", &name))),
            _ => Err("not in this test".into()),
        }
    }
    fn leave(&mut self, _: u64) {}
    fn presence(&mut self, _: u64, _: &Presence) {}
    fn send(&mut self, _: u64, _: reissbrett_collab::message::ClientMsg) {}
    fn poll(&mut self) -> Vec<(u64, Event)> {
        Vec::new()
    }
}

/// The app, connected to Ada's account on a scripted server with `files`, keeping copies in memory.
fn connected(files: Vec<AccountFile>) -> (Session, Arc<MemoryReplicas>, Arc<Mutex<Wire>>) {
    let wire = Arc::new(Mutex::new(Wire { files, ..Wire::default() }));
    let store = MemoryReplicas::new();
    let mut s = Session::new();
    s.live.install(Box::new(Link(wire.clone())));
    s.install_replicas(store.clone());
    s.execute("account.status", &json!({})).unwrap();
    // The connect command is the one that fills in who: here the link says so for any request.
    s.live.server_account.info = Some(ada());
    s.execute("account.status", &json!({})).unwrap();
    (s, store, wire)
}

fn keep(store: &MemoryReplicas, id: &str, meta: Meta, doc: &Document) {
    let data = Data { who: Some(Who { session: 1, client: 3, seq: 9, secret: 7 }), base: Some(doc.clone()), local: None };
    store.put(&scope(), id, Part::Data, &replica::encode(&data).unwrap()).unwrap();
    store.put(&scope(), id, Part::Meta, &meta.to_bytes()).unwrap();
}

fn meta(name: &str, opened: u64) -> Meta {
    Meta { version: replica::VERSION, name: name.into(), opened, synced: opened, ..Meta::default() }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[test]
fn a_copy_comes_back_whole_and_a_cut_off_one_is_not_used() {
    let mut doc = Document::new("Plan");
    doc.repair();
    let mut local = doc.clone();
    local.name = "Plan, changed here".into();
    let data = Data { who: Some(Who { session: 4, client: 2, seq: 31, secret: 99 }), base: Some(doc.clone()), local: Some(local) };
    let bytes = replica::encode(&data).unwrap();
    let back = replica::decode(&bytes).unwrap();
    assert_eq!(back.who, data.who);
    assert_eq!(back.base.as_ref().map(|d| d.name.clone()), Some("Plan".into()));
    assert_eq!(back.local.as_ref().map(|d| d.name.clone()), Some("Plan, changed here".into()));
    // Whole or not at all: any part cut off, or a file that isn't one, gives nothing.
    for cut in [0, 3, 10, bytes.len() / 2, bytes.len() - 1] {
        assert!(replica::decode(&bytes[..cut]).is_none(), "cut at {cut}");
    }
    assert!(replica::decode(b"not a copy at all").is_none());
    // The copy names no token: what the server gave the app to prove who it is isn't in it.
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("fct_") && !text.contains("fcr_") && !text.contains("acct."));
}

#[test]
fn what_is_kept_is_bounded_and_work_the_server_hasnt_got_is_never_let_go() {
    let (mut s, store, _) = connected(vec![]);
    let mut doc = Document::new("File");
    doc.repair();
    let long_ago = now() - 120 * 24 * 3600;
    keep(&store, "old", meta("Old", long_ago), &doc);
    keep(&store, "recent", meta("Recent", now()), &doc);
    // Old, but holding changes the server doesn't have: kept, however long it has been.
    keep(&store, "unsent", Meta { unsent: true, ..meta("Unsent", long_ago) }, &doc);
    // A file made here isn't a copy of anything: it stays until it is uploaded.
    keep(&store, "draft-1", Meta { draft: true, ..meta("Draft", long_ago) }, &doc);
    // The app starts again (the copies are looked at when the account is known).
    s.execute("account.disconnect", &json!({})).unwrap();
    s.execute("account.status", &json!({})).unwrap();
    s.live.server_account.info = Some(ada());
    s.execute("account.status", &json!({})).unwrap();
    let mut left = store.files(&scope());
    left.sort();
    assert_eq!(left, ["draft-1", "recent", "unsent"], "the 90-day rule cut what nobody opened for months");
    // Too many: the ones opened longest ago go first, the others stay.
    for i in 0..205u64 {
        keep(&store, &format!("f{i}"), meta("F", now() - 1000 + i), &doc);
    }
    s.execute("account.disconnect", &json!({})).unwrap();
    s.live.server_account.info = Some(ada());
    s.execute("account.status", &json!({})).unwrap();
    let left = store.files(&scope());
    assert!(left.contains(&"draft-1".to_string()) && left.contains(&"unsent".to_string()));
    assert!(left.contains(&"f204".to_string()) && !left.contains(&"f0".to_string()), "the newest stay, the oldest go");
    assert!(left.len() <= 200 + 2, "{} copies", left.len());
}

#[test]
fn the_list_kept_from_earlier_shows_greyed_while_the_server_cant_be_asked() {
    let (mut s, store, wire) = connected(vec![file("f1", "Mood board"), file("f2", "Icons")]);
    // Asked and kept.
    let r = s.execute("account.files.list", &json!({})).unwrap();
    assert_eq!((r["online"].as_bool(), r["files"][0]["name"].as_str()), (Some(true), Some("Mood board")));
    assert!(store.get(&scope(), "", Part::List).is_some());
    // The app starts again with the server away: the list is the kept one, said to be stale.
    wire.lock().unwrap().unreachable = true;
    s.execute("account.disconnect", &json!({})).unwrap();
    s.live.server_account.info = Some(ada());
    s.execute("account.status", &json!({})).unwrap();
    let r = s.execute("account.sync.status", &json!({})).unwrap();
    assert_eq!((r["stale"].as_bool(), r["files"].as_array().map(Vec::len)), (Some(true), Some(2)), "{r}");
    // Asking again says it can't, and still has the files: the command isn't an error to the window.
    let r = s.execute("account.files.list", &json!({})).unwrap();
    assert_eq!((r["online"].as_bool(), r["files"][1]["name"].as_str()), (Some(false), Some("Icons")));
    assert!(r["problem"].as_str().is_some_and(|p| p.contains("couldn't reach")));
    // A file the account no longer has loses its copy at the next list, unless it holds changes.
    let mut doc = Document::new("Gone");
    doc.repair();
    keep(&store, "f9", meta("Gone", now()), &doc);
    keep(&store, "f8", Meta { unsent: true, ..meta("Gone but unsent", now()) }, &doc);
    s.execute("account.disconnect", &json!({})).unwrap();
    s.live.server_account.info = Some(ada());
    s.execute("account.status", &json!({})).unwrap();
    wire.lock().unwrap().unreachable = false;
    s.execute("account.files.list", &json!({})).unwrap();
    let mut left = store.files(&scope());
    left.sort();
    assert_eq!(left, ["f8"]);
}

#[test]
fn a_file_opens_from_its_copy_as_the_client_the_app_was() {
    let (mut s, store, wire) = connected(vec![file("f1", "Plan")]);
    s.execute("account.files.list", &json!({})).unwrap();
    let mut doc = Document::new("Plan");
    doc.repair();
    keep(&store, "f1", meta("Plan", now()), &doc);
    let docs = s.docs.len();
    let r = s.execute("account.files.open", &json!({"id": "f1"})).unwrap();
    assert_eq!(r["fromCopy"], true, "{r}");
    assert_eq!(s.docs.len(), docs + 1, "its tab is there at once, before the server answers");
    assert_eq!(s.doc().unwrap().name, "Plan");
    let w = wire.lock().unwrap();
    assert_eq!(w.joined.len(), 1);
    assert!(w.joined[0].contains("account=1") && !w.joined[0].contains("token"), "no secret in the link");
    // As the client it was, asking for the whole file (nothing is "after" this number).
    let resumed = w.resumed[0].unwrap();
    assert_eq!((resumed.session, resumed.client_id, resumed.secret), (1, 3, 7));
    assert_eq!(resumed.seq, u64::MAX);
    // It is editable while it connects, and it is the account's: nothing to save to disk.
    drop(w);
    assert!(s.active_read_only().is_none());
    assert!(s.account_doc(s.docs[s.active].uid));
}

#[test]
fn a_file_without_a_usable_copy_opens_from_the_server_and_one_with_a_damaged_copy_too() {
    let (mut s, store, wire) = connected(vec![file("f1", "Plan")]);
    s.execute("account.files.list", &json!({})).unwrap();
    store.put(&scope(), "f1", Part::Data, b"cut off").unwrap();
    store.put(&scope(), "f1", Part::Meta, &meta("Plan", now()).to_bytes()).unwrap();
    let docs = s.docs.len();
    let r = s.execute("account.files.open", &json!({"id": "f1"})).unwrap();
    assert_eq!((r["status"].as_str(), r["fromCopy"].is_null()), (Some("connecting"), true), "{r}");
    assert_eq!(s.docs.len(), docs, "no tab until the server's file arrives");
    assert_eq!(wire.lock().unwrap().resumed, [None]);
}

#[test]
fn a_file_made_without_the_server_is_a_draft_that_survives_closing_its_tab() {
    let (mut s, store, wire) = connected(vec![]);
    wire.lock().unwrap().unreachable = true;
    let r = s.execute("account.files.create", &json!({"name": "Sketch"})).unwrap();
    assert_eq!(r["draft"], true, "{r}");
    let id = r["id"].as_str().unwrap().to_string();
    let rows = s.unified_rows();
    assert_eq!((rows[0].id.as_str(), rows[0].state.id(), rows[0].draft), (id.as_str(), "notUploaded", true));
    assert_eq!(s.unified_unsent(), ["Sketch"], "it is work the server doesn't have");
    // Kept on disk at once, and still a file in the list once its tab is closed.
    assert!(store.get(&scope(), &id, Part::Data).is_some() && Meta::parse(&store.get(&scope(), &id, Part::Meta).unwrap()).unwrap().draft);
    s.execute("file.close", &json!({})).unwrap();
    assert!(s.docs.iter().all(|d| d.doc.name != "Sketch"), "the tab is closed");
    assert_eq!(s.unified_rows()[0].id, id, "the file is still in the list");
    let r = s.execute("account.files.open", &json!({"id": id})).unwrap();
    assert_eq!(r["draft"], true);
    assert_eq!(s.doc().unwrap().name, "Sketch");
    // Deleting it needs no server: it was never there.
    let r = s.execute("account.files.delete", &json!({"id": id})).unwrap();
    assert_eq!(r["draft"], true);
    assert!(store.get(&scope(), &id, Part::Data).is_none() && s.unified_rows().is_empty());
}

#[test]
fn what_is_asked_of_the_network_and_what_isnt() {
    // The words the network link uses for "couldn't be reached" are the ones the engine reads.
    for why in ["couldn't reach reissbrett.test: connection refused", "reissbrett.test didn't answer in time", "no answer from reissbrett.test"] {
        assert!(crate::live::is_offline(why), "{why}");
    }
    for why in ["the server refused (400): the name is too long", "this server keeps at most 1000 files for an account"] {
        assert!(!crate::live::is_offline(why), "{why}");
    }
    // Not connected to an account: the app is what it was.
    let mut s = Session::new();
    assert!(!s.unified());
    let e = s.execute("account.sync.run", &json!({})).unwrap_err();
    assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
    let r = s.execute("account.sync.status", &json!({})).unwrap();
    assert_eq!((r["connected"].as_bool(), r["unsent"].as_u64()), (Some(false), Some(0)));
}
