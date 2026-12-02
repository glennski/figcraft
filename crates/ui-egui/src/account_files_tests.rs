//! Home ▸ Your files in the window, for a page signed in to an account: the home screen starts on
//! the files the server lists, a row opens its file as a session of the account, New file makes
//! one on the server, the row menu deletes (after asking), and a server that can't be reached says
//! so; a page that isn't signed in has no such section.

use std::sync::{Arc, Mutex};

use egui::{Shape, pos2};
use reissbrett_engine::live::{
    AccountFile, Event as LiveEvent, FilesReply, FilesReq, HostOptions, LiveLink, NetReply, NetRequest, Presence, SessionInfo,
};
use reissbrett_engine::reissbrett_collab::message::ClientMsg;
use serde_json::json;

use crate::live_tests::{Harness, has_text, text_center, texts};

const SERVER: &str = "wss://reissbrett.test/";

/// What the scripted server keeps and was asked, and the answers the link hands out next.
#[derive(Default)]
struct Script {
    files: Vec<AccountFile>,
    asked: Vec<FilesReq>,
    joined: Vec<String>,
    answers: Vec<LiveEvent>,
    offline: bool,
    session: u64,
}

type Shared = Arc<Mutex<Script>>;

struct Link(Shared);

fn file(id: &str, name: &str) -> AccountFile {
    AccountFile { id: id.into(), name: name.into(), bytes: 2048, updated: 1_791_800_000 }
}

impl LiveLink for Link {
    fn host(&mut self, _: u64, _: HostOptions) -> Result<SessionInfo, String> {
        Err("not in this test".into())
    }
    fn join(&mut self, session: u64, link: &str, _: &str) -> Result<(), String> {
        let mut s = self.0.lock().unwrap();
        s.session = session;
        s.joined.push(link.to_string());
        Ok(())
    }
    fn account_files(&mut self, req: FilesReq) -> Result<FilesReply, String> {
        let mut s = self.0.lock().unwrap();
        s.asked.push(req.clone());
        if s.offline {
            return Err("no answer from the server".into());
        }
        Ok(match req {
            FilesReq::List => FilesReply::Files(s.files.clone()),
            FilesReq::Create { name } => {
                let made = file(&format!("n{}", s.files.len() + 1), &name);
                s.files.insert(0, made.clone());
                FilesReply::File(made)
            }
            FilesReq::Rename { id, name } => {
                let f = s.files.iter_mut().find(|f| f.id == id).ok_or("no such file")?;
                f.name = name;
                FilesReply::File(f.clone())
            }
            FilesReq::Remove { id } => {
                s.files.retain(|f| f.id != id);
                FilesReply::Done
            }
            FilesReq::Import { .. } => return Err("not in this test".into()),
        })
    }
    fn background(&mut self, job: u64, req: NetRequest) -> bool {
        // Answered at the next poll, as the network would.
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

/// A window on the home screen of a page signed in as Ada, with these files in her account.
fn harness(files: Vec<AccountFile>) -> (Harness, Shared) {
    let (mut h, _) = Harness::new();
    let script = Shared::default();
    script.lock().unwrap().files = files;
    h.app.session.live.install(Box::new(Link(script.clone())));
    h.app.session.sign_in_account(SERVER, "Ada", "ada@example.com");
    h.app.ui.home = true;
    h.frames(5);
    (h, script)
}

fn names(shapes: &[Shape]) -> Vec<String> {
    texts(shapes).iter().map(|t| t.0.clone()).collect()
}

/// Open the menu of the row of the file called `name`.
fn menu(h: &mut Harness, name: &str) -> Vec<Shape> {
    let shapes = h.frames(1);
    // The button at the row's end (the list is 720 wide from x = 280).
    h.click(pos2(280.0 + 720.0 - 18.0, text_center(&shapes, name).y));
    h.frames(3)
}

fn click(h: &mut Harness, shapes: &[Shape], text: &str) -> Vec<Shape> {
    h.click(text_center(shapes, text));
    h.frames(4)
}

#[test]
fn a_signed_in_page_starts_on_its_files_and_asks_the_server_once() {
    let (mut h, script) = harness(vec![file("f1", "Mood board"), file("f2", "Icons")]);
    let shapes = h.frames(1);
    for t in ["Your files", "Mood board", "Icons", "2 KB · Changed 2026-10-12"] {
        assert!(has_text(&shapes, t), "the home screen shows {t:?}: {:?}", names(&shapes));
    }
    assert_eq!(script.lock().unwrap().asked, [FilesReq::List]);
    let a = &h.app.inspect()["account"];
    assert_eq!((&a["signedIn"], &a["open"], &a["files"][1]["name"]), (&json!(true), &json!(true), &json!("Icons")));
    // Staying asks nothing more.
    h.frames(10);
    assert_eq!(script.lock().unwrap().asked.len(), 1);
}

#[test]
fn a_page_that_is_not_signed_in_has_no_such_section() {
    let (mut h, _) = Harness::new();
    h.app.ui.home = true;
    let shapes = h.frames(3);
    assert!(has_text(&shapes, "Recents") && has_text(&shapes, "Online") && !has_text(&shapes, "Your files"), "{:?}", names(&shapes));
    assert_eq!(h.app.inspect()["account"]["signedIn"], false);
}

#[test]
fn a_row_opens_its_file_as_a_session_of_the_account() {
    let (mut h, script) = harness(vec![file("f1", "Mood board")]);
    let shapes = h.frames(1);
    let shapes = click(&mut h, &shapes, "Mood board");
    assert_eq!(script.lock().unwrap().joined, ["figcraft://join?server=wss://reissbrett.test/&file=f1&account=1"]);
    assert!(has_text(&shapes, "Joining…") && h.app.ui.home, "still on the home screen while it joins");
    assert_eq!(h.app.session.live.iter().filter(|l| l.account.as_deref() == Some("f1")).count(), 1);
}

#[test]
fn new_file_makes_one_on_the_server_and_opens_it() {
    let (mut h, script) = harness(vec![file("f1", "Mood board")]);
    let shapes = h.frames(1);
    let shapes = click(&mut h, &shapes, "New file");
    assert_eq!(script.lock().unwrap().asked.last(), Some(&FilesReq::Create { name: "Untitled".into() }));
    assert_eq!(script.lock().unwrap().joined, ["figcraft://join?server=wss://reissbrett.test/&file=n2&account=1"]);
    assert!(has_text(&shapes, "Joining…"), "{:?}", names(&shapes));
}

#[test]
fn the_row_menu_deletes_after_asking() {
    let (mut h, script) = harness(vec![file("f1", "Mood board"), file("f2", "Icons")]);
    let shapes = menu(&mut h, "Mood board");
    for t in ["Open", "Rename…", "Delete…"] {
        assert!(has_text(&shapes, t), "the menu has {t:?}");
    }
    let shapes = click(&mut h, &shapes, "Delete…");
    assert!(has_text(&shapes, "Delete Mood board from your account?"), "{:?}", names(&shapes));
    assert!(script.lock().unwrap().files.len() == 2, "nothing is deleted before it is confirmed");
    // Cancel keeps it.
    let shapes = click(&mut h, &shapes, "Cancel");
    assert!(!has_text(&shapes, "Delete Mood board from your account?") && script.lock().unwrap().files.len() == 2);
    let shapes = menu(&mut h, "Mood board");
    let shapes = click(&mut h, &shapes, "Delete…");
    let shapes = click(&mut h, &shapes, "Delete");
    assert_eq!(script.lock().unwrap().asked.last(), Some(&FilesReq::Remove { id: "f1".into() }));
    assert!(!has_text(&shapes, "Mood board") && has_text(&shapes, "Icons"), "{:?}", names(&shapes));
    assert_eq!(h.app.ui.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default(), "Mood board was deleted");
}

#[test]
fn a_server_that_cant_be_reached_says_so_and_try_again_asks_again() {
    let (mut h, script) = harness(vec![file("f1", "Mood board")]);
    // The first list worked before the server went away; going to Recents and back asks again.
    script.lock().unwrap().offline = true;
    let shapes = h.frames(1);
    let shapes = click(&mut h, &shapes, "Recents");
    let shapes = click(&mut h, &shapes, "Your files");
    assert!(has_text(&shapes, "Couldn't reach your account's files: no answer from the server"), "{:?}", names(&shapes));
    assert!(has_text(&shapes, "Mood board"), "what was listed stays");
    script.lock().unwrap().offline = false;
    let shapes = click(&mut h, &shapes, "Try again");
    assert!(!has_text(&shapes, "Try again"), "{:?}", names(&shapes));
}
