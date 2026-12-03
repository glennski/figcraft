//! `/mcp`: MCP over HTTP (the Streamable HTTP transport, JSON responses only).
//!
//! Every request carries a bearer access token with scope `mcp`; the tools act on that token's
//! account, never on another's. What an agent has open lives in a *workspace*, one for each
//! account and app (OAuth client): a headless engine session on a thread of its own (the engine
//! isn't `Send`), run through [`reissbrett_mcp::Server`]. It does not belong to a connection: a
//! client that sends `initialize` again, leaves out `Mcp-Session-Id`, sends one the server doesn't
//! know or ends its "session" with `DELETE` finds the same workspace and its open files. Many
//! clients do one of these on every call, so nothing may hang on the header. The workspace has no
//! file system at all: [`Roots`] with no folder refuse every path, and the one network it may reach
//! is this server, to join the account's files, so people in the browser see what the agent does
//! as it happens. A workspace ends after it has been idle for half an hour (the files stay as they
//! are on the server), when a newer one of the account's apps takes its place, or when the person
//! ends the app's access.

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

/// Most workspaces one account holds (a new one makes the least recently used go), and in all.
const PER_ACCOUNT: usize = 4;
const IN_ALL: usize = 64;
/// A workspace with no request for this long ends.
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

/// One workspace: what an account's app has open.
struct Entry {
    account: String,
    /// The OAuth client (the app) it belongs to.
    client: String,
    /// What its access token hangs on ([`Granted::family`]): the workspace ends with it.
    origin: String,
    jobs: Sender<Job>,
    last: u64,
}

/// The workspaces, the files they act on and how often each token asks.
pub struct Mcp {
    workspaces: Mutex<Vec<Entry>>,
    rate: Mutex<HashMap<String, (u64, u32)>>,
    files: Arc<dyn AccountFiles>,
    /// Where the server listens, as this machine reaches it (`None`: no workspaces start).
    local: Option<SocketAddr>,
}

impl Default for Mcp {
    fn default() -> Self {
        Mcp { workspaces: Mutex::new(Vec::new()), rate: Mutex::new(HashMap::new()), files: Arc::new(NoFiles), local: None }
    }
}

/// A short, harmless handle for the log: the first characters of an id.
fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

impl Mcp {
    /// Act on `files`, joining them at `local`.
    pub fn serving(files: Arc<dyn AccountFiles>, local: SocketAddr) -> Mcp {
        Mcp { files, local: Some(local), ..Mcp::default() }
    }

    /// End the workspaces `account` has through `client`.
    pub fn close_client(&self, account: &str, client: &str) {
        self.workspaces.lock().unwrap_or_else(PoisonError::into_inner).retain(|e| !(e.account == account && e.client == client));
    }

    /// End the workspaces whose access has ended (signed out, the app's access removed, the
    /// password changed, the account gone): their threads, and the files they have open, go with
    /// them.
    pub fn end_revoked(&self, accounts: &Accounts, at: u64) {
        let mut g = self.workspaces.lock().unwrap_or_else(PoisonError::into_inner);
        g.retain(|e| {
            let live = accounts.origin_account(&e.origin, at).as_deref() == Some(e.account.as_str());
            if !live {
                log::info!("MCP workspace of account {} ended: its access ended", short(&e.account));
            }
            live
        });
    }

    /// Workspaces open now.
    pub fn open_sessions(&self) -> usize {
        self.workspaces.lock().unwrap_or_else(PoisonError::into_inner).len()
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

    /// End the workspace of `account` and `client` that `jobs` belongs to (its thread has stopped).
    fn drop_dead(&self, account: &str, client: &str) {
        self.workspaces.lock().unwrap_or_else(PoisonError::into_inner).retain(|e| !(e.account == account && e.client == client));
    }

    /// Where requests for the workspace of `granted`'s account and app go: the one it has, or a new
    /// one. `display` names its agent (a new workspace only); the flag says it is new.
    fn workspace(&self, accounts: &Accounts, granted: &Granted, display: &str, at: u64) -> Result<(Sender<Job>, bool), HttpResponse> {
        let who = &granted.account;
        let Some(local) = self.local else { return Err(HttpResponse::text(503, "MCP isn't set up on this server\n")) };
        let mut g = self.workspaces.lock().unwrap_or_else(PoisonError::into_inner);
        g.retain(|e| {
            let fresh = at.saturating_sub(e.last) < IDLE;
            if !fresh {
                log::info!("MCP workspace of account {} ended: idle", short(&e.account));
            }
            fresh
        });
        if let Some(e) = g.iter_mut().find(|e| e.account == who.id && e.client == granted.client) {
            if e.origin == granted.family {
                e.last = at;
                return Ok((e.jobs.clone(), false));
            }
            // The person allowed the app again: what it holds hangs on the old access.
            let (account, client) = (e.account.clone(), e.client.clone());
            g.retain(|e| !(e.account == account && e.client == client));
        }
        // The account's least recently used workspace makes room for a new one.
        while g.iter().filter(|e| e.account == who.id).count() >= PER_ACCOUNT {
            let Some(oldest) = g.iter().enumerate().filter(|(_, e)| e.account == who.id).min_by_key(|(_, e)| e.last).map(|(i, _)| i) else { break };
            log::info!("MCP workspace of account {} ended: the account's limit of {PER_ACCOUNT}", short(&who.id));
            g.remove(oldest);
        }
        if g.len() >= IN_ALL {
            return Err(HttpResponse::text(503, "too many MCP workspaces on this server; try again later\n"));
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
        log::info!("MCP workspace started for account {} (app {})", short(&who.id), short(&granted.client));
        g.push(Entry { account: who.id.clone(), client: granted.client.clone(), origin: granted.family.clone(), jobs: jobs.clone(), last: at });
        Ok((jobs, true))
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

/// Why a request got no answer from its workspace.
enum Unanswered {
    /// The workspace's thread has stopped.
    Ended,
    Slow,
}

/// Run `line` on a workspace's thread.
fn ask(jobs: &Sender<Job>, line: String) -> Result<Option<String>, Unanswered> {
    let (answer, reply) = channel();
    if jobs.send(Job { line, answer }).is_err() {
        return Err(Unanswered::Ended);
    }
    reply.recv_timeout(ANSWER).map_err(|e| match e {
        std::sync::mpsc::RecvTimeoutError::Timeout => Unanswered::Slow,
        std::sync::mpsc::RecvTimeoutError::Disconnected => Unanswered::Ended,
    })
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
    let initialize = is_initialize(&body);
    let sent = req.http.header("mcp-session-id").map(str::trim).filter(|s| !s.is_empty());
    let display = cx.oauth.registry_name(&granted.client).unwrap_or_else(|| client_title(&body));
    let line = String::from_utf8_lossy(&req.http.body).into_owned();
    // A workspace whose thread stopped (idle, at the same moment) is replaced once.
    let mut said = Err(Unanswered::Ended);
    for _ in 0..2 {
        let (jobs, created) = match cx.mcp.workspace(&cx.accounts, &granted, &display, at) {
            Ok(w) => w,
            Err(r) => return r,
        };
        log::debug!(
            "MCP request from app {}: initialize {initialize}, session header {}, workspace {}",
            short(&granted.client),
            if sent.is_some() { "sent" } else { "missing" },
            if created { "new" } else { "reused" }
        );
        said = ask(&jobs, line.clone());
        if !matches!(said, Err(Unanswered::Ended)) {
            break;
        }
        cx.mcp.drop_dead(&granted.account.id, &granted.client);
    }
    answer(said, initialize, sent, &body)
}

/// The HTTP answer to what a workspace said. The session id is a courtesy to clients that want
/// one: `initialize` makes a new one, any other answer repeats the one the request carried.
fn answer(said: Result<Option<String>, Unanswered>, initialize: bool, sent: Option<&str>, body: &Value) -> HttpResponse {
    let text = match said {
        Ok(s) => s,
        Err(Unanswered::Ended) => return HttpResponse::text(503, "the workspace ended; try again\n"),
        Err(Unanswered::Slow) => {
            return HttpResponse::text(503, "the workspace is still busy with an earlier call; ask workspace_status, then try again\n");
        }
    };
    let Some(text) = text else { return HttpResponse::new(202, "text/plain; charset=utf-8", "") };
    let text = if text.len() > MAX_ANSWER {
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": "the answer is too large to send: ask for less"}}).to_string()
    } else {
        text
    };
    let r = HttpResponse::new(200, "application/json", text.clone());
    if initialize && serde_json::from_str::<Value>(&text).is_ok_and(|v| v.get("result").is_some()) {
        return match random_id() {
            Ok(id) => r.with("Mcp-Session-Id", &id),
            Err(_) => r,
        };
    }
    match sent {
        Some(id) => r.with("Mcp-Session-Id", id),
        None => r,
    }
}

/// A client that ends its session lets go of the connection only: the workspace (and the files it
/// has open) stays for the app's next one, until it has been idle.
fn delete(cx: &Ctx, req: &Req) -> HttpResponse {
    match admit(cx, req) {
        Ok(_) => HttpResponse::new(204, "text/plain; charset=utf-8", ""),
        Err(r) => r,
    }
}
