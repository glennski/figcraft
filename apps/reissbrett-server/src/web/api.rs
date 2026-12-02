//! `/api/v1`: JSON for the web client and the apps (`docs/server-accounts.md`, "JSON API").
//!
//! A request is signed in with the web session's cookie, which every request but a `GET` backs
//! with the `X-CSRF` header (the value `GET /me` gives), or with an access token in
//! `Authorization: Bearer`. `POST /session` and `POST /session/refresh` are the two that need
//! neither: they trade an email and password, or a refresh token, for tokens. Bodies are JSON
//! (`Content-Type: application/json`) and so are answers, errors included:
//! `{"error": "<code>", "message": "<text>"}`.

use reissbrett_collab::{Change, same_secret};
use reissbrett_collab_net::hub::HttpResponse;
use serde_json::{Value, json};

use super::login::{ACCOUNT_FAILURES, ADDRESS_FAILURES};
use super::util::set_cookie;
use super::{Ctx, Req};
use crate::accounts::{Account, Kind, csrf_of, normal_email};
use crate::store::{AccountError, AccountFile, now};

const PREFIX: &str = "/api/v1";

/// Failed refreshes in a window before an address is turned away (a token is 256 random bits:
/// this only stops a loop of guesses from costing the server).
const REFRESH_FAILURES: u32 = 30;

/// Longest name a client may say it is (`client` of `POST /session`), as the credential keeps it.
const MAX_BODY_NAME: usize = 256;

pub fn handle(cx: &Ctx, req: &Req) -> Option<HttpResponse> {
    let rest = req.http.path.strip_prefix(PREFIX)?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    Some(route(cx, req, rest.trim_matches('/')))
}

/// An error answer.
fn fail(status: u16, code: &str, message: &str) -> HttpResponse {
    answer(status, &json!({"error": code, "message": message}))
}

/// A JSON answer.
fn answer(status: u16, body: &Value) -> HttpResponse {
    HttpResponse::new(status, "application/json", body.to_string())
}

fn no_content() -> HttpResponse {
    HttpResponse::new(204, "application/json", Vec::new())
}

/// Who is asking, and how.
struct Asker {
    account: Account,
    /// The web session's token or the access token presented.
    token: String,
    /// It came with the session cookie (not a bearer token).
    cookie: bool,
}

fn route(cx: &Ctx, req: &Req, path: &str) -> HttpResponse {
    let segments: Vec<&str> = if path.is_empty() { Vec::new() } else { path.split('/').collect() };
    let method = req.http.method.as_str();
    // The two requests that sign in.
    match (method, segments.as_slice()) {
        ("POST", ["session"]) => return sign_in(cx, req),
        ("POST", ["session", "refresh"]) => return refresh(cx, req),
        _ => {}
    }
    // Everything else is the account's own; what is no route at all is told before who asks.
    let known = matches!(segments.as_slice(), ["me"] | ["session"] | ["ws-ticket"] | ["files"] | ["files", _] | ["session", "refresh"]);
    if !known {
        return fail(404, "not_found", "There is no such request.");
    }
    // Ending a credential takes whatever scope it has; everything else is the scope `files`.
    let ends = method == "DELETE" && segments.as_slice() == ["session"];
    let who = match authenticate(cx, req, !ends) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match (method, segments.as_slice()) {
        ("GET", ["me"]) => me(cx, &who),
        ("DELETE", ["session"]) => sign_out(cx, &who),
        ("GET", ["ws-ticket"]) => ticket(cx, &who),
        ("GET", ["files"]) => answer(200, &json!(cx.store.with(|s| s.account_files(&who.account.id)))),
        ("POST", ["files"]) => create(cx, req, &who),
        ("PATCH", ["files", id]) => rename(cx, req, &who, id),
        ("DELETE", ["files", id]) => remove(cx, &who, id),
        _ => fail(405, "method_not_allowed", "That request doesn't take this method.").with("Allow", "GET, POST, PATCH, DELETE"),
    }
}

/// The account the request is from, or the answer that says it isn't. An access token must have
/// the scope `files` when `files` says so (a web session has every scope).
fn authenticate(cx: &Ctx, req: &Req, files: bool) -> Result<Asker, HttpResponse> {
    let http = req.http;
    if let Some(header) = http.header("authorization") {
        let token = header.split_once(' ').filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer")).map(|(_, t)| t.trim());
        let Some((token, granted)) = token.and_then(|t| Some((t, cx.accounts.access_scoped(t, now())?))) else {
            return Err(
                fail(401, "unauthorized", "The access token isn't valid or has expired.").with("WWW-Authenticate", "Bearer error=\"invalid_token\"")
            );
        };
        if files && !granted.allows("files") {
            return Err(fail(403, "insufficient_scope", "The access token doesn't have the scope files.")
                .with("WWW-Authenticate", "Bearer error=\"insufficient_scope\", scope=\"files\""));
        }
        return Ok(Asker { account: granted.account, token: token.to_string(), cookie: false });
    }
    let Some(who) = &req.who else { return Err(fail(401, "unauthorized", "Sign in first.")) };
    // A browser says what started the request: another site's script can't act as the person.
    if http.header("sec-fetch-site").is_some_and(|s| !matches!(s, "same-origin" | "none")) {
        return Err(fail(403, "forbidden", "Requests from another site are refused."));
    }
    if !matches!(http.method.as_str(), "GET" | "HEAD") && !same_secret(&csrf_of(&who.token), http.header("x-csrf").unwrap_or_default()) {
        return Err(fail(403, "csrf", "Send the X-CSRF header with the value GET /api/v1/me gives."));
    }
    Ok(Asker { account: who.account.clone(), token: who.token.clone(), cookie: true })
}

fn account_json(a: &Account) -> Value {
    json!({"id": a.id, "name": a.name, "email": a.email, "admin": a.admin})
}

fn me(_cx: &Ctx, who: &Asker) -> HttpResponse {
    let mut body = account_json(&who.account);
    // The page's own requests carry it back as the `X-CSRF` header.
    if who.cookie
        && let Some(o) = body.as_object_mut()
    {
        o.insert("csrf".into(), json!(csrf_of(&who.token)));
    }
    answer(200, &body)
}

/// The JSON a request carries, or the answer that says why not.
fn body(req: &Req) -> Result<Value, HttpResponse> {
    let kind = req.http.header("content-type").unwrap_or_default().to_ascii_lowercase();
    if !kind.starts_with("application/json") {
        return Err(fail(415, "unsupported_media_type", "Send JSON (Content-Type: application/json)."));
    }
    match serde_json::from_slice::<Value>(&req.http.body) {
        Ok(v) if v.is_object() => Ok(v),
        _ => Err(fail(400, "bad_request", "The body must be a JSON object.")),
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn sign_in(cx: &Ctx, req: &Req) -> HttpResponse {
    let v = match body(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (email, password) = (text(&v, "email"), text(&v, "password"));
    let (ip, acct, at) = (format!("ip:{}", req.http.client), format!("acct:{}", normal_email(email)), now());
    if cx.throttle.blocked(&ip, ADDRESS_FAILURES, at) || cx.throttle.blocked(&acct, ACCOUNT_FAILURES, at) {
        log::info!("event=login_refused ip={} reason=too_many_failures", req.http.client);
        return fail(429, "too_many_attempts", "Too many failed attempts. Wait a few minutes and try again.");
    }
    // A wrong password and an unknown email give the same answer, after the same work.
    let Some(account) = cx.accounts.verify(email, password) else {
        cx.throttle.fail(&ip, at);
        cx.throttle.fail(&acct, at);
        log::info!("event=login_failed ip={}", req.http.client);
        return fail(401, "invalid_credentials", "Wrong email or password.");
    };
    cx.throttle.clear(&acct);
    let client: String = text(&v, "client").chars().take(MAX_BODY_NAME).collect();
    match cx.accounts.issue(&account, &client, at) {
        Ok(pair) => {
            log::info!("event=token_login account={} ip={}", account.id, req.http.client);
            answer(200, &tokens(&pair.access, &pair.refresh, pair.expires_in, Some(&account)))
        }
        Err(e) => {
            log::error!("can't make tokens: {e}");
            fail(500, "server_error", "The server couldn't sign you in. Its log says why.")
        }
    }
}

fn tokens(access: &str, refresh: &str, expires_in: u64, account: Option<&Account>) -> Value {
    let mut v = json!({"access_token": access, "refresh_token": refresh, "token_type": "Bearer", "expires_in": expires_in});
    if let (Some(a), Some(o)) = (account, v.as_object_mut()) {
        o.insert("account".into(), account_json(a));
    }
    v
}

fn refresh(cx: &Ctx, req: &Req) -> HttpResponse {
    let v = match body(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let (key, at) = (format!("refresh:{}", req.http.client), now());
    if cx.throttle.blocked(&key, REFRESH_FAILURES, at) {
        return fail(429, "too_many_attempts", "Too many failed attempts. Wait a few minutes and try again.");
    }
    match cx.accounts.refresh(text(&v, "refresh_token"), at) {
        Ok(Some(pair)) => answer(200, &tokens(&pair.access, &pair.refresh, pair.expires_in, None)),
        Ok(None) => {
            cx.throttle.fail(&key, at);
            fail(401, "invalid_grant", "The refresh token isn't valid or has been used already: sign in again.")
        }
        Err(e) => {
            log::error!("can't refresh tokens: {e}");
            fail(500, "server_error", "The server couldn't make new tokens. Its log says why.")
        }
    }
}

fn sign_out(cx: &Ctx, who: &Asker) -> HttpResponse {
    cx.accounts.revoke(&who.token, now());
    let done = no_content();
    if who.cookie { done.with("Set-Cookie", &set_cookie(cx, cx.session_cookie(), "", 0, false)) } else { done }
}

fn ticket(cx: &Ctx, who: &Asker) -> HttpResponse {
    let at = now();
    let made = cx
        .accounts
        .origin(&who.token, at)
        .ok_or_else(|| "the credential ended".to_string())
        .and_then(|(account, origin)| cx.accounts.ticket(&account, &origin, at));
    match made {
        Ok(ticket) => answer(200, &json!({"ticket": ticket, "expires_in": Kind::Ticket.life()})),
        Err(e) => {
            log::error!("can't make a ticket: {e}");
            fail(500, "server_error", "The server couldn't make a ticket. Its log says why.")
        }
    }
}

/// The answer to a request about a file that didn't go through.
fn refused(e: AccountError) -> HttpResponse {
    match e {
        AccountError::Missing => fail(404, "not_found", "There is no such file in your account."),
        AccountError::Limit(m) => fail(409, "limit_reached", &m),
        AccountError::Refused(m) => fail(400, "refused", &m),
    }
}

fn file(f: &AccountFile) -> Value {
    json!(f)
}

/// What a document put in the account is sent as: `message::encode` of its snapshot.
const SNAPSHOT_TYPE: &str = "application/vnd.figcraft.snapshot";

fn create(cx: &Ctx, req: &Req, who: &Asker) -> HttpResponse {
    if req.http.header("content-type").is_some_and(|k| k.to_ascii_lowercase().starts_with(SNAPSHOT_TYPE)) {
        return import(cx, req, who);
    }
    let v = match body(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match cx.store.with(|s| s.create_account_file(&who.account.id, text(&v, "name"))) {
        Ok(f) => answer(201, &file(&f)),
        Err(e) => refused(e),
    }
}

/// `POST /files?name=…` with a snapshot: a new file that starts as that document, ids and all.
/// The body is read as any client's message is (its size bounded by what the server keeps), and
/// the file is checked as one published to the server is.
fn import(cx: &Ctx, req: &Req, who: &Asker) -> HttpResponse {
    let limit = cx.store.with(|s| usize::try_from(s.max_file_bytes()).unwrap_or(usize::MAX));
    let snapshot = match reissbrett_collab::message::decode::<Vec<Change>>(&req.http.body, limit) {
        Ok(s) => s,
        Err(_) => return fail(400, "bad_request", "The body isn't a document snapshot this server can read."),
    };
    let name = super::util::Pairs::parse(&req.http.query).get("name").to_string();
    match cx.store.with(|s| s.create_account_file_from(&who.account.id, &name, Some(&snapshot))) {
        Ok(f) => answer(201, &file(&f)),
        Err(e) => refused(e),
    }
}

fn rename(cx: &Ctx, req: &Req, who: &Asker, id: &str) -> HttpResponse {
    let v = match body(req) {
        Ok(v) => v,
        Err(r) => return r,
    };
    match cx.store.with(|s| s.rename_account_file(&who.account.id, id, text(&v, "name"))) {
        Ok(f) => answer(200, &file(&f)),
        Err(e) => refused(e),
    }
}

fn remove(cx: &Ctx, who: &Asker, id: &str) -> HttpResponse {
    match cx.store.with(|s| s.remove_account_file(&who.account.id, id)) {
        Ok(()) => no_content(),
        Err(e) => refused(e),
    }
}
