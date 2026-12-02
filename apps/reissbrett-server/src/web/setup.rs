//! `/setup`: the first account, made with the setup token the server logged at start. It exists
//! only while there is no account.

use reissbrett_collab_net::hub::HttpResponse;

use super::theme::PRODUCT_NAME;
use super::util::{error, form, form_csrf, form_csrf_ok, hidden, input, page, with_cookie};
use super::{Ctx, Req, login};
use crate::store::now;

/// Wrong setup tokens an address may send in a window.
const GUESSES: u32 = 10;

pub fn handle(cx: &Ctx, req: &Req) -> Option<HttpResponse> {
    if req.http.path != "/setup" {
        return None;
    }
    if !cx.accounts.is_empty() {
        return Some(HttpResponse::redirect("/login"));
    }
    Some(match req.http.method.as_str() {
        "GET" => show(cx, req, 200, "", ("", "")),
        "POST" => submit(cx, req),
        _ => HttpResponse::text(405, "use GET or POST\n"),
    })
}

fn show(cx: &Ctx, req: &Req, status: u16, problem: &str, (name, email): (&str, &str)) -> HttpResponse {
    let (csrf, cookie) = form_csrf(cx, req.http);
    let body = format!(
        "<p>Create the first account. It becomes the administrator. The setup token is in the server's log \
         from when it started (and in <code>setup.token</code> in its data directory).</p>{}\
         <form method=\"post\" action=\"/setup\">{}{}{}{}{}{}\
         <button class=\"block\" type=\"submit\">Create the account</button></form>",
        error(problem),
        hidden("csrf", &csrf),
        input("Setup token", "token", "text", "off", ""),
        input("Name", "name", "text", "name", name),
        input("Email", "email", "email", "username", email),
        input("Password (at least 10 characters)", "password", "password", "new-password", ""),
        input("Password again", "password2", "password", "new-password", ""),
    );
    with_cookie(page(status, &format!("Set up {PRODUCT_NAME}"), &body), cookie)
}

fn submit(cx: &Ctx, req: &Req) -> HttpResponse {
    let f = match form(req.http) {
        Ok(f) => f,
        Err(r) => return r,
    };
    let (name, email) = (f.get("name"), f.get("email"));
    if !form_csrf_ok(cx, req.http, f.get("csrf")) {
        return show(cx, req, 403, "The form expired. Try again.", (name, email));
    }
    let (key, at) = (format!("ip:{}", req.http.client), now());
    if cx.throttle.blocked(&key, GUESSES, at) {
        return show(cx, req, 429, "Too many wrong tokens from your address. Wait a few minutes.", (name, email));
    }
    if !cx.accounts.check_setup(f.get("token")) {
        cx.throttle.fail(&key, at);
        return show(cx, req, 403, "That setup token isn't right.", (name, email));
    }
    if f.get("password") != f.get("password2") {
        return show(cx, req, 400, "The two passwords differ.", (name, email));
    }
    match cx.accounts.add_first(name, email, f.get("password"), at) {
        Ok(account) => {
            log::info!("event=setup account={}", account.id);
            login::signed_in(cx, &account, "/")
        }
        Err(e) => show(cx, req, 400, &e, (name, email)),
    }
}
