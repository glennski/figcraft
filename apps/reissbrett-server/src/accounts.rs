//! Accounts and the credentials they sign in with (`docs/server-accounts.md`).
//!
//! `accounts.json` holds the people (Argon2id password hashes, PHC strings); `sessions.json` holds
//! the credentials handed out to them: web sessions, access and refresh tokens, and the
//! single-use tickets a browser trades for a WebSocket hello. Only SHA-256 hashes of tokens are
//! stored, every comparison runs in constant time, and both files are written atomically and, on
//! Unix, readable by the owner only. The `reissbrett-server user` commands edit `accounts.json`
//! while the server runs: the server reloads it when it changes, and a credential stops working
//! when its account is gone or its password changed.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::Engine as _;
use reissbrett_collab::same_secret;
use serde::{Deserialize, Serialize};

use crate::disk;
use crate::store::hash;

pub const ACCOUNTS: &str = "accounts.json";
pub const SESSIONS: &str = "sessions.json";
/// The setup token, kept until the first account exists.
pub const SETUP_TOKEN: &str = "setup.token";

/// Longest password taken, in bytes (Argon2 would take more; nobody types it).
pub const MAX_PASSWORD: usize = 1024;
/// Shortest password taken, in characters.
pub const MIN_PASSWORD: usize = 10;
/// Most credentials one account holds at once (the oldest go first), so a client in a loop can't
/// grow `sessions.json` without end.
const MAX_PER_ACCOUNT: usize = 500;
/// A file is read at most this large.
const MAX_FILE: u64 = 64 << 20;
/// A web session is extended when it was last extended more than this long ago (seconds).
const SLIDE_AFTER: u64 = 3600;

/// One person.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// Random and URL-safe.
    pub id: String,
    pub name: String,
    /// Compared lower-cased.
    pub email: String,
    /// An Argon2id PHC string.
    pub password: String,
    /// Seconds since 1970.
    pub created: u64,
    pub admin: bool,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account").field("id", &self.id).field("email", &self.email).field("admin", &self.admin).finish_non_exhaustive()
    }
}

/// What a credential is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A browser's session (cookie), 30 days, sliding.
    Web,
    /// A bearer token, 1 hour.
    Access,
    /// Trades for a new pair, 90 days, rotated on use.
    Refresh,
    /// A WebSocket hello's token, 60 seconds, once.
    Ticket,
    /// A hello's token for the server's own MCP sessions: said again at each reconnect, a day.
    Agent,
}

impl Kind {
    pub fn prefix(self) -> &'static str {
        match self {
            Kind::Web => "fcs_",
            Kind::Access => "fct_",
            Kind::Refresh => "fcr_",
            Kind::Ticket => "fcw_",
            Kind::Agent => "fca_",
        }
    }

    /// How long it lives, in seconds.
    pub fn life(self) -> u64 {
        match self {
            Kind::Web => 30 * 86_400,
            Kind::Access => 3600,
            Kind::Refresh => 90 * 86_400,
            Kind::Ticket => 60,
            Kind::Agent => 86_400,
        }
    }
}

/// A stored credential: everything but the token itself.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Cred {
    /// SHA-256 of the token, hex.
    hash: String,
    kind: Kind,
    account: String,
    /// Which password the account had when this was made (a new password ends it).
    stamp: String,
    created: u64,
    expires: u64,
    /// An access and refresh token made together share one.
    family: String,
    /// What asked for it: an OAuth client's id, or a first-party client's own name.
    client: String,
    /// What the credential may do, space-separated (`files mcp`). Empty (a credential from before
    /// scopes, or a first-party one) is everything.
    #[serde(default)]
    scope: String,
}

/// Every scope there is: `files` (list, open and edit the account's files) and `mcp` (use the
/// server's MCP tools).
pub const SCOPES: &[&str] = &["files", "mcp"];

/// The scopes in `text` (space-separated), when every one of them exists; `None` otherwise.
pub fn parse_scope(text: &str) -> Option<Vec<&'static str>> {
    let mut out = Vec::new();
    for word in text.split_whitespace() {
        let known = SCOPES.iter().find(|s| **s == word)?;
        if !out.contains(known) {
            out.push(*known);
        }
    }
    Some(out)
}

/// An access token's owner and what it may do.
#[derive(Clone, Debug)]
pub struct Granted {
    pub account: Account,
    /// The scopes, in the order [`SCOPES`] has them.
    pub scope: Vec<&'static str>,
    /// What it was issued to (an OAuth client's id).
    pub client: String,
    /// What ties it to its refresh token (see [`Accounts::origin`]).
    pub family: String,
}

impl Granted {
    pub fn allows(&self, scope: &str) -> bool {
        self.scope.contains(&scope)
    }
}

/// What a person has granted a client, for the connections page.
#[derive(Clone, Debug)]
pub struct Grant {
    pub client: String,
    pub scope: Vec<&'static str>,
    /// Seconds since 1970.
    pub created: u64,
}

/// An access and refresh token, made together.
#[derive(Clone, Debug)]
pub struct Pair {
    pub access: String,
    pub refresh: String,
    /// The access token's life, in seconds.
    pub expires_in: u64,
    /// What ties the two (and whatever a later refresh makes of them) together.
    pub family: String,
}

#[derive(Default, Serialize, Deserialize)]
struct AccountFile {
    accounts: Vec<Account>,
}

#[derive(Default, Serialize, Deserialize)]
struct CredFile {
    credentials: Vec<Cred>,
}

#[derive(Default)]
struct Inner {
    accounts: Vec<Account>,
    /// What `accounts.json` looked like when it was read (size, modified).
    seen: Option<(u64, Option<SystemTime>)>,
    creds: Vec<Cred>,
}

/// The accounts and credentials of a data directory.
pub struct Accounts {
    dir: PathBuf,
    argon: Argon2<'static>,
    /// A hash nobody's password matches, verified against when an email is unknown, so the answer
    /// takes as long as a real one.
    dummy: String,
    inner: Mutex<Inner>,
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| format!("no secure random numbers: {e}"))?;
    Ok(b)
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// A random URL-safe string of 128 bits (ids, CSRF values).
pub fn random_id() -> Result<String, String> {
    Ok(b64(&random_bytes::<16>()?))
}

/// The CSRF token of a web session: only whoever holds the session's token can compute it.
pub fn csrf_of(session_token: &str) -> String {
    hash(&format!("reissbrett-csrf:{session_token}"))
}

fn stamp_of(a: &Account) -> String {
    hash(&a.password).chars().take(16).collect()
}

/// An email as it is compared and stored.
pub fn normal_email(email: &str) -> String {
    email.trim().to_lowercase()
}

fn valid_email(e: &str) -> bool {
    let Some((local, domain)) = e.split_once('@') else { return false };
    e.len() <= 254 && !local.is_empty() && domain.len() >= 3 && !domain.contains('@') && !e.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Why `password` can't be one, if it can't.
pub fn check_password(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!("The password needs at least {MIN_PASSWORD} characters."));
    }
    if password.len() > MAX_PASSWORD {
        return Err(format!("The password can be at most {MAX_PASSWORD} bytes."));
    }
    Ok(())
}

fn file_state(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    std::fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()))
}

fn read_accounts(path: &Path) -> Result<Vec<Account>, String> {
    match disk::read_capped(path, MAX_FILE) {
        Ok(bytes) => Ok(serde_json::from_slice::<AccountFile>(&bytes).map_err(|e| format!("{ACCOUNTS} is damaged ({e})"))?.accounts),
        Err(_) if !path.exists() => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    disk::write_atomic_private(path, &text).map_err(|e| format!("can't write {}: {e}", path.display()))
}

impl Accounts {
    /// Open the accounts of `dir` (the data directory). A damaged file is an error: nothing is
    /// ever written over it.
    pub fn open(dir: &Path) -> Result<Accounts, String> {
        let argon = Argon2::default();
        let dummy = argon.hash_password(&random_bytes::<16>()?).map_err(|e| e.to_string())?.to_string();
        let path = dir.join(ACCOUNTS);
        let accounts = read_accounts(&path)?;
        let creds = match disk::read_capped(&dir.join(SESSIONS), MAX_FILE) {
            Ok(bytes) => serde_json::from_slice::<CredFile>(&bytes).map(|f| f.credentials).unwrap_or_else(|e| {
                log::warn!("{SESSIONS} is damaged ({e}): everyone has to sign in again");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        // Dropped from memory only: the `user` commands open this too, and `sessions.json` is the
        // running server's to write.
        let now = crate::store::now();
        let creds = creds.into_iter().filter(|c| c.expires > now).collect();
        Ok(Accounts { dir: dir.to_path_buf(), argon, dummy, inner: Mutex::new(Inner { seen: file_state(&path), accounts, creds }) })
    }

    /// The state, reloaded first when the `user` command changed `accounts.json`.
    fn guard(&self) -> MutexGuard<'_, Inner> {
        let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let path = self.dir.join(ACCOUNTS);
        let state = file_state(&path);
        // A file changed in the last moments is read again whatever it looks like: some file
        // systems keep modification times to the second, and a new password is as long as the old.
        let fresh = state.and_then(|(_, m)| m?.elapsed().ok()).is_some_and(|age| age < std::time::Duration::from_secs(2));
        if state != g.seen || fresh {
            g.seen = state;
            match read_accounts(&path) {
                Ok(a) => g.accounts = a,
                Err(e) => log::warn!("{e}: keeping the accounts as they were"),
            }
        }
        g
    }

    fn save_accounts(&self, g: &mut Inner) -> Result<(), String> {
        let path = self.dir.join(ACCOUNTS);
        write_json(&path, &AccountFile { accounts: g.accounts.clone() })?;
        g.seen = file_state(&path);
        Ok(())
    }

    fn save_creds(&self, g: &Inner) {
        if let Err(e) = write_json(&self.dir.join(SESSIONS), &CredFile { credentials: g.creds.clone() }) {
            log::warn!("{e}");
        }
    }

    /// The data directory this keeps its files in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn is_empty(&self) -> bool {
        self.guard().accounts.is_empty()
    }

    pub fn list(&self) -> Vec<Account> {
        self.guard().accounts.clone()
    }

    pub fn find(&self, email: &str) -> Option<Account> {
        let email = normal_email(email);
        self.guard().accounts.iter().find(|a| a.email == email).cloned()
    }

    pub fn by_id(&self, id: &str) -> Option<Account> {
        self.guard().accounts.iter().find(|a| a.id == id).cloned()
    }

    fn hash_password(&self, password: &str) -> Result<String, String> {
        check_password(password)?;
        Ok(self.argon.hash_password(password.as_bytes()).map_err(|e| format!("can't hash the password: {e}"))?.to_string())
    }

    fn add_with(&self, name: &str, email: &str, password: &str, admin: bool, first_only: bool, now: u64) -> Result<Account, String> {
        let email = normal_email(email);
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(100).collect();
        if name.is_empty() {
            return Err("Enter a name.".into());
        }
        if !valid_email(&email) {
            return Err("Enter an email address like name@example.com.".into());
        }
        // Hashing takes a moment: before the lock, not under it.
        let password = self.hash_password(password)?;
        let mut g = self.guard();
        if first_only && !g.accounts.is_empty() {
            return Err("There is an account already.".into());
        }
        if g.accounts.iter().any(|a| a.email == email) {
            return Err(format!("{email} has an account already."));
        }
        let account = Account { id: random_id()?, name, email, password, created: now, admin };
        g.accounts.push(account.clone());
        if let Err(e) = self.save_accounts(&mut g) {
            g.accounts.pop();
            return Err(e);
        }
        drop(g);
        let _ = std::fs::remove_file(self.dir.join(SETUP_TOKEN));
        Ok(account)
    }

    /// Add an account.
    pub fn add(&self, name: &str, email: &str, password: &str, admin: bool, now: u64) -> Result<Account, String> {
        self.add_with(name, email, password, admin, false, now)
    }

    /// Add the first account, an admin: refused when there is one already (two setups at once
    /// make one account).
    pub fn add_first(&self, name: &str, email: &str, password: &str, now: u64) -> Result<Account, String> {
        self.add_with(name, email, password, true, true, now)
    }

    /// Remove an account. Its credentials stop working (they name an account that isn't there);
    /// the `user` command leaves `sessions.json`, which is the running server's, alone.
    pub fn remove(&self, email: &str) -> Result<(), String> {
        let email = normal_email(email);
        let mut g = self.guard();
        let Some(i) = g.accounts.iter().position(|a| a.email == email) else { return Err(format!("no account for {email}")) };
        let gone = g.accounts.remove(i);
        if let Err(e) = self.save_accounts(&mut g) {
            g.accounts.insert(i, gone);
            return Err(e);
        }
        Ok(())
    }

    /// Give an account a new password; every credential made before it stops working.
    pub fn set_password(&self, email: &str, password: &str) -> Result<(), String> {
        let email = normal_email(email);
        let hashed = self.hash_password(password)?;
        let mut g = self.guard();
        let Some(a) = g.accounts.iter_mut().find(|a| a.email == email) else { return Err(format!("no account for {email}")) };
        a.password = hashed;
        self.save_accounts(&mut g)
    }

    /// The account `email` and `password` name. An unknown email takes as long as a wrong password.
    pub fn verify(&self, email: &str, password: &str) -> Option<Account> {
        let account = self.find(email);
        let phc = account.as_ref().map_or(self.dummy.as_str(), |a| a.password.as_str());
        let ok = password.len() <= MAX_PASSWORD && PasswordHash::new(phc).is_ok_and(|h| self.argon.verify_password(password.as_bytes(), &h).is_ok());
        account.filter(|_| ok)
    }

    /// The setup token: made (and kept in the data directory) while there is no account, `None`
    /// once there is one.
    pub fn setup_token(&self) -> Result<Option<String>, String> {
        if !self.is_empty() {
            return Ok(None);
        }
        let path = self.dir.join(SETUP_TOKEN);
        if let Ok(t) = std::fs::read_to_string(&path)
            && t.trim().len() >= 20
        {
            return Ok(Some(t.trim().to_string()));
        }
        let token = format!("fcu_{}", b64(&random_bytes::<24>()?));
        disk::write_atomic_private(&path, format!("{token}\n").as_bytes()).map_err(|e| format!("can't write {SETUP_TOKEN}: {e}"))?;
        Ok(Some(token))
    }

    /// Whether `presented` is the setup token (and there is still no account).
    pub fn check_setup(&self, presented: &str) -> bool {
        match std::fs::read_to_string(self.dir.join(SETUP_TOKEN)) {
            Ok(t) => self.is_empty() && same_secret(&hash(presented.trim()), &hash(t.trim())),
            Err(_) => false,
        }
    }

    // --- credentials ---

    /// The account of `rec`, when it still exists and has the password the credential was made under.
    fn owner(g: &Inner, rec: &Cred) -> Option<Account> {
        g.accounts.iter().find(|a| a.id == rec.account && stamp_of(a) == rec.stamp).cloned()
    }

    /// Where the live credential of `kind` that `token` is lies (every one is compared).
    fn position(g: &Inner, token: &str, kind: Kind, now: u64) -> Option<usize> {
        if !token.starts_with(kind.prefix()) || token.len() > 200 {
            return None;
        }
        let presented = hash(token);
        let mut found = None;
        for (i, c) in g.creds.iter().enumerate() {
            if c.kind == kind && same_secret(&presented, &c.hash) && c.expires > now {
                found = Some(i);
            }
        }
        found
    }

    /// A credential of `kind`; `who` is its family, client and scope.
    fn mint(&self, g: &mut Inner, account: &Account, kind: Kind, who: (&str, &str, &str), now: u64) -> Result<String, String> {
        let (family, client, scope) = who;
        let token = format!("{}{}", kind.prefix(), b64(&random_bytes::<32>()?));
        g.creds.retain(|c| c.expires > now);
        g.creds.push(Cred {
            hash: hash(&token),
            kind,
            account: account.id.clone(),
            stamp: stamp_of(account),
            created: now,
            expires: now + kind.life(),
            family: family.to_string(),
            client: client.chars().filter(|c| !c.is_control()).take(100).collect(),
            scope: scope.to_string(),
        });
        let mine: Vec<usize> = g.creds.iter().enumerate().filter(|(_, c)| c.account == account.id).map(|(i, _)| i).collect();
        if mine.len() > MAX_PER_ACCOUNT
            && let Some(&oldest) = mine.iter().min_by_key(|&&i| g.creds.get(i).map_or(0, |c| c.created))
        {
            g.creds.remove(oldest);
        }
        Ok(token)
    }

    /// A browser session for `account`: its token (the cookie's value).
    pub fn create_session(&self, account: &Account, now: u64) -> Result<String, String> {
        let mut g = self.guard();
        let token = self.mint(&mut g, account, Kind::Web, ("", "", ""), now)?;
        self.save_creds(&g);
        Ok(token)
    }

    /// The account a web session belongs to. A session used more than an hour after it was last
    /// extended is extended to a full life again.
    pub fn session(&self, token: &str, now: u64) -> Option<Account> {
        let mut g = self.guard();
        let i = Self::position(&g, token, Kind::Web, now)?;
        let rec = g.creds.get(i)?.clone();
        let account = Self::owner(&g, &rec)?;
        if now + Kind::Web.life() > rec.expires + SLIDE_AFTER
            && let Some(c) = g.creds.get_mut(i)
        {
            c.expires = now + Kind::Web.life();
            self.save_creds(&g);
        }
        Some(account)
    }

    /// End whatever credential `token` is (an access or refresh token ends its whole family).
    pub fn revoke(&self, token: &str, now: u64) -> bool {
        let mut g = self.guard();
        let found = [Kind::Web, Kind::Access, Kind::Refresh, Kind::Ticket, Kind::Agent].iter().find_map(|&k| Self::position(&g, token, k, now));
        let Some(rec) = found.and_then(|i| g.creds.get(i).cloned()) else { return false };
        // A ticket carries the family of what it was made from: ending the ticket ends only it.
        let family = if matches!(rec.kind, Kind::Ticket | Kind::Agent) { String::new() } else { rec.family.clone() };
        // Tickets made from a web session name it as their family: they go with it.
        g.creds.retain(|c| c.hash != rec.hash && c.family != rec.hash && (family.is_empty() || c.family != family));
        self.save_creds(&g);
        true
    }

    /// An access token and a refresh token for `account`; `client` names what asked.
    pub fn issue(&self, account: &Account, client: &str, now: u64) -> Result<Pair, String> {
        self.issue_scoped(account, client, "", now)
    }

    /// [`Accounts::issue`] limited to `scope` (space-separated; empty is everything).
    pub fn issue_scoped(&self, account: &Account, client: &str, scope: &str, now: u64) -> Result<Pair, String> {
        let mut g = self.guard();
        let family = random_id()?;
        let access = self.mint(&mut g, account, Kind::Access, (&family, client, scope), now)?;
        let refresh = self.mint(&mut g, account, Kind::Refresh, (&family, client, scope), now)?;
        self.save_creds(&g);
        Ok(Pair { access, refresh, expires_in: Kind::Access.life(), family })
    }

    /// Trade a refresh token for a new pair; the old one (and its access token) stop working.
    pub fn refresh(&self, token: &str, now: u64) -> Result<Option<Pair>, String> {
        self.refresh_for(token, None, now)
    }

    /// [`Accounts::refresh`] for the OAuth client `client`: a refresh token made for another
    /// client trades for nothing (and stays good for its own).
    pub fn refresh_for(&self, token: &str, client: Option<&str>, now: u64) -> Result<Option<Pair>, String> {
        let mut g = self.guard();
        let Some(rec) = Self::position(&g, token, Kind::Refresh, now).and_then(|i| g.creds.get(i).cloned()) else { return Ok(None) };
        if client.is_some_and(|c| c != rec.client) {
            return Ok(None);
        }
        let Some(account) = Self::owner(&g, &rec) else { return Ok(None) };
        // The pair goes; tickets and an MCP session's token made from it stay (the family lives on).
        g.creds.retain(|c| c.family != rec.family || !matches!(c.kind, Kind::Access | Kind::Refresh));
        // The new pair keeps the family: what is connected through the old one (see
        // [`origin`](Self::origin)) stays connected through a refresh.
        let family = rec.family.clone();
        let who = (family.as_str(), rec.client.as_str(), rec.scope.as_str());
        let access = self.mint(&mut g, &account, Kind::Access, who, now)?;
        let refresh = self.mint(&mut g, &account, Kind::Refresh, who, now)?;
        self.save_creds(&g);
        Ok(Some(Pair { access, refresh, expires_in: Kind::Access.life(), family }))
    }

    /// The scopes of the live refresh token `token`.
    pub fn refresh_scope(&self, token: &str, now: u64) -> Option<Vec<&'static str>> {
        let g = self.guard();
        let rec = g.creds.get(Self::position(&g, token, Kind::Refresh, now)?)?;
        Some(Self::scopes_of(rec))
    }

    fn scopes_of(rec: &Cred) -> Vec<&'static str> {
        if rec.scope.is_empty() { SCOPES.to_vec() } else { parse_scope(&rec.scope).unwrap_or_default() }
    }

    /// End every credential of `family` (a code used twice ends what it made).
    pub fn revoke_family(&self, family: &str) {
        if family.is_empty() {
            return;
        }
        let mut g = self.guard();
        let before = g.creds.len();
        g.creds.retain(|c| c.family != family);
        if g.creds.len() != before {
            self.save_creds(&g);
        }
    }

    /// What `account_id` has granted: one entry per client.
    pub fn grants(&self, account_id: &str, now: u64) -> Vec<Grant> {
        let g = self.guard();
        let mut out: Vec<Grant> = Vec::new();
        for c in g.creds.iter().filter(|c| c.account == account_id && c.kind == Kind::Refresh && c.expires > now && !c.client.is_empty()) {
            let scope = Self::scopes_of(c);
            match out.iter_mut().find(|o| o.client == c.client) {
                Some(o) => {
                    o.created = o.created.min(c.created);
                    for s in scope {
                        if !o.scope.contains(&s) {
                            o.scope.push(s);
                        }
                    }
                }
                None => out.push(Grant { client: c.client.clone(), scope, created: c.created }),
            }
        }
        out.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.client.cmp(&b.client)));
        out
    }

    /// Whether any live credential was issued to `client` (by id).
    pub fn client_in_use(&self, client: &str, now: u64) -> bool {
        self.guard().creds.iter().any(|c| c.client == client && c.expires > now)
    }

    /// End every access and refresh token `account_id` gave `client`; how many went.
    pub fn revoke_client(&self, account_id: &str, client: &str) -> usize {
        let mut g = self.guard();
        let before = g.creds.len();
        g.creds.retain(|c| !(c.account == account_id && c.client == client && matches!(c.kind, Kind::Access | Kind::Refresh)));
        let gone = before - g.creds.len();
        if gone > 0 {
            self.save_creds(&g);
        }
        gone
    }

    /// The account an access token belongs to (whatever its scope: a resource that depends on one
    /// asks [`Accounts::access_scoped`]).
    pub fn access(&self, token: &str, now: u64) -> Option<Account> {
        self.access_scoped(token, now).map(|g| g.account)
    }

    /// The account an access token belongs to, and what it may do.
    pub fn access_scoped(&self, token: &str, now: u64) -> Option<Granted> {
        let g = self.guard();
        let rec = g.creds.get(Self::position(&g, token, Kind::Access, now)?)?;
        let account = Self::owner(&g, rec)?;
        Some(Granted { account, scope: Self::scopes_of(rec), client: rec.client.clone(), family: rec.family.clone() })
    }

    /// The account behind a web session or an access token with the scope `files`, and what a
    /// connection opened with it hangs on: the session itself, or the access token's family (a
    /// refresh keeps it). The connection is good while [`origin_account`](Self::origin_account)
    /// still names the account.
    pub fn origin(&self, token: &str, now: u64) -> Option<(Account, String)> {
        let g = self.guard();
        [Kind::Web, Kind::Access].into_iter().find_map(|kind| {
            let rec = g.creds.get(Self::position(&g, token, kind, now)?)?;
            if kind == Kind::Access && !Self::scopes_of(rec).contains(&"files") {
                return None;
            }
            Some((Self::owner(&g, rec)?, if kind == Kind::Web { rec.hash.clone() } else { rec.family.clone() }))
        })
    }

    /// The id of the account `origin` (from [`origin`](Self::origin)) still stands for: its web
    /// session, or its access token's refresh token, lives and its account has the password it was
    /// made under. `None` once it was signed out, ran out, or the account went or changed password.
    pub fn origin_account(&self, origin: &str, now: u64) -> Option<String> {
        let g = self.guard();
        Self::origin_in(&g, origin, now).and_then(|c| Self::owner(&g, c)).map(|a| a.id)
    }

    /// A WebSocket ticket made from the web session or access token `origin` names: valid for a
    /// minute, once.
    pub fn ticket(&self, account: &Account, origin: &str, now: u64) -> Result<String, String> {
        let mut g = self.guard();
        let token = self.mint(&mut g, account, Kind::Ticket, (origin, "", ""), now)?;
        self.save_creds(&g);
        Ok(token)
    }

    /// A hello token for an MCP session of the server (see [`Kind::Agent`]), made from the
    /// refresh-token family `origin`: it lets the session reconnect, and ends with its origin.
    pub fn agent_token(&self, account: &Account, origin: &str, now: u64) -> Result<String, String> {
        let mut g = self.guard();
        let token = self.mint(&mut g, account, Kind::Agent, (origin, "", ""), now)?;
        self.save_creds(&g);
        Ok(token)
    }

    /// The account a ticket belongs to and the origin it was made from; the ticket is used up,
    /// whether or not its origin still stands.
    pub fn redeem_ticket(&self, token: &str, now: u64) -> Option<(Account, String)> {
        let mut g = self.guard();
        let i = Self::position(&g, token, Kind::Ticket, now)?;
        let rec = g.creds.remove(i);
        self.save_creds(&g);
        let account = Self::owner(&g, &rec)?;
        // Signed out between asking for the ticket and using it.
        Self::origin_in(&g, &rec.family, now).is_some().then_some((account, rec.family))
    }

    /// The live credential that `origin` is the hash of (a web session) or the family of (a
    /// refresh token).
    fn origin_in<'a>(g: &'a Inner, origin: &str, now: u64) -> Option<&'a Cred> {
        g.creds.iter().find(|c| c.expires > now && ((c.kind == Kind::Web && c.hash == origin) || (c.kind == Kind::Refresh && c.family == origin)))
    }

    /// Who an `acct.` hello token (without the prefix) lets in, and what the connection hangs on:
    /// a ticket (used up), an MCP session's token, or an access token.
    pub fn admit(&self, token: &str, now: u64) -> Option<(Account, String)> {
        if token.starts_with(Kind::Ticket.prefix()) {
            self.redeem_ticket(token, now)
        } else if token.starts_with(Kind::Agent.prefix()) {
            let g = self.guard();
            let rec = g.creds.get(Self::position(&g, token, Kind::Agent, now)?)?;
            Self::origin_in(&g, &rec.family, now)?;
            Some((Self::owner(&g, rec)?, rec.family.clone()))
        } else if token.starts_with(Kind::Access.prefix()) {
            self.origin(token, now)
        } else {
            None
        }
    }

    /// Forget credentials that ran out.
    pub fn cleanup(&self, now: u64) {
        let mut g = self.guard();
        let before = g.creds.len();
        g.creds.retain(|c| c.expires > now);
        if g.creds.len() != before {
            self.save_creds(&g);
        }
    }
}
