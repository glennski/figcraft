//! Files that belong to accounts, over real sockets: the JSON API (who may ask what), tickets,
//! opening a file over the WebSocket with one, and what a signed-out, changed or removed account
//! can no longer do (including an already open connection).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use reissbrett_collab::message::{Access, ServerMsg};
use reissbrett_collab::{Client, Document};
use serde_json::{Value, json};

use crate::accounts::Accounts;
use crate::config::Config;
use crate::test_util::{Raw, TempDir, config};
use crate::web::util::percent_encode;

const PASSWORD: &str = "correct horse battery";
const OTHER_PASSWORD: &str = "staple stapler stapling";

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&self.body)))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The error code of a JSON error answer.
    fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or_default().to_string()
    }
}

fn send(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&[u8]>, content_type: &str) -> Resp {
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: reissbrett.test\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    if let Some(b) = body {
        s.write_all(b).unwrap();
    }
    let mut bytes = Vec::new();
    s.read_to_end(&mut bytes).unwrap();
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").expect("an HTTP answer");
    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|l| l.split_once(": ")).map(|(n, v)| (n.to_string(), v.to_string())).collect();
    Resp { status, headers, body: bytes[end + 4..].to_vec() }
}

/// A JSON request, signed in as `auth` says (`Bearer fct_…`, or a cookie header's value).
fn api(addr: SocketAddr, method: &str, path: &str, auth: &Auth, body: Option<Value>) -> Resp {
    let mut headers: Vec<(&str, &str)> = Vec::new();
    let value;
    match auth {
        Auth::None => {}
        Auth::Bearer(t) => {
            value = format!("Bearer {t}");
            headers.push(("Authorization", &value));
        }
        Auth::Cookie { cookie, csrf } => {
            headers.push(("Cookie", cookie));
            if let Some(c) = csrf {
                headers.push(("X-CSRF", c));
            }
        }
    }
    let text = body.map(|b| b.to_string());
    send(addr, method, &format!("/api/v1{path}"), &headers, text.as_deref().map(str::as_bytes), "application/json")
}

enum Auth {
    None,
    Bearer(String),
    Cookie { cookie: String, csrf: Option<String> },
}

/// A running server with accounts, and two people on it.
struct Fixture {
    _dir: TempDir,
    cfg: Config,
    server: crate::Running,
    accounts: Accounts,
}

impl Fixture {
    fn new(tweak: impl FnOnce(&mut Config)) -> Fixture {
        let dir = TempDir::new("account-files");
        let mut cfg = Config { accounts: true, data: dir.path().join("data"), ..config(dir.path()) };
        tweak(&mut cfg);
        // Checked often, so a revoked credential is felt within a moment.
        let server = crate::start_checking(&cfg, Some(Duration::from_millis(40))).unwrap();
        // Like `reissbrett-server user add`: another process with its own copy of the files.
        let accounts = Accounts::open(&cfg.data).unwrap();
        accounts.add("Ada", "ada@example.com", PASSWORD, true, crate::store::now()).unwrap();
        accounts.add("Bo", "bo@example.com", PASSWORD, false, crate::store::now()).unwrap();
        Fixture { _dir: dir, cfg, server, accounts }
    }

    fn addr(&self) -> SocketAddr {
        self.server.addr()
    }

    /// An access token for `who` (`POST /session`).
    fn token(&self, who: &str) -> Auth {
        let r = api(self.addr(), "POST", "/session", &Auth::None, Some(json!({"email": format!("{who}@example.com"), "password": PASSWORD})));
        assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
        Auth::Bearer(r.json()["access_token"].as_str().unwrap().to_string())
    }

    fn ada(&self) -> Auth {
        self.token("ada")
    }

    /// A new file for `auth`: its id.
    fn file(&self, auth: &Auth, name: &str) -> String {
        let r = api(self.addr(), "POST", "/files", auth, Some(json!({"name": name})));
        assert_eq!(r.status, 201, "{}", String::from_utf8_lossy(&r.body));
        r.json()["id"].as_str().unwrap().to_string()
    }

    fn ticket(&self, auth: &Auth) -> String {
        let r = api(self.addr(), "GET", "/ws-ticket", auth, None);
        assert_eq!(r.status, 200);
        r.json()["ticket"].as_str().unwrap().to_string()
    }
}

/// What a hello with `token` for `file` is answered with.
fn hello(addr: SocketAddr, file: &str, token: &str) -> (Raw, ServerMsg) {
    let mut raw = Raw::connect(addr);
    raw.send(&Client::hello(file, token, "Test", ""));
    let first = raw.next();
    (raw, first)
}

fn welcomed(m: &ServerMsg) -> bool {
    matches!(m, ServerMsg::Welcome { access: Access::Edit, .. })
}

fn refusal(m: &ServerMsg) -> String {
    match m {
        ServerMsg::Refused { reason } => reason.clone(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn bearer(a: &Auth) -> &str {
    match a {
        Auth::Bearer(t) => t,
        _ => panic!("not a bearer token"),
    }
}

#[test]
fn every_request_but_signing_in_needs_an_account() {
    let fx = Fixture::new(|_| {});
    let any = fx.addr();
    for (method, path) in [
        ("GET", "/me"),
        ("DELETE", "/session"),
        ("GET", "/ws-ticket"),
        ("GET", "/files"),
        ("POST", "/files"),
        ("PATCH", "/files/x"),
        ("DELETE", "/files/x"),
    ] {
        let r = api(any, method, path, &Auth::None, Some(json!({"name": "x"})));
        assert_eq!((r.status, r.error()), (401, "unauthorized".to_string()), "{method} {path}");
        let r = api(any, method, path, &Auth::Bearer("fct_made-up".into()), Some(json!({"name": "x"})));
        assert_eq!((r.status, r.error()), (401, "unauthorized".to_string()), "{method} {path} with a made-up token");
        assert!(r.header("WWW-Authenticate").is_some_and(|h| h.contains("invalid_token")));
    }
    // A refresh token isn't an access token, and nothing else is a route.
    let pair = api(any, "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": PASSWORD}))).json();
    let refresh = Auth::Bearer(pair["refresh_token"].as_str().unwrap().to_string());
    assert_eq!(api(any, "GET", "/me", &refresh, None).status, 401);
    assert_eq!(api(any, "GET", "/nothing", &Auth::None, None).status, 404);
    // Only the API's own prefix is the API's: anything else is the web client's, behind the sign-in.
    let other = send(any, "GET", "/api/v1x/me", &[], None, "");
    assert_eq!((other.status, other.header("Location")), (303, Some("/login?next=%2Fapi%2Fv1x%2Fme")));
    // Errors are JSON with a message a person can read.
    let r = api(any, "GET", "/me", &Auth::None, None);
    assert_eq!(r.header("Content-Type"), Some("application/json"));
    assert!(r.json()["message"].as_str().is_some_and(|m| !m.is_empty()));
}

#[test]
fn tokens_come_for_a_password_rotate_with_a_refresh_and_end_when_signed_out() {
    let fx = Fixture::new(|_| {});
    let addr = fx.addr();
    // A wrong password and an unknown email are told apart by nothing.
    let wrong = api(addr, "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": "not it at all"})));
    let unknown = api(addr, "POST", "/session", &Auth::None, Some(json!({"email": "nobody@example.com", "password": PASSWORD})));
    assert_eq!((wrong.status, wrong.body.clone()), (401, unknown.body.clone()));
    assert_eq!(wrong.error(), "invalid_credentials");
    let r = api(addr, "POST", "/session", &Auth::None, Some(json!({"email": " ADA@example.com", "password": PASSWORD, "client": "desktop"})));
    assert_eq!(r.status, 200);
    let first = r.json();
    assert_eq!(first["account"]["email"], "ada@example.com");
    assert_eq!(first["account"]["admin"], true);
    assert!(first["expires_in"].as_u64().unwrap() > 0 && first.get("password").is_none());
    let access = Auth::Bearer(first["access_token"].as_str().unwrap().to_string());
    let me = api(addr, "GET", "/me", &access, None).json();
    assert_eq!((me["name"].as_str(), me["email"].as_str()), (Some("Ada"), Some("ada@example.com")));
    assert!(me.get("csrf").is_none(), "a bearer token needs no CSRF value");
    // Refreshing hands out a new pair and ends the old one, whole.
    let refreshed = api(addr, "POST", "/session/refresh", &Auth::None, Some(json!({"refresh_token": first["refresh_token"]})));
    assert_eq!(refreshed.status, 200);
    let second = refreshed.json();
    assert_eq!(api(addr, "GET", "/me", &access, None).status, 401, "the old access token ended with its refresh token");
    let again = api(addr, "POST", "/session/refresh", &Auth::None, Some(json!({"refresh_token": first["refresh_token"]})));
    assert_eq!((again.status, again.error()), (401, "invalid_grant".to_string()), "a refresh token is used once");
    let access = Auth::Bearer(second["access_token"].as_str().unwrap().to_string());
    assert_eq!(api(addr, "GET", "/me", &access, None).status, 200);
    // Signing out ends it, and its refresh token with it.
    assert_eq!(api(addr, "DELETE", "/session", &access, None).status, 204);
    assert_eq!(api(addr, "GET", "/me", &access, None).status, 401);
    let late = api(addr, "POST", "/session/refresh", &Auth::None, Some(json!({"refresh_token": second["refresh_token"]})));
    assert_eq!(late.status, 401);
    // The body must be JSON.
    let r = send(addr, "POST", "/api/v1/session", &[], Some(b"email=ada"), "application/x-www-form-urlencoded");
    assert_eq!(r.status, 415);
    let r = send(addr, "POST", "/api/v1/session", &[], Some(b"[1]"), "application/json");
    assert_eq!(r.status, 400);
}

#[test]
fn guessing_a_password_is_slowed_as_at_the_sign_in_page() {
    let fx = Fixture::new(|_| {});
    for _ in 0..5 {
        let r = api(fx.addr(), "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": "wrong wrong wrong"})));
        assert_eq!(r.status, 401);
    }
    // Locked out, even for the right password.
    let r = api(fx.addr(), "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": PASSWORD})));
    assert_eq!((r.status, r.error()), (429, "too_many_attempts".to_string()));
    // Somebody else on the same address is fine until the address itself has failed too often.
    let r = api(fx.addr(), "POST", "/session", &Auth::None, Some(json!({"email": "bo@example.com", "password": PASSWORD})));
    assert_eq!(r.status, 200);
}

/// Sign in through the page's form, as a browser does.
fn browser(fx: &Fixture, email: &str) -> Auth {
    let (cookie, csrf) = browser_parts(fx, email);
    Auth::Cookie { cookie, csrf: Some(csrf) }
}

/// The cookie header a browser signed in through the form sends, and what `GET /me` says the CSRF
/// value is.
fn browser_parts(fx: &Fixture, email: &str) -> (String, String) {
    let page = send(fx.addr(), "GET", "/login", &[], None, "");
    let set = |r: &Resp, name: &str| {
        r.headers
            .iter()
            .filter(|(n, _)| n.eq_ignore_ascii_case("set-cookie"))
            .find_map(|(_, v)| v.strip_prefix(&format!("{name}=")).map(|v| v.split(';').next().unwrap().to_string()))
    };
    let csrf_cookie = set(&page, "reissbrett-csrf").unwrap();
    let text = String::from_utf8_lossy(&page.body).into_owned();
    let at = text.find("name=\"csrf\" value=\"").unwrap() + "name=\"csrf\" value=\"".len();
    let field = text[at..].split('"').next().unwrap().to_string();
    let form = format!("csrf={}&email={}&password={}&next=", percent_encode(&field), percent_encode(email), percent_encode(PASSWORD));
    let cookie = format!("reissbrett-csrf={csrf_cookie}");
    let r = send(fx.addr(), "POST", "/login", &[("Cookie", &cookie)], Some(form.as_bytes()), "application/x-www-form-urlencoded");
    assert_eq!(r.status, 303);
    let session = format!("reissbrett={}", set(&r, "reissbrett").unwrap());
    let me = api(fx.addr(), "GET", "/me", &Auth::Cookie { cookie: session.clone(), csrf: None }, None).json();
    (session, me["csrf"].as_str().unwrap().to_string())
}

#[test]
fn a_browser_session_works_with_its_csrf_value_and_only_from_the_same_site() {
    let fx = Fixture::new(|_| {});
    let (cookie, csrf) = browser_parts(&fx, "ada@example.com");
    let addr = fx.addr();
    let without = Auth::Cookie { cookie: cookie.clone(), csrf: None };
    let with = Auth::Cookie { cookie: cookie.clone(), csrf: Some(csrf.clone()) };
    // Reading needs only the cookie; changing needs the value too.
    assert_eq!(api(addr, "GET", "/files", &without, None).status, 200);
    let r = api(addr, "POST", "/files", &without, Some(json!({"name": "Mine"})));
    assert_eq!((r.status, r.error()), (403, "csrf".to_string()));
    let wrong = Auth::Cookie { cookie: cookie.clone(), csrf: Some("0".repeat(csrf.len())) };
    assert_eq!(api(addr, "POST", "/files", &wrong, Some(json!({"name": "Mine"}))).status, 403);
    assert_eq!(api(addr, "POST", "/files", &with, Some(json!({"name": "Mine"}))).status, 201);
    // A request another site started is refused, whatever it carries.
    let r = send(
        addr,
        "POST",
        "/api/v1/files",
        &[("Cookie", &cookie), ("X-CSRF", &csrf), ("Sec-Fetch-Site", "cross-site")],
        Some(b"{\"name\":\"x\"}"),
        "application/json",
    );
    assert_eq!(r.status, 403);
    let r = send(addr, "GET", "/api/v1/ws-ticket", &[("Cookie", &cookie), ("Sec-Fetch-Site", "cross-site")], None, "");
    assert_eq!(r.status, 403);
    let r = send(addr, "GET", "/api/v1/ws-ticket", &[("Cookie", &cookie), ("Sec-Fetch-Site", "same-origin")], None, "");
    assert_eq!(r.status, 200);
    // Signing out ends the session and clears the cookie.
    let r = api(addr, "DELETE", "/session", &with, None);
    assert_eq!(r.status, 204);
    assert!(r.header("Set-Cookie").is_some_and(|c| c.contains("Max-Age=0")));
    assert_eq!(api(addr, "GET", "/files", &without, None).status, 401);
}

#[test]
fn an_account_lists_makes_renames_and_removes_its_own_files_only() {
    let fx = Fixture::new(|c| c.max_account_files = 3);
    let (addr, ada, bo) = (fx.addr(), fx.token("ada"), fx.token("bo"));
    assert_eq!(api(addr, "GET", "/files", &ada, None).json(), json!([]));
    let made = api(addr, "POST", "/files", &ada, Some(json!({"name": "  Moodboard\n"})));
    assert_eq!(made.status, 201);
    let file = made.json();
    let id = file["id"].as_str().unwrap().to_string();
    assert_eq!((file["name"].as_str(), file["shared"].as_bool()), (Some("Moodboard"), Some(false)));
    assert!(file["bytes"].as_u64().unwrap() > 0 && file["updated"].as_u64().unwrap() > 1_700_000_000);
    // A name is optional.
    let plain = api(addr, "POST", "/files", &ada, Some(json!({}))).json();
    assert_eq!(plain["name"], "Untitled");
    let list = api(addr, "GET", "/files", &ada, None).json();
    let ids: Vec<&str> = list.as_array().unwrap().iter().map(|f| f["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&id.as_str()));
    // Bo sees none of it, and can neither rename nor remove it: it is as if it weren't there.
    assert_eq!(api(addr, "GET", "/files", &bo, None).json(), json!([]));
    for r in
        [api(addr, "PATCH", &format!("/files/{id}"), &bo, Some(json!({"name": "Mine"}))), api(addr, "DELETE", &format!("/files/{id}"), &bo, None)]
    {
        assert_eq!((r.status, r.error()), (404, "not_found".to_string()));
    }
    assert_eq!(api(addr, "PATCH", "/files/not-a-file", &ada, Some(json!({"name": "x"}))).status, 404);
    // Renaming.
    let r = api(addr, "PATCH", &format!("/files/{id}"), &ada, Some(json!({"name": "Moodboard v2"})));
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["name"], "Moodboard v2");
    let r = api(addr, "PATCH", &format!("/files/{id}"), &ada, Some(json!({"name": "   "})));
    assert_eq!((r.status, r.error()), (400, "refused".to_string()));
    assert!(api(addr, "GET", "/files", &ada, None).json().as_array().unwrap().iter().any(|f| f["name"] == "Moodboard v2"));
    // The most one account keeps.
    api(addr, "POST", "/files", &ada, Some(json!({"name": "Third"})));
    let r = api(addr, "POST", "/files", &ada, Some(json!({"name": "Fourth"})));
    assert_eq!((r.status, r.error()), (409, "limit_reached".to_string()));
    assert_eq!(api(addr, "POST", "/files", &bo, Some(json!({"name": "Bo's"}))).status, 201, "the limit is per account");
    // Removing frees the place, and the file is gone for good.
    assert_eq!(api(addr, "DELETE", &format!("/files/{id}"), &ada, None).status, 204);
    assert_eq!(api(addr, "DELETE", &format!("/files/{id}"), &ada, None).status, 404);
    assert_eq!(api(addr, "POST", "/files", &ada, Some(json!({"name": "Fourth"}))).status, 201);
    assert!(!fx.cfg.data.join("files").join(&id).exists(), "the folder is deleted");
}

#[test]
fn a_file_opens_with_a_ticket_once_and_only_for_its_account() {
    let fx = Fixture::new(|_| {});
    let (addr, ada, bo) = (fx.addr(), fx.token("ada"), fx.token("bo"));
    let id = fx.file(&ada, "Mine");
    // Ada's ticket opens it, once.
    let ticket = fx.ticket(&ada);
    assert!(ticket.starts_with("fcw_"));
    let (_conn, first) = hello(addr, &id, &format!("acct.{ticket}"));
    assert!(welcomed(&first), "{first:?}");
    let (_c, again) = hello(addr, &id, &format!("acct.{ticket}"));
    assert!(refusal(&again).contains("isn't valid"), "a ticket is used up: {again:?}");
    // Her access token opens it as well, as often as it lives.
    let token = bearer(&ada);
    let (_c2, by_token) = hello(addr, &id, &format!("acct.{token}"));
    assert!(welcomed(&by_token));
    let (_c3, twice) = hello(addr, &id, &format!("acct.{token}"));
    assert!(welcomed(&twice));
    // Bo's credentials don't, and say the same as for a file that isn't there.
    let (_c4, theirs) = hello(addr, &id, &format!("acct.{}", fx.ticket(&bo)));
    let missing = hello(addr, "no-such-file-at-all", &format!("acct.{}", fx.ticket(&bo))).1;
    assert_eq!(refusal(&theirs), refusal(&missing));
    let (_c5, theirs) = hello(addr, &id, &format!("acct.{}", bearer(&bo)));
    assert!(refusal(&theirs).contains("isn't on the server"));
    // Neither does a session cookie's value, a refresh token or nonsense, nor no prefix at all.
    let r = api(addr, "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": PASSWORD}))).json();
    for token in [r["refresh_token"].as_str().unwrap(), "fcs_whatever", "nonsense", ""] {
        let (_c, m) = hello(addr, &id, &format!("acct.{token}"));
        assert!(refusal(&m).contains("isn't valid"), "{token}: {m:?}");
        let (_c, m) = hello(addr, &id, token);
        assert!(refusal(&m).contains("isn't valid"), "{token} without the prefix: {m:?}");
    }
}

#[test]
fn what_is_edited_over_an_account_connection_is_kept() {
    let fx = Fixture::new(|_| {});
    let (addr, ada) = (fx.addr(), fx.ada());
    let id = fx.file(&ada, "Kept");
    let (mut raw, welcome) = hello(addr, &id, &format!("acct.{}", fx.ticket(&ada)));
    let mut client = Client::join(welcome).unwrap();
    let mut doc = client.document().clone();
    let page = doc.first_page().unwrap();
    let rect = doc.create(page, reissbrett_doc::NodeKind::Rectangle, "Card", 0.0, 0.0, 100.0, 60.0).unwrap();
    raw.send(&client.edit(&doc).unwrap().unwrap());
    loop {
        if let ServerMsg::Changes(_) = raw.next() {
            break;
        }
    }
    drop(raw);
    // Back on a fresh ticket, it is there.
    let (_raw, again) = hello(addr, &id, &format!("acct.{}", fx.ticket(&ada)));
    let client = Client::join(again).unwrap();
    assert!(client.document().contains(rect));
}

/// Connect Ada to a file of hers, and say when something has cut her off.
fn connected(fx: &Fixture) -> (Raw, String) {
    let ada = fx.ada();
    let id = fx.file(&ada, "Open");
    let ticket = fx.ticket(&ada);
    let (raw, first) = hello(fx.addr(), &id, &format!("acct.{ticket}"));
    assert!(welcomed(&first));
    (raw, id)
}

#[test]
fn signing_out_cuts_the_connection_that_credential_opened() {
    let fx = Fixture::new(|_| {});
    let auth = browser(&fx, "ada@example.com");
    let id = fx.file(&auth, "Open");
    let (mut raw, first) = hello(fx.addr(), &id, &format!("acct.{}", fx.ticket(&auth)));
    assert!(welcomed(&first));
    // Another sign-in's connection isn't touched.
    let other = fx.ada();
    let (mut kept, first) = hello(fx.addr(), &id, &format!("acct.{}", fx.ticket(&other)));
    assert!(welcomed(&first));
    assert_eq!(api(fx.addr(), "DELETE", "/session", &auth, None).status, 204);
    assert!(raw.closed_within(Duration::from_secs(5)), "still connected after signing out");
    assert!(!kept.closed_within(Duration::from_millis(500)), "someone else's connection was cut");
    // And no new ticket nor hello comes of it.
    assert_eq!(api(fx.addr(), "GET", "/ws-ticket", &auth, None).status, 401);
}

#[test]
fn a_connection_through_an_access_token_stays_through_a_refresh_and_goes_with_its_end() {
    let fx = Fixture::new(|_| {});
    let r = api(fx.addr(), "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": PASSWORD}))).json();
    let access = Auth::Bearer(r["access_token"].as_str().unwrap().to_string());
    let id = fx.file(&access, "Open");
    let (mut raw, first) = hello(fx.addr(), &id, &format!("acct.{}", bearer(&access)));
    assert!(welcomed(&first));
    let next = api(fx.addr(), "POST", "/session/refresh", &Auth::None, Some(json!({"refresh_token": r["refresh_token"]}))).json();
    assert!(!raw.closed_within(Duration::from_millis(600)), "a refresh cut the connection");
    let access = Auth::Bearer(next["access_token"].as_str().unwrap().to_string());
    assert_eq!(api(fx.addr(), "DELETE", "/session", &access, None).status, 204);
    assert!(raw.closed_within(Duration::from_secs(5)));
}

#[test]
fn a_new_password_ends_what_was_signed_in_before_it_and_cuts_its_connections() {
    let fx = Fixture::new(|_| {});
    let (mut raw, id) = connected(&fx);
    let old = fx.ada();
    let old_cookie = browser(&fx, "ada@example.com");
    let ticket = fx.ticket(&old);
    let pair = api(fx.addr(), "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": PASSWORD}))).json();
    // `reissbrett-server user passwd`, in another process.
    fx.accounts.set_password("ada@example.com", OTHER_PASSWORD).unwrap();
    assert!(raw.closed_within(Duration::from_secs(5)), "the connection outlived the old password");
    for auth in [&old, &old_cookie] {
        assert_eq!(api(fx.addr(), "GET", "/me", auth, None).status, 401);
        assert_eq!(api(fx.addr(), "GET", "/files", auth, None).status, 401);
    }
    let r = api(fx.addr(), "POST", "/session/refresh", &Auth::None, Some(json!({"refresh_token": pair["refresh_token"]})));
    assert_eq!(r.status, 401, "the refresh token of before the password changed");
    let (_c, m) = hello(fx.addr(), &id, &format!("acct.{ticket}"));
    assert!(refusal(&m).contains("isn't valid"), "a ticket made before the password changed");
    // The new one signs in, and the file is still hers.
    let r = api(fx.addr(), "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": OTHER_PASSWORD})));
    assert_eq!(r.status, 200);
    let access = Auth::Bearer(r.json()["access_token"].as_str().unwrap().to_string());
    assert_eq!(api(fx.addr(), "GET", "/files", &access, None).json().as_array().unwrap().len(), 1);
}

#[test]
fn removing_the_account_or_the_file_cuts_its_connections() {
    let fx = Fixture::new(|_| {});
    let (mut raw, _) = connected(&fx);
    fx.accounts.remove("ada@example.com").unwrap();
    assert!(raw.closed_within(Duration::from_secs(5)), "the connection outlived its account");
    let fx = Fixture::new(|_| {});
    let (mut raw, id) = connected(&fx);
    let ada = fx.ada();
    assert_eq!(api(fx.addr(), "DELETE", &format!("/files/{id}"), &ada, None).status, 204);
    assert!(raw.closed_within(Duration::from_secs(5)), "the connection outlived its file");
    let (_c, m) = hello(fx.addr(), &id, &format!("acct.{}", fx.ticket(&ada)));
    assert!(refusal(&m).contains("isn't on the server"));
}

#[test]
fn files_made_without_accounts_work_as_they_did() {
    // Published the way the app does, with the server key: edit and view links, no account.
    let dir = TempDir::new("account-files-plain");
    let mut store = crate::store::Store::open(dir.path(), config(dir.path()).store()).unwrap();
    let snapshot = reissbrett_collab::Replica::new(Document::new("Plain")).snapshot().unwrap();
    let (info, edit, view) = store.publish("Plain", &snapshot).unwrap();
    drop(store);
    // A server over the same files gets them without an account; nobody's list has them and no
    // account's credential opens them, while their links still do.
    let cfg = Config { accounts: true, data: dir.path().to_path_buf(), ..config(dir.path()) };
    let server = crate::start(&cfg).unwrap();
    let accounts = Accounts::open(dir.path()).unwrap();
    accounts.add("Ada", "ada@example.com", PASSWORD, true, crate::store::now()).unwrap();
    let r = api(server.addr(), "POST", "/session", &Auth::None, Some(json!({"email": "ada@example.com", "password": PASSWORD})));
    let ada = Auth::Bearer(r.json()["access_token"].as_str().unwrap().to_string());
    assert_eq!(api(server.addr(), "GET", "/files", &ada, None).json(), json!([]));
    let (_c, m) = hello(server.addr(), &info.id, &format!("acct.{}", bearer(&ada)));
    assert!(refusal(&m).contains("isn't on the server"));
    let (_c, m) = hello(server.addr(), &info.id, &edit.token);
    assert!(welcomed(&m));
    let (_c, m) = hello(server.addr(), &info.id, &view.token);
    assert!(matches!(m, ServerMsg::Welcome { access: Access::View, .. }));
}
