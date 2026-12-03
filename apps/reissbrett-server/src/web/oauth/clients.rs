//! What the authorization server remembers: the clients that registered, how a redirect URI is
//! matched, and the authorization codes (single use, 60 seconds, in memory only).

use std::collections::{HashMap, VecDeque};
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::accounts::{SCOPES, random_id};
use crate::disk;
use crate::store::hash;

/// The desktop app's client: public, with loopback redirects, pre-registered.
pub const FIRST_PARTY: &str = "reissbrett-desktop";
/// The command line's client (`reissbrett-cli`): public, pre-registered, signs in with the device
/// flow (RFC 8628) because it may run where there is no browser, such as a container.
pub const CLI: &str = "reissbrett-cli";
const CLIENTS: &str = "oauth-clients.json";
/// Most registered clients kept, and most redirect URIs one of them names.
const MAX_CLIENTS: usize = 500;
pub const MAX_REDIRECTS: usize = 5;
/// Longest redirect URI taken, in bytes.
const MAX_URI: usize = 512;
/// How long a code can be exchanged for, in seconds.
pub const CODE_LIFE: u64 = 60;
/// Most codes waiting to be exchanged, and most used ones remembered (for a day) to notice a replay.
const MAX_CODES: usize = 5000;
const MAX_USED: usize = 5000;
const USED_FOR: u64 = 86_400;

/// A client that may ask for access.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    /// The scopes it may ask for, space-separated.
    pub scope: String,
    pub created: u64,
}

impl Client {
    fn first_party() -> Client {
        Client {
            id: FIRST_PARTY.into(),
            name: "Reißbrett desktop app".into(),
            redirect_uris: ["http://127.0.0.1/callback", "http://[::1]/callback", "http://localhost/callback"].map(String::from).to_vec(),
            scope: SCOPES.join(" "),
            created: 0,
        }
    }

    fn cli() -> Client {
        Client { id: CLI.into(), name: "Reißbrett command line".into(), redirect_uris: Vec::new(), scope: SCOPES.join(" "), created: 0 }
    }

    /// Whether this client may sign in with a device code.
    pub fn takes_device_codes(&self) -> bool {
        self.id == CLI
    }

    /// Whether `requested` is one of its redirect URIs.
    pub fn allows_redirect(&self, requested: &str) -> bool {
        self.redirect_uris.iter().any(|r| redirect_matches(r, requested))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct ClientFile {
    clients: Vec<Client>,
}

/// A redirect URI taken apart, once it passed [`parse_uri`].
#[derive(Debug)]
pub struct Uri<'a> {
    pub secure: bool,
    /// As written, lower-cased (`[::1]` keeps its brackets).
    pub host: String,
    pub port: Option<u16>,
    pub path: &'a str,
    pub query: Option<&'a str>,
}

impl Uri<'_> {
    /// `http` to this machine: the one kind of URI that isn't `https`.
    pub fn loopback(&self) -> bool {
        !self.secure && loopback_name(&self.host)
    }

    /// Where it leads, as a CSP source: a loopback address on any port, else its own origin.
    pub fn csp_source(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        match (self.loopback(), self.port) {
            (true, _) => format!("{scheme}://{}:*", self.host),
            (false, Some(p)) => format!("{scheme}://{}:{p}", self.host),
            (false, None) => format!("{scheme}://{}", self.host),
        }
    }
}

fn loopback_name(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// `host[:port]` of a URI's authority; no user information.
fn split_authority(a: &str) -> Option<(String, Option<u16>)> {
    let port = |p: &str| (!p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse::<u16>().ok()).flatten();
    if let Some(v6) = a.strip_prefix('[') {
        let (ip, rest) = v6.split_once(']')?;
        ip.parse::<Ipv6Addr>().ok()?;
        let host = format!("[{}]", ip.to_ascii_lowercase());
        return match rest {
            "" => Some((host, None)),
            r => Some((host, Some(port(r.strip_prefix(':')?)?))),
        };
    }
    let (host, p) = match a.rsplit_once(':') {
        Some((h, p)) => (h, Some(port(p)?)),
        None => (a, None),
    };
    let ok = !host.is_empty()
        && host.len() <= 253
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    ok.then(|| (host.to_ascii_lowercase(), p))
}

/// A redirect URI this server takes: `https`, or `http` to this machine (`localhost`, `127.0.0.1`,
/// `[::1]`), with no user information, no fragment and nothing a header or a page could mistake.
pub fn parse_uri(s: &str) -> Option<Uri<'_>> {
    let bad = |b: u8| b <= b' ' || b >= 0x7f || matches!(b, b'\\' | b'#' | b'"' | b'\'' | b'<' | b'>' | b'`' | b'@');
    if s.len() > MAX_URI || s.bytes().any(bad) {
        return None;
    }
    let (secure, rest) = match s.strip_prefix("https://") {
        Some(r) => (true, r),
        None => (false, s.strip_prefix("http://")?),
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let (host, port) = split_authority(authority)?;
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (tail, None),
    };
    let uri = Uri { secure, host, port, path, query };
    (secure || uri.loopback()).then_some(uri)
}

/// Whether `requested` is the registered URI `registered`: the same text, or, for a loopback
/// `http` URI, the same host, path and query on any port (RFC 8252: the app listens on a free one).
pub fn redirect_matches(registered: &str, requested: &str) -> bool {
    if registered == requested {
        return true;
    }
    match (parse_uri(registered), parse_uri(requested)) {
        (Some(a), Some(b)) => a.loopback() && b.loopback() && a.host == b.host && a.path == b.path && a.query == b.query,
        _ => false,
    }
}

/// What a registration asks for, checked.
pub struct NewClient {
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub scope: String,
}

/// Why a registration was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// There are as many clients as the server keeps and each is in use.
    Full,
    Failed(String),
}

/// The clients that registered, in the data directory (`oauth-clients.json`), and the desktop's.
pub struct Registry {
    path: PathBuf,
    clients: Mutex<Vec<Client>>,
}

impl Registry {
    /// The clients kept in `dir`. A file that can't be read is left alone and starts the list empty:
    /// clients register again.
    pub fn open(dir: &Path) -> Registry {
        let path = dir.join(CLIENTS);
        let clients = match disk::read_capped(&path, 8 << 20) {
            Ok(bytes) => serde_json::from_slice::<ClientFile>(&bytes).map(|f| f.clients).unwrap_or_else(|e| {
                log::warn!("{CLIENTS} is damaged ({e}): apps register again");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Registry { path, clients: Mutex::new(clients) }
    }

    pub fn get(&self, id: &str) -> Option<Client> {
        if id == FIRST_PARTY {
            return Some(Client::first_party());
        }
        if id == CLI {
            return Some(Client::cli());
        }
        self.clients.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|c| c.id == id).cloned()
    }

    /// What to call client `id` on a page.
    pub fn name_of(&self, id: &str) -> String {
        self.get(id).map_or_else(|| format!("an app that is gone ({id})"), |c| c.name)
    }

    /// Register a client. When the list is full the oldest client nobody holds a credential for
    /// (`in_use`) makes room; when every one is in use nothing more registers.
    pub fn register(&self, new: NewClient, now: u64, in_use: impl Fn(&str) -> bool) -> Result<Client, Refusal> {
        let client =
            Client { id: random_id().map_err(Refusal::Failed)?, name: new.name, redirect_uris: new.redirect_uris, scope: new.scope, created: now };
        let mut g = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if g.len() >= MAX_CLIENTS {
            let free = g.iter().position(|c| !in_use(&c.id)).ok_or(Refusal::Full)?;
            g.remove(free);
        }
        g.push(client.clone());
        let text = serde_json::to_vec_pretty(&ClientFile { clients: g.clone() }).map_err(|e| Refusal::Failed(e.to_string()))?;
        if let Err(e) = disk::write_atomic_private(&self.path, &text) {
            g.pop();
            return Err(Refusal::Failed(format!("can't write {CLIENTS}: {e}")));
        }
        Ok(client)
    }
}

/// What a code stands for.
#[derive(Clone, Debug)]
pub struct CodeRec {
    pub client: String,
    pub redirect_uri: String,
    pub challenge: String,
    pub account: String,
    /// Space-separated scopes.
    pub scope: String,
    pub expires: u64,
}

/// What presenting a code finds.
#[derive(Debug)]
pub enum Taken {
    /// A code that waited, and is used up now.
    Fresh(CodeRec),
    /// A code that was used before: what it made (`family`, empty while it was still being made).
    Replayed(String),
    /// Not a code this server made, or one that ran out.
    Unknown,
}

#[derive(Default)]
struct CodeState {
    waiting: HashMap<String, CodeRec>,
    /// Hash, family and when, of codes that were exchanged.
    used: VecDeque<(String, String, u64)>,
}

/// Authorization codes. Only their hashes are kept.
#[derive(Default)]
pub struct Codes(Mutex<CodeState>);

impl Codes {
    /// A new code for `rec`; `None` when too many wait (they run out in a minute).
    pub fn make(&self, rec: CodeRec, now: u64) -> Result<String, String> {
        let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if g.waiting.len() >= MAX_CODES {
            g.waiting.retain(|_, r| r.expires > now);
            if g.waiting.len() >= MAX_CODES {
                return Err("too many sign-ins are waiting; try again in a minute".into());
            }
        }
        let code = format!("fcc_{}", random_id()?);
        g.waiting.insert(hash(&code), rec);
        Ok(code)
    }

    /// Present `code`: it is used up whatever comes of it.
    pub fn take(&self, code: &str, now: u64) -> Taken {
        let key = hash(code);
        let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rec) = g.waiting.remove(&key) {
            if rec.expires <= now {
                return Taken::Unknown;
            }
            g.used.retain(|(_, _, at)| now.saturating_sub(*at) < USED_FOR);
            if g.used.len() >= MAX_USED {
                g.used.pop_front();
            }
            g.used.push_back((key, String::new(), now));
            return Taken::Fresh(rec);
        }
        match g.used.iter().find(|(h, _, _)| *h == key) {
            Some((_, family, _)) => Taken::Replayed(family.clone()),
            None => Taken::Unknown,
        }
    }

    /// Note which credentials `code` made.
    pub fn issued(&self, code: &str, family: &str) {
        let key = hash(code);
        let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(u) = g.used.iter_mut().find(|(h, _, _)| *h == key) {
            u.1 = family.to_string();
        }
    }
}
