//! The desktop app's account client (`reissbrett_collab_net::account`) against this server, the real
//! one on its real store: password sign-in, the browser flow with a person's browser played by the
//! test, a saved sign-in that rotates its refresh token, the account's file list, and what ending
//! the sign-in does at the server.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use reissbrett_collab::Client;
use reissbrett_collab::message::ServerMsg;
use reissbrett_collab_net::account::{Accounts, Opener};
use reissbrett_engine::account::{AccountReq, Secret};
use serde_json::{Value, json};

use crate::accounts::Accounts as ServerAccounts;
use crate::config::Config;
use crate::oauth_tests::{Browser, PASSWORD, hidden_fields, request};
use crate::test_util::{Raw, TempDir, config};

fn serve(dir: &TempDir) -> (crate::Running, SocketAddr) {
    let cfg = Config { accounts: true, data: dir.path().join("data"), ..config(dir.path()) };
    std::fs::create_dir_all(&cfg.data).unwrap();
    let accounts = ServerAccounts::open(&cfg.data).unwrap();
    accounts.add("Ada", "ada@example.com", PASSWORD, true, crate::store::now()).unwrap();
    let server = crate::start(&cfg).unwrap();
    let addr = server.addr();
    (server, addr)
}

/// What the app says to sign in with an email and a password.
fn password(addr: SocketAddr, email: &str, password: &str) -> AccountReq {
    AccountReq::Password { server: format!("http://{addr}"), email: email.into(), password: Secret::new(password) }
}

/// "The system browser": a person who is (or isn't) signed in to the server in their browser
/// opens the address, answers the consent page with `decision`, and the browser follows the
/// redirect to the app's own listener.
fn browser(addr: SocketAddr, decision: &'static str) -> Opener {
    Arc::new(move |url: &str| {
        let target = url.strip_prefix(&format!("http://{addr}")).unwrap_or(url).to_string();
        std::thread::spawn(move || {
            let mut b = Browser::new(addr);
            assert_eq!(b.sign_in("ada@example.com", PASSWORD, "").status, 303);
            let page = b.get(&target);
            assert_eq!(page.status, 200, "{}", page.text());
            let mut fields = hidden_fields(&page.text());
            fields.push(("decision".into(), decision.into()));
            let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let done = b.post("/oauth/authorize", &refs);
            assert_eq!(done.status, 303, "{}", done.text());
            // The browser goes where the server says: the app's listener on a loopback port.
            let back = done.location().strip_prefix("http://").unwrap().to_string();
            let (host, path) = back.split_once('/').unwrap();
            let r = request(host.parse().unwrap(), "GET", &format!("/{path}"), &[], b"");
            assert_eq!(r.status, 200, "{}", r.text());
        });
        true
    })
}

fn bearer(token: &str) -> [(&'static str, String); 1] {
    [("Authorization", format!("Bearer {token}"))]
}

/// `GET path` of the API with a bearer token: the status.
fn status_with(addr: SocketAddr, path: &str, token: &str) -> u16 {
    let h = bearer(token);
    request(addr, "GET", &format!("/api/v1{path}"), &[(h[0].0, h[0].1.as_str())], b"").status
}

fn saved_refresh_token(store: &Path) -> String {
    serde_json::from_slice::<Value>(&std::fs::read(store).unwrap()).unwrap()["refreshToken"].as_str().unwrap().to_string()
}

/// Make a file for Ada through the API with a bearer token.
fn make_file(addr: SocketAddr, token: &str, name: &str) -> String {
    let h = bearer(token);
    let r = request(
        addr,
        "POST",
        "/api/v1/files",
        &[(h[0].0, h[0].1.as_str()), ("Content-Type", "application/json")],
        json!({"name": name}).to_string().as_bytes(),
    );
    assert_eq!(r.status, 201, "{}", r.text());
    r.json()["id"].as_str().unwrap().to_string()
}

#[test]
fn a_password_sign_in_lists_the_accounts_files_and_survives_a_restart_with_a_rotated_token() {
    let dir = TempDir::new("desktop-password");
    let (_server, addr) = serve(&dir);
    let store = dir.path().join("settings").join("server-account.json");
    let app = Accounts::new(Some(store.clone()), None);
    // A wrong password is refused with a reason a person can act on, and nothing is kept.
    let wrong = app.handle(password(addr, "ada@example.com", "not the password")).unwrap_err();
    assert!(wrong.contains("password"), "{wrong}");
    assert!(app.info().is_none() && !store.exists());
    // The right one signs in: who, no token in what the engine may show, a saved refresh token.
    let info = app.handle(password(addr, "ada@example.com", PASSWORD)).unwrap().unwrap();
    assert_eq!((info.name.as_str(), info.email.as_str(), info.files), ("Ada", "ada@example.com", Some(0)));
    assert!(info.plain_http, "the test server speaks plain http");
    let (_, access) = app.access_token().unwrap();
    let first_refresh = saved_refresh_token(&store);
    assert!(access.starts_with("fct_") && first_refresh.starts_with("fcr_"));
    // The files the server lists are the ones of the account, as the client reads them.
    let id = make_file(addr, &access, "Brand board");
    let files = app.files().unwrap();
    assert_eq!(files.iter().map(|f| (f.id.as_str(), f.name.as_str(), f.shared)).collect::<Vec<_>>(), [(id.as_str(), "Brand board", false)]);
    assert!(files[0].updated.is_some_and(|t| t > 1_000_000_000), "the server's `updated` is read as seconds since 1970");
    // The access token is also what opens the file over the live protocol.
    let mut raw = Raw::connect(addr);
    raw.send(&Client::hello(&id, &format!("acct.{access}"), "Ada's desktop", ""));
    assert!(matches!(raw.next(), ServerMsg::Welcome { .. }));
    // After a restart only the refresh token is left: the first request renews the sign-in, and
    // the server rotates the token, so the saved one is the new one and the old one is dead.
    let restarted = Accounts::new(Some(store.clone()), None);
    assert_eq!(restarted.info().map(|i| i.email), Some("ada@example.com".to_string()));
    assert_eq!(restarted.files().unwrap().len(), 1);
    let second_refresh = saved_refresh_token(&store);
    assert_ne!(first_refresh, second_refresh, "the refresh token is replaced on use");
    let reused = request(
        addr,
        "POST",
        "/api/v1/session/refresh",
        &[("Content-Type", "application/json")],
        json!({"refresh_token": first_refresh}).to_string().as_bytes(),
    );
    assert_eq!(reused.status, 401, "a rotated refresh token is no good any more");
    // And the renewed sign-in keeps working through another renewal.
    let (_, renewed) = restarted.access_token().unwrap();
    assert_eq!(status_with(addr, "/me", &renewed), 200);
}

#[test]
fn the_browser_flow_signs_the_app_in_with_a_loopback_redirect_and_a_decline_does_not() {
    let dir = TempDir::new("desktop-browser");
    let (_server, addr) = serve(&dir);
    let store = dir.path().join("server-account.json");
    // The person allows it in their browser: the app is signed in, with the token the server
    // made for the desktop client and nothing more than a refresh token kept.
    let app = Accounts::with_wait(Some(store.clone()), Some(browser(addr, "allow")), std::time::Duration::from_secs(30));
    let info = app.handle(AccountReq::Browser { server: format!("http://{addr}") }).unwrap().unwrap();
    assert_eq!((info.name.as_str(), info.email.as_str()), ("Ada", "ada@example.com"), "the name comes from /me when the token answer has none");
    let (_, access) = app.access_token().unwrap();
    assert_eq!(status_with(addr, "/me", &access), 200);
    assert_eq!(status_with(addr, "/files", &access), 200, "the scope the app asks for covers the files");
    assert!(saved_refresh_token(&store).starts_with("fcr_"));
    // It shows up on the page of connected apps as the desktop app.
    let mut b = Browser::new(addr);
    assert_eq!(b.sign_in("ada@example.com", PASSWORD, "").status, 303);
    assert!(b.get("/account/connections").text().contains("reissbrett-desktop"));
    // A person who says no leaves the app signed out, with the server's reason.
    let declined = Accounts::with_wait(None, Some(browser(addr, "deny")), std::time::Duration::from_secs(30));
    let why = declined.handle(AccountReq::Browser { server: format!("http://{addr}") }).unwrap_err();
    assert!(declined.info().is_none(), "{why}");
}

#[test]
fn disconnecting_ends_the_session_at_the_server_and_revoking_it_there_ends_the_apps() {
    let dir = TempDir::new("desktop-disconnect");
    let (_server, addr) = serve(&dir);
    let store = dir.path().join("server-account.json");
    let app = Accounts::new(Some(store.clone()), None);
    app.handle(password(addr, "ada@example.com", PASSWORD)).unwrap();
    let (_, access) = app.access_token().unwrap();
    let refresh = saved_refresh_token(&store);
    assert_eq!(status_with(addr, "/me", &access), 200);
    // Disconnect: this computer forgets at once, and the server no longer honours either token.
    assert!(app.disconnect().is_none() && !store.exists());
    assert_eq!(status_with(addr, "/me", &access), 401, "the access token ended with the sign-out");
    let r = request(
        addr,
        "POST",
        "/api/v1/session/refresh",
        &[("Content-Type", "application/json")],
        json!({"refresh_token": refresh}).to_string().as_bytes(),
    );
    assert_eq!(r.status, 401);
    // The other way round: a sign-in the person ended at the server (the connected apps page) is
    // found out at the next request, and the app signs itself out with the reason.
    let app = Accounts::with_wait(Some(store.clone()), Some(browser(addr, "allow")), std::time::Duration::from_secs(30));
    app.handle(AccountReq::Browser { server: format!("http://{addr}") }).unwrap();
    let mut b = Browser::new(addr);
    assert_eq!(b.sign_in("ada@example.com", PASSWORD, "").status, 303);
    let fields = hidden_fields(&b.get("/account/connections").text());
    assert!(fields.iter().any(|(k, v)| k == "client" && v == "reissbrett-desktop"));
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(b.post("/account/connections/revoke", &refs).status, 200);
    let err = app.files().unwrap_err();
    assert!(err.contains("connect again"), "{err}");
    assert!(app.info().is_none() && !store.exists(), "a sign-in the server ended is forgotten");
}

/// What a person does with the code a program shows: signs in on the server's page and answers.
fn person_answers(addr: SocketAddr, decision: &str, code: &reissbrett_collab_net::account::DeviceCode) {
    let mut b = Browser::new(addr);
    assert_eq!(b.sign_in("ada@example.com", PASSWORD, "").status, 303);
    let page = b.get(&format!("/oauth/device?user_code={}", code.user_code));
    assert_eq!(page.status, 200, "{}", page.text());
    let mut fields = hidden_fields(&page.text());
    fields.push(("decision".into(), decision.into()));
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(b.post("/oauth/device", &refs).status, 200);
}

#[test]
fn a_program_with_no_browser_signs_in_with_a_code_and_keeps_the_sign_in() {
    let dir = TempDir::new("desktop-device");
    let (_server, addr) = serve(&dir);
    let store = dir.path().join("cli-account.json");
    let cli = Accounts::new(Some(store.clone()), None);
    let shown = std::sync::Mutex::new(None);
    let info = cli
        .sign_in_device(
            &format!("http://{addr}"),
            &|code| {
                // The code is what the person is told; they answer on another device.
                assert!(code.verification_uri.ends_with("/oauth/device") && code.user_code.len() == 9, "{code:?}");
                *shown.lock().unwrap() = Some(code.clone());
                person_answers(addr, "allow", code);
            },
            &|| false,
            Some(std::time::Duration::from_millis(50)),
        )
        .unwrap()
        .unwrap();
    assert_eq!((info.email.as_str(), info.name.as_str()), ("ada@example.com", "Ada"));
    // It works like any other sign-in: the account's files, and a sign-in that survives a restart.
    assert!(cli.files().unwrap().is_empty());
    let again = Accounts::new(Some(store.clone()), None);
    assert_eq!(again.info().map(|i| i.email), Some("ada@example.com".to_string()));
    assert!(again.files().is_ok());
    // The token the server gave is good at the server, and signing out forgets it here.
    let (_, access) = again.access_token().unwrap();
    assert_eq!(request(addr, "GET", "/api/v1/me", &[("Authorization", &format!("Bearer {access}"))], b"").status, 200);
    again.disconnect();
    assert!(!store.exists());
}

#[test]
fn a_sign_in_with_a_code_the_person_denies_or_the_program_gives_up_keeps_nothing() {
    let dir = TempDir::new("desktop-device-denied");
    let (_server, addr) = serve(&dir);
    let store = dir.path().join("cli-account.json");
    let cli = Accounts::new(Some(store.clone()), None);
    let pace = Some(std::time::Duration::from_millis(50));
    let denied = cli.sign_in_device(&format!("http://{addr}"), &|code| person_answers(addr, "deny", code), &|| false, pace).unwrap_err();
    assert!(denied.contains("denied"), "{denied}");
    let gave_up = cli.sign_in_device(&format!("http://{addr}"), &|_| {}, &|| true, pace).unwrap_err();
    assert!(gave_up.contains("cancelled"), "{gave_up}");
    assert!(cli.info().is_none() && !store.exists());
    // A server that isn't one with accounts says so, not "denied".
    let nothing = cli.sign_in_device("http://127.0.0.1:9", &|_| {}, &|| false, pace).unwrap_err();
    assert!(nothing.contains("couldn't reach"), "{nothing}");
}

#[test]
fn a_file_of_the_account_is_edited_live_from_a_program_with_no_window_and_the_edit_stays_on_the_server() {
    use reissbrett_collab_net::remote::Remote;
    let dir = TempDir::new("desktop-remote");
    let (_server, addr) = serve(&dir);
    let store = dir.path().join("cli-account.json");
    let first = Accounts::new(Some(store.clone()), None);
    first.handle(password(addr, "ada@example.com", PASSWORD)).unwrap();
    let made = first.files_request(reissbrett_engine::live::FilesReq::Create { name: "Landing".into() }).unwrap();
    let reissbrett_engine::live::FilesReply::File(file) = made else { panic!("a file") };

    // One program run edits the file by its name and ends.
    let mut remote = Remote::open(first, "Landing").unwrap();
    assert_eq!(remote.id, file.id);
    remote.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 30, "height": 20, "name": "FromTheCli"})).unwrap();
    remote.settle();
    drop(remote);

    // The next run is a new program with only the kept sign-in: it finds the edit, by id this time.
    let again = Accounts::new(Some(store), None);
    let remote = Remote::open(again, &file.id).unwrap();
    assert!(remote.doc().unwrap().nodes().any(|n| n.name == "FromTheCli"));

    // A name nobody has, and a file that isn't there, are told apart from a server that can't be reached.
    let nobody = Remote::open(Accounts::new(Some(dir.path().join("cli-account.json")), None), "Nothing here").err().unwrap();
    assert!(nobody.contains("no file"), "{nobody}");
}

#[test]
fn the_sign_in_of_a_program_with_a_code_reaches_the_servers_mcp() {
    let dir = TempDir::new("desktop-mcp-bridge");
    let (_server, addr) = serve(&dir);
    let cli = Accounts::new(Some(dir.path().join("cli-account.json")), None);
    cli.sign_in_device(&format!("http://{addr}"), &|code| person_answers(addr, "allow", code), &|| false, Some(std::time::Duration::from_millis(50)))
        .unwrap();
    cli.files_request(reissbrett_engine::live::FilesReq::Create { name: "Landing".into() }).unwrap();

    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}});
    let answer = cli.mcp_request(&init).unwrap().unwrap();
    assert!(answer["result"]["protocolVersion"].is_string(), "{answer}");
    // A notification is only taken.
    assert!(cli.mcp_request(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).unwrap().is_none());
    // The account's files are there, with no session id kept from call to call.
    let listed = cli
        .mcp_request(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "list_files", "arguments": {}}}))
        .unwrap()
        .unwrap();
    assert!(listed.to_string().contains("Landing"), "{listed}");
}
