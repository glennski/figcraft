//! The desktop side of a server account (`docs/server-accounts.md`): sign in to a `reissbrett-server`
//! with an email and password, or in the system browser (OAuth authorization code with PKCE and a
//! loopback redirect, client `reissbrett-desktop`), keep the sign-in alive, list the account's files
//! and sign out.
//!
//! Only the refresh token, the server and who it is stay on this computer ([`store`]); the access
//! token lives in memory and is renewed when it runs out (the refresh token is replaced each time:
//! the server rotates it). A password is sent once and forgotten. Nothing here logs or returns a
//! token or a password.
//!
//! The engine's `account.*` commands reach this through [`NetLink`](crate::NetLink), which holds one
//! [`Accounts`].

mod address;
mod api;
mod loopback;
mod pkce;
mod store;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use reissbrett_engine::account::{AccountInfo, AccountReq};
use reissbrett_engine::live::{AccountFile, FilesReply, FilesReq};
use serde_json::{Value, json};

pub use address::ServerUrl;
use api::{Http, Reply};
use loopback::Loopback;
use store::{Store, Stored};

use crate::invite::Endpoint;
use crate::join::{TokenFailure, TokenSource};

/// The client id the desktop app is registered under.
pub const CLIENT_ID: &str = "reissbrett-desktop";

/// The client id the command line is registered under (it signs in with a device code).
pub const CLI_CLIENT_ID: &str = "reissbrett-cli";

/// What the app asks to be allowed to do.
pub const SCOPE: &str = "files mcp";

/// What a device sign-in tells the person: where to go, and the code to type there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCode {
    /// The page to open on any device with a browser.
    pub verification_uri: String,
    /// The same with the code in it (a QR code or a link may carry it).
    pub verification_uri_complete: String,
    pub user_code: String,
    /// Seconds the person has.
    pub expires_in: u64,
}

/// Longest wait between two asks, whatever the server says.
const MAX_INTERVAL: Duration = Duration::from_secs(60);

/// How long a browser sign-in waits for the person.
const BROWSER_WAIT: Duration = Duration::from_secs(300);

/// An access token is renewed this long before it runs out.
const RENEW_BEFORE: Duration = Duration::from_secs(30);

/// Opens `url` in the system browser; false when it couldn't. The app gives its own way of
/// opening links (`Services::open_url`).
pub type Opener = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// One of the account's files, as the server lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteFile {
    pub id: String,
    pub name: String,
    pub bytes: u64,
    /// When it last changed (seconds since 1970), if the server says.
    pub updated: Option<u64>,
    /// Someone other than the owner can open it through a link.
    pub shared: bool,
}

struct Access {
    token: String,
    until: Instant,
}

/// A signed-in account. Never printed: it holds the tokens.
struct Conn {
    server: ServerUrl,
    refresh_token: String,
    access: Option<Access>,
    id: String,
    name: String,
    email: String,
    files: Option<usize>,
}

/// What a sign-in or a renewal brought back.
struct Tokens {
    access: String,
    refresh: Option<String>,
    expires_in: Duration,
    /// Id, name and email, when the answer carries the account.
    account: Option<(String, String, String)>,
}

impl Tokens {
    fn parse(body: &Value) -> Result<Tokens, String> {
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        let access = text(body, "access_token").ok_or("the server's answer has no access token: is that a Reißbrett server?")?;
        let secs = body.get("expires_in").and_then(Value::as_u64).unwrap_or(3600).clamp(60, 30 * 24 * 3600);
        let account = body
            .get("account")
            .map(|a| (text(a, "id").unwrap_or_default(), text(a, "name").unwrap_or_default(), text(a, "email").unwrap_or_default()));
        Ok(Tokens { access, refresh: text(body, "refresh_token"), expires_in: Duration::from_secs(secs), account })
    }

    fn access(&self) -> Access {
        Access { token: self.access.clone(), until: Instant::now() + self.expires_in }
    }
}

struct Shared {
    conn: Mutex<Option<Conn>>,
    /// Held while a renewal is on its way: the refresh token is single use, so two at once would
    /// have the second one refused.
    renewing: Mutex<()>,
    /// Counts sign-in attempts; a browser sign-in whose number is no longer current has been
    /// cancelled (by a disconnect or a newer sign-in).
    flow: AtomicU64,
    store: Option<Store>,
    opener: Option<Opener>,
    http: Http,
    browser_wait: Duration,
}

/// The server account this app is signed in to, if any. Cheap to clone: threads share it.
#[derive(Clone)]
pub struct Accounts {
    shared: Arc<Shared>,
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Accounts {
    /// Signed out, or signed in again from what `store` (a file in the settings folder) kept.
    /// `opener` opens the browser; without one only the email and password sign-in works.
    pub fn new(store: Option<PathBuf>, opener: Option<Opener>) -> Self {
        Self::with_wait(store, opener, BROWSER_WAIT)
    }

    /// [`new`](Self::new) with another time to wait for the browser.
    pub fn with_wait(store: Option<PathBuf>, opener: Option<Opener>, browser_wait: Duration) -> Self {
        let store = store.map(Store::new);
        let conn = store.as_ref().and_then(Store::load).and_then(|s| {
            let server = ServerUrl::parse(&s.server).ok()?;
            Some(Conn { server, refresh_token: s.refresh_token, access: None, id: s.id, name: s.name, email: s.email, files: None })
        });
        let shared =
            Shared { conn: Mutex::new(conn), renewing: Mutex::new(()), flow: AtomicU64::new(0), store, opener, http: Http::new(), browser_wait };
        Accounts { shared: Arc::new(shared) }
    }

    /// Who is signed in, as far as this computer knows (no request).
    pub fn info(&self) -> Option<AccountInfo> {
        let c = locked(&self.shared.conn);
        c.as_ref().map(|c| AccountInfo {
            server: c.server.origin().to_string(),
            id: c.id.clone(),
            name: c.name.clone(),
            email: c.email.clone(),
            files: c.files,
            plain_http: c.server.is_plain_http(),
        })
    }

    /// Answer one request of the engine (see [`AccountReq`]). Blocks: a browser sign-in until the
    /// person has answered.
    pub fn handle(&self, req: AccountReq) -> Result<Option<AccountInfo>, String> {
        match req {
            AccountReq::Password { server, email, password } => self.sign_in_password(&server, &email, password.expose()),
            AccountReq::Browser { server } => self.sign_in_browser(&server),
            AccountReq::Status { refresh } => self.status(refresh),
            AccountReq::Disconnect => Ok(self.disconnect()),
        }
    }

    fn sign_in_password(&self, server: &str, email: &str, password: &str) -> Result<Option<AccountInfo>, String> {
        let server = ServerUrl::parse(server)?;
        self.shared.flow.fetch_add(1, Ordering::SeqCst);
        let body = json!({"email": email, "password": password, "client": "Reißbrett desktop"});
        let reply = self.shared.http.post_json(&server.url("/api/v1/session"), None, &body)?;
        if !reply.ok() {
            return Err(match reply.status {
                401 | 403 => format!("{} (check the email and password)", reply.problem()),
                _ => reply.problem(),
            });
        }
        self.finish_sign_in(server, Tokens::parse(&reply.body)?)
    }

    fn sign_in_browser(&self, server: &str) -> Result<Option<AccountInfo>, String> {
        let server = ServerUrl::parse(server)?;
        let opener = self.shared.opener.clone().ok_or("opening the browser needs the desktop app: sign in with an email and password instead")?;
        let mine = self.shared.flow.fetch_add(1, Ordering::SeqCst) + 1;
        let listener = Loopback::bind()?;
        let (verifier, state) = (pkce::verifier()?, pkce::state()?);
        let redirect = listener.redirect_uri();
        let url = authorize_url(&server, &redirect, &state, &pkce::challenge(&verifier));
        if !opener(&url) {
            return Err("couldn't open the browser".into());
        }
        let code = listener.wait(&state, self.shared.browser_wait, || self.shared.flow.load(Ordering::SeqCst) != mine)?;
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect),
            ("client_id", CLIENT_ID),
            ("code_verifier", &verifier),
        ];
        let reply = self.shared.http.post_form(&server.url("/oauth/token"), &fields)?;
        if !reply.ok() {
            return Err(reply.problem());
        }
        let tokens = Tokens::parse(&reply.body)?;
        if tokens.refresh.is_none() {
            return Err("the server gave this app no way to stay signed in (no refresh token)".into());
        }
        if self.shared.flow.load(Ordering::SeqCst) != mine {
            return Err("sign-in cancelled".into());
        }
        self.finish_sign_in(server, tokens)
    }

    /// Sign in with a device code (RFC 8628), for a program with no browser to come back to: the
    /// server gives a code, `show` tells the person where to type it (any device will do), and this
    /// waits until they have answered, `give_up` says so, or the code runs out. `pace` replaces the
    /// server's waiting time between asks (tests).
    pub fn sign_in_device(
        &self,
        server: &str,
        show: &dyn Fn(&DeviceCode),
        give_up: &dyn Fn() -> bool,
        pace: Option<Duration>,
    ) -> Result<Option<AccountInfo>, String> {
        let server = ServerUrl::parse(server)?;
        let mine = self.shared.flow.fetch_add(1, Ordering::SeqCst) + 1;
        let started = self.shared.http.post_form(&server.url("/oauth/device_authorization"), &[("client_id", CLI_CLIENT_ID), ("scope", SCOPE)])?;
        if !started.ok() {
            return Err(started.problem());
        }
        let text = |k: &str| started.body.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        let number = |k: &str, default: u64| started.body.get(k).and_then(Value::as_u64).unwrap_or(default);
        let (device, user_code) =
            text("device_code").zip(text("user_code")).ok_or("the server's answer has no device code: does it sign programs in this way?")?;
        let verification_uri = text("verification_uri").unwrap_or_else(|| server.url("/oauth/device"));
        let code = DeviceCode {
            verification_uri_complete: text("verification_uri_complete").unwrap_or_else(|| verification_uri.clone()),
            verification_uri,
            user_code,
            expires_in: number("expires_in", 600),
        };
        show(&code);
        let mut interval = pace.unwrap_or_else(|| Duration::from_secs(number("interval", 5).clamp(1, 60)));
        let deadline = Instant::now() + Duration::from_secs(code.expires_in.clamp(30, 1800));
        let fields = [("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", &device), ("client_id", CLI_CLIENT_ID)];
        loop {
            if give_up() || self.shared.flow.load(Ordering::SeqCst) != mine {
                return Err("sign-in cancelled".into());
            }
            if Instant::now() >= deadline {
                return Err("the code ran out before it was confirmed: start again".into());
            }
            let reply = self.shared.http.post_form(&server.url("/oauth/token"), &fields)?;
            if reply.ok() {
                let tokens = Tokens::parse(&reply.body)?;
                if tokens.refresh.is_none() {
                    return Err("the server gave this app no way to stay signed in (no refresh token)".into());
                }
                return self.finish_sign_in(server, tokens);
            }
            match reply.body.get("error").and_then(Value::as_str) {
                Some("authorization_pending") => {}
                Some("slow_down") => interval = (interval + Duration::from_secs(5)).min(MAX_INTERVAL),
                Some("access_denied") => return Err("the sign-in was denied".into()),
                Some("expired_token") => return Err("the code ran out before it was confirmed: start again".into()),
                _ => return Err(reply.problem()),
            }
            std::thread::sleep(interval);
        }
    }

    /// Keep what a sign-in brought: it replaces an earlier one (which the server is told to end),
    /// and what is needed to stay signed in is saved.
    fn finish_sign_in(&self, server: ServerUrl, t: Tokens) -> Result<Option<AccountInfo>, String> {
        let refresh_token = t.refresh.clone().ok_or("the server gave this app no way to stay signed in (no refresh token)")?;
        let (id, name, email) = match t.account.clone().filter(|(_, _, e)| !e.is_empty()) {
            Some(a) => a,
            None => {
                let reply = self.shared.http.get(&server.url("/api/v1/me"), Some(&t.access))?;
                if !reply.ok() {
                    return Err(reply.problem());
                }
                let text = |k: &str| reply.body.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
                (text("id"), text("name"), text("email"))
            }
        };
        let conn = Conn { server, refresh_token, access: Some(t.access()), id, name, email, files: None };
        self.save(&conn);
        let old = locked(&self.shared.conn).replace(conn);
        if let Some(old) = old {
            self.revoke(old);
        }
        // The count is a courtesy: a failure here doesn't undo the sign-in.
        if let Ok(files) = self.files() {
            self.update(|c| c.files = Some(files.len()));
        }
        Ok(self.info())
    }

    fn status(&self, refresh: bool) -> Result<Option<AccountInfo>, String> {
        if !refresh || locked(&self.shared.conn).is_none() {
            return Ok(self.info());
        }
        let reply = self.authed(|http, server, token| http.get(&server.url("/api/v1/me"), Some(token)))?;
        if !reply.ok() {
            return Err(reply.problem());
        }
        let text = |k: &str| reply.body.get(k).and_then(Value::as_str).map(str::to_string);
        self.update(|c| {
            c.id = text("id").unwrap_or_else(|| c.id.clone());
            c.name = text("name").unwrap_or_else(|| c.name.clone());
            c.email = text("email").unwrap_or_else(|| c.email.clone());
        });
        let files = self.files()?;
        self.update(|c| c.files = Some(files.len()));
        self.save_current();
        Ok(self.info())
    }

    /// The account's files, as the server lists them. Renews the sign-in when it has run out.
    pub fn files(&self) -> Result<Vec<RemoteFile>, String> {
        let reply = self.authed(|http, server, token| http.get(&server.url("/api/v1/files"), Some(token)))?;
        if !reply.ok() {
            return Err(reply.problem());
        }
        let list = reply.body.as_array().ok_or("the server's list of files isn't a list")?;
        Ok(list.iter().filter_map(remote_file).collect())
    }

    /// One MCP message (a request, a notification or a batch) to the server's `/mcp`, as the signed-in
    /// account: its answer, or `None` when the server only took it (a notification). A call may
    /// take long (a render), so it is given five minutes.
    pub fn mcp_request(&self, message: &Value) -> Result<Option<Value>, String> {
        let bytes = message.to_string().into_bytes();
        let reply = self
            .authed(|http, server, token| http.post_bytes(&server.url("/mcp"), Some(token), "application/json", &bytes, Duration::from_secs(300)))?;
        match reply.status {
            202 | 204 => Ok(None),
            _ if reply.ok() => Ok(Some(reply.body)),
            401 | 403 => Err("the server doesn't let this sign-in use MCP: run `reissbrett-cli login SERVER` again".into()),
            _ => Err(reply.problem()),
        }
    }

    /// An access token for the account's server (renewed when it ran out), with the server's
    /// address: what opening the account's files over the live protocol needs.
    pub fn access_token(&self) -> Result<(ServerUrl, String), String> {
        self.access()
    }

    /// What makes the hello token of a file of this account on `server` (a `ws://` or `wss://`
    /// endpoint), once per connection: the access token as it is now. A file of any other server
    /// is refused: the token is only ever sent to the server it was made by.
    pub fn token_source(&self, server: &Endpoint) -> Result<TokenSource, String> {
        if !locked(&self.shared.conn).as_ref().is_some_and(|c| c.server.is_endpoint(server)) {
            return Err("this app is signed in to another server (or none): connect to this one in Preferences first".into());
        }
        let me = self.clone();
        Ok(Arc::new(move || match me.access() {
            Ok((_, token)) => Ok(token),
            // Signed out (or ended by the server) meanwhile: no connection will do.
            Err(e) if me.info().is_none() => Err(TokenFailure::Final(e)),
            Err(e) => Err(TokenFailure::Later(e)),
        }))
    }

    /// One request of the engine about the account's files ([`FilesReq`]).
    pub fn files_request(&self, req: FilesReq) -> Result<FilesReply, String> {
        const FILES: &str = "/api/v1/files";
        let one = |reply: Reply| -> Result<FilesReply, String> {
            if !reply.ok() {
                return Err(files_problem(&reply));
            }
            remote_file(&reply.body).map(|f| FilesReply::File(account_file(f))).ok_or_else(|| "the server's answer isn't a file".to_string())
        };
        match req {
            FilesReq::List => {
                let files = self.files()?;
                self.learn_id();
                Ok(FilesReply::Files(files.into_iter().map(account_file).collect()))
            }
            FilesReq::Create { name } => {
                one(self.authed(|http, server, token| http.post_json(&server.url(FILES), Some(token), &json!({"name": name})))?)
            }
            FilesReq::Rename { id, name } => {
                let path = format!("{FILES}/{}", address::encode(&id));
                one(self.authed(|http, server, token| http.patch_json(&server.url(&path), Some(token), &json!({"name": name})))?)
            }
            FilesReq::Remove { id } => {
                let path = format!("{FILES}/{}", address::encode(&id));
                let reply = self.authed(|http, server, token| http.delete(&server.url(&path), Some(token)))?;
                if reply.ok() { Ok(FilesReply::Done) } else { Err(files_problem(&reply)) }
            }
            FilesReq::Import { name, bytes } => {
                let path = format!("{FILES}?name={}", address::encode(&name));
                // A large file takes its time: a minute, and a second for each 200 KB more.
                let within = Duration::from_secs(60 + (bytes.len() / 200_000) as u64);
                one(self.authed(|http, server, token| http.post_bytes(&server.url(&path), Some(token), SNAPSHOT_TYPE, &bytes, within))?)
            }
        }
    }

    /// The account's id, when a sign-in kept from an older version didn't have it: asked once.
    fn learn_id(&self) {
        if !locked(&self.shared.conn).as_ref().is_some_and(|c| c.id.is_empty()) {
            return;
        }
        if let Ok(reply) = self.authed(|http, server, token| http.get(&server.url("/api/v1/me"), Some(token)))
            && reply.ok()
            && let Some(id) = reply.body.get("id").and_then(Value::as_str)
        {
            self.update(|c| c.id = id.to_string());
            self.save_current();
        }
    }

    /// Sign out: this computer forgets the tokens at once, then the server is told (if it can't
    /// be reached, the session ends there on its own in time). A browser sign-in still waiting is
    /// given up.
    pub fn disconnect(&self) -> Option<AccountInfo> {
        self.shared.flow.fetch_add(1, Ordering::SeqCst);
        if let Some(old) = self.forget() {
            self.revoke(old);
        }
        None
    }

    /// Drop the sign-in from memory and from the settings folder; the account it was, if any.
    fn forget(&self) -> Option<Conn> {
        let old = locked(&self.shared.conn).take();
        if let Some(store) = &self.shared.store {
            store.clear();
        }
        old
    }

    /// Tell the server to end `conn`'s session. Best effort: nothing waits on the answer.
    fn revoke(&self, conn: Conn) {
        let token = match conn.access.filter(|a| a.until > Instant::now() + RENEW_BEFORE) {
            Some(a) => Some(a.token),
            None => self
                .shared
                .http
                .post_json(&conn.server.url("/api/v1/session/refresh"), None, &json!({"refresh_token": conn.refresh_token}))
                .ok()
                .filter(Reply::ok)
                .and_then(|r| Tokens::parse(&r.body).ok())
                .map(|t| t.access),
        };
        if let Some(token) = token
            && let Err(e) = self.shared.http.delete(&conn.server.url("/api/v1/session"), Some(&token))
        {
            log::debug!("server account: the sign-out didn't reach {}: {e}", conn.server.host());
        }
    }

    fn update(&self, f: impl FnOnce(&mut Conn)) {
        if let Some(c) = locked(&self.shared.conn).as_mut() {
            f(c);
        }
    }

    fn save_current(&self) {
        if let Some(c) = locked(&self.shared.conn).as_ref() {
            self.save(c);
        }
    }

    fn save(&self, c: &Conn) {
        let Some(store) = &self.shared.store else { return };
        let saved = Stored {
            server: c.server.origin().to_string(),
            refresh_token: c.refresh_token.clone(),
            id: c.id.clone(),
            name: c.name.clone(),
            email: c.email.clone(),
        };
        if let Err(e) = store.save(&saved) {
            log::warn!("server account: couldn't save the sign-in: {e}");
        }
    }

    /// The access token in use, renewed when it has run out or is about to.
    fn access(&self) -> Result<(ServerUrl, String), String> {
        if let Some(a) = self.current_access() {
            return Ok(a);
        }
        let _renewing = locked(&self.shared.renewing);
        // Another thread may have renewed it while this one waited.
        match self.current_access() {
            Some(a) => Ok(a),
            None => self.renew(),
        }
    }

    fn current_access(&self) -> Option<(ServerUrl, String)> {
        let c = locked(&self.shared.conn);
        let c = c.as_ref()?;
        let a = c.access.as_ref().filter(|a| a.until > Instant::now() + RENEW_BEFORE)?;
        Some((c.server.clone(), a.token.clone()))
    }

    /// Swap the refresh token for a new pair. The caller holds `renewing`.
    fn renew(&self) -> Result<(ServerUrl, String), String> {
        let (server, used) = match locked(&self.shared.conn).as_ref() {
            Some(c) => (c.server.clone(), c.refresh_token.clone()),
            None => return Err("not connected to a server account".into()),
        };
        let reply = self.shared.http.post_json(&server.url("/api/v1/session/refresh"), None, &json!({"refresh_token": used}))?;
        if !reply.ok() {
            if matches!(reply.status, 400 | 401 | 403) {
                // The server doesn't honour this sign-in any more (expired, revoked, a newer one
                // used the token): nothing here can fix it.
                self.forget();
                return Err("the server ended this sign-in: connect again".into());
            }
            return Err(reply.problem());
        }
        let t = Tokens::parse(&reply.body)?;
        let token = t.access.clone();
        let mut conn = locked(&self.shared.conn);
        // Signed out, or in again, while the request was out: this answer is not for the account now.
        let Some(c) = conn.as_mut().filter(|c| c.refresh_token == used) else { return Err("not connected to a server account".into()) };
        c.access = Some(t.access());
        if let Some(next) = t.refresh {
            c.refresh_token = next;
        }
        self.save(c);
        Ok((server, token))
    }

    /// Run `send` with the access token; when the server doesn't know it, renew and run it once more.
    fn authed(&self, send: impl Fn(&Http, &ServerUrl, &str) -> Result<Reply, String>) -> Result<Reply, String> {
        let (server, token) = self.access()?;
        let reply = send(&self.shared.http, &server, &token)?;
        if reply.status != 401 {
            return Ok(reply);
        }
        let (server, token) = {
            let _renewing = locked(&self.shared.renewing);
            self.update(|c| c.access = None);
            self.renew()?
        };
        send(&self.shared.http, &server, &token)
    }
}

/// What a document being put in the account is sent as: `reissbrett_collab::message::encode` of its
/// snapshot (the changes that build it), which the server keeps as the file's first state.
pub const SNAPSHOT_TYPE: &str = "application/vnd.figcraft.snapshot";

/// A file as the server's JSON says it (`None`: that isn't a file).
fn remote_file(f: &Value) -> Option<RemoteFile> {
    let text = |k: &str| f.get(k).and_then(Value::as_str).map(str::to_string);
    Some(RemoteFile {
        id: text("id").filter(|id| !id.is_empty())?,
        name: text("name").unwrap_or_default(),
        bytes: f.get("bytes").and_then(Value::as_u64).unwrap_or(0),
        updated: f.get("updated").and_then(|u| u.as_u64().or_else(|| u.as_str()?.parse().ok())),
        shared: f.get("shared").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn account_file(f: RemoteFile) -> AccountFile {
    AccountFile { id: f.id, name: f.name, bytes: f.bytes, updated: f.updated.unwrap_or(0) }
}

/// What to tell the person about a file request the server turned down: its own words.
fn files_problem(reply: &Reply) -> String {
    let said = reply.body.get("message").and_then(Value::as_str).map(|s| s.chars().filter(|c| !c.is_control()).take(200).collect::<String>());
    match (reply.status, said) {
        (_, Some(m)) if !m.is_empty() => m,
        (413, _) => "the file is larger than this server keeps".into(),
        _ => reply.problem(),
    }
}

/// Where the browser goes to ask for the sign-in.
fn authorize_url(server: &ServerUrl, redirect: &str, state: &str, challenge: &str) -> String {
    use address::encode;
    format!(
        "{}?response_type=code&client_id={CLIENT_ID}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        server.url("/oauth/authorize"),
        encode(redirect),
        encode(SCOPE),
        encode(state),
        encode(challenge)
    )
}

#[cfg(test)]
mod tests;
