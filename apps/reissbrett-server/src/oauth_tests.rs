//! The authorization server over real sockets: metadata, registration, the consent page, codes
//! and tokens, and what each of them refuses.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::accounts::{Accounts, SESSIONS};
use crate::config::Config;
use crate::test_util::{TempDir, config};
use crate::web::mcp::{AccountFiles, NoFiles};
use crate::web::oauth::clients::{CODE_LIFE, CodeRec, Codes, FIRST_PARTY, Taken, parse_uri, redirect_matches};
use crate::web::util::percent_encode;

pub(crate) const PASSWORD: &str = "correct horse battery";
pub(crate) const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

pub(crate) struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.text()))
    }

    pub fn location(&self) -> &str {
        self.header("location").unwrap_or_default()
    }
}

/// One request, one connection.
pub(crate) fn request(addr: SocketAddr, method: &str, target: &str, headers: &[(&str, &str)], body: &[u8]) -> Resp {
    let mut req = format!("{method} {target} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        req.push_str("Host: reissbrett.test\r\n");
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    // A server that refuses a body as too large answers and closes before the end of it: the
    // answer is still there to read (a reset after it may cost the read its tail).
    let sent = s.write_all(body);
    let mut bytes = Vec::new();
    let read = s.read_to_end(&mut bytes);
    if sent.is_err() && bytes.is_empty() {
        panic!("the server closed without answering: {sent:?} {read:?}");
    }
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else { return Resp { status: 0, headers: Vec::new(), body: bytes } };
    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|l| l.split_once(": ")).map(|(n, v)| (n.to_string(), v.to_string())).collect();
    Resp { status, headers, body: bytes[end + 4..].to_vec() }
}

pub(crate) fn form_body(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v))).collect::<Vec<_>>().join("&")
}

/// A browser: remembers cookies.
pub(crate) struct Browser {
    pub addr: SocketAddr,
    jar: Vec<(String, String)>,
}

impl Browser {
    pub fn new(addr: SocketAddr) -> Browser {
        Browser { addr, jar: Vec::new() }
    }

    fn send(&mut self, method: &str, target: &str, form: Option<&[(&str, &str)]>) -> Resp {
        let mut headers: Vec<(String, String)> = Vec::new();
        if !self.jar.is_empty() {
            headers.push(("Cookie".into(), self.jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")));
        }
        let body = form.map(form_body).unwrap_or_default();
        if form.is_some() {
            headers.push(("Content-Type".into(), "application/x-www-form-urlencoded".into()));
        }
        let h: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let resp = request(self.addr, method, target, &h, body.as_bytes());
        for (n, v) in &resp.headers {
            if n.eq_ignore_ascii_case("set-cookie") {
                let (pair, rest) = v.split_once(';').unwrap_or((v, ""));
                let (name, value) = pair.split_once('=').unwrap();
                self.jar.retain(|(k, _)| k != name);
                if !rest.contains("Max-Age=0") {
                    self.jar.push((name.to_string(), value.to_string()));
                }
            }
        }
        resp
    }

    pub fn get(&mut self, target: &str) -> Resp {
        self.send("GET", target, None)
    }

    pub fn post(&mut self, target: &str, form: &[(&str, &str)]) -> Resp {
        self.send("POST", target, Some(form))
    }

    /// Sign in through the page, as a person would.
    pub fn sign_in(&mut self, email: &str, password: &str, next: &str) -> Resp {
        let page = self.get("/login");
        let csrf = hidden_fields(&page.text()).into_iter().find(|(k, _)| k == "csrf").unwrap().1;
        self.post("/login", &[("csrf", &csrf), ("email", email), ("password", password), ("next", next)])
    }
}

/// The hidden fields of the form on `html`, as a browser would send them.
pub(crate) fn hidden_fields(html: &str) -> Vec<(String, String)> {
    let unescape = |s: &str| s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    html.split("<input type=\"hidden\" name=\"")
        .skip(1)
        .map(|rest| {
            let (name, rest) = rest.split_once("\" value=\"").unwrap();
            let (value, _) = rest.split_once('"').unwrap();
            (name.to_string(), unescape(value))
        })
        .collect()
}

pub(crate) fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// A server with the accounts of Ada and Bo.
pub(crate) fn serve(dir: &TempDir) -> (crate::Running, Config) {
    serve_with(dir, Arc::new(NoFiles))
}

/// [`serve`] with `files` as the account files agents see.
pub(crate) fn serve_with(dir: &TempDir, files: Arc<dyn AccountFiles>) -> (crate::Running, Config) {
    let cfg = Config { accounts: true, data: dir.path().join("data"), ..config(dir.path()) };
    std::fs::create_dir_all(&cfg.data).unwrap();
    let accounts = Accounts::open(&cfg.data).unwrap();
    accounts.add("Ada", "ada@example.com", PASSWORD, true, crate::store::now()).unwrap();
    accounts.add("Bo", "bo@example.com", PASSWORD, false, crate::store::now()).unwrap();
    (crate::start_with(&cfg, files).unwrap(), cfg)
}

/// `GET` target of an authorization request.
pub(crate) fn authorize_target(client: &str, redirect: &str, scope: &str, state: &str, challenge: &str) -> String {
    let mut fields = vec![
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", redirect),
        ("state", state),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
    ];
    if !scope.is_empty() {
        fields.push(("scope", scope));
    }
    format!("/oauth/authorize?{}", form_body(&fields))
}

/// The value of query parameter `name` of the URL a redirect leads to.
pub(crate) fn query_of(url: &str, name: &str) -> String {
    let query = url.split_once('?').map_or("", |(_, q)| q);
    let decode = crate::web::util::percent_decode;
    query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| decode(v, true)).unwrap_or_default()
}

pub(crate) const REDIRECT: &str = "http://127.0.0.1:5173/callback";

/// Register a public client with `redirect` and return its id.
pub(crate) fn register(addr: SocketAddr, redirect: &str) -> String {
    let body = json!({"client_name": "Test agent", "redirect_uris": [redirect], "token_endpoint_auth_method": "none"}).to_string();
    let r = request(addr, "POST", "/oauth/register", &[("Content-Type", "application/json")], body.as_bytes());
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()["client_id"].as_str().unwrap().to_string()
}

/// A signed-in browser's whole consent: the code the client is handed.
pub(crate) fn consent(b: &mut Browser, client: &str, redirect: &str, scope: &str, verifier: &str) -> String {
    let page = b.get(&authorize_target(client, redirect, scope, "state-1", &challenge(verifier)));
    assert_eq!(page.status, 200, "{}", page.text());
    let mut fields = hidden_fields(&page.text());
    fields.push(("decision".into(), "allow".into()));
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let done = b.post("/oauth/authorize", &refs);
    assert_eq!(done.status, 303, "{}", done.text());
    assert!(done.location().starts_with(redirect), "{}", done.location());
    assert_eq!(query_of(done.location(), "state"), "state-1");
    query_of(done.location(), "code")
}

pub(crate) fn token(addr: SocketAddr, fields: &[(&str, &str)]) -> Resp {
    request(addr, "POST", "/oauth/token", &[("Content-Type", "application/x-www-form-urlencoded")], form_body(fields).as_bytes())
}

pub(crate) fn exchange(addr: SocketAddr, client: &str, redirect: &str, code: &str, verifier: &str) -> Resp {
    token(
        addr,
        &[("grant_type", "authorization_code"), ("code", code), ("client_id", client), ("redirect_uri", redirect), ("code_verifier", verifier)],
    )
}

/// Everything up to a token pair: a registered client, Ada's consent, the exchange.
pub(crate) fn connect(addr: SocketAddr, scope: &str) -> (Value, String, Browser) {
    connect_as(addr, "ada@example.com", scope)
}

/// [`connect`] for the person who signs in as `email`.
pub(crate) fn connect_as(addr: SocketAddr, email: &str, scope: &str) -> (Value, String, Browser) {
    let client = register(addr, REDIRECT);
    let mut b = Browser::new(addr);
    assert_eq!(b.sign_in(email, PASSWORD, "").status, 303);
    let code = consent(&mut b, &client, REDIRECT, scope, VERIFIER);
    let r = exchange(addr, &client, REDIRECT, &code, VERIFIER);
    assert_eq!(r.status, 200, "{}", r.text());
    (r.json(), client, b)
}

#[test]
fn the_metadata_documents_say_what_a_client_needs_to_find_everything() {
    let dir = TempDir::new("oauth-meta");
    let (server, _cfg) = serve(&dir);
    let base = format!("http://{}", server.addr());
    let r = request(server.addr(), "GET", "/.well-known/oauth-authorization-server", &[], b"");
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("application/json"));
    let m = r.json();
    // Without a `public_url`, a Host that isn't this machine's is not repeated: the server says
    // where it is by itself.
    assert_eq!(m["issuer"], base);
    for (key, path) in
        [("authorization_endpoint", "/oauth/authorize"), ("token_endpoint", "/oauth/token"), ("registration_endpoint", "/oauth/register")]
    {
        assert_eq!(m[key], format!("{base}{path}"), "{key}");
    }
    assert_eq!(m["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(m["response_types_supported"], json!(["code"]));
    assert_eq!(m["token_endpoint_auth_methods_supported"], json!(["none"]));
    assert_eq!(m["grant_types_supported"], json!(["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:device_code"]));
    assert_eq!(m["scopes_supported"], json!(["files", "mcp"]));
    for path in ["/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp"] {
        let p = request(server.addr(), "GET", path, &[], b"").json();
        assert_eq!(p["resource"], format!("{base}/mcp"));
        assert_eq!(p["authorization_servers"], json!([base]));
        assert_eq!(p["bearer_methods_supported"], json!(["header"]));
    }
    assert_eq!(request(server.addr(), "POST", "/.well-known/oauth-authorization-server", &[], b"").status, 405);
}

#[test]
fn a_host_name_the_client_makes_up_is_not_repeated_in_the_documents() {
    let dir = TempDir::new("oauth-host");
    let (server, _cfg) = serve(&dir);
    let base = format!("http://{}", server.addr());
    for host in ["evil.example", "reissbrett.test:80", "127.0.0.1.evil.example", "[::1]x"] {
        let r = request(server.addr(), "GET", "/.well-known/oauth-authorization-server", &[("Host", host)], b"");
        assert_eq!(r.json()["issuer"], base, "{host}");
    }
    // This machine's own name is the same server.
    let local = format!("localhost:{}", server.addr().port());
    let r = request(server.addr(), "GET", "/.well-known/oauth-authorization-server", &[("Host", &local)], b"");
    assert_eq!(r.json()["issuer"], format!("http://{local}"));
}

#[test]
fn the_whole_flow_gives_tokens_that_refresh_once_and_end_when_revoked() {
    let dir = TempDir::new("oauth-flow");
    let (server, cfg) = serve(&dir);
    let addr = server.addr();
    let (t, client, mut browser) = connect(addr, "files mcp");
    assert_eq!((t["token_type"].as_str(), t["scope"].as_str()), (Some("Bearer"), Some("files mcp")));
    let (access, refresh) = (t["access_token"].as_str().unwrap().to_string(), t["refresh_token"].as_str().unwrap().to_string());
    assert!(access.starts_with("fct_") && refresh.starts_with("fcr_") && t["expires_in"].as_u64().unwrap() > 0);
    let accounts = Accounts::open(&cfg.data).unwrap();
    let granted = accounts.access_scoped(&access, crate::store::now()).unwrap();
    assert_eq!(
        (granted.account.email.as_str(), granted.scope.clone(), granted.client.as_str()),
        ("ada@example.com", vec!["files", "mcp"], client.as_str())
    );

    // A refresh gives a new pair, the old refresh token is spent, and another client can't use it.
    let other = register(addr, "http://127.0.0.1/other");
    let r = token(addr, &[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &other)]);
    assert_eq!((r.status, r.json()["error"].clone()), (400, json!("invalid_grant")));
    let r = token(addr, &[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &client)]);
    assert_eq!(r.status, 200, "{}", r.text());
    let next = r.json();
    let (access2, refresh2) = (next["access_token"].as_str().unwrap().to_string(), next["refresh_token"].as_str().unwrap().to_string());
    assert!(access2 != access && refresh2 != refresh);
    let again = token(addr, &[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &client)]);
    assert_eq!((again.status, again.json()["error"].clone()), (400, json!("invalid_grant")), "a rotated token is gone");
    let accounts = Accounts::open(&cfg.data).unwrap();
    assert!(accounts.access_scoped(&access, crate::store::now()).is_none(), "the old access token went with its refresh token");
    assert!(accounts.access_scoped(&access2, crate::store::now()).is_some());
    // A refresh can't ask for more than was granted.
    let more = token(addr, &[("grant_type", "refresh_token"), ("refresh_token", &refresh2), ("client_id", &client), ("scope", "files")]);
    assert_eq!(more.json()["error"], "invalid_scope");

    // The person sees the app and ends its access.
    let page = browser.get("/account/connections");
    assert_eq!(page.status, 200);
    assert!(page.text().contains("Test agent") && page.text().contains("Revoke"), "{}", page.text());
    let fields = hidden_fields(&page.text());
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(browser.post("/account/connections/revoke", &[("csrf", "forged"), ("client", &client)]).status, 403);
    let done = browser.post("/account/connections/revoke", &refs);
    assert_eq!(done.status, 200, "{}", done.text());
    assert!(done.text().contains("can no longer reach"));
    let accounts = Accounts::open(&cfg.data).unwrap();
    assert!(accounts.access_scoped(&access2, crate::store::now()).is_none());
    let r = token(addr, &[("grant_type", "refresh_token"), ("refresh_token", &refresh2), ("client_id", &client)]);
    assert_eq!(r.json()["error"], "invalid_grant");
    assert!(browser.get("/account/connections").text().contains("No app is connected"));
    // None of it is kept in the clear.
    let stored = std::fs::read_to_string(cfg.data.join(SESSIONS)).unwrap();
    assert!(![&access, &refresh, &access2, &refresh2].iter().any(|t| stored.contains(t.as_str())));
}

#[test]
fn a_signed_out_person_signs_in_and_lands_on_the_same_request() {
    let dir = TempDir::new("oauth-login");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let client = register(addr, REDIRECT);
    let target = authorize_target(&client, REDIRECT, "mcp", "s", &challenge(VERIFIER));
    let mut b = Browser::new(addr);
    let r = b.get(&target);
    assert_eq!(r.status, 303);
    assert!(r.location().starts_with("/login?next="), "{}", r.location());
    assert_eq!(query_of(r.location(), "next"), target);
    // Signing in with that `next` leads back to the consent page, which is there now.
    let signed = b.sign_in("ada@example.com", PASSWORD, &query_of(r.location(), "next"));
    assert_eq!(signed.location(), target);
    let page = b.get(&target);
    assert_eq!(page.status, 200);
    let html = page.text();
    assert!(html.contains("Test agent") && html.contains("127.0.0.1") && html.contains("Allow") && html.contains("Deny"), "{html}");
    assert!(html.contains("design tools for you") && !html.contains("edit the files"), "only the scope asked for: {html}");
    // The page can't be framed, and may send its answer on only to the client's own address.
    let csp = page.header("content-security-policy").unwrap();
    assert!(csp.contains("frame-ancestors 'none'") && csp.contains("form-action 'self' http://127.0.0.1:*"), "{csp}");
    assert_eq!(page.header("x-frame-options"), Some("DENY"));
}

#[test]
fn deny_gives_the_client_an_error_and_no_code() {
    let dir = TempDir::new("oauth-deny");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let client = register(addr, REDIRECT);
    let mut b = Browser::new(addr);
    b.sign_in("ada@example.com", PASSWORD, "");
    let page = b.get(&authorize_target(&client, REDIRECT, "", "keep-me", &challenge(VERIFIER)));
    let mut fields = hidden_fields(&page.text());
    fields.push(("decision".into(), "deny".into()));
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let r = b.post("/oauth/authorize", &refs);
    assert_eq!(r.status, 303);
    assert!(r.location().starts_with(REDIRECT));
    assert_eq!((query_of(r.location(), "error").as_str(), query_of(r.location(), "state").as_str()), ("access_denied", "keep-me"));
    assert!(query_of(r.location(), "code").is_empty());
}

#[test]
fn the_consent_form_needs_the_session_it_was_shown_to() {
    let dir = TempDir::new("oauth-csrf");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let client = register(addr, REDIRECT);
    let mut b = Browser::new(addr);
    b.sign_in("ada@example.com", PASSWORD, "");
    let page = b.get(&authorize_target(&client, REDIRECT, "", "s", &challenge(VERIFIER)));
    let mut forged: Vec<(String, String)> =
        hidden_fields(&page.text()).into_iter().map(|(k, v)| if k == "csrf" { (k, "x".repeat(43)) } else { (k, v) }).collect();
    forged.push(("decision".into(), "allow".into()));
    let refs: Vec<(&str, &str)> = forged.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let r = b.post("/oauth/authorize", &refs);
    assert_eq!(r.status, 403);
    assert!(!r.location().contains("code="));
    // Not signed in at all: no code either.
    let mut stranger = Browser::new(addr);
    let r = stranger.post("/oauth/authorize", &refs);
    assert_eq!(r.status, 403);
    // A page from another site can't post it (the router's cross-site check).
    let sent = form_body(&refs);
    let r = request(
        addr,
        "POST",
        "/oauth/authorize",
        &[("Content-Type", "application/x-www-form-urlencoded"), ("Sec-Fetch-Site", "cross-site")],
        sent.as_bytes(),
    );
    assert_eq!(r.status, 403);
}

#[test]
fn a_wrong_verifier_burns_the_code_and_gives_no_token() {
    let dir = TempDir::new("oauth-pkce");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let client = register(addr, REDIRECT);
    let mut b = Browser::new(addr);
    b.sign_in("ada@example.com", PASSWORD, "");
    let code = consent(&mut b, &client, REDIRECT, "", VERIFIER);
    let wrong = "a".repeat(43);
    let r = exchange(addr, &client, REDIRECT, &code, &wrong);
    assert_eq!((r.status, r.json()["error"].clone()), (400, json!("invalid_grant")));
    let r = exchange(addr, &client, REDIRECT, &code, VERIFIER);
    assert_eq!(r.json()["error"], "invalid_grant", "a code that was presented once is gone, even with the right verifier now");
    // Too short or odd verifiers are refused without being compared.
    let code = consent(&mut b, &client, REDIRECT, "", VERIFIER);
    assert_eq!(exchange(addr, &client, REDIRECT, &code, "short").json()["error"], "invalid_grant");
}

#[test]
fn a_code_is_for_the_client_and_redirect_it_was_made_for() {
    let dir = TempDir::new("oauth-bound");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let client = register(addr, REDIRECT);
    let other = register(addr, "http://127.0.0.1/other");
    let mut b = Browser::new(addr);
    b.sign_in("ada@example.com", PASSWORD, "");
    let code = consent(&mut b, &client, REDIRECT, "", VERIFIER);
    assert_eq!(exchange(addr, &other, REDIRECT, &code, VERIFIER).json()["error"], "invalid_grant", "another client");
    let code = consent(&mut b, &client, REDIRECT, "", VERIFIER);
    assert_eq!(exchange(addr, &client, "http://127.0.0.1:5173/elsewhere", &code, VERIFIER).json()["error"], "invalid_grant", "another redirect");
    // A client can't log in with a secret or a header: there are none here.
    let r = request(
        addr,
        "POST",
        "/oauth/token",
        &[("Authorization", "Basic YTpi"), ("Content-Type", "application/x-www-form-urlencoded")],
        b"grant_type=authorization_code",
    );
    assert_eq!((r.status, r.json()["error"].clone()), (401, json!("invalid_client")));
}

#[test]
fn a_code_used_twice_ends_the_tokens_it_made() {
    let dir = TempDir::new("oauth-replay");
    let (server, cfg) = serve(&dir);
    let addr = server.addr();
    let client = register(addr, REDIRECT);
    let mut b = Browser::new(addr);
    b.sign_in("ada@example.com", PASSWORD, "");
    let code = consent(&mut b, &client, REDIRECT, "files mcp", VERIFIER);
    let first = exchange(addr, &client, REDIRECT, &code, VERIFIER);
    assert_eq!(first.status, 200);
    let (access, refresh) = (first.json()["access_token"].as_str().unwrap().to_string(), first.json()["refresh_token"].as_str().unwrap().to_string());
    assert!(Accounts::open(&cfg.data).unwrap().access_scoped(&access, crate::store::now()).is_some());
    let second = exchange(addr, &client, REDIRECT, &code, VERIFIER);
    assert_eq!((second.status, second.json()["error"].clone()), (400, json!("invalid_grant")));
    let accounts = Accounts::open(&cfg.data).unwrap();
    assert!(accounts.access_scoped(&access, crate::store::now()).is_none(), "the access token the code made is revoked");
    let r = token(addr, &[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &client)]);
    assert_eq!(r.json()["error"], "invalid_grant", "and so is its refresh token");
}

#[test]
fn a_code_runs_out_after_a_minute() {
    let codes = Codes::default();
    let rec = |at: u64| CodeRec {
        client: "c".into(),
        redirect_uri: "http://127.0.0.1/cb".into(),
        challenge: "x".into(),
        account: "a".into(),
        scope: "mcp".into(),
        expires: at + CODE_LIFE,
    };
    let t0 = 1_800_000_000;
    let code = codes.make(rec(t0), t0).unwrap();
    assert!(matches!(codes.take(&code, t0 + CODE_LIFE), Taken::Unknown), "expired at its end");
    let code = codes.make(rec(t0), t0).unwrap();
    assert!(matches!(codes.take(&code, t0 + CODE_LIFE - 1), Taken::Fresh(_)));
    assert!(matches!(codes.take(&code, t0 + CODE_LIFE - 1), Taken::Replayed(_)));
    assert!(matches!(codes.take("fcc_made-up", t0), Taken::Unknown));
}

#[test]
fn only_the_requests_a_client_registered_for_get_a_consent_page() {
    let dir = TempDir::new("oauth-bad");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let client = register(addr, "https://app.example/callback");
    let mut b = Browser::new(addr);
    b.sign_in("ada@example.com", PASSWORD, "");
    let ch = challenge(VERIFIER);
    // Open redirects: the person is told, nobody is redirected to the address.
    for evil in [
        "https://evil.example/callback",
        "https://app.example/callback/../x",
        "https://app.example.evil.example/callback",
        "https://app.example@evil.example/callback",
        "https://app.example/callback#x",
        "//evil.example/callback",
        "javascript:alert(1)",
        "",
    ] {
        let r = b.get(&authorize_target(&client, evil, "", "s", &ch));
        assert_eq!(r.status, 400, "{evil}");
        assert!(r.location().is_empty(), "{evil}");
    }
    assert_eq!(b.get(&authorize_target("nobody", "https://app.example/callback", "", "s", &ch)).status, 400, "an unknown client");
    // Once the redirect is the client's, the client hears what is wrong with the rest.
    let cb = "https://app.example/callback";
    let cases = [
        (
            format!(
                "/oauth/authorize?response_type=token&client_id={client}&redirect_uri={}&code_challenge={ch}&code_challenge_method=S256",
                percent_encode(cb)
            ),
            "unsupported_response_type",
        ),
        (format!("/oauth/authorize?response_type=code&client_id={client}&redirect_uri={}", percent_encode(cb)), "invalid_request"),
        (
            format!(
                "/oauth/authorize?response_type=code&client_id={client}&redirect_uri={}&code_challenge={ch}&code_challenge_method=plain",
                percent_encode(cb)
            ),
            "invalid_request",
        ),
        (
            format!(
                "/oauth/authorize?response_type=code&client_id={client}&redirect_uri={}&code_challenge=short&code_challenge_method=S256",
                percent_encode(cb)
            ),
            "invalid_request",
        ),
        (authorize_target(&client, cb, "files admin", "s", &ch), "invalid_scope"),
    ];
    for (target, error) in cases {
        let r = b.get(&target);
        assert_eq!(r.status, 303, "{target}");
        assert!(r.location().starts_with(cb), "{}", r.location());
        assert_eq!(query_of(r.location(), "error"), error, "{target}");
    }
    // A resource that isn't this server is refused.
    let target = format!("{}&resource={}", authorize_target(&client, cb, "", "s", &ch), percent_encode("https://other.example/mcp"));
    assert_eq!(query_of(b.get(&target).location(), "error"), "invalid_target");
    let ok = format!("{}&resource={}", authorize_target(&client, cb, "", "s", &ch), percent_encode(&format!("http://{addr}/mcp")));
    assert_eq!(b.get(&ok).status, 200);
}

#[test]
fn loopback_redirects_match_on_any_port_and_nothing_else_does() {
    assert!(redirect_matches("http://127.0.0.1/callback", "http://127.0.0.1:49152/callback"));
    assert!(redirect_matches("http://localhost:1/cb?x=1", "http://localhost:2/cb?x=1"));
    assert!(redirect_matches("http://[::1]/callback", "http://[::1]:7/callback"));
    assert!(!redirect_matches("http://127.0.0.1/callback", "http://127.0.0.1:49152/other"));
    assert!(!redirect_matches("http://127.0.0.1/callback", "http://localhost:49152/callback"));
    assert!(!redirect_matches("http://127.0.0.1/callback", "http://127.0.0.1.evil.example/callback"));
    assert!(!redirect_matches("http://127.0.0.1/callback", "https://127.0.0.1/callback"));
    assert!(!redirect_matches("https://app.example/cb", "https://app.example:444/cb"), "no port games for a site");
    assert!(!redirect_matches("https://app.example/cb", "https://App.example/cb2"));
    // What is not a URI this server takes.
    for bad in [
        "http://app.example/cb",
        "ftp://app.example/",
        "https://user@app.example/",
        "https://app.example/a b",
        "https://app.example/#f",
        "https://[::1/",
        "http://127.0.0.1:99999/",
    ] {
        assert!(parse_uri(bad).is_none(), "{bad}");
    }
    assert!(parse_uri(&format!("https://app.example/{}", "a".repeat(600))).is_none());
}

#[test]
fn registration_takes_public_clients_with_safe_redirects_and_few_of_them() {
    let dir = TempDir::new("oauth-register");
    let (server, cfg) = serve(&dir);
    let addr = server.addr();
    let post = |body: &Value| request(addr, "POST", "/oauth/register", &[("Content-Type", "application/json")], body.to_string().as_bytes());
    let r = post(
        &json!({"client_name": "  Claude\n Code ", "redirect_uris": ["http://localhost:3118/callback", "https://claude.ai/api/callback"], "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "token_endpoint_auth_method": "none", "scope": "mcp"}),
    );
    assert_eq!(r.status, 201, "{}", r.text());
    let c = r.json();
    assert_eq!(
        (c["client_name"].as_str(), c["scope"].as_str(), c["token_endpoint_auth_method"].as_str()),
        (Some("Claude Code"), Some("mcp"), Some("none"))
    );
    assert!(c.get("client_secret").is_none() && !c["client_id"].as_str().unwrap().is_empty());
    assert!(
        std::fs::read_to_string(cfg.data.join("oauth-clients.json")).unwrap().contains(c["client_id"].as_str().unwrap()),
        "kept in the data directory"
    );
    // What a client may not ask for.
    let refused = [
        (json!({"redirect_uris": []}), "invalid_redirect_uri"),
        (json!({}), "invalid_redirect_uri"),
        (json!({"redirect_uris": ["http://app.example/cb"]}), "invalid_redirect_uri"),
        (json!({"redirect_uris": ["https://u:p@app.example/cb"]}), "invalid_redirect_uri"),
        (json!({"redirect_uris": ["https://app.example/cb#frag"]}), "invalid_redirect_uri"),
        (json!({"redirect_uris": ["javascript:alert(1)"]}), "invalid_redirect_uri"),
        (
            json!({"redirect_uris": ["https://a.example/1", "https://a.example/2", "https://a.example/3", "https://a.example/4", "https://a.example/5", "https://a.example/6"]}),
            "invalid_redirect_uri",
        ),
        (json!({"redirect_uris": [format!("https://a.example/{}", "x".repeat(600))]}), "invalid_redirect_uri"),
        (json!({"redirect_uris": ["https://a.example/cb"], "token_endpoint_auth_method": "client_secret_basic"}), "invalid_client_metadata"),
        (json!({"redirect_uris": ["https://a.example/cb"], "grant_types": ["password"]}), "invalid_client_metadata"),
        (json!({"redirect_uris": ["https://a.example/cb"], "grant_types": ["refresh_token"]}), "invalid_client_metadata"),
        (json!({"redirect_uris": ["https://a.example/cb"], "scope": "files admin"}), "invalid_client_metadata"),
    ];
    for (body, error) in refused {
        let r = post(&body);
        assert_eq!((r.status, r.json()["error"].clone()), (400, json!(error)), "{body}");
    }
    assert_eq!(request(addr, "POST", "/oauth/register", &[("Content-Type", "text/plain")], b"{}").status, 400);
    assert_eq!(request(addr, "POST", "/oauth/register", &[("Content-Type", "application/json")], b"not json").status, 400);
    let big = format!("{{\"client_name\":\"{}\",\"redirect_uris\":[\"https://a.example/cb\"]}}", "x".repeat(20_000));
    assert_eq!(request(addr, "POST", "/oauth/register", &[("Content-Type", "application/json")], big.as_bytes()).status, 413);
    // An address that keeps registering is slowed down (the refused ones counted too).
    let mut last = 0;
    for i in 0..15 {
        last = post(&json!({"client_name": format!("c{i}"), "redirect_uris": ["https://a.example/cb"]})).status;
        if last == 429 {
            break;
        }
    }
    assert_eq!(last, 429, "registrations are limited per address");
}

#[test]
fn the_desktop_app_is_registered_with_loopback_redirects() {
    let dir = TempDir::new("oauth-desktop");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let mut b = Browser::new(addr);
    b.sign_in("ada@example.com", PASSWORD, "");
    let redirect = "http://127.0.0.1:53682/callback";
    let code = consent(&mut b, FIRST_PARTY, redirect, "files mcp", VERIFIER);
    let r = exchange(addr, FIRST_PARTY, redirect, &code, VERIFIER);
    assert_eq!(r.status, 200, "{}", r.text());
    // The desktop's redirect is not just any loopback path.
    let page = b.get(&authorize_target(FIRST_PARTY, "http://127.0.0.1:53682/steal", "", "s", &challenge(VERIFIER)));
    assert_eq!(page.status, 400);
    // Wrong grant types and methods.
    assert_eq!(token(addr, &[("grant_type", "password"), ("username", "ada")]).json()["error"], "unsupported_grant_type");
    assert_eq!(request(addr, "GET", "/oauth/token", &[], b"").status, 405);
}

const CLI: &str = "reissbrett-cli";

fn device_start(addr: SocketAddr, client: &str, scope: &str) -> Resp {
    let body = form_body(&[("client_id", client), ("scope", scope)]);
    request(addr, "POST", "/oauth/device_authorization", &[("Content-Type", "application/x-www-form-urlencoded")], body.as_bytes())
}

fn device_poll(addr: SocketAddr, client: &str, device: &str) -> Resp {
    token(addr, &[("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", device), ("client_id", client)])
}

/// The person's answer on the verification page, signed in as Ada.
fn device_answer(b: &mut Browser, user_code: &str, decision: &str) -> Resp {
    let page = b.get(&format!("/oauth/device?user_code={user_code}"));
    assert_eq!(page.status, 200, "{}", page.text());
    let mut fields = hidden_fields(&page.text());
    fields.push(("decision".into(), decision.into()));
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    b.post("/oauth/device", &refs)
}

#[test]
fn a_program_with_no_browser_signs_in_with_a_device_code() {
    let dir = TempDir::new("oauth-device");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let meta = request(addr, "GET", "/.well-known/oauth-authorization-server", &[], b"").json();
    assert!(meta["device_authorization_endpoint"].as_str().unwrap().ends_with("/oauth/device_authorization"));
    let started = device_start(addr, CLI, "files mcp");
    assert_eq!(started.status, 200, "{}", started.text());
    let s = started.json();
    let (device, user) = (s["device_code"].as_str().unwrap(), s["user_code"].as_str().unwrap());
    assert!(s["verification_uri_complete"].as_str().unwrap().contains(user));
    // Nobody has answered yet.
    let waiting = device_poll(addr, CLI, device);
    assert_eq!((waiting.status, waiting.json()["error"].as_str()), (400, Some("authorization_pending")));
    // The person signs in on the server's page and sees what is asked for.
    let mut b = Browser::new(addr);
    assert_eq!(b.sign_in("ada@example.com", PASSWORD, "").status, 303);
    let page = b.get(&format!("/oauth/device?user_code={user}")).text();
    assert!(page.contains("Reißbrett command line") && page.contains(user), "{page}");
    let done = device_answer(&mut b, user, "allow");
    assert_eq!(done.status, 200, "{}", done.text());
    // The program now gets a pair that works like any other: it refreshes, and ends with its app.
    let got = device_poll(addr, CLI, device);
    assert_eq!(got.status, 200, "{}", got.text());
    let pair = got.json();
    assert_eq!(pair["scope"], "files mcp");
    let refreshed = token(addr, &[("grant_type", "refresh_token"), ("refresh_token", pair["refresh_token"].as_str().unwrap()), ("client_id", CLI)]);
    assert_eq!(refreshed.status, 200, "{}", refreshed.text());
    // An answer is given once.
    assert_eq!(device_poll(addr, CLI, device).json()["error"], "expired_token");
    // The person sees it under their connected apps.
    assert!(b.get("/account/connections").text().contains("Reißbrett command line"));
}

#[test]
fn a_device_code_needs_the_person_and_is_refused_to_what_may_not_use_it() {
    let dir = TempDir::new("oauth-device-refused");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let s = device_start(addr, CLI, "files").json();
    let (device, user) = (s["device_code"].as_str().unwrap().to_string(), s["user_code"].as_str().unwrap().to_string());
    // Signed out, the page sends the person to sign in first; the answer can't be posted either.
    let anon = request(addr, "GET", &format!("/oauth/device?user_code={user}"), &[], b"");
    assert_eq!(anon.status, 303);
    assert!(anon.location().starts_with("/login"), "{}", anon.location());
    assert_eq!(request(addr, "POST", "/oauth/device", &[("Content-Type", "application/x-www-form-urlencoded")], b"decision=allow").status, 403);
    // The person can say no.
    let mut b = Browser::new(addr);
    assert_eq!(b.sign_in("ada@example.com", PASSWORD, "").status, 303);
    assert_eq!(device_answer(&mut b, &user, "deny").status, 200);
    assert_eq!(device_poll(addr, CLI, &device).json()["error"], "access_denied");
    // Another app's code is no use to the command line, and an app that registered may not ask.
    let other = register(addr, REDIRECT);
    assert_eq!(device_start(addr, &other, "files").json()["error"], "unauthorized_client");
    let mine = device_start(addr, CLI, "files").json();
    assert_eq!(device_poll(addr, &other, mine["device_code"].as_str().unwrap()).json()["error"], "expired_token");
    assert_eq!(device_start(addr, CLI, "everything").json()["error"], "invalid_scope");
    // Asking again at once, while nobody has answered, is told to wait.
    let waiting = device_start(addr, CLI, "files").json();
    let d = waiting["device_code"].as_str().unwrap();
    assert_eq!(device_poll(addr, CLI, d).json()["error"], "authorization_pending");
    assert_eq!(device_poll(addr, CLI, d).json()["error"], "slow_down");
    // Last, because it blocks the address for a while: a wrong code is told so, and typing many of
    // them is stopped.
    assert!(b.get("/oauth/device?user_code=BBBB-BBBB").text().contains("t right, or it ran out"));
    let statuses: Vec<u16> = (0..14).map(|_| b.get("/oauth/device?user_code=CCCC-CCCC").status).collect();
    assert!(statuses.contains(&429), "{statuses:?}");
}
