//! Preferences ▸ Server account: what the section shows in each state, that it acts only through
//! the `account.*` commands (a sign-in in the browser is a background command the window starts,
//! never a script), the plain-http warning in words, and what a screen reader gets: named fields
//! (the password as dots), a state line that is a live region, and buttons named as they read.

use std::sync::{Arc, Mutex};

use egui::accesskit::{Live, Node, Role};
use egui::{Event, Key, Pos2};
use reissbrett_engine::Session;
use reissbrett_engine::account::{AccountInfo, AccountReq};
use reissbrett_engine::live::{Event as LiveEvent, HostOptions, LiveLink, NetReply, NetRequest, Presence, SessionInfo};
use reissbrett_engine::reissbrett_collab::message::ClientMsg;
use serde_json::json;

use crate::layers_drag_tests::Ui;
use crate::live_tests::{Harness, has_text, text_center};

#[derive(Default)]
struct Wire {
    /// Requests sent in the background, waiting for the test to answer.
    out: Vec<(u64, NetRequest)>,
    answers: Vec<LiveEvent>,
    /// Requests answered at once (the window's own asks).
    waited: Vec<String>,
}

struct Link(Arc<Mutex<Wire>>);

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
    fn poll(&mut self) -> Vec<(u64, LiveEvent)> {
        std::mem::take(&mut self.0.lock().unwrap().answers).into_iter().map(|e| (0, e)).collect()
    }
    fn account(&mut self, req: AccountReq) -> Result<Option<AccountInfo>, String> {
        self.0.lock().unwrap().waited.push(format!("{req:?}"));
        Ok(None)
    }
    fn background(&mut self, job: u64, req: NetRequest) -> bool {
        self.0.lock().unwrap().out.push((job, req));
        true
    }
}

fn ada(plain_http: bool) -> AccountInfo {
    let server = if plain_http { "http://nas.local:47900" } else { "https://reissbrett.example.com" };
    AccountInfo { server: server.into(), id: "acct-ada".into(), name: "Ada".into(), email: "ada@example.com".into(), files: Some(2), plain_http }
}

fn wire() -> (Session, Arc<Mutex<Wire>>) {
    let wire = Arc::new(Mutex::new(Wire::default()));
    let mut s = Session::new();
    s.live.install(Box::new(Link(wire.clone())));
    (s, wire)
}

fn harness() -> (Harness, Arc<Mutex<Wire>>) {
    let (mut h, _) = Harness::new();
    let (s, wire) = wire();
    h.app.session.live = s.live;
    h.app.ui.preferences = true;
    (h, wire)
}

/// Answer the request out, as the link would, and let the window take it.
fn answer(h: &mut Harness, wire: &Arc<Mutex<Wire>>, reply: Result<Option<AccountInfo>, String>) -> NetRequest {
    let (job, req) = wire.lock().unwrap().out.remove(0);
    wire.lock().unwrap().answers.push(LiveEvent::Net { job, reply: Box::new(NetReply::Account(reply)) });
    h.frames(3);
    req
}

/// Click the field beside `label` and type `text` into it, then Enter.
fn type_into(h: &mut Harness, label: &str, text: &str) {
    let shapes = h.frames(2);
    let at = text_center(&shapes, label);
    h.click(Pos2::new(at.x + 140.0, at.y));
    h.frame(vec![Event::Text(text.into())]);
    for pressed in [true, false] {
        h.frame(vec![Event::Key { key: Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() }]);
    }
    h.frames(2);
}

fn click_text(h: &mut Harness, label: &str) {
    let shapes = h.frames(2);
    h.click(text_center(&shapes, label));
    h.frames(2);
}

#[test]
fn preferences_offer_the_browser_first_and_keep_the_password_folded_away() {
    let (mut h, _) = harness();
    let shapes = h.frames(3);
    for shown in ["Server account", "Not connected", "Server address", "Connect with browser", "Use email and password instead"] {
        assert!(has_text(&shapes, shown), "{shown}");
    }
    for hidden in ["Email", "Password", "Sign in", "Disconnect"] {
        assert!(!has_text(&shapes, hidden), "{hidden} shows before it is needed");
    }
    click_text(&mut h, "Use email and password instead");
    let shapes = h.frames(2);
    for shown in ["Email", "Password", "Sign in"] {
        assert!(has_text(&shapes, shown), "{shown}");
    }
}

#[test]
fn connecting_with_the_browser_runs_the_command_in_the_background_and_shows_who_signed_in() {
    let (mut h, wire) = harness();
    // No address yet: nothing to connect to.
    click_text(&mut h, "Connect with browser");
    assert!(wire.lock().unwrap().out.is_empty());
    type_into(&mut h, "Server address", "reissbrett.example.com");
    assert_eq!(h.app.ui.account.url, "reissbrett.example.com");
    click_text(&mut h, "Connect with browser");
    assert!(h.app.session.waiting_for("account.connect"));
    let shapes = h.frames(2);
    assert!(has_text(&shapes, "Waiting for you to confirm in the browser…") && has_text(&shapes, "Cancel"));
    let req = answer(&mut h, &wire, Ok(Some(ada(false))));
    assert!(matches!(req, NetRequest::Account(AccountReq::Browser { ref server }) if server == "reissbrett.example.com"), "{req:?}");
    let shapes = h.frames(2);
    assert!(has_text(&shapes, "Signed in as Ada (ada@example.com) on https://reissbrett.example.com"));
    assert!(has_text(&shapes, "Disconnect") && !has_text(&shapes, "Connect with browser"), "a signed-in app offers to disconnect, not to connect");
    assert!(!has_text(
        &shapes,
        "Warning: this address uses plain http. Your password and your files travel unencrypted; use https:// if the server has it."
    ));
}

#[test]
fn cancelling_the_wait_signs_out_so_the_link_gives_up_its_listener() {
    let (mut h, wire) = harness();
    type_into(&mut h, "Server address", "reissbrett.example.com");
    click_text(&mut h, "Connect with browser");
    click_text(&mut h, "Cancel");
    assert!(!h.app.session.waiting_for("account.connect"), "the wait is over");
    let asked = wire.lock().unwrap().out.iter().map(|(_, r)| format!("{r:?}")).collect::<Vec<_>>();
    assert!(asked.iter().any(|r| r.contains("Disconnect")), "{asked:?}");
    let shapes = h.frames(2);
    assert!(has_text(&shapes, "Connect with browser") && !has_text(&shapes, "Waiting for you to confirm in the browser…"));
}

#[test]
fn a_failed_sign_in_says_why_in_the_state_line_and_the_form_stays() {
    let (mut h, wire) = harness();
    type_into(&mut h, "Server address", "reissbrett.example.com");
    click_text(&mut h, "Connect with browser");
    answer(&mut h, &wire, Err("the browser sign-in wasn't completed in time".into()));
    let shapes = h.frames(2);
    assert!(has_text(&shapes, "Couldn't connect: the browser sign-in wasn't completed in time"));
    assert!(has_text(&shapes, "Connect with browser"), "and it can be tried again");
}

#[test]
fn the_password_sign_in_sends_the_typed_address_and_login_and_forgets_the_password() {
    let (mut h, wire) = harness();
    type_into(&mut h, "Server address", "https://reissbrett.example.com");
    click_text(&mut h, "Use email and password instead");
    type_into(&mut h, "Email", "ada@example.com");
    type_into(&mut h, "Password", "hunter2hunter2");
    assert_eq!(h.app.ui.account.email, "ada@example.com");
    click_text(&mut h, "Sign in");
    assert!(h.app.session.waiting_for("account.connect"));
    let shapes = h.frames(2);
    assert!(has_text(&shapes, "Signing in…"), "a password sign-in doesn't claim to wait for a browser");
    let req = answer(&mut h, &wire, Ok(Some(ada(false))));
    let NetRequest::Account(AccountReq::Password { server, email, password }) = req else { panic!("not a password sign-in") };
    assert_eq!((server.as_str(), email.as_str(), password.expose()), ("https://reissbrett.example.com", "ada@example.com", "hunter2hunter2"));
    assert!(h.app.ui.account.password.is_empty(), "the typed password is gone from the form once sent");
    assert!(!format!("{:?}", h.app.ui.account).contains("hunter2"));
    assert!(!format!("{:?}", h.app.session.journal).contains("hunter2"));
}

#[test]
fn a_plain_http_address_is_warned_about_in_words_before_and_after_connecting() {
    let (mut h, wire) = harness();
    let warning = "Warning: this address uses plain http. Your password and your files travel unencrypted; use https:// if the server has it.";
    type_into(&mut h, "Server address", "http://nas.local:47900");
    assert!(has_text(&h.frames(2), warning));
    click_text(&mut h, "Connect with browser");
    answer(&mut h, &wire, Ok(Some(ada(true))));
    let shapes = h.frames(2);
    assert!(has_text(&shapes, warning), "the warning stays while signed in over http");
    assert!(has_text(&shapes, "Signed in as Ada (ada@example.com) on http://nas.local:47900"));
}

#[test]
fn disconnect_runs_the_command_and_the_form_comes_back() {
    let (mut h, wire) = harness();
    h.app.session.live.server_account.info = Some(ada(false));
    click_text(&mut h, "Disconnect");
    let req = answer(&mut h, &wire, Ok(None));
    assert!(matches!(req, NetRequest::Account(AccountReq::Disconnect)));
    let shapes = h.frames(2);
    assert!(has_text(&shapes, "Not connected") && has_text(&shapes, "Connect with browser"));
}

#[test]
fn a_script_that_connects_without_a_password_opens_preferences_at_the_account_with_its_address() {
    let (mut h, wire) = harness();
    h.app.ui.preferences = false;
    h.app.run("account.connect", json!({"url": "reissbrett.example.com"}));
    assert!(h.app.ui.preferences, "the window shows where to start");
    assert_eq!(h.app.ui.account.url, "reissbrett.example.com");
    assert!(wire.lock().unwrap().out.is_empty() && wire.lock().unwrap().waited.is_empty(), "no browser, nothing sent");
    assert!(h.app.session.ui_requests.is_empty());
}

// --- what a screen reader gets ------------------------------------------------------------------

fn tree(u: &mut Ui) -> Vec<Node> {
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let out = u.frame_output(vec![]);
    out.platform_output.accesskit_update.expect("an AccessKit update").nodes.into_iter().map(|(_, n)| n).collect()
}

fn find<'a>(nodes: &'a [Node], role: Role, label: &str) -> &'a Node {
    nodes.iter().find(|n| n.role() == role && n.label() == Some(label)).unwrap_or_else(|| panic!("no {role:?} named {label:?}"))
}

#[test]
fn the_section_is_named_for_screen_readers_and_its_state_line_is_a_live_region() {
    let (s, _) = wire();
    let mut u = Ui::new(s);
    u.app.ui.preferences = true;
    u.app.ui.account.requested("reissbrett.example.com");
    u.frame(vec![]);
    let nodes = tree(&mut u);
    // Names start with the visible label; the address field says what it holds.
    let url = find(&nodes, Role::TextInput, "Server address");
    assert_eq!(url.value(), Some("reissbrett.example.com"));
    find(&nodes, Role::Button, "Connect with browser");
    let more = find(&nodes, Role::Button, "Use email and password instead");
    assert_eq!(more.is_expanded(), Some(false), "the fold says whether it is open");
    // The state is a polite live region: a change is read out wherever the keyboard is.
    let state = find(&nodes, Role::Status, "Not connected");
    assert_eq!(state.live(), Some(Live::Polite));

    // Open, the login fields are named too, and the password is dots to a screen reader as well.
    u.app.ui.account.password_open = true;
    u.app.ui.account.password = "hunter2".into();
    let nodes = tree(&mut u);
    assert_eq!(find(&nodes, Role::Button, "Use email and password instead").is_expanded(), Some(true));
    find(&nodes, Role::TextInput, "Email");
    let pw = find(&nodes, Role::TextInput, "Password");
    assert_eq!(pw.value(), Some("•••••••"));
    find(&nodes, Role::Button, "Sign in");

    // Signed in: the same line, new words, still a live region.
    u.app.session.live.server_account.info = Some(ada(false));
    let nodes = tree(&mut u);
    let state = find(&nodes, Role::Status, "Signed in as Ada (ada@example.com) on https://reissbrett.example.com");
    assert_eq!(state.live(), Some(Live::Polite));
    find(&nodes, Role::Button, "Disconnect");
}
