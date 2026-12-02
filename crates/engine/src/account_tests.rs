//! The `account.*` commands against a scripted link: signing in with a password goes to the link
//! and shows only who it is; the browser sign-in is a background request the app starts, and any
//! other caller only asks for the window; a failure is kept in words; nothing secret reaches a
//! result, the journal or debug output; and a session whose automation roots confine it never
//! reaches a server.

use std::sync::{Arc, Mutex};

use reissbrett_collab::message::ClientMsg;
use serde_json::{Value, json};

use crate::account::{AccountInfo, AccountReq};
use crate::file_access::Roots;
use crate::live::{Event, HostOptions, LiveLink, NetReply, NetRequest, Presence, SessionInfo};
use crate::{EngineError, Session};

const PASSWORD: &str = "correct horse battery staple";

#[derive(Default)]
struct Wire {
    /// What the link was asked, in order (a password shows as the word `password`).
    asked: Vec<String>,
    /// Who the link says is signed in.
    signed_in: Option<AccountInfo>,
    /// Why the next request fails.
    failing: Option<String>,
    background: bool,
    out: Vec<(u64, NetRequest)>,
    answers: Vec<Event>,
}

struct Link(Arc<Mutex<Wire>>);

fn ada() -> AccountInfo {
    AccountInfo {
        server: "https://reissbrett.example.com".into(),
        id: "acct-ada".into(),
        name: "Ada".into(),
        email: "ada@example.com".into(),
        files: Some(3),
        plain_http: false,
    }
}

impl Link {
    fn answer(w: &mut Wire, req: AccountReq) -> Result<Option<AccountInfo>, String> {
        w.asked.push(match &req {
            AccountReq::Password { server, email, .. } => format!("password {server} {email}"),
            AccountReq::Browser { server } => format!("browser {server}"),
            AccountReq::Status { refresh } => format!("status {refresh}"),
            AccountReq::Disconnect => "disconnect".into(),
        });
        if let Some(why) = w.failing.take().filter(|_| !matches!(req, AccountReq::Status { refresh: false })) {
            return Err(why);
        }
        match req {
            AccountReq::Password { .. } | AccountReq::Browser { .. } => w.signed_in = Some(ada()),
            AccountReq::Disconnect => w.signed_in = None,
            AccountReq::Status { .. } => {}
        }
        Ok(w.signed_in.clone())
    }
}

impl LiveLink for Link {
    fn host(&mut self, _: u64, _: HostOptions) -> Result<SessionInfo, String> {
        Err("no".into())
    }
    fn join(&mut self, _: u64, _: &str, _: &str) -> Result<(), String> {
        Err("no".into())
    }
    fn leave(&mut self, _: u64) {}
    fn presence(&mut self, _: u64, _: &Presence) {}
    fn send(&mut self, _: u64, _: ClientMsg) {}
    fn poll(&mut self) -> Vec<(u64, Event)> {
        std::mem::take(&mut self.0.lock().unwrap().answers).into_iter().map(|e| (0, e)).collect()
    }
    fn account(&mut self, req: AccountReq) -> Result<Option<AccountInfo>, String> {
        Link::answer(&mut self.0.lock().unwrap(), req)
    }
    fn background(&mut self, job: u64, req: NetRequest) -> bool {
        let mut w = self.0.lock().unwrap();
        if w.background {
            w.out.push((job, req));
        }
        w.background
    }
}

fn session(background: bool) -> (Session, Arc<Mutex<Wire>>) {
    let wire = Arc::new(Mutex::new(Wire { background, ..Wire::default() }));
    let mut s = Session::new();
    s.live.install(Box::new(Link(wire.clone())));
    (s, wire)
}

fn asked(wire: &Arc<Mutex<Wire>>) -> Vec<String> {
    wire.lock().unwrap().asked.clone()
}

const URL: &str = "reissbrett.example.com";

#[test]
fn a_password_sign_in_asks_the_link_and_answers_with_who_it_is_and_nothing_secret() {
    let (mut s, wire) = session(false);
    let r = s.execute("account.connect", &json!({"url": URL, "email": " ada@example.com ", "password": PASSWORD})).unwrap();
    assert_eq!(asked(&wire), ["password reissbrett.example.com ada@example.com"], "the email is trimmed, the address left for the link to normalise");
    assert_eq!(
        (r["connected"].clone(), r["name"].clone(), r["email"].clone(), r["files"].clone()),
        (json!(true), json!("Ada"), json!("ada@example.com"), json!(3))
    );
    assert!(!r.to_string().contains(PASSWORD));
    assert_eq!(s.live.server_account.info, Some(ada()));
    // The password is in no record of what was run.
    assert!(!format!("{:?}", s.journal).contains(PASSWORD), "the journal kept the password");
    assert!(s.last_command.is_none());
}

#[test]
fn a_password_goes_with_its_email_and_both_are_needed() {
    let (mut s, wire) = session(false);
    for params in
        [json!({"url": URL, "email": "ada@example.com"}), json!({"url": URL, "password": PASSWORD}), json!({"url": URL, "email": "", "password": ""})]
    {
        let e = s.execute("account.connect", &params).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
        assert!(!e.to_string().contains(PASSWORD));
    }
    assert!(matches!(s.execute("account.connect", &json!({})).unwrap_err(), EngineError::BadParams { .. }), "the server is needed");
    assert!(matches!(s.execute("account.connect", &json!({"url": "  "})).unwrap_err(), EngineError::BadParams { .. }));
    assert!(asked(&wire).is_empty());
}

#[test]
fn a_script_asking_for_the_browser_only_asks_the_window_to_show_where_to_start() {
    let (mut s, wire) = session(false);
    let r = s.execute("account.connect", &json!({"url": URL})).unwrap();
    assert_eq!(r["requested"], "ui");
    assert_eq!(r["connected"], false);
    assert!(asked(&wire).is_empty(), "no browser was started, nothing waited for a person");
    let ui = s.ui_requests.last().expect("a request for the window");
    assert_eq!((ui.kind.as_str(), ui.data["url"].as_str()), ("dialog.account", Some(URL)));
}

#[test]
fn the_browser_sign_in_runs_in_the_background_and_the_answer_names_the_account() {
    let (mut s, wire) = session(true);
    assert_eq!(s.start_background("account.connect", json!({"url": URL})).unwrap(), None);
    assert!(s.waiting_for("account.connect"));
    assert_eq!(s.live.server_account.info, None, "nobody yet");
    let out = std::mem::take(&mut wire.lock().unwrap().out);
    assert!(matches!(&out[..], [(_, NetRequest::Account(AccountReq::Browser { server }))] if server == URL), "{out:?}");
    // The person confirmed in the browser: the link answers.
    let signed = Link::answer(&mut wire.lock().unwrap(), AccountReq::Browser { server: URL.into() }).unwrap();
    wire.lock().unwrap().answers.push(Event::Net { job: out[0].0, reply: Box::new(NetReply::Account(Ok(signed))) });
    s.live_poll();
    let (command, result) = s.take_background_done().unwrap();
    assert_eq!(command, "account.connect");
    assert_eq!(result.unwrap()["email"], "ada@example.com");
    assert_eq!(s.live.server_account.info, Some(ada()));
    assert!(!s.waiting_for("account.connect"));
    // No UI request was queued by the background run, and no window opened by it.
    assert!(s.ui_requests.is_empty());
}

#[test]
fn cancelling_a_browser_sign_in_drops_its_answer() {
    let (mut s, wire) = session(true);
    s.start_background("account.connect", json!({"url": URL})).unwrap();
    let out = std::mem::take(&mut wire.lock().unwrap().out);
    s.cancel_background("account.connect");
    wire.lock().unwrap().answers.push(Event::Net { job: out[0].0, reply: Box::new(NetReply::Account(Ok(Some(ada())))) });
    s.live_poll();
    assert!(s.take_background_done().is_none());
    assert_eq!(s.live.server_account.info, None, "a sign-in that was cancelled isn't one");
}

#[test]
fn a_failure_is_kept_in_words_and_the_next_success_clears_it() {
    let (mut s, wire) = session(false);
    wire.lock().unwrap().failing = Some("the server refused (401): Wrong email or password".into());
    let e = s.execute("account.connect", &json!({"url": URL, "email": "ada@example.com", "password": PASSWORD})).unwrap_err();
    assert!(e.to_string().contains("Wrong email or password") && !e.to_string().contains(PASSWORD), "{e}");
    assert_eq!(s.live.server_account.problem.as_deref(), Some("the server refused (401): Wrong email or password"));
    assert_eq!(s.live.server_account.info, None);
    let status = s.execute("account.status", &json!({})).unwrap();
    assert_eq!(status["problem"], "the server refused (401): Wrong email or password");
    s.execute("account.connect", &json!({"url": URL, "email": "ada@example.com", "password": PASSWORD})).unwrap();
    assert_eq!(s.live.server_account.problem, None);
}

#[test]
fn status_reads_what_the_link_remembers_without_asking_a_server_unless_told_to() {
    let (mut s, wire) = session(false);
    // A sign-in restored at start-up: the link knows it, the engine's view doesn't yet.
    wire.lock().unwrap().signed_in = Some(AccountInfo { files: None, ..ada() });
    let r = s.execute("account.status", &json!({})).unwrap();
    assert_eq!((r["connected"].clone(), r["files"].clone()), (json!(true), Value::Null));
    assert_eq!(asked(&wire), ["status false"]);
    wire.lock().unwrap().signed_in = Some(ada());
    let r = s.execute("account.status", &json!({"refresh": true})).unwrap();
    assert_eq!(r["files"], 3);
    assert_eq!(asked(&wire), ["status false", "status true"]);
    assert!(matches!(s.execute("account.status", &json!({"refresh": "yes"})).unwrap_err(), EngineError::BadParams { .. }));
    // Nothing in a status is secret: who, where, how many files.
    let keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["connected", "connecting", "email", "files", "name", "plainHttp", "problem", "server", "signedIn"]);
}

#[test]
fn a_sign_in_the_server_ended_leaves_the_view_signed_out_with_the_reason() {
    let (mut s, wire) = session(false);
    s.execute("account.connect", &json!({"url": URL, "email": "ada@example.com", "password": PASSWORD})).unwrap();
    // The link learns on a refresh that the server doesn't honour it any more.
    {
        let mut w = wire.lock().unwrap();
        w.signed_in = None;
        w.failing = Some("the server ended this sign-in: connect again".into());
    }
    assert!(s.execute("account.status", &json!({"refresh": true})).is_err());
    assert_eq!(s.live.server_account.info, None);
    assert_eq!(s.live.server_account.problem.as_deref(), Some("the server ended this sign-in: connect again"));
}

#[test]
fn disconnecting_signs_out_through_the_link_and_clears_the_view() {
    let (mut s, wire) = session(false);
    s.execute("account.connect", &json!({"url": URL, "email": "ada@example.com", "password": PASSWORD})).unwrap();
    let r = s.execute("account.disconnect", &json!({})).unwrap();
    assert_eq!(r["connected"], false);
    assert_eq!(s.live.server_account.info, None);
    assert_eq!(asked(&wire).last().map(String::as_str), Some("disconnect"));
    // Without a link there is nothing to sign out of, and that isn't an error.
    let mut bare = Session::new();
    assert_eq!(bare.execute("account.disconnect", &json!({})).unwrap()["connected"], false);
    assert_eq!(bare.execute("account.status", &json!({})).unwrap()["connected"], false);
}

#[test]
fn without_a_network_link_signing_in_says_what_is_needed() {
    let mut s = Session::new();
    let e = s.execute("account.connect", &json!({"url": URL, "email": "ada@example.com", "password": PASSWORD})).unwrap_err();
    assert!(e.to_string().contains("desktop app"), "{e}");
}

#[test]
fn a_session_confined_by_automation_roots_never_reaches_a_server_account() {
    let dir = std::env::temp_dir().join(format!("reissbrett-account-roots-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir_text = vec![dir.to_string_lossy().into_owned()];
    let roots = Arc::new(Roots::new(&dir_text, &dir_text).unwrap());
    let (mut s, wire) = session(false);
    for (cmd, params) in [
        ("account.connect", json!({"url": URL, "email": "ada@example.com", "password": PASSWORD})),
        ("account.status", json!({"refresh": true})),
        ("account.disconnect", json!({})),
    ] {
        let e = crate::file_access::confined(Some(&roots), || s.execute(cmd, &params)).unwrap_err();
        assert!(e.to_string().contains("automation roots"), "{cmd}: {e}");
    }
    assert!(asked(&wire).is_empty(), "the link was never asked");
}

#[test]
fn the_commands_are_registered_take_what_their_docs_list_and_are_not_in_the_palette_by_accident() {
    for id in ["account.connect", "account.disconnect", "account.status"] {
        let c = crate::find_command(id).unwrap_or_else(|| panic!("{id} isn't registered"));
        assert!(!c.history, "{id} isn't an edit: no undo step");
    }
    assert_eq!(crate::cmd::param_names("account.connect"), Some(&["url", "email", "password"][..]));
    assert_eq!(crate::cmd::param_names("account.status"), Some(&["refresh"][..]));
    assert!(crate::cmd::needs_params("account.connect"), "the palette doesn't run it without an address");
    assert!(!crate::cmd::needs_params("account.disconnect") && !crate::cmd::needs_params("account.status"));
    let (mut s, _) = session(false);
    assert!(
        matches!(s.execute("account.connect", &json!({"url": URL, "token": "x"})).unwrap_err(), EngineError::BadParams { .. }),
        "a misspelt name is refused"
    );
}

#[test]
fn debug_output_of_a_request_leaves_the_password_out() {
    let req = AccountReq::Password { server: URL.into(), email: "ada@example.com".into(), password: crate::account::Secret::new(PASSWORD) };
    assert!(!format!("{req:?} {:?}", NetRequest::Account(req.clone())).contains(PASSWORD));
}
