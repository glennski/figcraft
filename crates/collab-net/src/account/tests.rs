//! The server account client against a small stub server on the hub's HTTP port: the password and
//! the browser sign-ins end to end, how a sign-in is kept and renewed (the refresh token is
//! replaced each time), what is written to disk, and the loopback listener on its own.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reissbrett_engine::account::{AccountReq, Secret};
use serde_json::{Value, json};

use super::address::{ServerUrl, decode, encode};
use super::loopback::Loopback;
use super::{Accounts, Opener, pkce};
use crate::hub::{Admission, Backend, Closing, Hosting, HttpRequest, HttpResponse, HttpService};
use crate::net::NetLimits;

const EMAIL: &str = "ada@example.com";
const PASSWORD: &str = "correct horse battery staple";

// --- addresses ------------------------------------------------------------------------------

#[test]
fn what_people_type_becomes_one_origin() {
    let ok = |input: &str| ServerUrl::parse(input).unwrap().origin().to_string();
    assert_eq!(ok("reissbrett.example.com"), "https://reissbrett.example.com");
    assert_eq!(ok("  Reissbrett.Example.com:8443/ "), "https://reissbrett.example.com:8443");
    assert_eq!(ok("https://reissbrett.example.com/login?next=/x#y"), "https://reissbrett.example.com");
    assert_eq!(ok("https://reissbrett.example.com:443"), "https://reissbrett.example.com");
    assert_eq!(ok("http://nas.local:47900"), "http://nas.local:47900");
    assert_eq!(ok("http://nas.local:80"), "http://nas.local");
    // This machine needs no certificate to be tried out.
    assert_eq!(ok("localhost:47900"), "http://localhost:47900");
    assert_eq!(ok("127.0.0.1:47900"), "http://127.0.0.1:47900");
    assert_eq!(ok("[::1]:47900"), "http://[::1]:47900");
    assert_eq!(ok("https://localhost:47900"), "https://localhost:47900");
    // The address Preferences keep for online sharing names the same server.
    assert_eq!(ok("wss://collab.example.com/"), "https://collab.example.com");
    assert_eq!(ok("ws://127.0.0.1:47900/"), "http://127.0.0.1:47900");
    assert!(ServerUrl::parse("http://x.test").unwrap().is_plain_http());
    assert!(!ServerUrl::parse("x.test").unwrap().is_plain_http());
}

#[test]
fn addresses_that_cant_be_a_server_are_refused() {
    for bad in [
        "",
        "   ",
        "https://",
        "ftp://example.com",
        "user:secret@example.com",
        "https://user@example.com",
        "example.com:0",
        "example.com:99999",
        "example.com:port",
        "exa mple.com",
        "ex\u{e4}mple.com",
        "-example.com",
        "[::1",
        "[zz]:80",
        "a:b:c",
    ] {
        assert!(ServerUrl::parse(bad).is_err(), "{bad:?} was taken");
    }
    // The refusal never repeats a password that was typed into the address.
    let err = ServerUrl::parse("https://ada:hunter2@example.com").unwrap_err();
    assert!(!err.contains("hunter2"), "{err}");
}

#[test]
fn query_text_round_trips() {
    for s in ["abc", "a b&c=d/e?f", "ü€", "%41", "state+plus"] {
        assert_eq!(decode(&encode(s)), s);
    }
    assert_eq!(decode("a+b%20c%zz"), "a b c%zz");
}

// --- PKCE -------------------------------------------------------------------------------------

#[test]
fn pkce_matches_the_rfc_7636_appendix_b_vector() {
    assert_eq!(pkce::challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
}

#[test]
fn verifiers_and_states_are_long_url_safe_and_new_each_time() {
    let (a, b) = (pkce::verifier().unwrap(), pkce::verifier().unwrap());
    assert_ne!(a, b);
    // RFC 7636: 43 to 128 characters of the unreserved set.
    assert!((43..=128).contains(&a.len()));
    assert!(a.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._~".contains(&c)));
    assert_ne!(pkce::state().unwrap(), pkce::state().unwrap());
}

// --- the loopback listener -----------------------------------------------------------------

/// `GET target` on `addr`; the answer's status line and body.
fn get(addr: SocketAddr, target: &str) -> (String, String) {
    send(addr, &format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"))
}

fn send(addr: SocketAddr, raw: &str) -> (String, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out.lines().next().unwrap_or_default().to_string();
    (status, out.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

fn listener_addr(l: &Loopback) -> SocketAddr {
    l.redirect_uri().strip_prefix("http://").unwrap().strip_suffix("/callback").unwrap().parse().unwrap()
}

#[test]
fn the_listener_takes_only_the_callback_with_its_state_and_ignores_the_rest() {
    let l = Loopback::bind().unwrap();
    let addr = listener_addr(&l);
    assert!(l.redirect_uri().starts_with("http://127.0.0.1:"), "the redirect stays on this machine");
    let waiter = std::thread::spawn(move || l.wait("the-state", Duration::from_secs(20), || false));
    // Another path, another method, no state, a wrong state, a state without a code: all
    // answered, none of them ends the wait or hands over a code.
    assert!(get(addr, "/favicon.ico").0.contains("404"));
    assert!(get(addr, "/other?code=x&state=the-state").0.contains("404"));
    assert!(send(addr, "POST /callback?code=x&state=the-state HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n").0.contains("405"));
    assert!(get(addr, "/callback?code=evil").0.contains("400"));
    assert!(get(addr, "/callback?code=evil&state=another").0.contains("400"));
    assert!(get(addr, "/callback?code=evil&state=the-state-").0.contains("400"));
    assert!(get(addr, "/callback?state=the-state").0.contains("400"));
    assert!(send(addr, "garbage\r\n\r\n").0.starts_with("HTTP/1.1 4"));
    assert!(!waiter.is_finished(), "a stray request ended the sign-in");
    // The right one: its code, and a page that says to close the window.
    let (status, page) = get(addr, "/callback?code=a%2Bb%3D&state=the-state");
    assert!(status.contains("200"), "{status}");
    assert!(page.contains("You can close this window"), "{page}");
    assert_eq!(waiter.join().unwrap(), Ok("a+b=".to_string()));
}

#[test]
fn the_listener_goes_away_after_one_callback() {
    let l = Loopback::bind().unwrap();
    let addr = listener_addr(&l);
    let waiter = std::thread::spawn(move || l.wait("s", Duration::from_secs(20), || false));
    assert!(get(addr, "/callback?code=first&state=s").0.contains("200"));
    assert_eq!(waiter.join().unwrap(), Ok("first".to_string()));
    // Nothing listens any more: a second callback has nobody to take it.
    assert!(TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_err());
}

#[test]
fn a_declined_sign_in_ends_the_wait_with_a_reason_and_a_page_without_the_reason_in_it() {
    let l = Loopback::bind().unwrap();
    let addr = listener_addr(&l);
    let waiter = std::thread::spawn(move || l.wait("s", Duration::from_secs(20), || false));
    let (_, page) = get(addr, "/callback?error=access_denied&state=s");
    assert!(!page.contains("access_denied"), "text from the URL is not echoed into the page");
    let err = waiter.join().unwrap().unwrap_err();
    assert!(err.contains("access_denied"), "{err}");
}

#[test]
fn the_wait_ends_at_its_deadline_and_when_cancelled() {
    let started = std::time::Instant::now();
    let err = Loopback::bind().unwrap().wait("s", Duration::from_millis(150), || false).unwrap_err();
    assert!(err.contains("in time"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(10));
    let err = Loopback::bind().unwrap().wait("s", Duration::from_secs(60), || true).unwrap_err();
    assert!(err.contains("cancelled"), "{err}");
}

#[test]
fn a_connection_that_says_nothing_doesnt_hold_the_sign_in_hostage() {
    let l = Loopback::bind().unwrap();
    let addr = listener_addr(&l);
    let waiter = std::thread::spawn(move || l.wait("s", Duration::from_secs(30), || false));
    let _mute = TcpStream::connect(addr).unwrap();
    // The real callback waits behind it for the head timeout at most.
    assert!(get(addr, "/callback?code=c&state=s").0.contains("200"));
    assert_eq!(waiter.join().unwrap(), Ok("c".to_string()));
}

// --- the stub server ---------------------------------------------------------------------------

#[derive(Default)]
struct Seen {
    /// `METHOD path` of every request, in order.
    requests: Vec<String>,
    valid_access: HashSet<String>,
    valid_refresh: HashSet<String>,
    issued: u32,
    /// What the browser flow asked: the challenge, the redirect, and the code handed out.
    challenge: Option<String>,
    redirect: Option<String>,
    code: Option<String>,
    /// Every request is answered with a redirect.
    redirecting: bool,
    /// The refresh endpoint refuses every token.
    refusing_refresh: bool,
    /// The refresh tokens that were presented, in order.
    refreshed_with: Vec<String>,
    /// Request bodies, to look for secrets in.
    bodies: Vec<String>,
}

struct Stub(Mutex<Seen>);

struct Nobody;

impl Backend for Nobody {
    fn admit(&mut self, _file: &str, _token: &str) -> Result<Admission, String> {
        Err("no".into())
    }

    fn open(&mut self, _file: &str) -> Result<reissbrett_collab::Server, String> {
        Err("no".into())
    }

    fn closing(&self) -> Closing {
        Closing::Ended
    }
}

fn json_reply(status: u16, v: Value) -> HttpResponse {
    HttpResponse::new(status, "application/json", v.to_string())
}

impl Stub {
    fn pair(&self, s: &mut Seen, with_account: bool) -> Value {
        s.issued += 1;
        let (access, refresh) = (format!("fct_access{}", s.issued), format!("fcr_refresh{}", s.issued));
        s.valid_access.insert(access.clone());
        s.valid_refresh.insert(refresh.clone());
        let mut v = json!({"access_token": access, "refresh_token": refresh, "expires_in": 3600, "token_type": "Bearer"});
        if with_account {
            v["account"] = json!({"id": "a1", "name": "Ada", "email": EMAIL});
        }
        v
    }
}

impl HttpService for Stub {
    fn handle(&self, req: HttpRequest) -> HttpResponse {
        let mut s = self.0.lock().unwrap();
        s.requests.push(format!("{} {}", req.method, req.path));
        s.bodies.push(String::from_utf8_lossy(&req.body).into_owned());
        if s.redirecting {
            return HttpResponse::new(301, "text/plain", "").with("Location", "https://elsewhere.example/");
        }
        let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
        let bearer = req.header("Authorization").and_then(|h| h.strip_prefix("Bearer ")).map(str::to_string);
        let authed = bearer.as_ref().is_some_and(|t| s.valid_access.contains(t));
        let denied = || json_reply(401, json!({"error": "invalid_token", "message": "Sign in again"}));
        match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/api/v1/session") => {
                if body["email"] == EMAIL && body["password"] == PASSWORD {
                    json_reply(200, self.pair(&mut s, true))
                } else {
                    json_reply(401, json!({"error": "invalid_credentials", "message": "Wrong email or password"}))
                }
            }
            ("POST", "/api/v1/session/refresh") => {
                let token = body["refresh_token"].as_str().unwrap_or_default().to_string();
                s.refreshed_with.push(token.clone());
                // A refresh token works once: it is replaced by the pair that answers it.
                if s.refusing_refresh || !s.valid_refresh.remove(&token) {
                    return denied();
                }
                json_reply(200, self.pair(&mut s, true))
            }
            ("POST", "/oauth/token") => {
                let form: Vec<(String, String)> =
                    String::from_utf8_lossy(&req.body).split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect();
                let field = |k: &str| form.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
                let proven = s.challenge.as_deref() == Some(pkce::challenge(&field("code_verifier")).as_str());
                let good = field("grant_type") == "authorization_code"
                    && field("client_id") == "reissbrett-desktop"
                    && s.code.as_deref() == Some(field("code").as_str())
                    && s.redirect.as_deref() == Some(field("redirect_uri").as_str())
                    && proven;
                if good {
                    s.code = None;
                    // The token endpoint doesn't name the account: the client asks `/me`.
                    json_reply(200, self.pair(&mut s, false))
                } else {
                    json_reply(400, json!({"error": "invalid_grant", "error_description": "The code or its verifier is wrong"}))
                }
            }
            ("GET", "/api/v1/me") if authed => json_reply(200, json!({"id": "a1", "name": "Ada", "email": EMAIL, "admin": true})),
            ("GET", "/api/v1/files") if authed => json_reply(
                200,
                json!([
                    {"id": "f1", "name": "Poster", "bytes": 1200, "updated": 1_700_000_000u64, "shared": false},
                    {"id": "f2", "name": "Logo", "bytes": 34, "updated": 1_700_000_100u64, "shared": true},
                    {"name": "has no id"}
                ]),
            ),
            ("DELETE", "/api/v1/session") if authed => {
                if let Some(t) = bearer {
                    s.valid_access.remove(&t);
                }
                HttpResponse::new(204, "text/plain", "")
            }
            ("GET" | "DELETE", _) => denied(),
            _ => json_reply(404, json!({"error": "not_found", "message": "No such route"})),
        }
    }
}

struct Server {
    hosting: Hosting,
    stub: Arc<Stub>,
}

impl Server {
    fn start() -> Self {
        let stub = Arc::new(Stub(Mutex::new(Seen::default())));
        let hosting = Hosting::serve_with_http(TcpListener::bind("127.0.0.1:0").unwrap(), Nobody, NetLimits::default(), stub.clone()).unwrap();
        Server { hosting, stub }
    }

    /// The address a person would type.
    fn url(&self) -> String {
        format!("http://{}", self.hosting.addr())
    }

    fn seen<R>(&self, f: impl FnOnce(&mut Seen) -> R) -> R {
        f(&mut self.stub.0.lock().unwrap())
    }

    fn count(&self, what: &str) -> usize {
        self.seen(|s| s.requests.iter().filter(|r| *r == what).count())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.hosting.stop();
    }
}

/// A folder for the saved sign-in.
fn store_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("reissbrett-account-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("account.json")
}

fn password(url: &str, pw: &str) -> AccountReq {
    AccountReq::Password { server: url.into(), email: EMAIL.into(), password: Secret::new(pw) }
}

/// An opener that plays the browser: it reads the authorize URL, lets the stub issue a code for
/// it, and sends the redirect back to the listener (from another thread: the listener starts
/// waiting only after the opener returns). `asked` gets the URL; `state_of` is the state the
/// "browser" comes back with.
fn browser(server: &Arc<Server>, asked: Arc<Mutex<Vec<String>>>, state_of: fn(&str) -> String) -> Opener {
    let server = server.clone();
    Arc::new(move |url: &str| {
        asked.lock().unwrap().push(url.to_string());
        let query = url.split_once('?').unwrap().1;
        let q = |k: &str| query.split('&').filter_map(|kv| kv.split_once('=')).find(|(n, _)| *n == k).map(|(_, v)| decode(v)).unwrap_or_default();
        let redirect = q("redirect_uri");
        server.seen(|s| {
            s.challenge = Some(q("code_challenge"));
            s.redirect = Some(redirect.clone());
            s.code = Some("the-code".into());
        });
        let target = format!("/callback?code=the-code&state={}", encode(&state_of(&q("state"))));
        let addr: SocketAddr = redirect.strip_prefix("http://").unwrap().strip_suffix("/callback").unwrap().parse().unwrap();
        std::thread::spawn(move || {
            get(addr, &target);
        });
        true
    })
}

// --- signing in with a password -----------------------------------------------------------

#[test]
fn a_password_sign_in_names_the_account_keeps_only_the_refresh_token_and_forgets_the_password() {
    let server = Server::start();
    let path = store_path("password");
    let accounts = Accounts::new(Some(path.clone()), None);
    let info = accounts.handle(password(&server.url(), PASSWORD)).unwrap().expect("signed in");
    assert_eq!((info.name.as_str(), info.email.as_str()), ("Ada", EMAIL));
    assert_eq!(info.server, server.url());
    assert!(info.plain_http, "http is said to be unencrypted");
    // The files were counted for the status line (the one without an id is no file).
    assert_eq!(info.files, Some(2));
    assert_eq!(accounts.info(), Some(info));

    let kept = std::fs::read_to_string(&path).unwrap();
    let kept_json: Value = serde_json::from_str(&kept).unwrap();
    let issued = server.seen(|s| s.issued);
    assert_eq!(kept_json["refreshToken"], format!("fcr_refresh{issued}"));
    assert!(!kept.contains("fct_"), "an access token reached the disk: {kept}");
    assert!(!kept.contains(PASSWORD), "the password reached the disk");
    assert_eq!(kept_json.as_object().unwrap().len(), 5, "server, refresh token, the account's id, name, email and nothing else: {kept}");
    let leftovers =
        std::fs::read_dir(path.parent().unwrap()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp")).count();
    assert_eq!(leftovers, 0, "no temporary file is left");
}

#[test]
fn a_wrong_password_says_so_without_repeating_it_and_keeps_nothing() {
    let server = Server::start();
    let path = store_path("wrong");
    let accounts = Accounts::new(Some(path.clone()), None);
    let err = accounts.handle(password(&server.url(), "not-the-password")).unwrap_err();
    assert!(err.contains("Wrong email or password") && err.contains("check the email and password"), "{err}");
    assert!(!err.contains("not-the-password"));
    assert!(accounts.info().is_none());
    assert!(!path.exists());
}

#[test]
fn an_address_that_cant_be_reached_or_redirects_is_explained_without_the_password() {
    let server = Server::start();
    let accounts = Accounts::new(None, None);
    let err = accounts.handle(password("http://127.0.0.1:1", PASSWORD)).unwrap_err();
    assert!(err.contains("couldn't reach 127.0.0.1:1") && !err.contains(PASSWORD), "{err}");
    // A redirect is not followed: the password isn't sent where the person didn't type.
    server.seen(|s| s.redirecting = true);
    let err = accounts.handle(password(&server.url(), PASSWORD)).unwrap_err();
    assert!(err.contains("another address"), "{err}");
    assert!(accounts.info().is_none());
    let err = accounts.handle(password("not a server", PASSWORD)).unwrap_err();
    assert!(!err.contains(PASSWORD), "{err}");
}

// --- signing in with the browser -----------------------------------------------------------

#[test]
fn a_browser_sign_in_asks_for_the_scopes_proves_the_code_with_pkce_and_keeps_only_the_refresh_token() {
    let server = Arc::new(Server::start());
    let path = store_path("browser");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let accounts = Accounts::new(Some(path.clone()), Some(browser(&server, asked.clone(), |s| s.to_string())));
    let info = accounts.handle(AccountReq::Browser { server: server.url() }).unwrap().expect("signed in");
    assert_eq!((info.name.as_str(), info.email.as_str()), ("Ada", EMAIL), "named by /me: the token endpoint doesn't say");

    let url = asked.lock().unwrap().pop().unwrap();
    assert!(url.starts_with(&format!("{}/oauth/authorize?", server.url())), "{url}");
    for want in [
        "response_type=code",
        "client_id=reissbrett-desktop",
        "scope=files%20mcp",
        "code_challenge_method=S256",
        "redirect_uri=http%3A%2F%2F127.0.0.1%3A",
    ] {
        assert!(url.contains(want), "{want} is missing from {url}");
    }
    // The verifier itself never went in the URL, only its challenge.
    let sent = server.seen(|s| s.bodies.iter().find(|b| b.contains("code_verifier")).cloned()).unwrap();
    let verifier = sent.split('&').find_map(|kv| kv.strip_prefix("code_verifier=")).unwrap().to_string();
    assert!(!url.contains(&verifier));
    assert_eq!(server.count("POST /oauth/token"), 1);
    assert_eq!(server.count("GET /api/v1/me"), 1);

    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(!kept.contains("fct_") && !kept.contains("the-code") && !kept.contains(&verifier), "{kept}");
    assert!(kept.contains("fcr_refresh"), "the refresh token is what is kept");
}

#[test]
fn a_callback_for_another_sign_in_doesnt_sign_the_app_in() {
    let server = Arc::new(Server::start());
    let asked = Arc::new(Mutex::new(Vec::new()));
    // The "browser" comes back with a state this sign-in never made.
    let accounts = Accounts::with_wait(None, Some(browser(&server, asked, |s| format!("{s}x"))), Duration::from_millis(600));
    let err = accounts.handle(AccountReq::Browser { server: server.url() }).unwrap_err();
    assert!(err.contains("in time"), "{err}");
    assert!(accounts.info().is_none());
    assert_eq!(server.count("POST /oauth/token"), 0, "the code of a stranger was not exchanged");
}

#[test]
fn the_browser_sign_in_gives_up_and_says_why_when_it_cant_open_or_isnt_answered() {
    let server = Server::start();
    let err = Accounts::new(None, None).handle(AccountReq::Browser { server: server.url() }).unwrap_err();
    assert!(err.contains("email and password"), "no browser to open: {err}");
    let refuses: Opener = Arc::new(|_| false);
    let err = Accounts::new(None, Some(refuses)).handle(AccountReq::Browser { server: server.url() }).unwrap_err();
    assert!(err.contains("couldn't open the browser"), "{err}");
    let silent: Opener = Arc::new(|_| true);
    let err = Accounts::with_wait(None, Some(silent), Duration::from_millis(100)).handle(AccountReq::Browser { server: server.url() }).unwrap_err();
    assert!(err.contains("in time"), "{err}");
}

#[test]
fn disconnecting_gives_up_a_browser_sign_in_that_is_still_waiting() {
    let server = Server::start();
    let silent: Opener = Arc::new(|_| true);
    let accounts = Accounts::with_wait(None, Some(silent), Duration::from_secs(60));
    let waiting = {
        let (accounts, url) = (accounts.clone(), server.url());
        std::thread::spawn(move || accounts.handle(AccountReq::Browser { server: url }))
    };
    std::thread::sleep(Duration::from_millis(200));
    assert!(!waiting.is_finished());
    assert_eq!(accounts.handle(AccountReq::Disconnect), Ok(None));
    let err = waiting.join().unwrap().unwrap_err();
    assert!(err.contains("cancelled"), "{err}");
}

// --- keeping the sign-in --------------------------------------------------------------------

/// Make the access token look run out.
fn expire(accounts: &Accounts) {
    accounts.update(|c| c.access = None);
}

fn refresh_token_on_disk(path: &std::path::Path) -> String {
    serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap()["refreshToken"].as_str().unwrap().to_string()
}

#[test]
fn renewing_replaces_the_refresh_token_on_disk_and_the_old_one_stops_working() {
    let server = Server::start();
    let path = store_path("rotate");
    let accounts = Accounts::new(Some(path.clone()), None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    let first = refresh_token_on_disk(&path);

    expire(&accounts);
    assert_eq!(accounts.files().unwrap().len(), 2);
    let second = refresh_token_on_disk(&path);
    assert_ne!(first, second, "the rotated refresh token is the one kept");
    assert_eq!(server.seen(|s| s.refreshed_with.clone()), std::slice::from_ref(&first));

    // Used again, the old one would be refused by the server: the app never sends it twice.
    expire(&accounts);
    assert_eq!(accounts.files().unwrap().len(), 2);
    assert_eq!(server.seen(|s| s.refreshed_with.clone()), [first.clone(), second.clone()]);
    assert_ne!(refresh_token_on_disk(&path), second);
    let kept = std::fs::read_to_string(&path).unwrap();
    assert!(!kept.contains(&first) && !kept.contains(&second));

    // While the access token lasts nothing is renewed.
    accounts.files().unwrap();
    assert_eq!(server.count("POST /api/v1/session/refresh"), 2);
}

#[test]
fn many_threads_asking_after_the_access_token_ran_out_renew_it_once() {
    let server = Server::start();
    let accounts = Accounts::new(None, None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    expire(&accounts);
    let workers: Vec<_> = (0..6)
        .map(|_| {
            let accounts = accounts.clone();
            std::thread::spawn(move || accounts.files().map(|f| f.len()))
        })
        .collect();
    for w in workers {
        assert_eq!(w.join().unwrap(), Ok(2));
    }
    assert_eq!(server.count("POST /api/v1/session/refresh"), 1, "a second renewal would have been refused: the token works once");
}

#[test]
fn an_access_token_the_server_no_longer_knows_is_renewed_once_and_the_request_repeated() {
    let server = Server::start();
    let accounts = Accounts::new(None, None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    server.seen(|s| s.valid_access.clear());
    assert_eq!(accounts.files().unwrap().len(), 2);
    assert_eq!(server.count("POST /api/v1/session/refresh"), 1);
}

#[test]
fn a_sign_in_the_server_no_longer_honours_is_forgotten_with_an_explanation() {
    let server = Server::start();
    let path = store_path("ended");
    let accounts = Accounts::new(Some(path.clone()), None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    server.seen(|s| s.refusing_refresh = true);
    expire(&accounts);
    let err = accounts.handle(AccountReq::Status { refresh: true }).unwrap_err();
    assert!(err.contains("connect again"), "{err}");
    assert!(accounts.info().is_none(), "nothing can fix it from here");
    assert!(!path.exists());
}

#[test]
fn a_server_that_cant_be_reached_keeps_the_sign_in_for_later() {
    let server = Server::start();
    let path = store_path("offline");
    let accounts = Accounts::new(Some(path.clone()), None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    drop(server);
    expire(&accounts);
    assert!(accounts.handle(AccountReq::Status { refresh: true }).is_err());
    assert!(accounts.info().is_some() && path.exists(), "being offline isn't being signed out");
}

#[test]
fn a_restarted_app_is_signed_in_again_from_what_was_kept() {
    let server = Server::start();
    let path = store_path("restart");
    Accounts::new(Some(path.clone()), None).handle(password(&server.url(), PASSWORD)).unwrap();
    let again = Accounts::new(Some(path.clone()), None);
    let info = again.info().expect("restored");
    assert_eq!((info.name.as_str(), info.email.as_str(), info.files), ("Ada", EMAIL, None));
    // No request was made to restore it; the first one renews the access token.
    let before = server.count("POST /api/v1/session/refresh");
    let info = again.handle(AccountReq::Status { refresh: true }).unwrap().unwrap();
    assert_eq!(info.files, Some(2));
    assert_eq!(server.count("POST /api/v1/session/refresh"), before + 1);
}

#[test]
fn a_damaged_or_unfinished_file_means_signed_out() {
    let path = store_path("damaged");
    for text in [
        "",
        "not json",
        "{}",
        r#"{"server":"https://x.test"}"#,
        r#"{"server":"","refreshToken":"x"}"#,
        r#"{"server":"not a server","refreshToken":"x"}"#,
    ] {
        std::fs::write(&path, text).unwrap();
        assert!(Accounts::new(Some(path.clone()), None).info().is_none(), "{text:?}");
    }
}

// --- opening the account's files --------------------------------------------------------

#[test]
fn a_server_is_an_endpoint_by_scheme_host_and_port() {
    use crate::invite::Endpoint;
    let is = |server: &str, endpoint: &str| ServerUrl::parse(server).unwrap().is_endpoint(&Endpoint::parse(endpoint).unwrap().0);
    assert!(is("https://reissbrett.example.com", "wss://reissbrett.example.com/"));
    assert!(is("https://reissbrett.example.com:443", "wss://Reissbrett.Example.com:443/"));
    assert!(is("http://127.0.0.1:47900", "ws://127.0.0.1:47900/"));
    assert!(!is("http://127.0.0.1:47900", "wss://127.0.0.1:47900/"), "plain and secure are not one server");
    assert!(!is("https://reissbrett.example.com", "wss://reissbrett.example.com:8443/"));
    assert!(!is("https://reissbrett.example.com", "wss://other.example.com/"));
}

#[test]
fn the_hello_token_is_the_access_token_made_for_each_connection_and_only_for_the_server_it_is_from() {
    use crate::invite::Endpoint;
    use crate::join::TokenFailure;
    let server = Server::start();
    let accounts = Accounts::new(None, None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    let (here, _) = Endpoint::parse(&server.url().replace("http://", "ws://")).unwrap();
    let source = accounts.token_source(&here).unwrap();
    assert!(source().unwrap().starts_with("fct_"));
    // Another server never gets this app's token, whatever a link says.
    for other in ["ws://127.0.0.1:1/", "wss://127.0.0.1:1/"] {
        let err = accounts.token_source(&Endpoint::parse(other).unwrap().0).err().expect("refused");
        assert!(err.contains("another server"), "{err}");
    }
    // Signed out meanwhile: no connection will do, and the join ends instead of trying again.
    accounts.disconnect();
    assert!(matches!(source(), Err(TokenFailure::Final(_))));
    assert!(accounts.token_source(&here).is_err());
}

// --- signing out ------------------------------------------------------------------------------

#[test]
fn disconnecting_ends_the_session_on_the_server_and_forgets_it_here() {
    let server = Server::start();
    let path = store_path("out");
    let accounts = Accounts::new(Some(path.clone()), None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    assert!(path.exists());
    assert_eq!(accounts.handle(AccountReq::Disconnect), Ok(None));
    assert_eq!(server.count("DELETE /api/v1/session"), 1, "the server was told");
    assert!(!path.exists() && accounts.info().is_none());
    // Nothing is left to sign out of: no error, no request.
    assert_eq!(accounts.handle(AccountReq::Disconnect), Ok(None));
    assert_eq!(server.count("DELETE /api/v1/session"), 1);
    assert!(accounts.files().is_err());
}

#[test]
fn signing_out_still_forgets_the_tokens_when_the_server_is_gone() {
    let server = Server::start();
    let path = store_path("gone");
    let accounts = Accounts::new(Some(path.clone()), None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    drop(server);
    assert_eq!(accounts.handle(AccountReq::Disconnect), Ok(None));
    assert!(!path.exists() && accounts.info().is_none());
}

#[test]
fn signing_in_again_ends_the_earlier_session() {
    let server = Server::start();
    let accounts = Accounts::new(None, None);
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    accounts.handle(password(&server.url(), PASSWORD)).unwrap();
    assert_eq!(server.count("DELETE /api/v1/session"), 1);
}

// --- what never leaks -----------------------------------------------------------------------

#[test]
fn no_debug_output_of_a_request_or_the_saved_state_carries_a_secret() {
    let req = password("https://x.test", PASSWORD);
    assert!(!format!("{req:?}").contains(PASSWORD));
    let stored = super::Stored {
        server: "https://x.test".into(),
        refresh_token: "fcr_secret".into(),
        id: "acct-ada".into(),
        name: "Ada".into(),
        email: EMAIL.into(),
    };
    assert!(!format!("{stored:?}").contains("fcr_secret"));
}

#[cfg(unix)]
#[test]
fn the_saved_sign_in_can_be_read_by_its_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start();
    let path = store_path("mode");
    // A file left behind by an older run, readable by others, is narrowed too.
    std::fs::write(path.with_extension("json.tmp"), "x").unwrap();
    std::fs::set_permissions(path.with_extension("json.tmp"), std::fs::Permissions::from_mode(0o644)).unwrap();
    Accounts::new(Some(path.clone()), None).handle(password(&server.url(), PASSWORD)).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
}
