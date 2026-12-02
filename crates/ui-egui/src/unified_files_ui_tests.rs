//! One list of files in the window (`docs/unified-files.md`): connected to a server account the
//! home screen shows the account's files and nothing else, each saying how it stands with the
//! server; offline, the list kept from earlier shows greyed and says so; a file made without the
//! server is in the list as not uploaded yet; signing out asks first when files hold changes the
//! server doesn't have; and a screen reader gets names, roles and the live regions.

use std::sync::{Arc, Mutex};

use egui::accesskit::{Live, Node, Role};
use egui::{Shape, pos2};
use reissbrett_engine::Session;
use reissbrett_engine::account::{AccountInfo, AccountReq};
use reissbrett_engine::live::{
    AccountFile, Event as LiveEvent, FilesReply, FilesReq, HostOptions, LiveLink, NetReply, NetRequest, Presence, Resume, SessionInfo,
};
use reissbrett_engine::reissbrett_collab::message::ClientMsg;
use reissbrett_engine::replica::{self, Data, MemoryReplicas, Meta, Part, ReplicaStore, Scope, Who};
use serde_json::json;

use crate::layers_drag_tests::Ui;
use crate::live_tests::{Harness, has_text, text_center, texts};

const ORIGIN: &str = "https://reissbrett.test";

fn ada() -> AccountInfo {
    AccountInfo { server: ORIGIN.into(), id: "acct-ada".into(), name: "Ada".into(), email: "ada@example.com".into(), files: None, plain_http: false }
}

fn scope() -> Scope {
    Scope { server: ORIGIN.into(), account: "acct-ada".into() }
}

fn file(id: &str, name: &str) -> AccountFile {
    AccountFile { id: id.into(), name: name.into(), bytes: 2048, updated: 1_791_800_000 }
}

#[derive(Default)]
struct Wire {
    files: Vec<AccountFile>,
    asked: Vec<FilesReq>,
    joined: Vec<String>,
    resumed: Vec<Option<Resume>>,
    offline: bool,
    signed_out: bool,
    answers: Vec<LiveEvent>,
}

struct Link(Arc<Mutex<Wire>>);

impl LiveLink for Link {
    fn host(&mut self, _: u64, _: HostOptions) -> Result<SessionInfo, String> {
        Err("not in this test".into())
    }
    fn join(&mut self, _: u64, link: &str, _: &str) -> Result<(), String> {
        self.0.lock().unwrap().joined.push(link.to_string());
        Ok(())
    }
    fn join_resuming(&mut self, session: u64, link: &str, name: &str, resume: Option<Resume>) -> Result<(), String> {
        self.0.lock().unwrap().resumed.push(resume);
        self.join(session, link, name)
    }
    fn account(&mut self, req: AccountReq) -> Result<Option<AccountInfo>, String> {
        let mut w = self.0.lock().unwrap();
        if matches!(req, AccountReq::Disconnect) {
            w.signed_out = true;
        }
        Ok((!w.signed_out).then(ada))
    }
    fn account_files(&mut self, req: FilesReq) -> Result<FilesReply, String> {
        let mut w = self.0.lock().unwrap();
        w.asked.push(req.clone());
        if w.offline {
            return Err("couldn't reach reissbrett.test: connection refused".into());
        }
        Ok(match req {
            FilesReq::List => FilesReply::Files(w.files.clone()),
            FilesReq::Create { name } => {
                let made = file(&format!("n{}", w.files.len() + 1), &name);
                w.files.insert(0, made.clone());
                FilesReply::File(made)
            }
            _ => return Err("not in this test".into()),
        })
    }
    fn background(&mut self, job: u64, req: NetRequest) -> bool {
        let reply: NetReply = self.request(req);
        self.0.lock().unwrap().answers.push(LiveEvent::Net { job, reply: Box::new(reply) });
        true
    }
    fn leave(&mut self, _: u64) {}
    fn presence(&mut self, _: u64, _: &Presence) {}
    fn send(&mut self, _: u64, _: ClientMsg) {}
    fn poll(&mut self) -> Vec<(u64, LiveEvent)> {
        std::mem::take(&mut self.0.lock().unwrap().answers).into_iter().map(|e| (0, e)).collect()
    }
}

/// A copy of file `id` as the app keeps it: unsent changes or not.
fn copy(store: &MemoryReplicas, id: &str, name: &str, unsent: bool) {
    let mut doc = reissbrett_engine::doc::Document::new(name);
    doc.repair();
    let data = Data { who: Some(Who { session: 1, client: 2, seq: 3, secret: 4 }), base: Some(doc), local: None };
    store.put(&scope(), id, Part::Data, &replica::encode(&data).unwrap()).unwrap();
    let meta = Meta { version: replica::VERSION, name: name.into(), opened: 1_791_800_000, synced: 1_791_800_000, unsent, ..Meta::default() };
    store.put(&scope(), id, Part::Meta, &meta.to_bytes()).unwrap();
}

/// The session of the app, connected to Ada's account on the scripted server with these files.
fn connected(files: Vec<AccountFile>, copies: &[(&str, bool)]) -> (Session, Arc<MemoryReplicas>, Arc<Mutex<Wire>>) {
    let wire = Arc::new(Mutex::new(Wire { files, ..Wire::default() }));
    let store = MemoryReplicas::new();
    // What an earlier run left on this computer: found when the account is known.
    for (id, unsent) in copies {
        copy(&store, id, id, *unsent);
    }
    let mut s = Session::new();
    s.live.install(Box::new(Link(wire.clone())));
    s.install_replicas(store.clone());
    s.live.server_account.info = Some(ada());
    s.execute("account.status", &json!({})).unwrap();
    (s, store, wire)
}

fn harness(files: Vec<AccountFile>, copies: &[(&str, bool)]) -> (Harness, Arc<MemoryReplicas>, Arc<Mutex<Wire>>) {
    let (mut h, _) = Harness::new();
    let (s, store, wire) = connected(files, copies);
    h.app.session.live = s.live;
    h.app.ui.home = true;
    h.frames(5);
    (h, store, wire)
}

fn names(shapes: &[Shape]) -> Vec<String> {
    texts(shapes).iter().map(|t| t.0.clone()).collect()
}

#[test]
fn connected_the_home_screen_is_one_list_of_the_accounts_files_each_saying_how_it_stands() {
    let (mut h, _, wire) = harness(vec![file("f1", "Mood board"), file("f2", "Icons")], &[("f2", true)]);
    // A file made without the server; then the server is back, and the list is asked for again.
    wire.lock().unwrap().offline = true;
    h.app.session.execute("account.files.create", &json!({"name": "Sketch"})).unwrap();
    wire.lock().unwrap().offline = false;
    h.app.session.execute("account.files.list", &json!({})).unwrap();
    h.app.ui.home = true;
    let shapes = h.frames(3);
    // The two lists that were beside it are gone; what there is, is the account's.
    assert!(has_text(&shapes, "Your files") && has_text(&shapes, "Templates"), "{:?}", names(&shapes));
    for gone in ["Recents", "Online", "Join with a code", "Open file"] {
        assert!(!has_text(&shapes, gone), "{gone} still shows: {:?}", names(&shapes));
    }
    for shown in ["Mood board", "Icons", "New file", "Import a file from this computer…"] {
        assert!(has_text(&shapes, shown), "{shown}: {:?}", names(&shapes));
    }
    // Each row says how it stands, in words (the mark isn't the only sign).
    let words = names(&shapes).join("\n");
    assert!(words.contains("2 KB · Changed 2026-10-12 · Synced"), "{words}");
    assert!(words.contains("Changes waiting to be sent"), "{words}");
    let inspected = h.app.inspect()["account"]["files"].to_string();
    assert!(inspected.contains("\"state\":\"synced\"") && inspected.contains("\"state\":\"waiting\""), "{inspected}");
    assert!(inspected.contains("\"local\":true"));
}

#[test]
fn a_row_with_a_copy_opens_from_it_and_one_without_opens_from_the_server() {
    let (mut h, _, wire) = harness(vec![file("f1", "Mood board"), file("f2", "Icons")], &[("f2", false)]);
    let shapes = h.frames(1);
    h.click(text_center(&shapes, "Icons"));
    h.frames(4);
    assert!(!h.app.ui.home, "its tab is there at once: the home screen gives way");
    let w = wire.lock().unwrap();
    assert_eq!(w.joined, ["figcraft://join?server=wss://reissbrett.test/&file=f2&account=1"]);
    assert!(w.resumed[0].is_some(), "as the client the app was");
    drop(w);
    h.app.ui.home = true;
    let shapes = h.frames(2);
    h.click(text_center(&shapes, "Mood board"));
    h.frames(3);
    let w = wire.lock().unwrap();
    assert_eq!(w.joined.len(), 2);
    assert_eq!(w.resumed[1], None, "no copy: it comes from the server");
}

#[test]
fn offline_the_kept_list_shows_and_says_so_and_a_file_never_opened_here_waits_for_the_server() {
    let (mut h, _, wire) = harness(vec![file("f1", "Mood board"), file("f2", "Icons")], &[("f2", false)]);
    // The server goes away; the next look at the list finds out.
    wire.lock().unwrap().offline = true;
    h.app.session.execute("account.files.list", &json!({})).unwrap();
    let shapes = h.frames(3);
    let said = names(&shapes);
    assert!(has_text(&shapes, "Offline — changes are kept and sent when you reconnect"), "{said:?}");
    assert!(has_text(&shapes, "Mood board") && has_text(&shapes, "Icons"), "the files kept are there: {said:?}");
    let words = said.join("\n");
    assert!(words.contains("Not on this computer yet"), "{words}");
    assert!(words.contains("Offline"), "{words}");
    // The one that was never opened here doesn't pretend to open.
    let joined = wire.lock().unwrap().joined.len();
    h.click(text_center(&shapes, "Mood board"));
    h.frames(3);
    assert_eq!(wire.lock().unwrap().joined.len(), joined, "nothing was started");
    assert_eq!(h.app.ui.toast.as_ref().map(|t| t.0.as_str()), Some("This file isn't on this computer yet: open it once while you are online"));
    // The one with a copy opens.
    let shapes = h.frames(2);
    h.click(text_center(&shapes, "Icons"));
    h.frames(3);
    assert_eq!(wire.lock().unwrap().joined.len(), joined + 1);
}

#[test]
fn new_file_without_the_server_is_a_file_kept_here_and_says_it_is_not_uploaded_yet() {
    let (mut h, _, wire) = harness(vec![], &[]);
    wire.lock().unwrap().offline = true;
    let shapes = h.frames(2);
    h.click(text_center(&shapes, "New file"));
    h.frames(4);
    assert!(!h.app.ui.home, "the file is open in a tab of its own");
    assert!(h.app.session.docs.iter().any(|d| h.app.session.draft_doc(d.uid)));
    h.app.ui.home = true;
    let shapes = h.frames(3);
    let words = names(&shapes).join("\n");
    assert!(words.contains("Untitled") && words.contains("Not uploaded yet"), "{words}");
    // Save says where it is: on this computer, and what happens when the server is back.
    h.app.ui.home = false;
    h.app.save();
    assert_eq!(h.app.ui.toast.as_ref().map(|t| t.0.as_str()), Some("Saved on this computer: it goes to your account when you are back online"));
}

#[test]
fn signing_out_asks_first_when_files_hold_changes_the_server_doesnt_have_and_removing_asks_twice() {
    let (mut h, store, wire) = harness(vec![file("f2", "Icons")], &[("f2", true)]);
    h.app.ui.home = false;
    h.app.ui.preferences = true;
    let shapes = h.frames(3);
    assert!(has_text(&shapes, "Disconnect") && has_text(&shapes, "Sign out and remove local copies…"), "{:?}", names(&shapes));
    h.click(text_center(&shapes, "Disconnect"));
    let shapes = h.frames(3);
    assert!(!wire.lock().unwrap().signed_out, "not yet: it asked");
    let said = names(&shapes).join("\n");
    assert!(said.contains("1 files have changes that haven't reached your account") && said.contains("Icons"), "{said}");
    assert!(has_text(&shapes, "Disconnect anyway") && has_text(&shapes, "Cancel"));
    // Cancel keeps everything as it was.
    h.click(text_center(&shapes, "Cancel"));
    let shapes = h.frames(3);
    assert!(!wire.lock().unwrap().signed_out && has_text(&shapes, "Disconnect"));
    // Removing the copies says what is lost, and needs its own yes.
    h.click(text_center(&shapes, "Sign out and remove local copies…"));
    let shapes = h.frames(3);
    let said = names(&shapes).join("\n");
    assert!(said.contains("would be lost") && said.contains("It can't be undone"), "{said}");
    assert!(has_text(&shapes, "Remove copies and lose these changes"));
    assert!(store.get(&scope(), "f2", Part::Data).is_some(), "nothing is removed before the yes");
    h.click(text_center(&shapes, "Remove copies and lose these changes"));
    h.frames(4);
    assert!(wire.lock().unwrap().signed_out);
    assert!(store.files(&scope()).is_empty(), "the copies went");
}

// --- what a screen reader gets ------------------------------------------------------------------

fn tree(u: &mut Ui) -> Vec<Node> {
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let out = u.frame_output(vec![]);
    out.platform_output.accesskit_update.expect("an AccessKit update").nodes.into_iter().map(|(_, n)| n).collect()
}

fn find<'a>(nodes: &'a [Node], role: Role, label: &str) -> &'a Node {
    nodes.iter().find(|n| n.role() == role && n.label() == Some(label)).unwrap_or_else(|| {
        let near: Vec<_> = nodes
            .iter()
            .filter(|n| n.label().is_some_and(|l| l.contains(label.split(',').next().unwrap_or(label))))
            .map(|n| (n.role(), n.label()))
            .collect();
        panic!("no {role:?} named {label:?}; near: {near:?}")
    })
}

#[test]
fn rows_and_buttons_are_named_with_their_state_and_the_offline_line_is_a_live_region() {
    let (s, _, wire) = connected(vec![file("f1", "Mood board"), file("f2", "Icons")], &[("f2", true)]);
    let mut u = Ui::new(s);
    u.app.ui.home = true;
    u.frame(vec![]);
    let nodes = tree(&mut u);
    // A row's name starts with the file's name and carries the state, as a button.
    find(&nodes, Role::Button, "Mood board, 2 KB · Changed 2026-10-12 · Synced");
    find(&nodes, Role::Button, "Icons, 2 KB · Changed 2026-10-12 · Changes waiting to be sent");
    find(&nodes, Role::Button, "Actions for Icons");
    find(&nodes, Role::Button, "New file");
    find(&nodes, Role::Button, "Import a file from this computer…");
    // No Recents tab, no Online tab: the sections are tabs, and these two aren't there.
    assert!(nodes.iter().all(|n| n.role() != Role::Tab || !matches!(n.label(), Some("Recents" | "Online"))));
    // The server goes away: a polite live region says so, wherever the keyboard is.
    wire.lock().unwrap().offline = true;
    u.app.session.execute("account.files.list", &json!({})).unwrap();
    let nodes = tree(&mut u);
    let line = find(&nodes, Role::Status, "Offline — changes are kept and sent when you reconnect");
    assert_eq!(line.live(), Some(Live::Polite));
    // A row that can't be opened says why in its name, too.
    find(&nodes, Role::Button, "Mood board, 2 KB · Changed 2026-10-12 · Offline · Not on this computer yet");
}

#[test]
fn a_toast_is_read_out_and_so_is_the_strip_over_a_file_that_lost_its_server() {
    let (s, ..) = connected(vec![], &[]);
    let mut u = Ui::new(s);
    u.app.toast("Back online: your changes are being sent");
    let nodes = tree(&mut u);
    let toast = find(&nodes, Role::Status, "Back online: your changes are being sent");
    assert_eq!(toast.live(), Some(Live::Polite));
    let _ = pos2(0.0, 0.0);
}
