//! What the window does without waiting on the server (`Session::start_background`): putting the
//! open file in the account and uploading what was made without the server run again from their
//! start when an answer arrives, and must not open a file twice or send one twice.

use std::sync::{Arc, Mutex};

use reissbrett_doc::Document;
use serde_json::json;

use crate::live::{AccountFile, Event, FilesReply, FilesReq, NetReply, NetRequest};
use crate::live_tests::{Script, session};
use crate::replica::MemoryReplicas;
use crate::{DocState, Session};

fn file(id: &str, name: &str) -> AccountFile {
    AccountFile { id: id.into(), name: name.into(), bytes: 10, updated: 1_800_000_000 }
}

/// The app connected to an account on `wss://reissbrett.test/`, with a link that takes requests in the
/// background and holds them until the test answers.
fn connected() -> (Session, Arc<Mutex<Script>>) {
    let (mut s, script) = session();
    script.lock().unwrap().background = true;
    s.sign_in_account("wss://reissbrett.test/", "Ada", "ada@example.com");
    if let Some(a) = s.live.account.as_mut() {
        (a.desktop, a.origin, a.id) = (true, "https://reissbrett.test".into(), "acct-ada".into());
    }
    s.install_replicas(MemoryReplicas::new());
    (s, script)
}

/// Answer every request the link holds with what `server` says to it; how many there were.
fn answer(s: &mut Session, script: &Arc<Mutex<Script>>, server: impl Fn(&FilesReq) -> Result<FilesReply, String>) -> usize {
    let out = std::mem::take(&mut script.lock().unwrap().net);
    for (job, req) in &out {
        let NetRequest::AccountFiles(req) = req else { panic!("not about the account: {req:?}") };
        script.lock().unwrap().events.push(Event::Net { job: *job, reply: Box::new(NetReply::AccountFiles(server(req))) });
    }
    s.live_poll();
    out.len()
}

#[test]
fn putting_the_open_file_in_the_account_opens_nothing_twice_and_sends_it_once() {
    let (mut s, script) = connected();
    s.docs.push(DocState::new(Document::new("Board"), None));
    s.active = s.docs.len() - 1;
    let docs = s.docs.len();
    assert_eq!(s.start_background("account.files.import", json!({"tab": true})).unwrap(), None, "the upload is out, nothing waits");
    let sent = std::cell::Cell::new(0);
    answer(&mut s, &script, |req| {
        let FilesReq::Import { name, bytes } = req else { return Err("unexpected".into()) };
        sent.set(sent.get() + 1);
        assert_eq!(name, "Board");
        assert!(!bytes.is_empty());
        Ok(FilesReply::File(file("imp", "Board")))
    });
    assert_eq!(sent.get(), 1);
    let (cmd, result) = s.take_background_done().unwrap();
    let r = result.unwrap();
    assert_eq!((cmd.as_str(), r["id"].as_str()), ("account.files.import", Some("imp")), "{r}");
    assert_eq!(s.docs.len(), docs, "the tab goes on as the file: no second one");
    assert_eq!(script.lock().unwrap().joined, ["figcraft://join?server=wss://reissbrett.test/&file=imp&account=1"]);
    assert!(s.account_doc(s.docs[s.active].uid));
    assert!(s.start_background("account.files.import", json!({"tab": true})).is_err(), "it is in the account already");
}

#[test]
fn a_file_opened_by_a_path_is_opened_once_while_the_upload_waits() {
    let (mut s, script) = connected();
    let dir = std::env::temp_dir().join(format!("reissbrett-unified-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("board.figcraft");
    let mut other = Session::new();
    other.execute("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    let docs = s.docs.len();
    assert_eq!(s.start_background("account.files.import", json!({"path": path.to_string_lossy()})).unwrap(), None);
    assert_eq!(s.docs.len(), docs + 1);
    answer(&mut s, &script, |_| Ok(FilesReply::File(file("imp", "board"))));
    assert!(s.take_background_done().unwrap().1.is_ok());
    assert_eq!(s.docs.len(), docs + 1, "the file was opened once, however often the command ran");
    assert!(s.docs[s.active].path.is_none(), "and its tab is the account's, with no path on disk to save to");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn what_was_made_without_the_server_is_uploaded_once_when_it_is_back() {
    let (mut s, script) = connected();
    // Made while the server can't be reached: a file here.
    assert_eq!(s.start_background("account.files.create", json!({"name": "Sketch"})).unwrap(), None);
    answer(&mut s, &script, |_| Err("couldn't reach reissbrett.test: connection refused".into()));
    let r = s.take_background_done().unwrap().1.unwrap();
    assert_eq!(r["draft"], true, "{r}");
    let draft = r["id"].as_str().unwrap().to_string();
    assert_eq!(s.unified_rows()[0].state.id(), "notUploaded");
    // The server is back: the draft goes up, as a new file, and its tab is that file.
    assert_eq!(s.start_background("account.sync.run", json!({})).unwrap(), None);
    let sent = std::cell::Cell::new(0);
    answer(&mut s, &script, |req| match req {
        FilesReq::Import { name, .. } => {
            sent.set(sent.get() + 1);
            Ok(FilesReply::File(file("up1", name)))
        }
        _ => Err("unexpected".into()),
    });
    let r = s.take_background_done().unwrap().1.unwrap();
    assert_eq!((r["uploaded"][0]["draft"].as_str(), r["uploaded"][0]["id"].as_str()), (Some(draft.as_str()), Some("up1")), "{r}");
    assert_eq!(sent.get(), 1, "sent once");
    let rows = s.unified_rows();
    assert_eq!((rows.len(), rows[0].id.as_str(), rows[0].draft), (1, "up1", false));
    assert!(s.account_doc(s.docs[s.active].uid) || s.docs.iter().any(|d| s.account_doc(d.uid)));
    // Nothing left to upload: asking again sends nothing.
    assert_eq!(s.start_background("account.sync.run", json!({})).unwrap().map(|r| r["uploaded"].as_array().map(Vec::len)), Some(Some(0)));
}
