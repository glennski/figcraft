//! One list of files (`docs/unified-files.md`): the desktop app connected to a real server account
//! lists, makes, opens, renames and deletes the account's files through the engine's commands,
//! keeps a local copy of each, works on it while the server is away and sends what it did when the
//! server is back. The server is the real one (its own store, its own accounts); the app is a
//! real engine session with the real network link and the real folder of copies.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reissbrett_collab_net::NetLink;
use reissbrett_collab_net::account::Accounts;
use reissbrett_collab_net::replicas::FileReplicas;
use reissbrett_engine::Session;
use reissbrett_engine::live::Status;
use reissbrett_engine::replica::{Part, ReplicaStore, Scope};
use serde_json::{Value, json};

use crate::accounts::Accounts as ServerAccounts;
use crate::config::Config;
use crate::oauth_tests::PASSWORD;
use crate::test_util::{TempDir, config, quick};

const EMAIL: &str = "ada@example.com";

/// A server with accounts, on `listen` (a free port when `None`): Ada is on it.
fn serve(dir: &TempDir, listen: Option<SocketAddr>) -> (crate::Running, SocketAddr, Config) {
    let cfg = Config {
        accounts: true,
        data: dir.path().join("data"),
        listen: listen.map_or_else(|| "127.0.0.1:0".into(), |a| a.to_string()),
        ..config(dir.path())
    };
    std::fs::create_dir_all(&cfg.data).unwrap();
    let accounts = ServerAccounts::open(&cfg.data).unwrap();
    if accounts.is_empty() {
        accounts.add("Ada", EMAIL, PASSWORD, true, crate::store::now()).unwrap();
    }
    let server = crate::start(&cfg).unwrap();
    let addr = server.addr();
    (server, addr, cfg)
}

/// One computer: its settings folder (the sign-in and the copies of the files).
struct Computer {
    settings: PathBuf,
}

impl Computer {
    fn new(dir: &TempDir, name: &str) -> Computer {
        Computer { settings: dir.path().join(name) }
    }

    /// The app starts on this computer: its sign-in and copies are what the folder has.
    fn start(&self) -> Session {
        let accounts = Accounts::new(Some(self.settings.join("account.json")), None);
        let mut s = Session::new();
        s.live.install(Box::new(NetLink::new(Arc::new(|| {})).with_accounts(accounts).with_guest_config(quick)));
        s.install_replicas(Arc::new(FileReplicas::new(self.settings.join("replicas"))));
        s.execute("pref.userName", &json!({"name": "Ada"})).unwrap();
        // As the app does at start: what this computer remembers of the sign-in.
        s.execute("account.status", &json!({})).unwrap();
        s
    }

    fn copies(&self) -> FileReplicas {
        FileReplicas::new(self.settings.join("replicas"))
    }
}

fn ex(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn sign_in(s: &mut Session, addr: SocketAddr) {
    let r = ex(s, "account.connect", json!({"url": format!("http://{addr}"), "email": EMAIL, "password": PASSWORD}));
    assert_eq!(r["connected"].as_bool(), Some(true), "{r}");
    assert!(s.unified());
}

/// The app's frame loop, until `f` holds: network events, edits going out, copies being written.
fn pump(sessions: &mut [&mut Session], what: &str, f: impl Fn(&[&mut Session]) -> bool) {
    let start = Instant::now();
    loop {
        for s in sessions.iter_mut() {
            s.live_poll();
            s.live_sync();
            s.replica_tick(start.elapsed().as_secs_f64() * 10.0);
        }
        if f(sessions) {
            return;
        }
        let states: Vec<String> = sessions.iter().map(|s| s.live_summary().to_string()).collect();
        assert!(start.elapsed() < Duration::from_secs(25), "timed out waiting for {what}: {states:#?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// [`pump`] for one session.
fn until(s: &mut Session, what: &str, f: impl Fn(&Session) -> bool) {
    pump(&mut [s], what, |all| f(&*all[0]));
}

/// The open file is in its session and the server has everything it sent.
fn settled(s: &Session) -> bool {
    s.live().status == Status::Live && s.live().syncing() && s.live().client().is_some_and(|c| c.pending() == 0) && !s.docs[s.active].is_dirty()
}

fn names(s: &Session) -> Vec<String> {
    let doc = s.doc().unwrap();
    doc.first_page()
        .and_then(|p| doc.node(p))
        .map(|p| p.children.iter().filter_map(|c| doc.node(*c)).map(|n| n.name.clone()).collect())
        .unwrap_or_default()
}

fn rect(s: &mut Session, name: &str, x: f64) -> Value {
    let r = ex(s, "shape.rectangle", json!({"x": x, "y": 0, "width": 40, "height": 30}));
    ex(s, "object.rename", json!({"ids": [r["id"]], "name": name}));
    r
}

fn files(s: &mut Session) -> Vec<Value> {
    ex(s, "account.files.list", json!({}))["files"].as_array().cloned().unwrap_or_default()
}

fn scope(s: &Session) -> Scope {
    let a = s.account().unwrap();
    Scope { server: a.origin.clone(), account: a.id.clone() }
}

#[test]
fn the_account_s_files_are_listed_made_opened_renamed_and_deleted_natively_and_the_copy_follows() {
    let dir = TempDir::new("unified-basic");
    let (_server, addr, _) = serve(&dir, None);
    let pc = Computer::new(&dir, "pc");
    let mut s = pc.start();
    // Not connected: nothing of this exists, and the app is what it was.
    assert!(!s.unified());
    assert!(s.execute("account.files.list", &json!({})).is_err());
    sign_in(&mut s, addr);
    assert!(s.unified());
    assert!(files(&mut s).is_empty());
    // A new file is made on the server and opens in a tab of its own, saved as it is edited.
    let made = ex(&mut s, "account.files.create", json!({"name": "Brand"}));
    let id = made["id"].as_str().unwrap().to_string();
    until(&mut s, "the file open", settled);
    rect(&mut s, "Logo", 0.0);
    until(&mut s, "the edit confirmed", settled);
    let row = files(&mut s).remove(0);
    assert_eq!((row["id"].as_str(), row["name"].as_str(), row["state"].as_str()), (Some(id.as_str()), Some("Brand"), Some("synced")));
    // The copy on this computer: written as the file is edited, never with a token in it.
    let (copies, sc) = (pc.copies(), scope(&s));
    until(&mut s, "the copy written", |_| copies.get(&sc, &id, Part::Data).is_some());
    s.replica_flush();
    let data = copies.get(&sc, &id, Part::Data).expect("a copy of the file");
    let meta = copies.get(&sc, &id, Part::Meta).expect("its description");
    assert!(!String::from_utf8_lossy(&data).contains("fct_") && !String::from_utf8_lossy(&meta).contains("fcr_"));
    assert_eq!(copies.files(&sc), std::slice::from_ref(&id));
    // Renamed in the list; the document inside keeps its own name.
    ex(&mut s, "account.files.rename", json!({"id": id, "name": "Brand 2"}));
    assert_eq!(files(&mut s)[0]["name"], "Brand 2");
    // Another computer of the same account sees the file and what is in it.
    let laptop = Computer::new(&dir, "laptop");
    let mut b = laptop.start();
    sign_in(&mut b, addr);
    let listed = files(&mut b);
    assert_eq!((listed[0]["id"].as_str(), listed[0]["name"].as_str()), (Some(id.as_str()), Some("Brand 2")));
    assert_eq!(listed[0]["local"], false, "no copy on a computer that never opened it");
    ex(&mut b, "account.files.open", json!({"id": id}));
    until(&mut b, "the file at the laptop", settled);
    assert_eq!(names(&b), ["Logo"]);
    // Deleting it on one computer takes it from the other's list, and the copy with it.
    ex(&mut s, "account.files.delete", json!({"id": id}));
    assert!(files(&mut s).is_empty());
    assert!(copies.files(&sc).is_empty(), "the copy went with the file");
    assert!(files(&mut b).is_empty());
    until(&mut b, "the file gone at the laptop", |s| !s.live().status.active());
    assert!(files(&mut b).is_empty() && laptop.copies().files(&scope(&b)).is_empty(), "the other computer's copy goes at its next look");
}

#[test]
fn work_done_while_the_server_is_away_is_kept_through_a_restart_and_sent_when_it_is_back() {
    let dir = TempDir::new("unified-offline");
    let (mut server, addr, _) = serve(&dir, None);
    let pc = Computer::new(&dir, "pc");
    let mut s = pc.start();
    sign_in(&mut s, addr);
    assert!(files(&mut s).is_empty(), "the home screen asks for the list as soon as it shows");
    let id = ex(&mut s, "account.files.create", json!({"name": "Plan"}))["id"].as_str().unwrap().to_string();
    until(&mut s, "the file open", settled);
    rect(&mut s, "Header", 0.0);
    until(&mut s, "confirmed", settled);
    // The server goes away. The app notices, and the file is offline, and editable.
    server.stop();
    until(&mut s, "the app noticing", |s| matches!(s.live().status, Status::Reconnecting { .. }));
    rect(&mut s, "Footer", 100.0);
    let layer = s.doc().unwrap().first_page().and_then(|p| s.doc().unwrap().node(p).map(|n| n.children[0])).unwrap();
    ex(&mut s, "object.rename", json!({"ids": [layer], "name": "Header 2"}));
    let (copies, sc) = (pc.copies(), scope(&s));
    let unsent = || copies.get(&sc, &id, Part::Meta).and_then(|b| reissbrett_engine::replica::Meta::parse(&b)).is_some_and(|m| m.unsent);
    until(&mut s, "the offline edit written", |_| unsent());
    assert_eq!(files(&mut s)[0]["state"], "offline");
    // The app quits (its copy is on disk) and starts again with the server still away: the file
    // list is the one kept, greyed as offline, and the file opens from its copy with both edits.
    s.replica_flush();
    drop(s);
    let mut s = pc.start();
    let listed = ex(&mut s, "account.sync.status", json!({}));
    assert_eq!((listed["connected"].as_bool(), listed["stale"].as_bool()), (Some(true), Some(true)), "{listed}");
    assert_eq!(listed["files"][0]["name"], "Plan");
    assert_eq!(listed["files"][0]["state"], "waiting", "changes the server doesn't have, and the file isn't open");
    assert_eq!(listed["unsent"], 1);
    ex(&mut s, "account.files.open", json!({"id": id}));
    let mut got = names(&s);
    got.sort();
    assert_eq!(got, ["Footer", "Header 2"], "the tab opened from the copy with the offline work");
    assert!(matches!(s.live().status, Status::Connecting | Status::Reconnecting { .. }));
    // The server is back (the same data, the same address): what was done meanwhile is sent.
    let (_server, _, _) = serve(&dir, Some(addr));
    until(&mut s, "the file back in sync", settled);
    let mut got = names(&s);
    got.sort();
    assert_eq!(got, ["Footer", "Header 2"]);
    // Another computer sees it all: the server has it.
    let laptop = Computer::new(&dir, "laptop");
    let mut b = laptop.start();
    sign_in(&mut b, addr);
    ex(&mut b, "account.files.open", json!({"id": id}));
    until(&mut b, "the file at the laptop", settled);
    let mut got = names(&b);
    got.sort();
    assert_eq!(got, ["Footer", "Header 2"]);
    assert_eq!(files(&mut s)[0]["state"], "synced");
}

/// The layer called `name` on the open page, its id.
fn layer(s: &Session, name: &str) -> Value {
    let doc = s.doc().unwrap();
    let page = doc.node(doc.first_page().unwrap()).unwrap();
    let id =
        page.children.iter().find(|c| doc.node(**c).is_some_and(|n| n.name == name)).unwrap_or_else(|| panic!("no layer {name}: {:?}", names(s)));
    json!(id)
}

fn call(s: &mut Session, name: &str, to: &str) {
    let id = layer(s, name);
    ex(s, "object.rename", json!({"ids": [id], "name": to}));
}

/// Ada's file with the layers A, B and C, open on her computer and the laptop, both in sync, and
/// the server then gone (it returns with [`serve`] on the same address).
fn two_computers(dir: &TempDir) -> (crate::Running, SocketAddr, Computer, Computer, Session, Session, String) {
    let (mut server, addr, _) = serve(dir, None);
    let (pc, laptop) = (Computer::new(dir, "pc"), Computer::new(dir, "laptop"));
    let (mut a, mut b) = (pc.start(), laptop.start());
    sign_in(&mut a, addr);
    sign_in(&mut b, addr);
    let id = ex(&mut a, "account.files.create", json!({"name": "Shared"}))["id"].as_str().unwrap().to_string();
    until(&mut a, "the file open", settled);
    for (i, n) in ["A", "B", "C"].into_iter().enumerate() {
        rect(&mut a, n, 50.0 * i as f64);
    }
    until(&mut a, "confirmed", settled);
    ex(&mut b, "account.files.open", json!({"id": id}));
    until(&mut b, "the file at the laptop", settled);
    assert_eq!(names(&b).len(), 3);
    server.stop();
    until(&mut a, "pc offline", |s| matches!(s.live().status, Status::Reconnecting { .. }));
    until(&mut b, "laptop offline", |s| matches!(s.live().status, Status::Reconnecting { .. }));
    (server, addr, pc, laptop, a, b, id)
}

/// What each computer did while the server was away: different layers and properties, and the same
/// property of C.
fn edit_both_ways(a: &mut Session, b: &mut Session) {
    call(a, "A", "A by pc");
    rect(a, "Only pc", 300.0);
    call(a, "C", "C by pc");
    call(b, "B", "B by laptop");
    rect(b, "Only laptop", 400.0);
    call(b, "C", "C by laptop");
}

fn sorted(s: &Session) -> Vec<String> {
    let mut n = names(s);
    n.sort();
    n
}

#[test]
fn two_computers_that_stay_open_edit_offline_and_converge_without_anyone_choosing() {
    let dir = TempDir::new("unified-two-open");
    let (_gone, addr, _pc, _laptop, mut a, mut b, _id) = two_computers(&dir);
    edit_both_ways(&mut a, &mut b);
    let (_server, _, _) = serve(&dir, Some(addr));
    pump(&mut [&mut a, &mut b], "both back in sync", |s| settled(s[0]) && settled(s[1]));
    // Let what each sent reach the other.
    pump(&mut [&mut a, &mut b], "the same file", |s| sorted(s[0]) == sorted(s[1]) && settled(s[0]) && settled(s[1]));
    let all = sorted(&a);
    for kept in ["A by pc", "B by laptop", "Only pc", "Only laptop"] {
        assert!(all.iter().any(|n| n == kept), "{kept} is in the file: {all:?}");
    }
    // The same property changed on both: one value, the same on both, not both. (Documented rule:
    // for a session that stayed open, the change the server orders last wins.)
    let c: Vec<&String> = all.iter().filter(|n| n.starts_with('C')).collect();
    assert_eq!(c.len(), 1, "{all:?}");
    assert!(c[0] == "C by pc" || c[0] == "C by laptop");
    assert_eq!(a.docs.len(), 2, "nothing was set aside: no offline copy");
}

#[test]
fn two_computers_that_both_quit_edit_offline_and_converge_and_the_loser_keeps_its_version_as_a_copy() {
    let dir = TempDir::new("unified-two-cold");
    let (_gone, addr, pc, laptop, mut a, mut b, id) = two_computers(&dir);
    edit_both_ways(&mut a, &mut b);
    a.replica_flush();
    b.replica_flush();
    drop((a, b));
    // The computers start again with the server still away. The PC opens the file from its copy and
    // is the first back at the server; the laptop opens its copy after that.
    let (mut a, mut b) = (pc.start(), laptop.start());
    ex(&mut a, "account.files.open", json!({"id": id}));
    assert_eq!(sorted(&a).len(), 4, "{:?}", names(&a));
    let (_server, _, _) = serve(&dir, Some(addr));
    until(&mut a, "the PC back in sync", settled);
    ex(&mut b, "account.files.open", json!({"id": id}));
    assert_eq!(sorted(&b).len(), 4, "{:?}", names(&b));
    pump(&mut [&mut a, &mut b], "both back in sync", |s| settled(s[0]) && settled(s[1]) && sorted(s[0]).len() == 5 && sorted(s[0]) == sorted(s[1]));
    let all = sorted(&a);
    for kept in ["A by pc", "B by laptop", "Only pc", "Only laptop"] {
        assert!(all.iter().any(|n| n == kept), "{kept} is in the file: {all:?}");
    }
    // C: the computer whose edit reached the server first has it; the other keeps its whole version
    // beside the file, so nothing is lost.
    let copies: Vec<String> =
        [&a, &b].iter().flat_map(|s| s.docs.iter().map(|d| d.doc.name.clone())).filter(|n| n.ends_with("(offline copy)")).collect();
    assert_eq!(copies.len(), 1, "{copies:?}");
}

fn state_of(s: &mut Session, id: &str) -> String {
    let status = ex(s, "account.sync.status", json!({}));
    status["files"].as_array().unwrap().iter().find(|f| f["id"] == id).map_or("absent".to_string(), |f| f["state"].as_str().unwrap().to_string())
}

#[test]
fn a_file_made_while_the_server_is_away_is_a_draft_that_goes_up_when_it_is_back() {
    let dir = TempDir::new("unified-draft");
    let (mut server, addr, _) = serve(&dir, None);
    let pc = Computer::new(&dir, "pc");
    let mut s = pc.start();
    sign_in(&mut s, addr);
    assert!(files(&mut s).is_empty());
    server.stop();
    // Made offline: it is a file in the list, "not uploaded yet", in a tab, kept on this computer.
    let made = ex(&mut s, "account.files.create", json!({"name": "Sketch"}));
    assert_eq!(made["draft"], true, "{made}");
    let draft = made["id"].as_str().unwrap().to_string();
    assert_eq!(state_of(&mut s, &draft), "notUploaded");
    rect(&mut s, "Frame", 0.0);
    s.replica_flush();
    // The app quits and starts again, still offline: the draft is still in the list, and opens.
    drop(s);
    let mut s = pc.start();
    assert_eq!(state_of(&mut s, &draft), "notUploaded");
    let opened = ex(&mut s, "account.files.open", json!({"id": draft}));
    assert_eq!(opened["draft"], true);
    assert_eq!(names(&s), ["Frame"]);
    // The server is back: the draft is uploaded as a new file and its tab is that file.
    let (_server, _, _) = serve(&dir, Some(addr));
    let r = ex(&mut s, "account.sync.run", json!({}));
    assert_eq!(r["uploaded"][0]["draft"], draft.as_str(), "{r}");
    until(&mut s, "the file as the server has it", settled);
    let listed = files(&mut s);
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(
        (listed[0]["name"].as_str(), listed[0]["state"].as_str(), listed[0]["draft"].as_bool()),
        (Some("Sketch"), Some("synced"), Some(false))
    );
    assert_eq!(names(&s), ["Frame"]);
    assert!(pc.copies().get(&scope(&s), &draft, Part::Data).is_none(), "the draft's own copy went");
    // The other computer has the file, Frame in it.
    let laptop = Computer::new(&dir, "laptop");
    let mut b = laptop.start();
    sign_in(&mut b, addr);
    let id = files(&mut b)[0]["id"].as_str().unwrap().to_string();
    ex(&mut b, "account.files.open", json!({"id": id}));
    until(&mut b, "the file at the laptop", settled);
    assert_eq!(names(&b), ["Frame"]);
}

#[test]
fn a_file_from_this_computer_is_put_in_the_account_and_the_file_on_disk_is_left_alone() {
    let dir = TempDir::new("unified-import");
    let (_server, addr, _) = serve(&dir, None);
    // A file on disk, made by another run of the app.
    let path = dir.path().join("moodboard.figcraft");
    let mut other = Session::new();
    rect(&mut other, "Swatch", 0.0);
    ex(&mut other, "file.save", json!({"path": path.to_string_lossy()}));
    let before = std::fs::read(&path).unwrap();
    let pc = Computer::new(&dir, "pc");
    let mut s = pc.start();
    // Not connected: importing is for the connected app.
    assert!(s.execute("account.files.import", &json!({"path": path.to_string_lossy()})).is_err());
    sign_in(&mut s, addr);
    let r = ex(&mut s, "account.files.import", json!({"path": path.to_string_lossy()}));
    assert!(r["session"].as_u64().is_some(), "{r}");
    until(&mut s, "the imported file as the server has it", settled);
    assert_eq!(names(&s), ["Swatch"]);
    assert!(s.docs[s.active].path.is_none(), "its tab is the account's file now: Save has nowhere on disk to go");
    let listed = files(&mut s);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["state"], "synced");
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file on disk is as it was");
    // And it is the account's: another computer has it.
    let laptop = Computer::new(&dir, "laptop");
    let mut b = laptop.start();
    sign_in(&mut b, addr);
    let id = files(&mut b)[0]["id"].as_str().unwrap().to_string();
    ex(&mut b, "account.files.open", json!({"id": id}));
    until(&mut b, "the imported file at the laptop", settled);
    assert_eq!(names(&b), ["Swatch"]);
}

#[test]
fn signing_out_keeps_the_copies_and_never_drops_unsent_work_unless_told_to() {
    let dir = TempDir::new("unified-signout");
    let (mut server, addr, _) = serve(&dir, None);
    let pc = Computer::new(&dir, "pc");
    let mut s = pc.start();
    sign_in(&mut s, addr);
    let id = ex(&mut s, "account.files.create", json!({"name": "Plan"}))["id"].as_str().unwrap().to_string();
    until(&mut s, "the file open", settled);
    rect(&mut s, "Kept", 0.0);
    until(&mut s, "confirmed", settled);
    server.stop();
    until(&mut s, "offline", |s| matches!(s.live().status, Status::Reconnecting { .. }));
    rect(&mut s, "Unsent", 100.0);
    // Removing the copies needs a yes, and is refused while a file holds work the server hasn't got.
    let e = s.execute("account.disconnect", &json!({"removeLocalCopies": true})).unwrap_err();
    assert!(e.to_string().contains("confirm"), "{e}");
    let e = s.execute("account.disconnect", &json!({"removeLocalCopies": true, "confirm": true})).unwrap_err();
    assert!(e.to_string().contains("Plan") && e.to_string().contains("haven't reached"), "{e}");
    assert!(s.unified(), "refused: still connected");
    // Signing out without removing keeps the copies, the unsent work in them, and says so.
    let r = ex(&mut s, "account.disconnect", json!({}));
    assert_eq!((r["connected"].as_bool(), r["unsent"].as_u64(), r["copiesKept"].as_bool()), (Some(false), Some(1), Some(true)), "{r}");
    assert!(!s.unified());
    // Signing in again, with the server back, finds the file's copy and sends what it holds.
    let (_server, _, _) = serve(&dir, Some(addr));
    sign_in(&mut s, addr);
    let listed = ex(&mut s, "account.sync.status", json!({}));
    assert_eq!(listed["unsent"], 1, "{listed}");
    files(&mut s);
    ex(&mut s, "account.files.open", json!({"id": id}));
    until(&mut s, "back in sync", settled);
    let mut got = sorted(&s);
    got.sort();
    assert_eq!(got, ["Kept", "Unsent"]);
    // Nothing unsent now: the copies can be removed, with a yes.
    let r = ex(&mut s, "account.disconnect", json!({"removeLocalCopies": true, "confirm": true}));
    assert_eq!((r["connected"].as_bool(), r["copiesKept"].as_bool()), (Some(false), Some(false)));
    assert_eq!(walk(&dir.path().join("pc").join("replicas")), 0, "no copy of any file is left on this computer");
}

/// How many files are under `dir`.
fn walk(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| if e.path().is_dir() { walk(&e.path()) } else { 1 }).sum()
}
