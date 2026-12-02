//! The whole path an AI agent takes, on the server's own store (no stand-ins): an account signs in
//! with OAuth, the agent uses MCP over HTTP to make and edit a file, a second client of the same
//! account sees it, another account sees nothing, and ending the app's access ends the agent.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reissbrett_collab::Client;
use reissbrett_collab::message::ServerMsg;
use serde_json::{Value, json};

use crate::accounts::Accounts;
use crate::config::Config;
use crate::mcp_tests::{Agent, access, post, text};
use crate::oauth_tests::{PASSWORD, connect, connect_as, hidden_fields, request};
use crate::store::Store;
use crate::test_util::{Raw, TempDir, config};
use reissbrett_collab_net::hub::Backend;

/// A server with accounts and the real store (the files of an account are the server's own), and
/// Ada and Bo on it.
fn serve(dir: &TempDir) -> (crate::Running, Config, Accounts) {
    let cfg = Config { accounts: true, data: dir.path().join("data"), ..config(dir.path()) };
    std::fs::create_dir_all(&cfg.data).unwrap();
    let accounts = Accounts::open(&cfg.data).unwrap();
    accounts.add("Ada", "ada@example.com", PASSWORD, true, crate::store::now()).unwrap();
    accounts.add("Bo", "bo@example.com", PASSWORD, false, crate::store::now()).unwrap();
    // Checked often, so a revoked credential is felt within a moment.
    (crate::start_checking(&cfg, Some(Duration::from_millis(40))).unwrap(), cfg, accounts)
}

/// A JSON request to `/api/v1` with a bearer token.
fn api(addr: SocketAddr, method: &str, path: &str, token: &str, body: Option<Value>) -> (u16, Value) {
    let bearer = format!("Bearer {token}");
    let text = body.map(|b| b.to_string());
    let r = request(
        addr,
        method,
        &format!("/api/v1{path}"),
        &[("Authorization", &bearer), ("Content-Type", "application/json")],
        text.as_deref().unwrap_or("").as_bytes(),
    );
    (r.status, if r.body.is_empty() { Value::Null } else { r.json() })
}

fn names(files: &Value) -> Vec<String> {
    files.as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap().to_string()).collect()
}

/// What a client of `file` that says hello with a fresh WebSocket ticket of the account `token`
/// belongs to is welcomed with: whether the document has a node called `name`.
fn sees(addr: SocketAddr, token: &str, file: &str, name: &str) -> bool {
    let (status, t) = api(addr, "GET", "/ws-ticket", token, None);
    assert_eq!(status, 200, "{t}");
    let mut raw = Raw::connect(addr);
    raw.send(&Client::hello(file, &format!("acct.{}", t["ticket"].as_str().unwrap()), "Ada in the browser", ""));
    let client = Client::join(raw.next()).unwrap();
    !client.document().find_by_name(name, None).is_empty()
}

/// Until `f` holds (the agent's edits arrive when the server has them).
fn within(secs: u64, what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn file_id(result: &Value) -> String {
    serde_json::from_str::<Value>(&text(result)).unwrap()["file"]["id"].as_str().unwrap().to_string()
}

#[test]
fn an_agent_signed_in_with_oauth_edits_its_accounts_file_and_the_account_sees_it() {
    let dir = TempDir::new("e2e-agent");
    let (server, _cfg, _accounts) = serve(&dir);
    let addr = server.addr();
    // Ada's app signs in (authorization code with PKCE) and starts an MCP session.
    let (ada, client, _browser) = connect(addr, "files mcp");
    let (ada_token, ada_refresh) = (access(&ada), ada["refresh_token"].as_str().unwrap().to_string());
    let mut agent = Agent::start(addr, &ada_token);
    assert_eq!(names(&serde_json::from_str::<Value>(&text(&agent.tool("list_files", json!({})))).unwrap()["files"]), Vec::<String>::new());
    // It makes a file (which opens it live) and draws in it.
    let created = agent.tool("create_file", json!({"name": "Landing"}));
    assert_eq!(created["isError"], false, "{created}");
    let id = file_id(&created);
    let drawn = agent.tool("create_node", json!({"type": "rectangle", "name": "AgentBox", "x": 10, "y": 10, "width": 50, "height": 40}));
    assert_eq!(drawn["isError"], false, "{drawn}");
    // The web API lists the same file, and a second client of the account (the browser's way in,
    // with a ticket) sees the agent's edit as it arrives.
    let (status, files) = api(addr, "GET", "/files", &ada_token, None);
    assert_eq!((status, names(&files)), (200, vec!["Landing".to_string()]));
    within(20, "the agent's rectangle in a second client", || sees(addr, &ada_token, &id, "AgentBox"));
    // Refreshing the app's token keeps the agent's connection (what it hangs on is the same).
    within(5, "the second client to leave", || server.connections() == 1);
    let refreshed = crate::oauth_tests::token(addr, &[("grant_type", "refresh_token"), ("refresh_token", &ada_refresh), ("client_id", &client)]);
    assert_eq!(refreshed.status, 200, "{}", refreshed.text());
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(server.connections(), 1, "a refresh doesn't end what the agent opened");
}

#[test]
fn another_accounts_token_reaches_none_of_a_files_doors() {
    let dir = TempDir::new("e2e-isolation");
    let (server, _cfg, _accounts) = serve(&dir);
    let addr = server.addr();
    let (ada, ..) = connect(addr, "files mcp");
    let (bo, ..) = connect_as(addr, "bo@example.com", "files mcp");
    let (ada_token, bo_token) = (access(&ada), access(&bo));
    let mut agent_a = Agent::start(addr, &ada_token);
    let mut agent_b = Agent::start(addr, &bo_token);
    let id = file_id(&agent_a.tool("create_file", json!({"name": "Ada's"})));
    agent_b.tool("create_file", json!({"name": "Bo's"}));
    // MCP: each lists its own, and Bo can't open Ada's by its id.
    let listed = |agent: &mut Agent| names(&serde_json::from_str::<Value>(&text(&agent.tool("list_files", json!({})))).unwrap()["files"]);
    assert_eq!((listed(&mut agent_a), listed(&mut agent_b)), (vec!["Ada's".to_string()], vec!["Bo's".to_string()]));
    let theirs = agent_b.tool("open_file", json!({"file": id}));
    assert_eq!(theirs["isError"], true);
    // The JSON API: the same lists, and what Bo does to Ada's file's id is "not found".
    assert_eq!(names(&api(addr, "GET", "/files", &bo_token, None).1), ["Bo's"]);
    for (method, body) in [("PATCH", Some(json!({"name": "Mine now"}))), ("DELETE", None)] {
        assert_eq!(api(addr, method, &format!("/files/{id}"), &bo_token, body).0, 404, "{method}");
    }
    // The WebSocket: Bo's ticket and Bo's access token don't open it either.
    let (_, ticket) = api(addr, "GET", "/ws-ticket", &bo_token, None);
    for token in [ticket["ticket"].as_str().unwrap(), bo_token.as_str()] {
        let mut raw = Raw::connect(addr);
        raw.send(&Client::hello(&id, &format!("acct.{token}"), "Bo", ""));
        assert!(matches!(raw.next(), ServerMsg::Refused { .. }));
    }
    // And Ada's file is still there, with its owner.
    assert_eq!(names(&api(addr, "GET", "/files", &ada_token, None).1), ["Ada's"]);
}

#[test]
fn a_token_without_the_scope_files_doesnt_reach_the_files_api_or_the_websocket() {
    let dir = TempDir::new("e2e-scope");
    let (server, _cfg, _accounts) = serve(&dir);
    let addr = server.addr();
    let (full, ..) = connect(addr, "files mcp");
    let id = api(addr, "POST", "/files", &access(&full), Some(json!({"name": "Mine"}))).1["id"].as_str().unwrap().to_string();
    let (mcp_only, ..) = connect(addr, "mcp");
    let token = access(&mcp_only);
    for (method, path) in [("GET", "/files"), ("POST", "/files"), ("GET", "/ws-ticket")] {
        let (status, body) = api(addr, method, path, &token, Some(json!({"name": "x"})));
        assert_eq!((status, body["error"].as_str()), (403, Some("insufficient_scope")), "{method} {path}");
    }
    let mut raw = Raw::connect(addr);
    raw.send(&Client::hello(&id, &format!("acct.{token}"), "App", ""));
    assert!(matches!(raw.next(), ServerMsg::Refused { .. }), "a token for MCP alone doesn't open the file over the socket");
    // It can still say who it is... and end itself.
    assert_eq!(api(addr, "DELETE", "/session", &token, None).0, 204);
    assert_eq!(api(addr, "GET", "/files", &access(&full), None).0, 200);
}

#[test]
fn ending_an_apps_access_ends_the_agent_and_the_files_it_has_open() {
    let dir = TempDir::new("e2e-revoke");
    let (server, _cfg, accounts) = serve(&dir);
    let addr = server.addr();
    // Three ways to end it: the person revokes the app; the password changes; the app signs out.
    // Each ends the same: the MCP session and its WebSocket.
    for way in ["revoke", "password", "sign-out"] {
        let (t, client, mut browser) = connect(addr, "files mcp");
        let token = access(&t);
        let mut agent = Agent::start(addr, &token);
        let opened = agent.tool("create_file", json!({"name": way}));
        assert_eq!(opened["isError"], false, "{opened}");
        let before = server.connections();
        assert!(before >= 1);
        match way {
            "revoke" => {
                let page = browser.get("/account/connections");
                let fields = hidden_fields(&page.text());
                assert!(fields.iter().any(|(k, v)| k == "client" && *v == client));
                let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                assert_eq!(browser.post("/account/connections/revoke", &refs).status, 200);
            }
            "password" => accounts.set_password("ada@example.com", "a different password").unwrap(),
            _ => assert_eq!(api(addr, "DELETE", "/session", &token, None).0, 204),
        }
        let ping = json!({"jsonrpc": "2.0", "id": 9, "method": "ping"});
        assert_eq!(post(addr, &token, Some(&agent.session), &ping).status, 401, "{way}: the token is dead");
        let end = Instant::now() + Duration::from_secs(10);
        while server.connections() >= before && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(server.connections() < before, "{way}: the agent's connection to its file stayed open");
        accounts.set_password("ada@example.com", PASSWORD).unwrap();
    }
}

#[test]
fn an_mcp_sessions_hello_token_is_good_again_at_each_reconnect_until_its_access_ends() {
    // A ticket is good once; the session's own token is good until what it hangs on ends.
    let dir = TempDir::new("e2e-resume");
    let cfg = Config { accounts: true, data: dir.path().join("data"), ..config(dir.path()) };
    std::fs::create_dir_all(&cfg.data).unwrap();
    let accounts = Arc::new(Accounts::open(&cfg.data).unwrap());
    let (ada, bo) =
        (accounts.add("Ada", "ada@example.com", PASSWORD, true, 1).unwrap(), accounts.add("Bo", "bo@example.com", PASSWORD, false, 1).unwrap());
    let mut store = Store::open(&cfg.data, cfg.store()).unwrap();
    store.use_accounts(accounts.clone());
    let file = store.create_account_file(&ada.id, "Mine").unwrap().id;
    let now = crate::store::now();
    let pair = accounts.issue_scoped(&ada, "client", "mcp", now).unwrap();
    let hello = accounts.agent_token(&ada, &pair.family, now).unwrap();
    let ticket = accounts.ticket(&ada, &pair.family, now).unwrap();
    for _ in 0..3 {
        assert!(store.admit(&file, &hello).is_ok(), "the session's token says hello as often as it must");
    }
    assert!(store.admit(&file, &format!("acct.{ticket}")).is_ok());
    assert!(store.admit(&file, &format!("acct.{ticket}")).is_err(), "a ticket is used up");
    // Not another account's file, and not once the app's access (what it hangs on) has ended.
    let theirs = store.create_account_file(&bo.id, "Theirs").unwrap().id;
    assert!(store.admit(&theirs, &hello).is_err());
    // A refresh keeps it good.
    let renewed = accounts.refresh(&pair.refresh, now).unwrap().unwrap();
    assert!(store.admit(&file, &hello).is_ok());
    let link = format!("acct:{}", renewed.family);
    assert!(store.still_valid(&file, &link).is_ok());
    accounts.revoke_family(&renewed.family);
    assert!(store.admit(&file, &hello).is_err());
    assert!(store.still_valid(&file, &link).is_err(), "and the connection it opened is cut at the next check");
}
