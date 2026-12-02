//! `/login` and `/logout`: the web session.

use reissbrett_collab::same_secret;
use reissbrett_collab_net::hub::HttpResponse;

use super::theme::PRODUCT_NAME;
use super::util::{Pairs, error, escape, form, form_csrf, form_csrf_ok, hidden, input, page, safe_next, set_cookie, with_cookie};
use super::{Ctx, Req};
use crate::accounts::{Account, csrf_of, normal_email};
use crate::store::now;

/// Failed sign-ins in a window before an address, or an account, is turned away.
pub(super) const ADDRESS_FAILURES: u32 = 10;
pub(super) const ACCOUNT_FAILURES: u32 = 5;

/// The cookie lives as long as a browser keeps one (400 days): how long the session is good is the
/// server's to say, and it extends a session that is used.
const COOKIE_AGE: u64 = 400 * 86_400;

pub fn handle(cx: &Ctx, req: &Req) -> Option<HttpResponse> {
    let path = req.http.path.as_str();
    if path != "/login" && path != "/logout" {
        return None;
    }
    Some(match (path, req.http.method.as_str()) {
        ("/login", "GET") => show_or_continue(cx, req),
        ("/login", "POST") => sign_in(cx, req),
        ("/logout", "POST") => sign_out(cx, req),
        _ => HttpResponse::text(405, "not allowed\n"),
    })
}

/// A session for `account`, and on to `to`.
pub fn signed_in(cx: &Ctx, account: &Account, to: &str) -> HttpResponse {
    match cx.accounts.create_session(account, now()) {
        Ok(token) => HttpResponse::redirect(to).with("Set-Cookie", &set_cookie(cx, cx.session_cookie(), &token, COOKIE_AGE, false)),
        Err(e) => {
            log::error!("can't make a session: {e}");
            page(500, "Something went wrong", &error("The server couldn't sign you in. Its log says why."))
        }
    }
}

fn show_form(cx: &Ctx, req: &Req, status: u16, problem: &str, email: &str, next: &str) -> HttpResponse {
    let (csrf, cookie) = form_csrf(cx, req.http);
    let body = format!(
        "{}<form method=\"post\" action=\"/login\">{}{}{}{}<button class=\"block\" type=\"submit\">Sign in</button></form>",
        error(problem),
        hidden("csrf", &csrf),
        hidden("next", next),
        input("Email", "email", "email", "username", email),
        input("Password", "password", "password", "current-password", ""),
    );
    with_cookie(page(status, "Sign in", &body), cookie)
}

fn show_or_continue(cx: &Ctx, req: &Req) -> HttpResponse {
    let q = Pairs::parse(&req.http.query);
    let next = safe_next(q.get("next"));
    let Some(who) = &req.who else { return show_form(cx, req, 200, "", "", &next) };
    if !q.get("next").is_empty() {
        return HttpResponse::redirect(&next);
    }
    let body = format!(
        "<p>You are signed in as {} ({}).</p><div class=\"actions\"><a class=\"btn\" href=\"/\">Open {PRODUCT_NAME}</a> \
         <a class=\"btn plain\" href=\"/account/connections\">Connected apps</a> \
         <form method=\"post\" action=\"/logout\">{}<button class=\"plain\" type=\"submit\">Sign out</button></form></div>",
        escape(&who.account.name),
        escape(&who.account.email),
        hidden("csrf", &csrf_of(&who.token)),
    );
    page(200, "Signed in", &body)
}

fn sign_in(cx: &Ctx, req: &Req) -> HttpResponse {
    let f = match form(req.http) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let (email, next) = (f.get("email"), safe_next(f.get("next")));
    if !form_csrf_ok(cx, req.http, f.get("csrf")) {
        return show_form(cx, req, 403, "The form expired. Try again.", email, &next);
    }
    let (ip, acct, at) = (format!("ip:{}", req.http.client), format!("acct:{}", normal_email(email)), now());
    if cx.throttle.blocked(&ip, ADDRESS_FAILURES, at) || cx.throttle.blocked(&acct, ACCOUNT_FAILURES, at) {
        log::info!("event=login_refused ip={} reason=too_many_failures", req.http.client);
        return show_form(cx, req, 429, "Too many failed attempts. Wait a few minutes and try again.", email, &next);
    }
    // A wrong password and an unknown email give the same answer, after the same work.
    let Some(account) = cx.accounts.verify(email, f.get("password")) else {
        cx.throttle.fail(&ip, at);
        cx.throttle.fail(&acct, at);
        log::info!("event=login_failed ip={}", req.http.client);
        return show_form(cx, req, 401, "Wrong email or password.", email, &next);
    };
    cx.throttle.clear(&acct);
    log::info!("event=login account={} ip={}", account.id, req.http.client);
    signed_in(cx, &account, &next)
}

fn sign_out(cx: &Ctx, req: &Req) -> HttpResponse {
    let f = match form(req.http) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let Some(who) = &req.who else { return HttpResponse::redirect("/login") };
    if !same_secret(&csrf_of(&who.token), f.get("csrf")) {
        return page(403, "Not signed out", &error("The form expired. Go back, reload the page and try again."));
    }
    cx.accounts.revoke(&who.token, now());
    HttpResponse::redirect("/login").with("Set-Cookie", &set_cookie(cx, cx.session_cookie(), "", 0, false))
}
