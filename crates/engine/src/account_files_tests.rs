//! The files of the account a page is signed in to (`account.*`), against a scripted link that
//! holds each background request until the test answers it: they are asked for without waiting,
//! the file a command makes opens in a session of its own, and such a session has nothing to save
//! once the server has what it sent.

use std::sync::{Arc, Mutex};

use reissbrett_collab::message::ServerMsg;
use reissbrett_doc::Document;
use serde_json::json;

use crate::live::{AccountFile, Event, FilesReply, FilesReq, NetReply, NetRequest, Role};
use crate::live_tests::{Script, info, push, relay, serve, session};
use crate::{EngineError, Session};

const SERVER: &str = "wss://reissbrett.test/";

fn file(id: &str, name: &str) -> AccountFile {
    AccountFile { id: id.into(), name: name.into(), bytes: 2048, updated: 1_800_000_000 }
}

/// A session signed in to Ada's account on [`SERVER`], with a link that takes requests in the
/// background.
fn signed_in() -> (Session, Arc<Mutex<Script>>) {
    let (mut s, script) = session();
    script.lock().unwrap().background = true;
    s.sign_in_account(SERVER, "Ada", "ada@example.com");
    (s, script)
}

/// Answer the requests the link holds with what `server` says to each, and let the session take
/// the answers; how many there were.
fn answer(s: &mut Session, script: &Arc<Mutex<Script>>, server: impl Fn(&FilesReq) -> Result<FilesReply, String>) -> usize {
    let out = std::mem::take(&mut script.lock().unwrap().net);
    for (job, req) in &out {
        let NetRequest::AccountFiles(req) = req else { panic!("not about the account: {req:?}") };
        push(script, vec![Event::Net { job: *job, reply: Box::new(NetReply::AccountFiles(server(req))) }]);
    }
    s.live_poll();
    out.len()
}

fn listed(_: &FilesReq) -> Result<FilesReply, String> {
    Ok(FilesReply::Files(vec![file("f1", "Mood board"), file("f2", "Icons")]))
}

#[test]
fn without_an_account_there_are_no_files_to_ask_about() {
    let (mut s, _) = session();
    // `account.status` is the app's server account (desktop) and the page's account (browser) in one
    // command: signed in to neither, it says so and has nothing else to say.
    let nobody = json!({"signedIn": false, "connected": false, "connecting": false, "plainHttp": false, "server": null, "name": null, "email": null, "files": null, "problem": null});
    assert_eq!(s.execute("account.status", &json!({})).unwrap(), nobody);
    for (cmd, p) in [
        ("account.files.list", json!({})),
        ("account.files.create", json!({})),
        ("account.files.open", json!({"id": "f1"})),
        ("account.files.rename", json!({"id": "f1", "name": "x"})),
        ("account.files.delete", json!({"id": "f1"})),
    ] {
        let e = s.execute(cmd, &p).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }) && e.to_string().contains("isn't signed in"), "{cmd}: {e}");
    }
}

#[test]
fn the_list_is_asked_for_in_the_background_and_kept() {
    let (mut s, script) = signed_in();
    assert_eq!(s.start_background("account.files.list", json!({})).unwrap(), None, "the request is out, nothing waits");
    assert!(s.waiting_for("account.files.list"));
    assert_eq!(answer(&mut s, &script, |r| if *r == FilesReq::List { listed(r) } else { Err("unexpected".into()) }), 1);
    let (cmd, result) = s.take_background_done().unwrap();
    assert_eq!(cmd, "account.files.list");
    let r = result.unwrap();
    assert_eq!(r["files"][0]["name"], "Mood board");
    assert_eq!((r["host"].as_str(), r["email"].as_str()), (Some("reissbrett.test"), Some("ada@example.com")));
    assert_eq!(s.execute("account.status", &json!({})).unwrap()["files"], 2);
    // A server that can't be reached is the command's error, and the status says why.
    assert_eq!(s.start_background("account.files.list", json!({})).unwrap(), None);
    answer(&mut s, &script, |_| Err("couldn't reach the server".into()));
    assert!(s.take_background_done().unwrap().1.is_err());
    assert_eq!(s.account().unwrap().problem.as_deref(), Some("couldn't reach the server"));
    assert_eq!(s.account().unwrap().files.as_ref().map(Vec::len), Some(2), "what was listed stays");
}

#[test]
fn a_new_file_is_made_on_the_server_and_opened_as_a_session_of_the_account() {
    let (mut s, script) = signed_in();
    assert_eq!(s.start_background("account.files.create", json!({"name": "  Fresh\n"})).unwrap(), None);
    let asked = |req: &FilesReq| {
        assert_eq!(*req, FilesReq::Create { name: "Fresh".into() });
        Ok(FilesReply::File(file("f9", "Fresh")))
    };
    assert_eq!(answer(&mut s, &script, asked), 1);
    let (_, result) = s.take_background_done().unwrap();
    let r = result.unwrap();
    assert_eq!(r["id"], "f9");
    let session = r["opened"]["session"].as_u64().unwrap();
    // The link joins a file of the account: no secret in it, and a ticket is asked for when it connects.
    assert_eq!(script.lock().unwrap().joined, ["figcraft://join?server=wss://reissbrett.test/&file=f9&account=1"]);
    assert_eq!(s.live.get(session).unwrap().account.as_deref(), Some("f9"));
    assert_eq!(s.account().unwrap().files.as_ref().unwrap()[0].id, "f9", "the new file leads the list");
    // Open already: its session is the answer, nothing new starts.
    let again = s.execute("account.files.open", &json!({"id": "f9"})).unwrap();
    assert_eq!((again["alreadyOpen"].as_bool(), again["session"].as_u64()), (Some(true), Some(session)));
    assert_eq!(script.lock().unwrap().joined.len(), 1);
    // It has no invite link to hand to others.
    assert!(s.live_summary()["link"].is_null() && s.live_summary()["url"].is_null());
    // Without opening: just the file.
    assert_eq!(s.start_background("account.files.create", json!({"name": "Other", "open": false})).unwrap(), None);
    answer(&mut s, &script, |_| Ok(FilesReply::File(file("fa", "Other"))));
    assert_eq!(s.take_background_done().unwrap().1.unwrap()["opened"], json!(null));
    assert_eq!(script.lock().unwrap().joined.len(), 1);
}

#[test]
fn only_the_ids_of_files_are_taken() {
    let (mut s, script) = signed_in();
    let long = "x".repeat(65);
    for id in ["", "a/b", "../x", "a b", long.as_str()] {
        let e = s.execute("account.files.open", &json!({"id": id})).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{id:?}: {e}");
    }
    assert!(script.lock().unwrap().joined.is_empty());
    // A server that answers with something else than a file is not believed.
    assert_eq!(s.start_background("account.files.create", json!({})).unwrap(), None);
    answer(&mut s, &script, |_| Ok(FilesReply::File(file("a/../b", "Odd"))));
    assert!(s.take_background_done().unwrap().1.is_err());
    assert!(script.lock().unwrap().joined.is_empty());
}

#[test]
fn renaming_and_deleting_follow_on_the_server_and_in_the_list() {
    let (mut s, script) = signed_in();
    s.start_background("account.files.list", json!({})).unwrap();
    answer(&mut s, &script, listed);
    s.take_background_done();
    assert_eq!(s.start_background("account.files.rename", json!({"id": "f1", "name": " Moodboard "})).unwrap(), None);
    answer(&mut s, &script, |req| {
        assert_eq!(*req, FilesReq::Rename { id: "f1".into(), name: "Moodboard".into() });
        Ok(FilesReply::File(file("f1", "Moodboard")))
    });
    assert_eq!(s.take_background_done().unwrap().1.unwrap()["name"], "Moodboard");
    assert_eq!(s.account().unwrap().files.as_ref().unwrap()[0].name, "Moodboard");
    assert!(s.execute("account.files.rename", &json!({"id": "f1", "name": "  "})).is_err());
    // Deleting a file ends the session open on it here.
    let opened = s.execute("account.files.open", &json!({"id": "f2"})).unwrap()["session"].as_u64().unwrap();
    assert!(s.live.get(opened).is_some());
    assert_eq!(s.start_background("account.files.delete", json!({"id": "f2"})).unwrap(), None);
    answer(&mut s, &script, |req| {
        assert_eq!(*req, FilesReq::Remove { id: "f2".into() });
        Ok(FilesReply::Done)
    });
    assert_eq!(s.take_background_done().unwrap().1.unwrap()["removed"], true);
    assert!(s.live.get(opened).is_none() && script.lock().unwrap().ended.contains(&opened));
    let ids: Vec<&str> = s.account().unwrap().files.as_ref().unwrap().iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["f1"]);
}

#[test]
fn a_file_of_the_account_has_nothing_unsaved_once_the_server_has_everything() {
    let (mut s, script) = signed_in();
    let opened = s.execute("account.files.open", &json!({"id": "f1"})).unwrap()["session"].as_u64().unwrap();
    // The welcome opens the file in a tab of its own.
    let mut doc = Document::new("Mood board");
    doc.repair();
    let (mut server, me, welcome) = serve(&doc);
    push(&script, vec![Event::Welcome { info: info(Role::Guest, me), peers: vec![] }, welcome]);
    s.live_poll();
    assert!(s.live_doc(s.docs.last().unwrap().uid) && s.account_doc(s.docs.last().unwrap().uid));
    assert_eq!(s.live.get(opened).unwrap().doc_uid, Some(s.docs.last().unwrap().uid));
    assert!(!s.docs.last().unwrap().is_dirty(), "a file just opened from the server");
    assert_eq!(s.live().shared(), Some(false), "its tab is marked as one only you are in");
    // An edit is unsaved until the server confirms it.
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 40})).unwrap();
    assert!(s.docs.last().unwrap().is_dirty(), "on its way");
    let answers = relay(&script, &mut server, me);
    assert!(answers.iter().any(|e| matches!(e, Event::Sync(ServerMsg::Changes(_)))));
    push(&script, answers);
    s.live_poll();
    assert!(!s.docs.last().unwrap().is_dirty(), "the server has it");
    // And one that isn't the account's keeps its own idea of saved.
    assert!(!s.account_doc(u64::MAX));
}
