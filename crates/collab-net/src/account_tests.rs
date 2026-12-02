//! Files of the signed-in account: the invite that names one (no secret in it), a connection that
//! asks the server for a fresh ticket each time it says hello, and how the server's JSON answers
//! are read.

use std::sync::Arc;
use std::time::Instant;

use reissbrett_collab::message::{self, ClientMsg, ServerMsg};
use reissbrett_collab::{Client, Limits, Outgoing, Server};
use reissbrett_doc::Document;
use reissbrett_engine::live::Status;

use crate::account_api::{self as account, SIGNED_OUT};
use crate::driver::{Driver, Socket};
use crate::guest::GuestConfig;
use crate::inbox::Inbox;
use crate::invite::{Endpoint, Invite};

const FILE: &str = "0123456789abcdef";
const TOKEN: &str = "AbCdEfGhIjKlMnOpQrStUv";

/// A socket that records what the driver does, and where tickets are asked for.
#[derive(Default)]
struct Wire {
    opened: Vec<String>,
    sent: Vec<ClientMsg>,
    tickets: usize,
    /// The ticket question fails at once.
    no_tickets: bool,
}

impl Socket for Wire {
    fn open(&mut self, url: &str) -> Result<(), String> {
        self.opened.push(url.to_string());
        Ok(())
    }
    fn send(&mut self, bytes: &[u8]) -> bool {
        self.sent.push(message::decode(bytes, usize::MAX).unwrap());
        true
    }
    fn close(&mut self) {}
    fn ticket(&mut self) -> Result<(), String> {
        if self.no_tickets {
            return Err("no ticket".into());
        }
        self.tickets += 1;
        Ok(())
    }
}

fn account_invite() -> Invite {
    Invite::account_file(Endpoint { host: "reissbrett.test:443".into(), path: "/".into(), secure: true, cert: None }, FILE)
}

fn started(wire: Wire, t0: Instant) -> (Driver<Wire>, Inbox) {
    let inbox = Inbox::new(Arc::new(|| {}));
    (Driver::start(wire, GuestConfig::new(account_invite(), "Ada".into()), inbox.clone(), t0), inbox)
}

/// The hello the driver sent last.
fn hello_token(d: &Driver<Wire>) -> String {
    match d.sock.sent.last() {
        Some(ClientMsg::Hello(h)) => h.token.clone(),
        other => panic!("no hello: {other:?}"),
    }
}

fn welcome() -> Vec<u8> {
    let mut doc = Document::new("Shared file");
    doc.repair();
    let mut server = Server::new(doc, TOKEN, Limits::default());
    let ClientMsg::Hello(h) = Client::hello(FILE, TOKEN, "Ada", "") else { panic!("no hello") };
    let (_, outs) = server.join(h).unwrap();
    let w = outs.into_iter().find_map(|o| if let Outgoing::To(_, w @ ServerMsg::Welcome { .. }) = o { Some(w) } else { None }).unwrap();
    message::encode(&w).unwrap()
}

#[test]
fn an_account_invite_carries_no_secret_and_reads_back() {
    let invite = account_invite();
    assert!(invite.account());
    for text in [invite.link(), invite.url()] {
        assert!(text.contains("account=1") && !text.contains("token") && !text.contains("acct."), "{text}");
    }
    let (read, lookup) = Invite::parse_join(&invite.link()).unwrap();
    assert_eq!((read, lookup), (invite, None));
    // An ordinary invite is not one, and a link with a token isn't taken for one.
    assert!(!Invite::new("127.0.0.1:47900", FILE, "AbCdEfGhIjKlMnOpQrStUv").account());
}

#[test]
fn a_connection_for_an_account_file_asks_for_a_new_ticket_each_time() {
    let t0 = Instant::now();
    let (mut d, inbox) = started(Wire::default(), t0);
    // It asks before it opens anything, and says nothing of the ticket in the address.
    assert_eq!((d.sock.tickets, d.sock.opened.len()), (1, 0));
    d.ticket(Ok("fcw_first".into()), t0);
    assert_eq!(d.sock.opened, vec!["wss://reissbrett.test:443/"]);
    d.opened(t0);
    assert_eq!(hello_token(&d), "acct.fcw_first");
    d.message(&welcome(), t0);
    assert!(inbox.drain().iter().any(|e| matches!(e, reissbrett_engine::live::Event::Welcome { info, .. } if !info.link.contains("fcw_"))));
    // The connection drops: the next one is a new ticket's, and waits for it.
    d.closed(1006, "", t0);
    let again = d.deadline().unwrap();
    d.tick(again);
    assert_eq!((d.sock.tickets, d.sock.opened.len()), (2, 1), "the second connection waits for its ticket");
    d.ticket(Ok("fcw_second".into()), again);
    assert_eq!(d.sock.opened.len(), 2);
    d.opened(again);
    assert_eq!(hello_token(&d), "acct.fcw_second");
    // An answer nobody is waiting for changes nothing.
    d.ticket(Ok("fcw_third".into()), again);
    assert_eq!(d.sock.opened.len(), 2);
}

#[test]
fn no_ticket_ends_a_first_join_and_is_retried_once_live() {
    let t0 = Instant::now();
    let (d, inbox) = started(Wire { no_tickets: true, ..Wire::default() }, t0);
    assert!(d.done());
    let ended = inbox
        .drain()
        .into_iter()
        .any(|e| matches!(e, reissbrett_engine::live::Event::Status(Status::Failed { reason }) if reason.contains("no ticket")));
    assert!(ended, "the person is told why");
    // A server that answered the question with a refusal ends it as well.
    let (mut d, _) = started(Wire::default(), t0);
    d.ticket(Err(SIGNED_OUT.into()), t0);
    assert!(d.done());
    // Once live, a missing ticket is a dropped connection like any other: it tries again.
    let (mut d, _) = started(Wire::default(), t0);
    d.ticket(Ok("fcw_first".into()), t0);
    d.opened(t0);
    d.message(&welcome(), t0);
    d.closed(1006, "", t0);
    d.tick(d.deadline().unwrap());
    d.ticket(Err("the server is busy".into()), t0);
    assert!(!d.done());
    assert!(d.deadline().is_some());
}

#[test]
fn the_servers_answers_are_read_and_a_signed_out_page_is_sent_to_the_sign_in() {
    let list = r#"[{"id":"a1","name":"  Moodboard\n","bytes":4096,"updated":1800000000,"shared":false},{"id":"b2","name":"x","bytes":1,"updated":2,"shared":true}]"#;
    let files = account::files(list).unwrap();
    assert_eq!(files.iter().map(|f| (f.id.as_str(), f.name.as_str(), f.bytes)).collect::<Vec<_>>(), vec![("a1", "Moodboard", 4096), ("b2", "x", 1)]);
    assert!(account::files(r#"[{"name":"no id"}]"#).is_err() && account::files("{}").is_err() && account::files("nonsense").is_err());
    assert_eq!(account::one(r#"{"id":"c3","name":"New"}"#).unwrap().id, "c3");
    assert_eq!(account::ticket(r#"{"ticket":"fcw_x","expires_in":60}"#).unwrap(), "fcw_x");
    assert!(account::ticket(r#"{"ticket":""}"#).is_err());
    assert_eq!(account::csrf(r#"{"csrf":"abc"}"#).unwrap(), "abc");
    // What goes wrong is told in the server's words, and a 401 means signing in again.
    assert_eq!(
        account::failure(409, r#"{"error":"limit_reached","message":"This server keeps at most 3 files for an account"}"#),
        "This server keeps at most 3 files for an account"
    );
    assert_eq!(account::failure(500, "<html>"), "the server answered 500");
    assert_eq!(account::failure(401, "{}"), SIGNED_OUT);
    assert_eq!(account::login_url("/app/?webgl#join=x y"), "/login?next=%2Fapp%2F%3Fwebgl%23join%3Dx%20y");
}

#[test]
fn a_ticket_is_never_asked_for_by_an_ordinary_invite() {
    let t0 = Instant::now();
    let inbox = Inbox::new(Arc::new(|| {}));
    let d = Driver::start(Wire::default(), GuestConfig::new(Invite::new("127.0.0.1:47900", FILE, "AbCdEfGhIjKlMnOpQrStUv"), "Ada".into()), inbox, t0);
    assert_eq!((d.sock.tickets, d.sock.opened.len()), (0, 1));
}
