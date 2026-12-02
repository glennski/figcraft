//! The server's plain HTTP side, on the hub's port: sign-in pages, the first-run setup and the web
//! client (`docs/server-accounts.md`).
//!
//! [`WebService`] asks each handler of [`CHAIN`] in turn; the first that answers wins. A feature
//! adds one file and one line to the chain.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use reissbrett_collab_net::hub::{HttpRequest, HttpResponse, HttpService};

use crate::accounts::{Account, Accounts};
use crate::store::{SharedStore, now};

mod api;
mod assets;
mod login;
pub mod mcp;
pub mod oauth;
mod setup;
pub(crate) mod theme;
pub(crate) mod util;

/// What the handlers share.
pub struct Ctx {
    pub accounts: Arc<Accounts>,
    /// The server's files, shared with the hub.
    pub store: SharedStore,
    /// The web client's files (`--web-dir`), served after sign-in.
    pub web_dir: Option<PathBuf>,
    /// Reached over TLS (a `wss://` `public_url`): cookies are `Secure` and `__Host-` prefixed.
    pub secure: bool,
    pub throttle: Throttle,
    pub oauth: oauth::OAuth,
    pub mcp: mcp::Mcp,
}

impl Ctx {
    pub fn session_cookie(&self) -> &'static str {
        if self.secure { "__Host-reissbrett" } else { "reissbrett" }
    }

    pub fn csrf_cookie(&self) -> &'static str {
        if self.secure { "__Host-reissbrett-csrf" } else { "reissbrett-csrf" }
    }
}

/// A signed-in browser: its session's token and its account.
pub struct Who {
    pub token: String,
    pub account: Account,
}

/// A request, and who made it.
pub struct Req<'a> {
    pub http: &'a HttpRequest,
    pub who: Option<Who>,
}

impl Req<'_> {
    pub fn is_get(&self) -> bool {
        self.http.method == "GET"
    }

    pub fn is_post(&self) -> bool {
        self.http.method == "POST"
    }
}

/// One feature's routes: `None` when the request isn't its own.
type Handler = fn(&Ctx, &Req) -> Option<HttpResponse>;

/// The router: setup, the icon, sign-in, then the web client for everything else.
const CHAIN: &[Handler] = &[setup::handle, theme::favicon, login::handle, oauth::handle, mcp::handle, api::handle, assets::handle];

/// Failures counted per key in a window, so guessing is slow: sign-ins per address and per
/// account, setup tokens per address.
#[derive(Default)]
pub struct Throttle(Mutex<HashMap<String, (u32, u64)>>);

/// How long a failure counts (seconds), and most keys remembered.
const WINDOW: u64 = 900;
const MAX_KEYS: usize = 10_000;

impl Throttle {
    /// Whether `key` has failed `limit` times in the window.
    pub fn blocked(&self, key: &str, limit: u32, now: u64) -> bool {
        let m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        m.get(key).is_some_and(|&(n, since)| n >= limit && now.saturating_sub(since) < WINDOW)
    }

    pub fn fail(&self, key: &str, now: u64) {
        let mut m = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if m.len() >= MAX_KEYS && !m.contains_key(key) {
            m.retain(|_, &mut (_, since)| now.saturating_sub(since) < WINDOW);
            // Still full (many addresses at once): forget everyone rather than grow.
            if m.len() >= MAX_KEYS {
                m.clear();
            }
        }
        let e = m.entry(key.to_string()).or_insert((0, now));
        if now.saturating_sub(e.1) >= WINDOW {
            *e = (0, now);
        }
        e.0 += 1;
    }

    pub fn clear(&self, key: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(key);
    }
}

/// The service the hub answers plain HTTP with.
pub struct WebService {
    cx: Ctx,
}

impl WebService {
    pub fn new(accounts: Arc<Accounts>, store: SharedStore, web_dir: Option<PathBuf>, secure: bool) -> WebService {
        let oauth = oauth::OAuth::open(accounts.dir());
        WebService { cx: Ctx { accounts, store, web_dir, secure, throttle: Throttle::default(), oauth, mcp: mcp::Mcp::default() } }
    }

    /// Say where the server is (`origin`: the address its OAuth documents and links name) and let
    /// MCP agents act on `files`, joining them at `local`.
    pub fn with_agents(mut self, origin: oauth::Origin, files: Arc<dyn mcp::AccountFiles>, local: std::net::SocketAddr) -> WebService {
        self.cx.oauth.set_origin(origin);
        self.cx.mcp = mcp::Mcp::serving(files, local);
        self
    }

    fn route(&self, mut http: HttpRequest) -> HttpResponse {
        let cx = &self.cx;
        // The transport leaves a HEAD's body off; the handlers answer it like a GET.
        if http.method == "HEAD" {
            http.method = "GET".into();
        }
        // A browser says what started a request: another site's form can't sign anyone out or in.
        let cross = http.header("sec-fetch-site").is_some_and(|s| !matches!(s, "same-origin" | "none"));
        if http.method == "POST" && cross {
            return HttpResponse::text(403, "cross-site request refused\n");
        }
        let token = util::cookie(&http, cx.session_cookie()).unwrap_or_default();
        let who = cx.accounts.session(&token, now()).map(|account| Who { token, account });
        let req = Req { http: &http, who };
        // Nothing but the first-run setup (its icon, and the API's own refusals) exists until there is an account.
        if cx.accounts.is_empty() && !http.path.starts_with("/setup") && !http.path.starts_with("/api/") && http.path != "/favicon.svg" {
            return HttpResponse::redirect("/setup");
        }
        CHAIN.iter().find_map(|h| h(cx, &req)).unwrap_or_else(|| HttpResponse::text(404, "not found\n"))
    }
}

impl HttpService for WebService {
    fn max_body(&self) -> usize {
        1 << 20
    }

    /// A document put in an account (`POST /api/v1/files` with a snapshot) may be as large as a file
    /// the server keeps; every other request is small.
    fn max_body_for(&self, method: &str, path: &str) -> usize {
        if method == "POST" && path.trim_end_matches('/') == "/api/v1/files" {
            let file = usize::try_from(self.cx.store.with(|s| s.max_file_bytes())).unwrap_or(usize::MAX);
            return self.max_body().max(file.saturating_add(self.max_body()));
        }
        self.max_body()
    }

    fn handle(&self, req: HttpRequest) -> HttpResponse {
        let mut r = self.route(req);
        for (name, value) in [("X-Frame-Options", "DENY"), ("Referrer-Policy", "no-referrer"), ("Cache-Control", "no-store")] {
            if !r.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                r.headers.push((name.into(), value.into()));
            }
        }
        r
    }
}
