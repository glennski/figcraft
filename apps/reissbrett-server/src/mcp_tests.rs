//! MCP over HTTP on real sockets: signing in to it, what a session is, whose files an agent
//! reaches, and that nothing it does touches a path.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use reissbrett_engine::Session;
use reissbrett_engine::live::Published;
use serde_json::{Value, json};

use crate::accounts::Account;
use crate::oauth_tests::{Resp, connect, connect_as, request, serve_with};
use crate::test_util::{TempDir, publish, pump, session};
use crate::web::mcp::{AccountFiles, FileRef};

const JSON: [(&str, &str); 2] = [("Content-Type", "application/json"), ("Accept", "application/json, text/event-stream")];

/// Two accounts' files, each with the link that opens it, and what was asked for.
#[derive(Default)]
struct Files {
    entries: Mutex<Vec<(String, FileRef, String)>>,
    /// `(account, file)` of every link made.
    links: Mutex<Vec<(String, String)>>,
    server: Mutex<Option<(SocketAddr, PathBuf)>>,
}

impl Files {
    fn add(&self, account: &str, name: &str, p: &Published) {
        let file = FileRef { id: p.file.clone(), name: name.into(), bytes: 1, updated: 2 };
        self.entries.lock().unwrap().push((account.into(), file, p.edit.clone()));
    }
}

impl AccountFiles for Files {
    fn list(&self, account: &str) -> Result<Vec<FileRef>, String> {
        Ok(self.entries.lock().unwrap().iter().filter(|e| e.0 == account).map(|e| e.1.clone()).collect())
    }

    fn create(&self, account: &str, name: &str) -> Result<FileRef, String> {
        let (addr, data) = self.server.lock().unwrap().clone().ok_or("no server")?;
        // The server keeps what a session publishes after the session is gone.
        let mut maker = session("maker");
        let p = publish(&mut maker, &data, addr);
        self.add(account, name, &p);
        Ok(self.list(account)?.into_iter().find(|f| f.id == p.file).ok_or("lost")?)
    }

    fn link(&self, account: &Account, file: &str, _: SocketAddr, _: &str) -> Result<String, String> {
        self.links.lock().unwrap().push((account.id.clone(), file.to_string()));
        let entries = self.entries.lock().unwrap();
        entries.iter().find(|e| e.0 == account.id && e.1.id == file).map(|e| e.2.clone()).ok_or_else(|| "not yours".into())
    }
}

fn ids(cfg: &crate::config::Config) -> (String, String) {
    let accounts = crate::accounts::Accounts::open(&cfg.data).unwrap();
    (accounts.find("ada@example.com").unwrap().id, accounts.find("bo@example.com").unwrap().id)
}

fn start(tag: &str) -> (TempDir, crate::Running, crate::config::Config, Arc<Files>) {
    let dir = TempDir::new(tag);
    let files = Arc::new(Files::default());
    let (server, cfg) = serve_with(&dir, files.clone());
    *files.server.lock().unwrap() = Some((server.addr(), cfg.data.clone()));
    (dir, server, cfg, files)
}

pub(crate) fn access(t: &Value) -> String {
    t["access_token"].as_str().unwrap().to_string()
}

pub(crate) fn post(addr: SocketAddr, token: &str, session: Option<&str>, body: &Value) -> Resp {
    let bearer = format!("Bearer {token}");
    let mut headers: Vec<(&str, &str)> = JSON.to_vec();
    if !token.is_empty() {
        headers.push(("Authorization", &bearer));
    }
    if let Some(s) = session {
        headers.push(("Mcp-Session-Id", s));
    }
    request(addr, "POST", "/mcp", &headers, body.to_string().as_bytes())
}

/// An MCP client: a session made by `initialize`.
pub(crate) struct Agent {
    addr: SocketAddr,
    token: String,
    pub(crate) session: String,
    next: u64,
}

impl Agent {
    pub(crate) fn start(addr: SocketAddr, token: &str) -> Agent {
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test-agent", "version": "1"}}});
        let r = post(addr, token, None, &init);
        assert_eq!(r.status, 200, "{}", r.text());
        let session = r.header("mcp-session-id").expect("a session id").to_string();
        let a = Agent { addr, token: token.into(), session, next: 2 };
        let done = post(addr, token, Some(&a.session), &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        assert_eq!(done.status, 202);
        a
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let r = post(self.addr, &self.token, Some(&self.session), &json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}));
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()
    }

    /// A tool's result (`isError`, `content`).
    pub(crate) fn tool(&mut self, name: &str, args: Value) -> Value {
        let r = self.rpc("tools/call", json!({"name": name, "arguments": args}));
        assert!(r.get("error").is_none(), "{r}");
        r["result"].clone()
    }
}

pub(crate) fn text(result: &Value) -> String {
    result["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

#[test]
fn without_a_token_the_answer_says_where_to_sign_in() {
    let (_dir, server, _cfg, _files) = start("mcp-401");
    let addr = server.addr();
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let metadata = format!("http://{addr}/.well-known/oauth-protected-resource");
    let r = post(addr, "", None, &ping);
    assert_eq!(r.status, 401);
    assert_eq!(r.header("www-authenticate"), Some(format!("Bearer resource_metadata=\"{metadata}\"").as_str()));
    // A token that isn't one, one that ran out, and one for something else are told so.
    let r = post(addr, "fct_not-a-token", None, &ping);
    assert_eq!(r.status, 401);
    assert_eq!(r.header("www-authenticate"), Some(format!("Bearer error=\"invalid_token\", resource_metadata=\"{metadata}\"").as_str()));
    let (t, _, _) = connect(addr, "files mcp");
    let refresh = t["refresh_token"].as_str().unwrap();
    assert_eq!(post(addr, refresh, None, &ping).status, 401, "a refresh token isn't a bearer token");
    // What it points at says who signs people in.
    let doc = request(addr, "GET", "/.well-known/oauth-protected-resource", &[], b"").json();
    assert_eq!(doc["resource"], format!("http://{addr}/mcp"));
    let issuer = request(addr, "GET", "/.well-known/oauth-authorization-server", &[], b"").json();
    assert_eq!(doc["authorization_servers"], json!([issuer["issuer"]]));
}

#[test]
fn a_token_without_the_scope_mcp_is_refused() {
    let (_dir, server, _cfg, _files) = start("mcp-scope");
    let addr = server.addr();
    let (t, _, _) = connect(addr, "files");
    let r = post(addr, &access(&t), None, &json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}));
    assert_eq!(r.status, 403);
    let challenge = r.header("www-authenticate").unwrap();
    assert!(challenge.contains("error=\"insufficient_scope\"") && challenge.contains("scope=\"mcp\""), "{challenge}");
    // A token with the scope reaches it, with no `initialize` before.
    let (t, _, _) = connect(addr, "mcp");
    assert_eq!(post(addr, &access(&t), None, &json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})).status, 200);
}

#[test]
fn a_session_starts_with_initialize_and_its_id_is_not_needed_again() {
    let (_dir, server, _cfg, _files) = start("mcp-session");
    let addr = server.addr();
    let (t, _, _) = connect(addr, "files mcp");
    let token = access(&t);
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "x"}}});
    let r = post(addr, &token, None, &init);
    assert_eq!(r.status, 200);
    let body = r.json();
    assert_eq!(body["result"]["protocolVersion"], "2025-03-26", "an older revision it supports is kept");
    let hello = body["result"]["instructions"].as_str().unwrap();
    assert!(hello.contains("one account") && hello.contains("no file system"), "{hello}");
    let session = r.header("mcp-session-id").unwrap().to_string();
    assert!(session.len() >= 20);
    let mut agent = Agent { addr, token: token.clone(), session: session.clone(), next: 1 };
    // Its tools: the account's files in place of paths.
    let tools: Vec<String> =
        agent.rpc("tools/list", json!({}))["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    for name in ["list_files", "create_file", "open_file", "create_node", "screenshot"] {
        assert!(tools.contains(&name.to_string()), "{name}");
    }
    assert!(!tools.contains(&"save_file".to_string()) && !tools.contains(&"sync_mappings".to_string()), "{tools:?}");
    assert_eq!(tools.iter().filter(|t| *t == "open_file").count(), 1);
    // The id isn't needed: a request without one, or with one the server never made, is answered
    // (many clients send neither). GET has no stream.
    let ping = json!({"jsonrpc": "2.0", "id": 9, "method": "ping"});
    assert_eq!(post(addr, &token, None, &ping).status, 200);
    let r = post(addr, &token, Some("made-up"), &ping);
    assert_eq!((r.status, r.header("mcp-session-id")), (200, Some("made-up")));
    let get = request(addr, "GET", "/mcp", &[("Authorization", &format!("Bearer {token}"))], b"");
    assert_eq!((get.status, get.header("allow")), (405, Some("POST, DELETE")));
    // Ending the session is taken, and the app still reaches its workspace afterwards.
    let del = request(addr, "DELETE", "/mcp", &[("Authorization", &format!("Bearer {token}")), ("Mcp-Session-Id", &session)], b"");
    assert_eq!(del.status, 204);
    assert_eq!(post(addr, &token, Some(&session), &ping).status, 200);
    // Without a token nothing is answered, whatever the id says.
    assert_eq!(post(addr, "", Some(&session), &ping).status, 401);
}

/// What `workspace_status` lists: the files this workspace has open, as `(file id, front)`.
fn open_files(agent: &mut Agent) -> Vec<(String, bool)> {
    let r = agent.tool("workspace_status", json!({}));
    assert_eq!(r["isError"], false, "{r}");
    let v: Value = serde_json::from_str(&text(&r)).unwrap();
    v["open"].as_array().unwrap().iter().map(|f| (f["file"].as_str().unwrap().to_string(), f["front"].as_bool().unwrap())).collect()
}

#[test]
fn a_client_that_starts_over_on_every_call_finds_its_open_file() {
    let (_dir, server, cfg, files) = start("mcp-stateless");
    let addr = server.addr();
    let (ada, _) = ids(&cfg);
    let mut human = session("Ada in the browser");
    let p = publish(&mut human, &cfg.data, addr);
    files.add(&ada, "Landing", &p);
    let (t, _, _) = connect(addr, "files mcp");
    let token = access(&t);
    let opened = Agent::start(addr, &token).tool("open_file", json!({"file": p.file}));
    assert_eq!(opened["isError"], false, "{opened}");
    // More new sessions than an account may hold at once: each starts over and still has the file.
    for _ in 0..6 {
        let mut again = Agent::start(addr, &token);
        assert_eq!(open_files(&mut again), [(p.file.clone(), true)]);
    }
    let mut agent = Agent::start(addr, &token);
    let made = agent.tool("create_node", json!({"file": p.file, "type": "rectangle", "name": "Box", "x": 0, "y": 0, "width": 20, "height": 20}));
    assert_eq!(made["isError"], false, "{made}");
    let shot = agent.tool("screenshot", json!({"file": p.file}));
    assert_eq!(shot["isError"], false, "a screenshot of the file named in the call: {shot}");
    // The file in front, with no `file` at all, is the one that was opened.
    assert_eq!(Agent::start(addr, &token).tool("inspect_document", json!({}))["isError"], false);
    // Opening it again joins nothing new.
    let again = serde_json::from_str::<Value>(&text(&agent.tool("open_file", json!({"file": p.file})))).unwrap();
    assert_eq!(again["reused"], true);
    assert_eq!(files.links.lock().unwrap().len(), 1, "one join for all those calls");
}

#[test]
fn a_call_without_a_session_header_reaches_the_workspace_and_a_file_named_in_it_opens() {
    let (_dir, server, cfg, files) = start("mcp-headerless");
    let addr = server.addr();
    let (ada, _) = ids(&cfg);
    let mut human = session("Ada in the browser");
    let p = publish(&mut human, &cfg.data, addr);
    files.add(&ada, "Landing", &p);
    let (t, _, _) = connect(addr, "files mcp");
    let token = access(&t);
    let call = |name: &str, args: Value| {
        let r = post(addr, &token, None, &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}));
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()["result"].clone()
    };
    // No initialize, no id, and the file is not open yet: naming it opens it.
    let made = call("create_node", json!({"file": p.file, "type": "rectangle", "name": "NoHeaderBox", "x": 0, "y": 0, "width": 20, "height": 20}));
    assert_eq!(made["isError"], false, "{made}");
    let seen = call("inspect_document", json!({"file": p.file}));
    assert!(text(&seen).contains("NoHeaderBox"), "{seen}");
    assert_eq!(call("close_file", json!({"file": p.file}))["isError"], false);
    let status: Value = serde_json::from_str(&text(&call("workspace_status", json!({})))).unwrap();
    assert_eq!(status["open"], json!([]));
    // A tool that names a file and a document at once is refused, not guessed.
    let both = call("inspect_document", json!({"file": p.file, "document": 1}));
    assert_eq!(both["isError"], true, "{both}");
}

#[test]
fn what_one_app_has_open_is_not_another_apps() {
    let (_dir, server, cfg, files) = start("mcp-apps");
    let addr = server.addr();
    let (ada, _) = ids(&cfg);
    let mut human = session("Ada in the browser");
    let p = publish(&mut human, &cfg.data, addr);
    files.add(&ada, "Landing", &p);
    // Two apps of one person: each has a workspace of its own.
    let (t1, _, _) = connect(addr, "files mcp");
    let (t2, _, _) = connect(addr, "files mcp");
    let (mut one, mut two) = (Agent::start(addr, &access(&t1)), Agent::start(addr, &access(&t2)));
    assert_eq!(one.tool("open_file", json!({"file": p.file}))["isError"], false);
    assert_eq!(open_files(&mut one).len(), 1);
    assert!(open_files(&mut two).is_empty());
}

#[test]
fn messages_are_checked_before_a_session_sees_them() {
    let (_dir, server, _cfg, _files) = start("mcp-shape");
    let addr = server.addr();
    let (t, _, _) = connect(addr, "files mcp");
    let token = access(&t);
    let mut agent = Agent::start(addr, &token);
    let bearer = format!("Bearer {token}");
    let with = |extra: &[(&str, &str)], body: &str| {
        let mut h = vec![("Authorization", bearer.as_str()), ("Mcp-Session-Id", agent.session.as_str())];
        h.extend_from_slice(extra);
        request(addr, "POST", "/mcp", &h, body.as_bytes())
    };
    let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
    assert_eq!(with(&[("Content-Type", "application/json"), ("Accept", "text/html")], ping).status, 406);
    assert_eq!(with(&[("Content-Type", "text/plain")], ping).status, 415);
    assert_eq!(with(&[("Content-Type", "application/json"), ("MCP-Protocol-Version", "1999-01-01")], ping).status, 400);
    assert_eq!(with(&[("Content-Type", "application/json"), ("MCP-Protocol-Version", "2025-06-18")], ping).status, 200);
    assert_eq!(with(&[("Content-Type", "application/json")], "{not json").status, 400);
    let huge = format!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{{\"x\":\"{}\"}}}}", "a".repeat(1_100_000));
    assert_eq!(with(&[("Content-Type", "application/json")], &huge).status, 413);
    // One notification (or response) is accepted without an answer; a batch answers each request.
    assert_eq!(with(&[("Content-Type", "application/json")], r#"{"jsonrpc":"2.0","method":"notifications/cancelled"}"#).status, 202);
    assert_eq!(with(&[("Content-Type", "application/json")], r#"[{"jsonrpc":"2.0","method":"notifications/cancelled"}]"#).status, 202);
    let batch = with(
        &[("Content-Type", "application/json")],
        r#"[{"jsonrpc":"2.0","id":"a","method":"ping"},{"jsonrpc":"2.0","method":"notifications/cancelled"},{"jsonrpc":"2.0","id":"b","method":"tools/list"}]"#,
    );
    assert_eq!(batch.status, 200);
    let answers = batch.json();
    let ids: Vec<&str> = answers.as_array().unwrap().iter().map(|a| a["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert!(agent.rpc("ping", json!({})).get("result").is_some(), "the session goes on");
}

#[test]
fn a_page_in_a_browser_cannot_reach_the_endpoint() {
    let (_dir, server, _cfg, _files) = start("mcp-origin");
    let addr = server.addr();
    let (t, _, _) = connect(addr, "files mcp");
    let token = access(&t);
    let bearer = format!("Bearer {token}");
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}).to_string();
    let attempt = |origin: &str| {
        let mut h = vec![("Authorization", bearer.as_str()), ("Content-Type", "application/json"), ("Accept", "application/json")];
        if !origin.is_empty() {
            h.push(("Origin", origin));
        }
        request(addr, "POST", "/mcp", &h, init.as_bytes()).status
    };
    for origin in ["http://evil.example", "https://evil.example", "null", &format!("http://{addr}.evil.example")] {
        assert_eq!(attempt(origin), 403, "{origin}");
    }
    assert_eq!(attempt(&format!("http://{addr}")), 200, "this server's own origin");
    assert_eq!(attempt(""), 200, "a client that isn't a browser sends none");
    // A browser that says the request came from another site is turned away before any of it.
    let r = request(
        addr,
        "POST",
        "/mcp",
        &[("Authorization", &bearer), ("Content-Type", "application/json"), ("Sec-Fetch-Site", "cross-site")],
        init.as_bytes(),
    );
    assert_eq!(r.status, 403);
}

#[test]
fn nothing_an_agent_runs_reaches_a_path() {
    let (dir, server, _cfg, _files) = start("mcp-paths");
    let addr = server.addr();
    let (t, _, _) = connect(addr, "files mcp");
    let mut agent = Agent::start(addr, &access(&t));
    let made = agent.tool("create_node", json!({"type": "rectangle", "name": "Box", "x": 0, "y": 0, "width": 40, "height": 30}));
    assert_eq!(made["isError"], false, "{made}");
    let outside = dir.path().join("written.figcraft");
    let png = dir.path().join("out.png");
    let attempts = [
        ("run_command", json!({"command": "file.save", "params": {"path": outside.to_string_lossy()}})),
        ("run_command", json!({"command": "file.saveAs", "params": {"path": outside.to_string_lossy()}})),
        ("run_command", json!({"command": "file.open", "params": {"path": dir.path().join("data").join("accounts.json").to_string_lossy()}})),
        ("export", json!({"format": "png", "path": png.to_string_lossy()})),
        ("run_command", json!({"command": "collab.join", "params": {"link": "ws://example.com/?file=abc&token=def"}})),
        ("run_command", json!({"command": "collab.host", "params": {}})),
        ("run_command", json!({"command": "collab.publish", "params": {"server": "ws://example.com/?key=k"}})),
    ];
    for (tool, args) in attempts {
        let r = agent.tool(tool, args.clone());
        assert_eq!(r["isError"], true, "{args}: {r}");
    }
    assert!(!outside.exists() && !png.exists(), "nothing was written");
    // The paths tools don't exist; what an export gives is data.
    let r = agent.rpc("tools/call", json!({"name": "save_file", "arguments": {"path": outside.to_string_lossy()}}));
    assert!(r.get("error").is_some(), "{r}");
    let shot = agent.tool("screenshot", json!({}));
    assert_eq!(shot["isError"], false, "{shot}");
    assert!(shot["content"].as_array().unwrap().iter().any(|c| c["type"] == "image"));
    let svg = agent.tool("export", json!({"format": "svg"}));
    assert!(text(&svg).contains("<svg"), "{svg}");
    let r = text(&agent.tool("run_command", json!({"command": "file.save", "params": {"path": outside.to_string_lossy()}})));
    assert!(r.contains("rejected") || r.contains("no folder"), "says why: {r}");
}

#[test]
fn an_agent_reaches_its_own_accounts_files_and_nobody_elses() {
    let (_dir, server, cfg, files) = start("mcp-isolation");
    let addr = server.addr();
    let (ada, bo) = ids(&cfg);
    let mut humans = session("people");
    let a = publish(&mut humans, &cfg.data, addr);
    files.add(&ada, "Ada's file", &a);
    let mut bos = session("Bo");
    let b = publish(&mut bos, &cfg.data, addr);
    files.add(&bo, "Bo's file", &b);

    let (ta, _, _) = connect(addr, "files mcp");
    let (tb, _, _) = connect_as(addr, "bo@example.com", "files mcp");
    let (mut agent_a, mut agent_b) = (Agent::start(addr, &access(&ta)), Agent::start(addr, &access(&tb)));
    let names = |r: &Value| -> Vec<String> {
        serde_json::from_str::<Value>(&text(r)).unwrap()["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names(&agent_a.tool("list_files", json!({}))), ["Ada's file"]);
    assert_eq!(names(&agent_b.tool("list_files", json!({}))), ["Bo's file"]);
    // Naming the other's file (or one that doesn't exist) is the same refusal, and no link is made.
    let theirs = agent_a.tool("open_file", json!({"file": b.file}));
    let nothing = agent_a.tool("open_file", json!({"file": "nope"}));
    assert_eq!((theirs["isError"].clone(), nothing["isError"].clone()), (json!(true), json!(true)));
    assert!(text(&theirs).contains("no file") && text(&nothing).contains("no file"));
    assert!(files.links.lock().unwrap().is_empty(), "the other account's file never got as far as a link");
    // A session id is no way in: Bo with Ada's id is in Bo's own workspace, which has nothing open.
    let r = post(
        addr,
        &access(&tb),
        Some(&agent_a.session),
        &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "workspace_status", "arguments": {}}}),
    );
    assert_eq!(r.status, 200);
    assert_eq!(serde_json::from_str::<Value>(r.json()["result"]["content"][0]["text"].as_str().unwrap()).unwrap()["open"], json!([]));
    // Each opens its own.
    assert_eq!(agent_a.tool("open_file", json!({"file": a.file}))["isError"], false);
    assert_eq!(files.links.lock().unwrap().clone(), [(ada, a.file.clone())]);
}

#[test]
fn what_an_agent_does_in_a_file_is_live_for_the_people_in_it() {
    let (_dir, server, cfg, files) = start("mcp-live");
    let addr = server.addr();
    let (ada, _) = ids(&cfg);
    let mut human = session("Ada in the browser");
    let p = publish(&mut human, &cfg.data, addr);
    files.add(&ada, "Landing", &p);
    let (t, _, _) = connect(addr, "files mcp");
    let mut agent = Agent::start(addr, &access(&t));
    let opened = agent.tool("open_file", json!({"file": p.file}));
    assert_eq!(opened["isError"], false, "{opened}");
    assert_eq!(serde_json::from_str::<Value>(&text(&opened)).unwrap()["live"], true);
    let made = agent.tool("create_node", json!({"type": "rectangle", "name": "AgentBox", "x": 10, "y": 10, "width": 50, "height": 40}));
    assert_eq!(made["isError"], false, "{made}");
    let has = |s: &Session, what: &str| {
        let options = reissbrett_engine::inspect::InspectOptions::parse(&json!({})).unwrap();
        reissbrett_engine::inspect::document_with_options(s, 8, true, &options).to_string().contains(what)
    };
    pump(&mut [&mut human], "the agent's rectangle", |s| has(s[0], "AgentBox"));
    // The agent is in the session under its own name.
    let peers = human.execute("collab.peers", &json!({})).unwrap();
    let names: Vec<&str> = peers["peers"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert!(names.iter().any(|n| n.contains("Test agent") && n.contains("Ada")), "{names:?}");
    // A file made through the agent is the account's too.
    let created = agent.tool("create_file", json!({"name": "Fresh"}));
    assert_eq!(created["isError"], false, "{created}");
    let listed: Value = serde_json::from_str(&text(&agent.tool("list_files", json!({})))).unwrap();
    assert!(listed["files"].as_array().unwrap().iter().any(|f| f["name"] == "Fresh"));
}

#[test]
fn ending_an_apps_access_ends_its_sessions_and_a_busy_token_is_slowed() {
    let (_dir, server, _cfg, _files) = start("mcp-revoke");
    let addr = server.addr();
    let (t, client, mut browser) = connect(addr, "files mcp");
    let token = access(&t);
    let agent = Agent::start(addr, &token);
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    assert_eq!(post(addr, &token, Some(&agent.session), &ping).status, 200);
    let page = browser.get("/account/connections");
    let fields = crate::oauth_tests::hidden_fields(&page.text());
    assert!(fields.iter().any(|(k, v)| k == "client" && *v == client));
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(browser.post("/account/connections/revoke", &refs).status, 200);
    assert_eq!(post(addr, &token, Some(&agent.session), &ping).status, 401);
    // A new connection of the same kind gets a token that is limited per minute.
    let (t, _, _) = connect(addr, "files mcp");
    let token = access(&t);
    let statuses: Vec<u16> = (0..260).map(|_| post(addr, &token, None, &ping).status).collect();
    assert_ne!(statuses[0], 429);
    assert!(statuses.contains(&429), "a token that asks without end is slowed");
}
