//! The sign-in side over real sockets: the first-run setup, signing in and out, guessing,
//! and the web client's files behind the session.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use crate::accounts::{ACCOUNTS, SESSIONS, SETUP_TOKEN};
use crate::config::Config;
use crate::store::hash;
use crate::test_util::{TempDir, config};
use crate::web::util::percent_encode;

const PASSWORD: &str = "correct horse battery";

struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The value of the CSRF field a form carries.
    fn csrf(&self) -> String {
        let text = self.text();
        let at = text.find("name=\"csrf\" value=\"").expect("a form with a csrf field") + "name=\"csrf\" value=\"".len();
        text[at..].split('"').next().unwrap().to_string()
    }
}

/// A browser: remembers cookies.
struct Browser {
    addr: SocketAddr,
    jar: Vec<(String, String)>,
    extra: Vec<(String, String)>,
}

impl Browser {
    fn new(addr: SocketAddr) -> Browser {
        Browser { addr, jar: Vec::new(), extra: Vec::new() }
    }

    fn send(&mut self, method: &str, target: &str, form: Option<&[(&str, &str)]>) -> Resp {
        let body = form
            .map(|f| f.iter().map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v))).collect::<Vec<_>>().join("&"))
            .unwrap_or_default();
        let mut req = format!("{method} {target} HTTP/1.1\r\nHost: reissbrett.test\r\nConnection: close\r\n");
        if !self.jar.is_empty() {
            let cookies: Vec<String> = self.jar.iter().map(|(k, v)| format!("{k}={v}")).collect();
            req.push_str(&format!("Cookie: {}\r\n", cookies.join("; ")));
        }
        for (k, v) in &self.extra {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if form.is_some() {
            req.push_str(&format!("Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", body.len()));
        }
        req.push_str("\r\n");
        req.push_str(&body);
        let resp = raw(self.addr, req.as_bytes());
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

    fn get(&mut self, target: &str) -> Resp {
        self.send("GET", target, None)
    }

    fn post(&mut self, target: &str, form: &[(&str, &str)]) -> Resp {
        self.send("POST", target, Some(form))
    }

    /// Fill in and send the form at `page`, with the CSRF value it hands out.
    fn submit(&mut self, page: &str, action: &str, fields: &[(&str, &str)]) -> Resp {
        let csrf = self.get(page).csrf();
        let mut all = vec![("csrf", csrf.as_str())];
        all.extend_from_slice(fields);
        self.post(action, &all)
    }

    fn sign_in(&mut self, email: &str, password: &str) -> Resp {
        self.submit("/login", "/login", &[("email", email), ("password", password), ("next", "")])
    }
}

fn raw(addr: SocketAddr, request: &[u8]) -> Resp {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(request).unwrap();
    let mut bytes = Vec::new();
    s.read_to_end(&mut bytes).unwrap();
    // Status 0: the server closed the connection without answering HTTP.
    let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else { return Resp { status: 0, headers: Vec::new(), body: bytes } };
    let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
    let headers = lines.filter_map(|l| l.split_once(": ")).map(|(n, v)| (n.to_string(), v.to_string())).collect();
    Resp { status, headers, body: bytes[end + 4..].to_vec() }
}

fn web_dir(dir: &Path) -> std::path::PathBuf {
    let web = dir.join("web");
    std::fs::create_dir_all(web.join("snippets")).unwrap();
    std::fs::write(web.join("index.html"), "<html>the editor</html>").unwrap();
    std::fs::write(web.join("reissbrett-web-0123456789abcdef.js"), "export default 1;").unwrap();
    std::fs::write(web.join("reissbrett-web-0123456789abcdef_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();
    std::fs::write(web.join("snippets").join("logo.svg"), "<svg/>").unwrap();
    std::fs::write(web.join("styles.css"), "body{}").unwrap();
    std::fs::write(web.join("data.json"), "{}").unwrap();
    std::fs::write(web.join("icon.png"), b"\x89PNG").unwrap();
    std::fs::write(web.join(".secret"), "dotfile").unwrap();
    web
}

/// A server with accounts and a web client, in a directory of its own.
fn serve(dir: &TempDir) -> (crate::Running, Config) {
    let cfg = Config { web_dir: Some(web_dir(dir.path())), data: dir.path().join("data"), ..config(dir.path()) };
    (crate::start(&cfg).unwrap(), cfg)
}

/// Make the first account through the setup page, as a person would: the browser, signed in.
fn first_account(addr: SocketAddr, cfg: &Config) -> Browser {
    let token = std::fs::read_to_string(cfg.data.join(SETUP_TOKEN)).unwrap();
    let mut b = Browser::new(addr);
    let r = b.submit(
        "/setup",
        "/setup",
        &[("token", token.trim()), ("name", "Ada"), ("email", "Ada@Example.com"), ("password", PASSWORD), ("password2", PASSWORD)],
    );
    assert_eq!(r.status, 303, "{}", r.text());
    b
}

fn location(r: &Resp) -> &str {
    r.header("location").unwrap_or_default()
}

#[test]
fn until_there_is_an_account_everything_leads_to_the_setup_which_needs_its_token() {
    let dir = TempDir::new("web-setup");
    let (server, cfg) = serve(&dir);
    let mut b = Browser::new(server.addr());
    for path in ["/", "/login", "/index.html", "/anything/else"] {
        let r = b.get(path);
        assert_eq!((r.status, location(&r)), (303, "/setup"), "{path}");
    }
    let page = b.get("/setup");
    assert_eq!(page.status, 200);
    let html = page.text();
    assert!(html.contains("autocomplete=\"new-password\"") && html.contains("<label for=\"email\">"), "{html}");
    assert!(page.header("content-security-policy").unwrap().contains("default-src 'none'"));
    let token = std::fs::read_to_string(cfg.data.join(SETUP_TOKEN)).unwrap();
    assert!(token.trim().starts_with("fcu_"));
    let fields =
        |token: &'static str| [("token", token), ("name", "Ada"), ("email", "ada@example.com"), ("password", PASSWORD), ("password2", PASSWORD)];
    // Without the token, with a wrong one, and without the form's CSRF value: no account.
    assert_eq!(b.submit("/setup", "/setup", &fields("")).status, 403);
    assert_eq!(b.submit("/setup", "/setup", &fields("fcu_wrong")).status, 403);
    assert_eq!(b.post("/setup", &fields("fcu_wrong")).status, 403);
    let mut stranger = Browser::new(server.addr());
    let mut with_token: Vec<(&str, &str)> = vec![("csrf", "forged-value-forged-value")];
    with_token.extend([("token", token.trim()), ("name", "Mallory"), ("email", "m@example.com"), ("password", PASSWORD), ("password2", PASSWORD)]);
    assert_eq!(stranger.post("/setup", &with_token).status, 403, "a form that didn't come from the page");
    assert!(!cfg.data.join(ACCOUNTS).exists());
    // Passwords that differ or are too short are told so.
    let t = token.trim();
    let r =
        b.submit("/setup", "/setup", &[("token", t), ("name", "Ada"), ("email", "ada@example.com"), ("password", PASSWORD), ("password2", "other")]);
    assert!(r.status == 400 && r.text().contains("differ"));
    let r =
        b.submit("/setup", "/setup", &[("token", t), ("name", "Ada"), ("email", "ada@example.com"), ("password", "short"), ("password2", "short")]);
    assert!(r.status == 400 && r.text().contains("at least"));
    // With it, the first account is made and signed in.
    let r =
        b.submit("/setup", "/setup", &[("token", t), ("name", "Ada"), ("email", "ada@example.com"), ("password", PASSWORD), ("password2", PASSWORD)]);
    assert_eq!((r.status, location(&r)), (303, "/"));
    assert!(r.header("set-cookie").unwrap().contains("HttpOnly"));
    assert!(!cfg.data.join(SETUP_TOKEN).exists(), "the token is used up");
    assert_eq!(b.get("/").status, 200, "signed in");
    // Nothing more can be set up, token or no token.
    let mut other = Browser::new(server.addr());
    assert_eq!((other.get("/setup").status, location(&other.get("/setup")).to_string()), (303, "/login".to_string()));
    let r = other.submit(
        "/login",
        "/setup",
        &[("token", t), ("name", "Mallory"), ("email", "m@example.com"), ("password", PASSWORD), ("password2", PASSWORD)],
    );
    assert_eq!(r.status, 303);
    let stored = std::fs::read_to_string(cfg.data.join(ACCOUNTS)).unwrap();
    assert!(stored.contains("ada@example.com") && !stored.contains("m@example.com"));
}

#[test]
fn signing_in_answers_alike_for_a_wrong_password_and_an_unknown_email() {
    let dir = TempDir::new("web-login");
    let (server, cfg) = serve(&dir);
    drop(first_account(server.addr(), &cfg));
    let mut b = Browser::new(server.addr());
    let page = b.get("/login");
    assert_eq!(page.status, 200);
    let html = page.text();
    assert!(html.contains("autocomplete=\"username\"") && html.contains("autocomplete=\"current-password\""), "{html}");
    let wrong = b.sign_in("ada@example.com", "not the password").text().replace("ada@example.com", "X");
    let r = b.sign_in("nobody@example.com", "not the password");
    assert_eq!(r.status, 401);
    assert_eq!(r.text().replace("nobody@example.com", "X"), wrong, "the same page");
    assert!(r.header("set-cookie").is_none_or(|c| !c.contains("reissbrett=")), "no session");
    // Right, with the email in another case.
    let r = b.sign_in("ADA@example.com", PASSWORD);
    assert_eq!((r.status, location(&r)), (303, "/"));
    assert_eq!(b.get("/").status, 200);
    // Signed in, the login page offers to sign out instead.
    assert!(b.get("/login").text().contains("signed in as Ada"));
}

#[test]
fn a_form_from_another_site_or_without_the_pages_token_is_refused() {
    let dir = TempDir::new("web-csrf");
    let (server, cfg) = serve(&dir);
    drop(first_account(server.addr(), &cfg));
    let mut b = Browser::new(server.addr());
    // No CSRF value at all, a made-up one, and the right one but sent by another site.
    assert_eq!(b.post("/login", &[("email", "ada@example.com"), ("password", PASSWORD)]).status, 403);
    assert_eq!(b.post("/login", &[("csrf", "made-up-made-up-made-up"), ("email", "ada@example.com"), ("password", PASSWORD)]).status, 403);
    let csrf = b.get("/login").csrf();
    b.extra.push(("Sec-Fetch-Site".into(), "cross-site".into()));
    assert_eq!(b.post("/login", &[("csrf", &csrf), ("email", "ada@example.com"), ("password", PASSWORD)]).status, 403);
    b.extra.clear();
    assert_eq!(b.get("/").status, 303, "none of it signed anyone in");
    // Not a form at all.
    let r =
        raw(server.addr(), b"POST /login HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}");
    assert_eq!(r.status, 415);
}

#[test]
fn only_a_path_on_this_site_can_follow_a_sign_in() {
    let dir = TempDir::new("web-next");
    let (server, cfg) = serve(&dir);
    drop(first_account(server.addr(), &cfg));
    for (next, goes_to) in [
        ("/snippets/logo.svg", "/snippets/logo.svg"),
        ("/a?b=c&d=e", "/a?b=c&d=e"),
        ("https://evil.example/", "/"),
        ("//evil.example/", "/"),
        ("/\\evil.example", "/"),
        ("javascript:alert(1)", "/"),
        ("/ok\r\nSet-Cookie: x=y", "/"),
        ("", "/"),
    ] {
        let mut b = Browser::new(server.addr());
        let r = b.submit("/login", "/login", &[("email", "ada@example.com"), ("password", PASSWORD), ("next", next)]);
        assert_eq!((r.status, location(&r)), (303, goes_to), "{next:?}");
    }
    // A signed-in browser sent to the login page with a hostile `next` goes nowhere else either.
    let mut b = Browser::new(server.addr());
    b.sign_in("ada@example.com", PASSWORD);
    assert_eq!(location(&b.get("/login?next=%2F%2Fevil.example")), "/");
    // Unsigned, the page remembers where the person wanted to go.
    let mut b = Browser::new(server.addr());
    assert_eq!(location(&b.get("/snippets/logo.svg?v=1")), "/login?next=%2Fsnippets%2Flogo.svg%3Fv%3D1");
}

#[test]
fn signing_out_ends_the_session_for_good() {
    let dir = TempDir::new("web-logout");
    let (server, cfg) = serve(&dir);
    let mut b = first_account(server.addr(), &cfg);
    let cookie = b.jar.iter().find(|(k, _)| k == "reissbrett").cloned().unwrap();
    assert_eq!(b.get("/").status, 200);
    // Another site can't do it, nor a form without the session's token.
    assert_eq!(b.post("/logout", &[("csrf", "nope")]).status, 403);
    assert_eq!(b.get("/").status, 200);
    let csrf = b.get("/login").csrf();
    let r = b.post("/logout", &[("csrf", &csrf)]);
    assert_eq!((r.status, location(&r)), (303, "/login"));
    assert_eq!(b.get("/").status, 303);
    // Someone who kept the cookie gets nothing from it.
    let mut thief = Browser::new(server.addr());
    thief.jar.push(cookie.clone());
    assert_eq!(thief.get("/").status, 303);
    assert!(!std::fs::read_to_string(cfg.data.join(SESSIONS)).unwrap().contains(&hash(&cookie.1)));
}

#[test]
fn guessing_passwords_is_slowed_per_account_and_per_address() {
    let dir = TempDir::new("web-limit");
    let (server, cfg) = serve(&dir);
    drop(first_account(server.addr(), &cfg));
    let mut b = Browser::new(server.addr());
    for _ in 0..5 {
        assert_eq!(b.sign_in("ada@example.com", "wrong guess").status, 401);
    }
    // The account is locked for a while: even the right password waits.
    assert_eq!(b.sign_in("ada@example.com", PASSWORD).status, 429);
    // Other accounts are still reachable from this address until it too has failed enough.
    for i in 0..5 {
        assert_eq!(b.sign_in(&format!("nobody{i}@example.com"), "wrong guess").status, 401, "{i}");
    }
    assert_eq!(b.sign_in("someone@example.com", "wrong guess").status, 429, "this address has failed ten times");
}

#[test]
fn the_web_client_is_served_to_signed_in_people_only_and_only_from_its_directory() {
    let dir = TempDir::new("web-assets");
    let (server, cfg) = serve(&dir);
    std::fs::write(dir.path().join("outside.txt"), "TOP SECRET").unwrap();
    let mut anon = Browser::new(server.addr());
    for path in ["/", "/index.html", "/styles.css", "/reissbrett-web-0123456789abcdef_bg.wasm"] {
        assert_eq!(anon.get(path).status, 303, "{path} before setup");
    }
    let mut b = first_account(server.addr(), &cfg);
    let mut stranger = Browser::new(server.addr());
    for path in ["/", "/index.html", "/styles.css", "/reissbrett-web-0123456789abcdef_bg.wasm", "/nothing"] {
        let r = stranger.get(path);
        assert_eq!(r.status, 303, "{path}");
        assert!(location(&r).starts_with("/login?next="), "{path}");
    }
    // Signed in: the right types, and caching that keeps hashed files and checks the rest.
    let index = b.get("/");
    assert_eq!((index.status, index.text().as_str()), (200, "<html>the editor</html>"));
    assert!(index.header("content-type").unwrap().starts_with("text/html"));
    assert_eq!(index.header("cache-control"), Some("no-cache"));
    assert!(index.header("content-security-policy").unwrap().contains("'wasm-unsafe-eval'"));
    assert_eq!(b.get("/index.html").text(), index.text());
    for (path, kind) in [
        ("/reissbrett-web-0123456789abcdef_bg.wasm", "application/wasm"),
        ("/reissbrett-web-0123456789abcdef.js", "text/javascript; charset=utf-8"),
        ("/snippets/logo.svg", "image/svg+xml"),
        ("/styles.css", "text/css; charset=utf-8"),
        ("/data.json", "application/json"),
        ("/icon.png", "image/png"),
    ] {
        let r = b.get(path);
        assert_eq!((r.status, r.header("content-type")), (200, Some(kind)), "{path}");
        let immutable = r.header("cache-control").unwrap().contains("immutable");
        assert_eq!(immutable, path.contains("0123456789abcdef"), "{path}");
    }
    assert_eq!(b.get("/reissbrett-web-0123456789abcdef_bg.wasm").body, b"\0asm\x01\0\0\0");
    assert_eq!(b.get("/snippets/").status, 404, "a directory without an index");
    assert_eq!(b.get("/nothing").status, 404);
    // The login and setup pages stay reachable without a session.
    assert_eq!(stranger.get("/login").status, 200);
    assert_eq!(b.send("HEAD", "/styles.css", None).status, 200);
    assert_eq!(b.send("DELETE", "/styles.css", None).status, 405);
    // Nothing outside the directory, however it is spelled.
    for path in [
        "/../outside.txt",
        "/%2e%2e/outside.txt",
        "/%2E%2E/outside.txt",
        "/..%2foutside.txt",
        "/%2e%2e%2foutside.txt",
        "/snippets/../../outside.txt",
        "/snippets/%2e%2e/%2e%2e/outside.txt",
        "/..\\outside.txt",
        "/..%5coutside.txt",
        "/snippets\\..\\..\\outside.txt",
        "//outside.txt",
        "/./../outside.txt",
        "/%00",
        "/C:/Windows/win.ini",
        "/%2e%2e/%2e%2e/%2e%2e/etc/passwd",
        "/.secret",
        "/snippets/.%2e/.secret",
    ] {
        let r = b.get(path);
        assert!(r.status == 404 && !r.text().contains("TOP SECRET") && !r.text().contains("dotfile"), "{path}: {}", r.status);
    }
    // The absolute path of a file outside is no more than a name that isn't there.
    let outside = percent_encode(&dir.path().join("outside.txt").to_string_lossy());
    assert_eq!(b.get(&format!("/{outside}")).status, 404);
}

#[cfg(unix)]
#[test]
fn a_link_out_of_the_web_directory_is_not_followed() {
    let dir = TempDir::new("web-symlink");
    let (server, cfg) = serve(&dir);
    let mut b = first_account(server.addr(), &cfg);
    std::fs::write(dir.path().join("outside.txt"), "TOP SECRET").unwrap();
    let web = cfg.web_dir.clone().unwrap();
    std::os::unix::fs::symlink(dir.path().join("outside.txt"), web.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(dir.path(), web.join("up")).unwrap();
    std::fs::write(web.join("real.txt"), "fine").unwrap();
    std::os::unix::fs::symlink(web.join("real.txt"), web.join("inside.txt")).unwrap();
    for path in ["/link.txt", "/up/outside.txt"] {
        let r = b.get(path);
        assert!(r.status == 404 && !r.text().contains("TOP SECRET"), "{path}");
    }
    assert_eq!(b.get("/inside.txt").text(), "fine", "a link that stays inside is fine");
}

#[test]
fn without_accounts_the_server_is_what_it_was() {
    let dir = TempDir::new("web-off");
    let server = crate::start(&config(dir.path())).unwrap();
    let r = raw(server.addr(), b"GET /login HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
    assert_ne!(r.status, 200, "no sign-in page");
    assert!(!dir.path().join(ACCOUNTS).exists() && !dir.path().join(SETUP_TOKEN).exists());
    assert_eq!(raw(server.addr(), b"GET /healthz HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").status, 200);
}

#[test]
fn accounts_alone_have_a_sign_in_without_a_web_client() {
    let dir = TempDir::new("web-noclient");
    let cfg = Config { accounts: true, ..config(dir.path()) };
    let server = crate::start(&cfg).unwrap();
    let mut b = first_account(server.addr(), &cfg);
    let r = b.get("/");
    assert!(r.status == 200 && r.text().contains("no web client"), "{}", r.text());
    assert_eq!(b.get("/healthz").status, 200, "uptime checks still answer");
}

#[test]
fn a_web_directory_without_an_index_is_refused_at_start() {
    let dir = TempDir::new("web-bad-dir");
    let cfg = Config { web_dir: Some(dir.path().to_path_buf()), ..config(dir.path()) };
    assert!(crate::start(&cfg).err().unwrap().contains("web_dir"));
}
