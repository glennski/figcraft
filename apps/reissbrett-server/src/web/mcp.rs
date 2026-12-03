//! `/mcp`: MCP over HTTP (the Streamable HTTP transport, JSON responses only).
//!
//! Every request carries a bearer access token with scope `mcp`; the tools act on that token's
//! account, never on another's. `initialize` starts a session (`Mcp-Session-Id`): a headless engine
//! session on a thread of its own (the engine isn't `Send`), run through [`reissbrett_mcp::Server`].
//! It has no file system at all: [`Roots`] with no folder refuse every path, and the one network it
//! may reach is this server, to join the account's files, so people in the browser see what the
//! agent does as it happens. A session ends after it has been idle for half an hour, when its
//! client says so (`DELETE`), or when the person ends the app's access.

mod tools;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use reissbrett_collab_net::hub::HttpResponse;
use reissbrett_engine::file_access::Roots;
use reissbrett_mcp::{Headless, SUPPORTED_VERSIONS, Server};
use serde_json::{Value, json};

use self::tools::AccountTools;
use super::{Ctx, Req};
use crate::accounts::{Account, Accounts, Granted, random_id};
use crate::store::{AccountError, AccountFile, SharedStore, hash, now};

/// A file of an account, as the agent sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRef {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    /// Seconds since 1970.
    pub updated: u64,
}

/// The account's files, which the MCP tools act on. Whatever answers it must keep an account to
/// its own files: `list` and `create` name the account, and the link `link` makes is how the
/// agent is admitted, so the store's own check is the second line behind this one.
pub trait AccountFiles: Send + Sync + 'static {
    /// The files `account` (an id) owns.
    fn list(&self, account: &str) -> Result<Vec<FileRef>, String>;

    /// A new, empty file for `account`.
    fn create(&self, account: &str, name: &str) -> Result<FileRef, String>;

    /// The `ws://` invite `account` joins its own file `file` with from this process, where the
    /// server listens at `local`; `hello` is the session's own hello token (`fca_…`, see
    /// [`Accounts::agent_token`]), good again at each reconnect (a link's token can't carry the
    /// `acct.` prefix, so the hub takes this kind of token without it). `file` was checked against
    /// [`AccountFiles::list`].
    fn link(&self, account: &Account, file: &str, local: SocketAddr, hello: &str) -> Result<String, String>;
}

/// The account files of the server's own store: the same files the web API lists, and the join
/// links its hub admits (`acct.` hellos).
pub struct StoreFiles(SharedStore);

impl StoreFiles {
    pub fn new(store: SharedStore) -> StoreFiles {
        StoreFiles(store)
    }
}

impl From<AccountFile> for FileRef {
    fn from(f: AccountFile) -> FileRef {
        FileRef { id: f.id, name: f.name, bytes: f.bytes, updated: f.updated }
    }
}

impl AccountFiles for StoreFiles {
    fn list(&self, account: &str) -> Result<Vec<FileRef>, String> {
        Ok(self.0.with(|s| s.account_files(account)).into_iter().map(FileRef::from).collect())
    }

    fn create(&self, account: &str, name: &str) -> Result<FileRef, String> {
        self.0.with(|s| s.create_account_file(account, name)).map(FileRef::from).map_err(|e| match e {
            AccountError::Missing => "the file vanished".to_string(),
            AccountError::Limit(m) | AccountError::Refused(m) => m,
        })
    }

    fn link(&self, account: &Account, file: &str, local: SocketAddr, hello: &str) -> Result<String, String> {
        // The hub checks the file's owner again when it admits the hello.
        if !self.list(&account.id)?.iter().any(|f| f.id == file) {
            return Err(format!("no file `{file}` in this account"));
        }
        Ok(format!("ws://{local}/?file={file}&token={hello}"))
    }
}

/// No files: a server whose files aren't tied to accounts has nothing for an agent to open.
pub struct NoFiles;

impl AccountFiles for NoFiles {
    fn list(&self, _: &str) -> Result<Vec<FileRef>, String> {
        Ok(Vec::new())
    }

    fn create(&self, _: &str, _: &str) -> Result<FileRef, String> {
        Err("this server doesn't keep files for accounts".into())
    }

    fn link(&self, _: &Account, _: &str, _: SocketAddr, _: &str) -> Result<String, String> {
        Err("this server doesn't keep files for accounts".into())
    }
}

/// Most MCP sessions one account holds (a new one makes the least recently used go), and in all.
const PER_ACCOUNT: usize = 4;
const IN_ALL: usize = 64;
/// A session with no request for this long ends.
const IDLE: u64 = 30 * 60;
/// Longest a request waits for its answer.
const ANSWER: Duration = Duration::from_secs(120);
/// Requests one token may make in a minute.
const PER_MINUTE: u32 = 240;
/// Largest answer sent (a screenshot or an export is the largest thing there is).
const MAX_ANSWER: usize = 24 << 20;

/// One request for a session's thread, and where its answer goes.
struct Job {
    line: String,
    answer: Sender<Option<String>>,
}

struct Entry {
    id: String,
    account: String,
    client: String,
    /// What its access token hangs on ([`Granted::family`]): the session ends with it.
    origin: String,
    jobs: Sender<Job>,
    last: u64,
}

/// The sessions, the files they act on and how often each token asks.
pub struct Mcp {
    sessions: Mutex<Vec<Entry>>,
    rate: Mutex<HashMap<String, (u64, u32)>>,
    files: Arc<dyn AccountFiles>,
    /// Where the server listens, as this machine reaches it (`None`: no sessions start).
    local: Option<SocketAddr>,
}

impl Default for Mcp {
    fn default() -> Self {
        Mcp { sessions: Mutex::new(Vec::new()), rate: Mutex::new(HashMap::new()), files: Arc::new(NoFiles), local: None }
    }
}

/// The first characters of a session id: enough to follow one session in the log, not to use it.
fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// Drop the sessions that were idle for [`IDLE`].
fn expire(g: &mut Vec<Entry>, at: u64) {
    g.retain(|e| {
        let live = at.saturating_sub(e.last) < IDLE;
        if !live {
            log::info!("event=mcp_session_end reason=idle session={}", short(&e.id));
        }
        live
    });
}

impl Mcp {
    /// Act on `files`, joining them at `local`.
    pub fn serving(files: Arc<dyn AccountFiles>, local: SocketAddr) -> Mcp {
        Mcp { files, local: Some(local), ..Mcp::default() }
    }

    /// End the sessions `account` has through `client`.
    pub fn close_client(&self, account: &str, client: &str) {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner).retain(|e| !(e.account == account && e.client == client));
    }

    /// End the sessions whose access has ended (signed out, the app's access removed, the password
    /// changed, the account gone): their threads, and the files they have open, go with them.
    pub fn end_revoked(&self, accounts: &Accounts, at: u64) {
        let mut g = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        g.retain(|e| {
            let live = accounts.origin_account(&e.origin, at).as_deref() == Some(e.account.as_str());
            if !live {
                log::info!("event=mcp_session_end reason=revoked session={}", short(&e.id));
            }
            live
        });
    }

    /// Sessions open now.
    pub fn open_sessions(&self) -> usize {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Whether the token `key` (a hash) may make another request this minute.
    fn allow(&self, key: &str, at: u64) -> bool {
        let mut m = self.rate.lock().unwrap_or_else(PoisonError::into_inner);
        if m.len() > 10_000 {
            m.retain(|_, (since, _)| at.saturating_sub(*since) < 60);
        }
        let e = m.entry(key.to_string()).or_insert((at, 0));
        if at.saturating_sub(e.0) >= 60 {
            *e = (at, 0);
        }
        e.1 += 1;
        e.1 <= PER_MINUTE
    }

    /// Where requests for session `id` of `account` go, when it is the account's and is open.
    fn jobs_of(&self, id: &str, account: &str, at: u64) -> Option<Sender<Job>> {
        let mut g = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        expire(&mut g, at);
        let e = g.iter_mut().find(|e| e.id == id && e.account == account)?;
        e.last = at;
        Some(e.jobs.clone())
    }

    fn forget(&self, id: &str) {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner).retain(|e| e.id != id);
    }

    /// Start a session for `who`, which `client` made: its id.
    fn start(&self, accounts: &Accounts, granted: &Granted, display: &str, at: u64) -> Result<String, HttpResponse> {
        let who = &granted.account;
        let Some(local) = self.local else { return Err(HttpResponse::text(503, "MCP isn't set up on this server\n")) };
        let id = random_id().map_err(|_| HttpResponse::text(500, "no random numbers\n"))?;
        let mut g = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        expire(&mut g, at);
        // The account's oldest idle session makes room for a new one.
        while g.iter().filter(|e| e.account == who.id).count() >= PER_ACCOUNT {
            let Some(oldest) = g.iter().enumerate().filter(|(_, e)| e.account == who.id).min_by_key(|(_, e)| e.last).map(|(i, _)| i) else { break };
            let gone = g.remove(oldest);
            log::info!("event=mcp_session_end reason=evicted session={} account={}", short(&gone.id), who.id);
        }
        if g.len() >= IN_ALL {
            return Err(HttpResponse::text(503, "too many MCP sessions on this server; try again later\n"));
        }
        let (jobs, inbox) = channel();
        let hello = accounts.agent_token(who, &granted.family, at).map_err(|e| {
            log::error!("can't make a hello token: {e}");
            HttpResponse::text(500, "can't start a session\n")
        })?;
        let env = Env { account: who.clone(), files: self.files.clone(), local, hello, agent: format!("{display} (for {})", who.name) };
        std::thread::Builder::new().name("reissbrett-mcp-session".into()).spawn(move || run_session(&inbox, &env)).map_err(|e| {
            log::error!("can't start an MCP session: {e}");
            HttpResponse::text(500, "can't start a session\n")
        })?;
        g.push(Entry { id: id.clone(), account: who.id.clone(), client: granted.client.clone(), origin: granted.family.clone(), jobs, last: at });
        log::info!(
            "event=mcp_session_start session={} account={} client={display:?} open={}",
            short(&id),
            who.id,
            g.iter().filter(|e| e.account == who.id).count()
        );
        Ok(id)
    }
}

/// What a session's thread works with.
struct Env {
    account: Account,
    files: Arc<dyn AccountFiles>,
    local: SocketAddr,
    /// What its files' links say hello with.
    hello: String,
    /// The name its cursor and comments carry.
    agent: String,
}

/// The session's thread: the engine session lives here and answers one request at a time until
/// nobody asks for [`IDLE`] seconds or the sessions list lets go of it.
fn run_session(inbox: &Receiver<Job>, env: &Env) {
    let roots = Roots::new(&[], &[]).map(|r| r.with_allowed_servers(vec![format!("ws://{}/", env.local)]));
    let Ok(roots) = roots else { return };
    let tools = AccountTools::new(env.account.clone(), env.files.clone(), env.local, env.hello.clone());
    let mut server = Server::new(Box::new(Headless::new())).with_roots(Some(roots)).with_extension(Box::new(tools));
    let name = json!({"command": "pref.userName", "params": {"name": env.agent.chars().take(64).collect::<String>()}});
    let _ = server.backend().call("engine.execute", name);
    while let Ok(job) = inbox.recv_timeout(Duration::from_secs(IDLE)) {
        let _ = job.answer.send(server.handle_line(&job.line));
    }
}

/// Run `line` on a session's thread.
fn ask(jobs: &Sender<Job>, line: String) -> Result<Option<String>, HttpResponse> {
    let (answer, reply) = channel();
    if jobs.send(Job { line, answer }).is_err() {
        return Err(HttpResponse::text(404, "the session ended\n"));
    }
    reply.recv_timeout(ANSWER).map_err(|_| HttpResponse::text(503, "the session took too long to answer\n"))
}

pub fn handle(cx: &Ctx, req: &Req) -> Option<HttpResponse> {
    if req.http.path != "/mcp" {
        return None;
    }
    Some(match req.http.method.as_str() {
        "POST" => post(cx, req),
        "DELETE" => delete(cx, req),
        // There is no stream the server starts.
        _ => HttpResponse::text(405, "this MCP endpoint answers POST (and DELETE to end a session)\n").with("Allow", "POST, DELETE"),
    })
}

/// A JSON-RPC error answer outside any request.
fn rpc_error(status: u16, code: i64, message: &str) -> HttpResponse {
    let body = json!({"jsonrpc": "2.0", "id": null, "error": {"code": code, "message": message}});
    HttpResponse::new(status, "application/json", body.to_string())
}

/// A browser says which site made a request: one that isn't this server's is a page trying to
/// reach an agent endpoint through the person's browser (DNS rebinding included).
fn wrong_origin(cx: &Ctx, req: &Req) -> bool {
    req.http.header("origin").is_some_and(|o| o.trim() != cx.oauth.origin.base(req.http))
}

/// The bearer token's owner, or the answer that tells the client how to sign in.
fn authenticate(cx: &Ctx, req: &Req) -> Result<Granted, HttpResponse> {
    let metadata = format!("{}/.well-known/oauth-protected-resource", cx.oauth.origin.base(req.http));
    let challenge = |error: &str| {
        let code = if error.is_empty() { String::new() } else { format!("error=\"{error}\", ") };
        format!("Bearer {code}resource_metadata=\"{metadata}\"")
    };
    let presented = req.http.header("authorization").and_then(|h| {
        let (scheme, token) = h.split_once(' ')?;
        scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
    });
    let Some(token) = presented else {
        return Err(HttpResponse::text(401, "sign in with OAuth: see the WWW-Authenticate header\n").with("WWW-Authenticate", &challenge("")));
    };
    let Some(granted) = cx.accounts.access_scoped(token, now()) else {
        return Err(HttpResponse::text(401, "the token is wrong, ran out or was revoked\n").with("WWW-Authenticate", &challenge("invalid_token")));
    };
    if !granted.allows("mcp") {
        let header = format!("Bearer error=\"insufficient_scope\", scope=\"mcp\", resource_metadata=\"{metadata}\"");
        return Err(HttpResponse::text(403, "the token doesn't have the scope mcp\n").with("WWW-Authenticate", &header));
    }
    Ok(granted)
}

/// The checks every request passes before its body is looked at.
fn admit(cx: &Ctx, req: &Req) -> Result<Granted, HttpResponse> {
    if wrong_origin(cx, req) {
        return Err(HttpResponse::text(403, "this endpoint isn't for web pages\n"));
    }
    let granted = authenticate(cx, req)?;
    let token = req.http.header("authorization").and_then(|h| h.split_once(' ')).map_or("", |(_, t)| t.trim());
    if !cx.mcp.allow(&hash(token), now()) {
        return Err(HttpResponse::text(429, "slow down\n").with("Retry-After", "30"));
    }
    Ok(granted)
}

fn accepts_json(accept: Option<&str>) -> bool {
    accept.is_none_or(|a| a.split(',').any(|t| matches!(t.split(';').next().map(str::trim), Some("application/json" | "application/*" | "*/*"))))
}

/// The request's headers, as far as they say what it can be: the answer when it can't be.
fn well_formed(req: &Req) -> Result<(), HttpResponse> {
    if !accepts_json(req.http.header("accept")) {
        return Err(HttpResponse::text(406, "this endpoint answers application/json\n"));
    }
    if !req.http.header("content-type").unwrap_or_default().to_ascii_lowercase().starts_with("application/json") {
        return Err(HttpResponse::text(415, "send application/json\n"));
    }
    match req.http.header("mcp-protocol-version").map(str::trim) {
        Some(v) if !SUPPORTED_VERSIONS.contains(&v) => Err(rpc_error(400, -32600, "unsupported MCP-Protocol-Version")),
        _ => Ok(()),
    }
}

/// Whether `body` is one `initialize` request, and the id it carries.
fn is_initialize(body: &Value) -> bool {
    body.get("method").and_then(Value::as_str) == Some("initialize") && body.get("id").is_some()
}

/// The name a client gives itself at `initialize`.
fn client_title(body: &Value) -> String {
    let info = body.pointer("/params/clientInfo");
    let name = |k: &str| info.and_then(|i| i.get(k)).and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty());
    name("title").or_else(|| name("name")).unwrap_or("An AI agent").chars().filter(|c| !c.is_control()).take(48).collect()
}

fn post(cx: &Ctx, req: &Req) -> HttpResponse {
    let granted = match admit(cx, req) {
        Ok(g) => g,
        Err(r) => return r,
    };
    if let Err(r) = well_formed(req) {
        return r;
    }
    let Ok(body) = serde_json::from_slice::<Value>(&req.http.body) else { return rpc_error(400, -32700, "the body isn't JSON") };
    let at = now();
    cx.mcp.end_revoked(&cx.accounts, at);
    let (jobs, session) = if is_initialize(&body) {
        let name = cx.oauth.registry_name(&granted.client);
        match cx.mcp.start(&cx.accounts, &granted, &name.unwrap_or_else(|| client_title(&body)), at) {
            Ok(id) => (cx.mcp.jobs_of(&id, &granted.account.id, at), Some(id)),
            Err(r) => return r,
        }
    } else {
        let id = req.http.header("mcp-session-id").map(str::trim).unwrap_or_default();
        if id.is_empty() {
            log::info!("event=mcp_session_header_missing account={}", granted.account.id);
            return rpc_error(400, -32600, "send initialize first and the Mcp-Session-Id it answers with");
        }
        (cx.mcp.jobs_of(id, &granted.account.id, at), None)
    };
    let Some(jobs) = jobs else {
        let id = req.http.header("mcp-session-id").map(str::trim).unwrap_or_default();
        log::info!("event=mcp_session_unknown session={} account={}", short(id), granted.account.id);
        return rpc_error(404, -32600, "no such session (it may have ended): send initialize again");
    };
    let line = String::from_utf8_lossy(&req.http.body).into_owned();
    answer(cx, ask(&jobs, line), session.as_deref(), &body)
}

/// The HTTP answer to what a session said.
fn answer(cx: &Ctx, said: Result<Option<String>, HttpResponse>, started: Option<&str>, body: &Value) -> HttpResponse {
    let said = match said {
        Ok(s) => s,
        Err(r) => {
            if let Some(id) = started {
                cx.mcp.forget(id);
            }
            return r;
        }
    };
    let Some(text) = said else { return HttpResponse::new(202, "text/plain; charset=utf-8", "") };
    let text = if text.len() > MAX_ANSWER {
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": "the answer is too large to send: ask for less"}}).to_string()
    } else {
        text
    };
    let ok = started.is_some() && serde_json::from_str::<Value>(&text).is_ok_and(|v| v.get("result").is_some());
    let r = HttpResponse::new(200, "application/json", text);
    match started {
        Some(id) if ok => r.with("Mcp-Session-Id", id),
        Some(id) => {
            cx.mcp.forget(id);
            r
        }
        None => r,
    }
}

fn delete(cx: &Ctx, req: &Req) -> HttpResponse {
    let granted = match admit(cx, req) {
        Ok(g) => g,
        Err(r) => return r,
    };
    let id = req.http.header("mcp-session-id").map(str::trim).unwrap_or_default();
    if cx.mcp.jobs_of(id, &granted.account.id, now()).is_none() {
        return HttpResponse::text(404, "no such session\n");
    }
    cx.mcp.forget(id);
    HttpResponse::new(204, "text/plain; charset=utf-8", "")
}
