//! The OAuth 2.1 authorization server (`docs/server-accounts.md`): metadata (RFC 8414, RFC 9728),
//! client registration (RFC 7591, public clients only), the authorization endpoint with its
//! consent page, the token endpoint, and the page where a person sees and ends what they granted.
//!
//! Authorization code with PKCE `S256` is the flow for apps with a browser. A code is single use and
//! lives 60 seconds; one presented twice ends the tokens it made. The command line has no browser
//! to come back to, so it signs in with a device code (RFC 8628, [`device`]). Tokens are the
//! account store's.

pub(crate) mod clients;
pub(crate) mod device;

use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use base64::Engine as _;
use reissbrett_collab::same_secret;
use reissbrett_collab_net::hub::{HttpRequest, HttpResponse};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use self::clients::{CODE_LIFE, Client, CodeRec, Codes, MAX_REDIRECTS, NewClient, Refusal, Registry, Taken, parse_uri};
use super::theme::PRODUCT_NAME;
use super::util::{Pairs, error, escape, form, hidden, notice, page, page_to, percent_encode, safe_next};
use super::{Ctx, Req, Who};
use crate::accounts::{SCOPES, csrf_of, parse_scope};
use crate::store::now;

/// Failures of the token endpoint an address may cause in a window, and registrations it may make.
const TOKEN_FAILURES: u32 = 30;
const REGISTRATIONS: u32 = 10;
/// Largest registration body taken.
const MAX_REGISTRATION: usize = 16 << 10;
/// The token endpoint's `grant_type` for a device code (RFC 8628).
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// Device sign-ins an address may start, and wrong user codes it may type, in a window.
const DEVICE_STARTS: u32 = 20;
const USER_CODE_FAILURES: u32 = 10;

/// Where this server says it is: the base of every absolute URL it hands out.
#[derive(Clone, Debug)]
pub struct Origin {
    /// `public_url`, as `scheme://host`, when the operator set it.
    configured: Option<String>,
    /// What to say without it and without a Host that is this machine's own.
    fallback: String,
    listen: IpAddr,
}

impl Default for Origin {
    fn default() -> Self {
        Origin { configured: None, fallback: "http://127.0.0.1".into(), listen: IpAddr::from([127, 0, 0, 1]) }
    }
}

impl Origin {
    /// `configured`: the operator's `scheme://host[:port]`; `fallback`: what the listen address is
    /// called from outside; `listen`: where the server listens.
    pub fn new(configured: Option<String>, fallback: String, listen: SocketAddr) -> Origin {
        Origin { configured, fallback, listen: listen.ip() }
    }

    /// `scheme://host[:port]` for the links in what `http` is answered with. With a `public_url`
    /// that, always. Without one the request's `Host` is used only when it names this machine
    /// (`localhost`, a loopback address, the address it listens on): a client can't make the server
    /// say another site's name.
    pub fn base(&self, http: &HttpRequest) -> String {
        if let Some(c) = &self.configured {
            return c.clone();
        }
        match http.header("host").map(str::trim) {
            Some(h) if self.is_ours(h) => format!("http://{h}"),
            _ => self.fallback.clone(),
        }
    }

    fn is_ours(&self, host: &str) -> bool {
        let name = match host.strip_prefix('[') {
            Some(v6) => {
                v6.split_once(']').and_then(|(ip, rest)| Some((format!("[{ip}]"), if rest.is_empty() { "" } else { rest.strip_prefix(':')? })))
            }
            None => Some(match host.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), p),
                None => (host.to_string(), ""),
            }),
        };
        let Some((name, port)) = name else { return false };
        let port_ok = port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit());
        let name = name.to_ascii_lowercase();
        let local = name == "localhost" || name.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback() || ip == self.listen);
        port_ok && local
    }
}

/// The authorization server's state.
pub struct OAuth {
    pub(super) origin: Origin,
    registry: Registry,
    codes: Codes,
    devices: device::Devices,
}

impl OAuth {
    pub(super) fn set_origin(&mut self, origin: Origin) {
        self.origin = origin;
    }

    /// The name client `id` registered with, when it is known.
    pub(super) fn registry_name(&self, id: &str) -> Option<String> {
        self.registry.get(id).map(|c| c.name)
    }

    /// The server's clients, from the data directory `dir`.
    pub fn open(dir: &Path) -> OAuth {
        OAuth { origin: Origin::default(), registry: Registry::open(dir), codes: Codes::default(), devices: device::Devices::default() }
    }
}

pub fn handle(cx: &Ctx, req: &Req) -> Option<HttpResponse> {
    let (path, method) = (req.http.path.as_str(), req.http.method.as_str());
    let answer = match (path, method) {
        ("/.well-known/oauth-authorization-server", "GET") => authorization_server(cx, req),
        ("/.well-known/oauth-protected-resource" | "/.well-known/oauth-protected-resource/mcp", "GET") => protected_resource(cx, req),
        ("/oauth/register", "POST") => register(cx, req),
        ("/oauth/authorize", "GET") => authorize(cx, req),
        ("/oauth/authorize", "POST") => decide(cx, req),
        ("/oauth/token", "POST") => token(cx, req),
        ("/oauth/device_authorization", "POST") => device_authorization(cx, req),
        ("/oauth/device", "GET") => device_page(cx, req),
        ("/oauth/device", "POST") => device_decide(cx, req),
        ("/account/connections", "GET") => connections(cx, req, ""),
        ("/account/connections/revoke", "POST") => revoke(cx, req),
        ("/.well-known/oauth-authorization-server" | "/.well-known/oauth-protected-resource" | "/.well-known/oauth-protected-resource/mcp", _)
        | (
            "/oauth/register"
            | "/oauth/authorize"
            | "/oauth/token"
            | "/oauth/device_authorization"
            | "/oauth/device"
            | "/account/connections"
            | "/account/connections/revoke",
            _,
        ) => HttpResponse::text(405, "method not allowed\n"),
        _ => return None,
    };
    Some(answer)
}

fn json_response(status: u16, v: &Value) -> HttpResponse {
    HttpResponse::new(status, "application/json", v.to_string()).with("Cache-Control", "no-store").with("Pragma", "no-cache")
}

/// An RFC 6749 error answer.
fn oauth_error(status: u16, code: &str, description: &str) -> HttpResponse {
    json_response(status, &json!({"error": code, "error_description": description}))
}

// ---------- metadata ----------

fn authorization_server(cx: &Ctx, req: &Req) -> HttpResponse {
    let base = cx.oauth.origin.base(req.http);
    let doc = json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/oauth/authorize"),
        "token_endpoint": format!("{base}/oauth/token"),
        "registration_endpoint": format!("{base}/oauth/register"),
        "device_authorization_endpoint": format!("{base}/oauth/device_authorization"),
        "scopes_supported": SCOPES,
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token", DEVICE_GRANT],
        "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"],
        "authorization_response_iss_parameter_supported": true,
    });
    json_response(200, &doc).with("Access-Control-Allow-Origin", "*").with("Cache-Control", "public, max-age=300")
}

fn protected_resource(cx: &Ctx, req: &Req) -> HttpResponse {
    let base = cx.oauth.origin.base(req.http);
    let doc = json!({
        "resource": format!("{base}/mcp"),
        "authorization_servers": [base],
        "scopes_supported": ["mcp"],
        "bearer_methods_supported": ["header"],
        "resource_name": "Reißbrett",
    });
    json_response(200, &doc).with("Access-Control-Allow-Origin", "*").with("Cache-Control", "public, max-age=300")
}

// ---------- registration ----------

fn client_error(code: &str, description: &str) -> HttpResponse {
    oauth_error(400, code, description)
}

/// The metadata a registration sent, checked: what to register, or the answer to give.
fn registration(body: &[u8]) -> Result<NewClient, HttpResponse> {
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(body) else {
        return Err(client_error("invalid_client_metadata", "send a JSON object"));
    };
    let strings = |key: &str| -> Option<Result<Vec<&str>, ()>> {
        m.get(key).map(|v| v.as_array().ok_or(()).and_then(|a| a.iter().map(|s| s.as_str().ok_or(())).collect()))
    };
    let uris = match strings("redirect_uris") {
        Some(Ok(u)) if (1..=MAX_REDIRECTS).contains(&u.len()) => u,
        _ => return Err(client_error("invalid_redirect_uri", &format!("redirect_uris: one to {MAX_REDIRECTS} URIs"))),
    };
    if let Some(bad) = uris.iter().find(|u| parse_uri(u).is_none()) {
        let shown: String = bad.chars().take(60).collect();
        return Err(client_error(
            "invalid_redirect_uri",
            &format!("{shown}: only https and loopback http URIs, without user information or a fragment"),
        ));
    }
    if m.get("token_endpoint_auth_method").is_some_and(|v| v != "none") {
        return Err(client_error("invalid_client_metadata", "only public clients (token_endpoint_auth_method none) register here"));
    }
    let list_ok = |key: &str, allowed: &[&str], need: &str| match strings(key) {
        None => true,
        Some(Ok(v)) => v.iter().all(|x| allowed.contains(x)) && v.contains(&need),
        Some(Err(())) => false,
    };
    if !list_ok("grant_types", &["authorization_code", "refresh_token"], "authorization_code") || !list_ok("response_types", &["code"], "code") {
        return Err(client_error("invalid_client_metadata", "grant_types: authorization_code and refresh_token; response_types: code"));
    }
    let scope = match m.get("scope") {
        None => SCOPES.join(" "),
        Some(v) => match v.as_str().and_then(parse_scope) {
            Some(s) if !s.is_empty() => s.join(" "),
            _ => return Err(client_error("invalid_client_metadata", &format!("scope: any of {}", SCOPES.join(", ")))),
        },
    };
    let name: String = m.get("client_name").and_then(Value::as_str).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
    let name = if name.is_empty() { "An app".to_string() } else { name };
    Ok(NewClient { name, redirect_uris: uris.into_iter().map(String::from).collect(), scope })
}

fn register(cx: &Ctx, req: &Req) -> HttpResponse {
    let (key, at) = (format!("register:{}", req.http.client), now());
    if cx.throttle.blocked(&key, REGISTRATIONS, at) {
        return oauth_error(429, "temporarily_unavailable", "too many registrations from your address; wait a while");
    }
    if !req.http.header("content-type").unwrap_or_default().to_ascii_lowercase().starts_with("application/json") {
        return client_error("invalid_client_metadata", "send application/json");
    }
    if req.http.body.len() > MAX_REGISTRATION {
        return HttpResponse::text(413, "too large\n");
    }
    let new = match registration(&req.http.body) {
        Ok(n) => n,
        Err(r) => return r,
    };
    let in_use = |id: &str| cx.accounts.client_in_use(id, at);
    match cx.oauth.registry.register(new, at, in_use) {
        Ok(c) => {
            // Only what is kept counts: a refused request costs nothing to answer.
            cx.throttle.fail(&key, at);
            log::info!("event=oauth_register client={} ip={}", c.id, req.http.client);
            json_response(
                201,
                &json!({
                    "client_id": c.id,
                    "client_name": c.name,
                    "client_id_issued_at": c.created,
                    "redirect_uris": c.redirect_uris,
                    "token_endpoint_auth_method": "none",
                    "grant_types": ["authorization_code", "refresh_token"],
                    "response_types": ["code"],
                    "scope": c.scope,
                }),
            )
        }
        Err(Refusal::Full) => oauth_error(503, "temporarily_unavailable", "this server can't take more app registrations"),
        Err(Refusal::Failed(why)) => {
            log::error!("can't register a client: {why}");
            oauth_error(500, "server_error", "the server couldn't save the registration")
        }
    }
}

// ---------- authorization ----------

/// An authorization request that passed every check.
struct Request {
    client: Client,
    redirect_uri: String,
    scope: Vec<&'static str>,
    state: String,
    challenge: String,
}

/// Why a request can't go on.
enum Refused {
    /// The person is told here: the client or its redirect URI can't be trusted to hear it.
    Page(String),
    /// The client is told by redirect.
    Redirect { to: String, state: String, error: &'static str, description: String },
}

fn s256_challenge(c: &str) -> bool {
    c.len() == 43 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Check the authorization parameters in `q`.
fn check_request(cx: &Ctx, base: &str, q: &Pairs) -> Result<Request, Refused> {
    let Some(client) = cx.oauth.registry.get(q.get("client_id")) else {
        return Err(Refused::Page("The app that sent you here isn't known to this server.".into()));
    };
    let redirect_uri = q.get("redirect_uri").to_string();
    if !client.allows_redirect(&redirect_uri) {
        return Err(Refused::Page("The address this app wants to return you to isn't one it registered.".into()));
    }
    let state: String = q.get("state").chars().filter(|c| !c.is_control()).take(512).collect();
    let fail = |error: &'static str, description: &str| Refused::Redirect {
        to: redirect_uri.clone(),
        state: state.clone(),
        error,
        description: description.to_string(),
    };
    if q.get("response_type") != "code" {
        return Err(fail("unsupported_response_type", "only response_type=code"));
    }
    if q.get("code_challenge_method") != "S256" || !s256_challenge(q.get("code_challenge")) {
        return Err(fail("invalid_request", "PKCE with code_challenge_method=S256 is required"));
    }
    let allowed = parse_scope(&client.scope).unwrap_or_default();
    let scope = match q.get("scope").trim() {
        "" => allowed.clone(),
        asked => parse_scope(asked)
            .filter(|s| !s.is_empty() && s.iter().all(|x| allowed.contains(x)))
            .ok_or_else(|| fail("invalid_scope", "unknown scope, or one this app may not ask for"))?,
    };
    let resource = q.get("resource");
    if !resource.is_empty() && resource != format!("{base}/mcp") && resource != base {
        return Err(fail("invalid_target", "resource isn't this server"));
    }
    Ok(Request { redirect_uri: redirect_uri.clone(), scope, state: state.clone(), challenge: q.get("code_challenge").to_string(), client })
}

/// `to` with `params` added to its query.
fn redirect_with(to: &str, params: &[(&str, &str)]) -> HttpResponse {
    let sep = if to.contains('?') { '&' } else { '?' };
    let query: Vec<String> = params.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", percent_encode(v))).collect();
    HttpResponse::redirect(&format!("{to}{sep}{}", query.join("&")))
}

fn refused(cx: &Ctx, req: &Req, r: Refused) -> HttpResponse {
    match r {
        Refused::Page(why) => page(400, "Can't sign in to that app", &format!("{}<p class=\"muted\">Nothing was shared.</p>", error(&why))),
        Refused::Redirect { to, state, error, description } => {
            let iss = cx.oauth.origin.base(req.http);
            redirect_with(&to, &[("error", error), ("error_description", &description), ("state", &state), ("iss", &iss)])
        }
    }
}

/// The page to send a person without a session to: sign in, then back here.
fn sign_in_first(req: &Req) -> HttpResponse {
    let target = if req.http.query.is_empty() { req.http.path.clone() } else { format!("{}?{}", req.http.path, req.http.query) };
    HttpResponse::redirect(&format!("/login?next={}", percent_encode(&safe_next(&target))))
}

fn scope_line(s: &str) -> String {
    match s {
        "files" => "See, open and edit the files in your account".into(),
        _ => format!("Use {PRODUCT_NAME}'s design tools for you, with the files in your account"),
    }
}

fn authorize(cx: &Ctx, req: &Req) -> HttpResponse {
    let Some(who) = &req.who else { return sign_in_first(req) };
    let q = Pairs::parse(&req.http.query);
    let base = cx.oauth.origin.base(req.http);
    match check_request(cx, &base, &q) {
        Ok(r) => consent(who, &r, &q),
        Err(e) => refused(cx, req, e),
    }
}

fn consent(who: &Who, r: &Request, q: &Pairs) -> HttpResponse {
    let target = parse_uri(&r.redirect_uri);
    let host = target.as_ref().map(|u| u.host.clone()).unwrap_or_default();
    let scopes: String = r.scope.iter().map(|s| format!("<li><span>{}</span></li>", escape(&scope_line(s)))).collect();
    let fields: String = ["client_id", "redirect_uri", "response_type", "scope", "state", "code_challenge", "code_challenge_method", "resource"]
        .iter()
        .map(|k| hidden(k, q.get(k)))
        .collect();
    let body = format!(
        "<p><strong>{name}</strong> asks to use {PRODUCT_NAME} as {account}.</p><ul class=\"scopes\">{scopes}</ul>\
         <p class=\"muted\">If you allow it, your browser goes back to <strong>{host}</strong>. You can end this any time under \
         <a href=\"/account/connections\">connected apps</a>.</p>\
         <form method=\"post\" action=\"/oauth/authorize\">{csrf}{fields}\
         <div class=\"actions\"><button type=\"submit\" name=\"decision\" value=\"allow\">Allow</button> \
         <button class=\"plain\" type=\"submit\" name=\"decision\" value=\"deny\">Deny</button></div></form>",
        name = escape(&r.client.name),
        account = escape(&who.account.email),
        host = escape(&host),
        csrf = hidden("csrf", &csrf_of(&who.token)),
    );
    let action = target.map_or("'self'".to_string(), |u| format!("'self' {}", u.csp_source()));
    page_to(200, "Allow access?", &body, &action)
}

/// The consent page's answer.
fn decide(cx: &Ctx, req: &Req) -> HttpResponse {
    let f = match form(req.http) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let Some(who) = &req.who else { return page(403, "Sign in first", &error("Your session ended. Start again from the app.")) };
    if !same_secret(&csrf_of(&who.token), f.get("csrf")) {
        return page(403, "Not allowed", &error("The form expired. Start again from the app."));
    }
    let base = cx.oauth.origin.base(req.http);
    let r = match check_request(cx, &base, &f) {
        Ok(r) => r,
        Err(e) => return refused(cx, req, e),
    };
    if f.get("decision") != "allow" {
        log::info!("event=oauth_denied account={} client={}", who.account.id, r.client.id);
        return refused(
            cx,
            req,
            Refused::Redirect { to: r.redirect_uri, state: r.state, error: "access_denied", description: "the person said no".into() },
        );
    }
    let rec = CodeRec {
        client: r.client.id.clone(),
        redirect_uri: r.redirect_uri.clone(),
        challenge: r.challenge.clone(),
        account: who.account.id.clone(),
        scope: r.scope.join(" "),
        expires: now() + CODE_LIFE,
    };
    match cx.oauth.codes.make(rec, now()) {
        Ok(code) => {
            log::info!("event=oauth_allowed account={} client={}", who.account.id, r.client.id);
            redirect_with(&r.redirect_uri, &[("code", &code), ("state", &r.state), ("iss", &base)])
        }
        Err(why) => page(503, "Try again", &error(&why)),
    }
}

// ---------- tokens ----------

fn token(cx: &Ctx, req: &Req) -> HttpResponse {
    let (key, at) = (format!("token:{}", req.http.client), now());
    if cx.throttle.blocked(&key, TOKEN_FAILURES, at) {
        return oauth_error(429, "slow_down", "too many failed requests; wait a few minutes");
    }
    let f = match form(req.http) {
        Ok(f) => f,
        Err(_) => return oauth_error(400, "invalid_request", "send application/x-www-form-urlencoded"),
    };
    // Public clients only: a secret or a client login is not how this server knows anyone.
    if req.http.header("authorization").is_some() || !f.get("client_secret").is_empty() {
        return oauth_error(401, "invalid_client", "this server has public clients only: send client_id, no secret");
    }
    // Asking again while the person decides is not a failure: it is not counted.
    if f.get("grant_type") == DEVICE_GRANT {
        return device_grant(cx, &f, &key, at);
    }
    let answer = match f.get("grant_type") {
        "authorization_code" => code_grant(cx, &f),
        "refresh_token" => refresh_grant(cx, &f),
        _ => Err(oauth_error(400, "unsupported_grant_type", "authorization_code or refresh_token")),
    };
    answer.unwrap_or_else(|e| {
        cx.throttle.fail(&key, at);
        e
    })
}

fn pair_response(p: &crate::accounts::Pair, scope: &str) -> HttpResponse {
    json_response(
        200,
        &json!({"access_token": p.access, "token_type": "Bearer", "expires_in": p.expires_in, "refresh_token": p.refresh, "scope": scope}),
    )
}

/// The PKCE verifier `verifier` answers `challenge`.
fn verifies(verifier: &str, challenge: &str) -> bool {
    let well_formed =
        (43..=128).contains(&verifier.len()) && verifier.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    well_formed && same_secret(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())), challenge)
}

fn code_grant(cx: &Ctx, f: &Pairs) -> Result<HttpResponse, HttpResponse> {
    let bad_grant = |why: &str| oauth_error(400, "invalid_grant", why);
    let at = now();
    let code = f.get("code");
    let rec = match cx.oauth.codes.take(code, at) {
        Taken::Fresh(rec) => rec,
        Taken::Replayed(family) => {
            // Someone presented a code twice: what it made can't be trusted.
            cx.accounts.revoke_family(&family);
            log::warn!("event=oauth_code_replayed");
            return Err(bad_grant("the code was already used"));
        }
        Taken::Unknown => return Err(bad_grant("the code is wrong or ran out")),
    };
    let right_client = rec.client == f.get("client_id");
    let right_redirect = rec.redirect_uri == f.get("redirect_uri");
    if !right_client || !right_redirect || !verifies(f.get("code_verifier"), &rec.challenge) {
        return Err(bad_grant("client_id, redirect_uri or code_verifier don't match the request that made the code"));
    }
    let Some(account) = cx.accounts.by_id(&rec.account) else { return Err(bad_grant("the account is gone")) };
    let pair = cx.accounts.issue_scoped(&account, &rec.client, &rec.scope, at).map_err(|e| {
        log::error!("can't issue tokens: {e}");
        oauth_error(500, "server_error", "the server couldn't make a token")
    })?;
    cx.oauth.codes.issued(code, &pair.family);
    log::info!("event=oauth_token account={} client={}", account.id, rec.client);
    Ok(pair_response(&pair, &rec.scope))
}

fn refresh_grant(cx: &Ctx, f: &Pairs) -> Result<HttpResponse, HttpResponse> {
    let at = now();
    let (refresh, client) = (f.get("refresh_token"), f.get("client_id"));
    let Some(granted) = cx.accounts.refresh_scope(refresh, at) else {
        return Err(oauth_error(400, "invalid_grant", "the refresh token is wrong, ran out or was used already"));
    };
    let asked = f.get("scope").trim();
    if !asked.is_empty() && !parse_scope(asked).is_some_and(|a| granted.len() == a.len() && a.iter().all(|s| granted.contains(s))) {
        return Err(oauth_error(400, "invalid_scope", "a refresh keeps the scopes that were granted"));
    }
    match cx.accounts.refresh_for(refresh, Some(client), at) {
        Ok(Some(pair)) => Ok(pair_response(&pair, &granted.join(" "))),
        Ok(None) => Err(oauth_error(400, "invalid_grant", "the refresh token isn't this client's, or is no longer good")),
        Err(e) => {
            log::error!("can't refresh: {e}");
            Err(oauth_error(500, "server_error", "the server couldn't make a token"))
        }
    }
}

// ---------- device codes ----------

/// Step one for a program with no browser: it asks for a device code and a user code.
fn device_authorization(cx: &Ctx, req: &Req) -> HttpResponse {
    let (key, at) = (format!("device-start:{}", req.http.client), now());
    if cx.throttle.blocked(&key, DEVICE_STARTS, at) {
        return oauth_error(429, "slow_down", "too many sign-ins started; wait a few minutes");
    }
    let f = match form(req.http) {
        Ok(f) => f,
        Err(_) => return oauth_error(400, "invalid_request", "send application/x-www-form-urlencoded"),
    };
    cx.throttle.fail(&key, at);
    let Some(client) = cx.oauth.registry.get(f.get("client_id")).filter(Client::takes_device_codes) else {
        return oauth_error(400, "unauthorized_client", "this app can't sign in with a device code");
    };
    let allowed = parse_scope(&client.scope).unwrap_or_default();
    let scope = match f.get("scope").trim() {
        "" => allowed,
        asked => match parse_scope(asked).filter(|s| !s.is_empty() && s.iter().all(|x| allowed.contains(x))) {
            Some(s) => s,
            None => return oauth_error(400, "invalid_scope", "unknown scope, or one this app may not ask for"),
        },
    };
    let (device, user) = match cx.oauth.devices.start(&client.id, &scope.join(" "), at) {
        Ok(c) => c,
        Err(why) => return oauth_error(503, "temporarily_unavailable", &why),
    };
    let base = cx.oauth.origin.base(req.http);
    json_response(
        200,
        &json!({
            "device_code": device,
            "user_code": user,
            "verification_uri": format!("{base}/oauth/device"),
            "verification_uri_complete": format!("{base}/oauth/device?user_code={}", percent_encode(&user)),
            "expires_in": device::LIFE,
            "interval": device::INTERVAL,
        }),
    )
}

/// The page where the person types, or is shown, the user code, and allows or denies it.
fn device_page(cx: &Ctx, req: &Req) -> HttpResponse {
    let Some(who) = &req.who else { return sign_in_first(req) };
    let q = Pairs::parse(&req.http.query);
    let typed = q.get("user_code").trim();
    if typed.is_empty() {
        return device_form("");
    }
    let (key, at) = (format!("user-code:{}", req.http.client), now());
    if cx.throttle.blocked(&key, USER_CODE_FAILURES, at) {
        return page(429, "Wait a moment", &error("Too many wrong codes. Wait a few minutes and try again."));
    }
    match cx.oauth.devices.show(typed, at) {
        Some(shown) => device_consent(cx, who, typed, &shown),
        None => {
            cx.throttle.fail(&key, at);
            device_form("That code isn't right, or it ran out. Start again in the app that showed it.")
        }
    }
}

fn device_form(said: &str) -> HttpResponse {
    let body = format!(
        "{}<p>Type the code your app shows.</p><form method=\"get\" action=\"/oauth/device\">\
         <input name=\"user_code\" autocomplete=\"off\" autocapitalize=\"characters\" spellcheck=\"false\" placeholder=\"ABCD-EFGH\" autofocus> \
         <div class=\"actions\"><button type=\"submit\">Continue</button></div></form>",
        notice(said)
    );
    page(200, "Connect an app", &body)
}

fn device_consent(cx: &Ctx, who: &Who, code: &str, shown: &device::Shown) -> HttpResponse {
    let scopes: String =
        parse_scope(&shown.scope).unwrap_or_default().iter().map(|s| format!("<li><span>{}</span></li>", escape(&scope_line(s)))).collect();
    let body = format!(
        "<p><strong>{name}</strong> asks to use {PRODUCT_NAME} as {account}.</p><ul class=\"scopes\">{scopes}</ul>\
         <p>Only allow it if the code <strong>{code}</strong> is the one the app shows now. You can end this any time under \
         <a href=\"/account/connections\">connected apps</a>.</p>\
         <form method=\"post\" action=\"/oauth/device\">{csrf}{field}\
         <div class=\"actions\"><button type=\"submit\" name=\"decision\" value=\"allow\">Allow</button> \
         <button class=\"plain\" type=\"submit\" name=\"decision\" value=\"deny\">Deny</button></div></form>",
        name = escape(&cx.oauth.registry.name_of(&shown.client)),
        account = escape(&who.account.email),
        code = escape(&device::display(code)),
        csrf = hidden("csrf", &csrf_of(&who.token)),
        field = hidden("user_code", code),
    );
    page(200, "Allow access?", &body)
}

fn device_decide(cx: &Ctx, req: &Req) -> HttpResponse {
    let f = match form(req.http) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let Some(who) = &req.who else { return page(403, "Sign in first", &error("Your session ended. Start again from the app.")) };
    if !same_secret(&csrf_of(&who.token), f.get("csrf")) {
        return page(403, "Not allowed", &error("The form expired. Start again from the app."));
    }
    let allow = f.get("decision") == "allow";
    if !cx.oauth.devices.decide(f.get("user_code"), &who.account.id, allow, now()) {
        return device_form("That code isn't right, or it ran out. Start again in the app that showed it.");
    }
    log::info!("event=oauth_device_{} account={}", if allow { "allowed" } else { "denied" }, who.account.id);
    let said = if allow { "Done. You can go back to the app." } else { "Nothing was shared." };
    page(200, if allow { "Connected" } else { "Not connected" }, &format!("<p>{said}</p>"))
}

/// Step three: the program asks whether the person answered.
fn device_grant(cx: &Ctx, f: &Pairs, key: &str, at: u64) -> HttpResponse {
    use device::Polled;
    match cx.oauth.devices.poll(f.get("device_code"), f.get("client_id"), at) {
        Polled::Pending => oauth_error(400, "authorization_pending", "the person hasn't answered yet"),
        Polled::SlowDown => oauth_error(400, "slow_down", "ask less often"),
        Polled::Denied => oauth_error(400, "access_denied", "the person said no"),
        Polled::Expired => {
            cx.throttle.fail(key, at);
            oauth_error(400, "expired_token", "the code is wrong or ran out: start again")
        }
        Polled::Allowed { account, client, scope } => {
            let Some(account) = cx.accounts.by_id(&account) else { return oauth_error(400, "invalid_grant", "the account is gone") };
            match cx.accounts.issue_scoped(&account, &client, &scope, at) {
                Ok(pair) => {
                    log::info!("event=oauth_token account={} client={client} flow=device", account.id);
                    pair_response(&pair, &scope)
                }
                Err(e) => {
                    log::error!("can't issue tokens: {e}");
                    oauth_error(500, "server_error", "the server couldn't make a token")
                }
            }
        }
    }
}

// ---------- connected apps ----------

fn connections(cx: &Ctx, req: &Req, said: &str) -> HttpResponse {
    let Some(who) = &req.who else { return sign_in_first(req) };
    let grants = cx.accounts.grants(&who.account.id, now());
    let rows: String = grants
        .iter()
        .map(|g| {
            format!(
                "<li><div><strong>{}</strong><br><span class=\"muted\">{}</span></div>\
                 <form method=\"post\" action=\"/account/connections/revoke\">{}{}<button class=\"plain\" type=\"submit\">Revoke</button></form></li>",
                escape(&cx.oauth.registry.name_of(&g.client)),
                escape(&g.scope.iter().map(|s| scope_line(s)).collect::<Vec<_>>().join("; ")),
                hidden("csrf", &csrf_of(&who.token)),
                hidden("client", &g.client),
            )
        })
        .collect();
    let list = if rows.is_empty() { "<p>No app is connected to your account.</p>".to_string() } else { format!("<ul class=\"apps\">{rows}</ul>") };
    page(200, "Connected apps", &format!("{}{list}<p><a href=\"/\">Back</a></p>", notice(said)))
}

fn revoke(cx: &Ctx, req: &Req) -> HttpResponse {
    let f = match form(req.http) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let Some(who) = &req.who else { return HttpResponse::redirect("/login") };
    if !same_secret(&csrf_of(&who.token), f.get("csrf")) {
        return page(403, "Not revoked", &error("The form expired. Go back, reload the page and try again."));
    }
    let client = f.get("client");
    let gone = cx.accounts.revoke_client(&who.account.id, client);
    cx.mcp.close_client(&who.account.id, client);
    log::info!("event=oauth_revoked account={} client={client} credentials={gone}", who.account.id);
    let name = cx.oauth.registry.name_of(client);
    connections(cx, req, &format!("{name} can no longer reach your account."))
}
