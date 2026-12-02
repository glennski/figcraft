//! What every page shares: escaping, forms, cookies, redirects and the one page layout.
//!
//! Pages are server-rendered HTML with no JavaScript and one inline style sheet, which the
//! `Content-Security-Policy` pins by its hash, so a page can load nothing else (but its own icon) and run nothing.

use reissbrett_collab::same_secret;
use reissbrett_collab_net::hub::{HttpRequest, HttpResponse};

use super::{Ctx, theme};
use crate::accounts::random_id;

/// Largest form body taken, and most fields in one.
const MAX_FORM: usize = 16 << 10;
const MAX_FIELDS: usize = 32;

/// Text for an HTML element or a quoted attribute.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// `%XX` turned into bytes (a stray `%` stays); `plus` also turns `+` into a space (forms and queries).
pub fn percent_decode(s: &str, plus: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        let hex = |k: usize| b.get(k).and_then(|d| (*d as char).to_digit(16));
        if c == b'%'
            && let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(if c == b'+' && plus { b' ' } else { c });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Text for a query value: everything but unreserved characters as `%XX`.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The `name=value` pairs of a query string or a form body.
#[derive(Debug, Default)]
pub struct Pairs(Vec<(String, String)>);

impl Pairs {
    pub fn parse(text: &str) -> Pairs {
        let pairs = text
            .split('&')
            .filter(|p| !p.is_empty())
            .take(MAX_FIELDS)
            .map(|p| {
                let (k, v) = p.split_once('=').unwrap_or((p, ""));
                (percent_decode(k, true), percent_decode(v, true))
            })
            .collect();
        Pairs(pairs)
    }

    /// The first value called `name` (empty when there is none).
    pub fn get(&self, name: &str) -> &str {
        self.0.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v.as_str())
    }
}

/// The form a `POST` carries, or the answer to give when it carries none that is fit to read.
pub fn form(req: &HttpRequest) -> Result<Pairs, HttpResponse> {
    let kind = req.header("content-type").unwrap_or_default().to_ascii_lowercase();
    if !kind.starts_with("application/x-www-form-urlencoded") {
        return Err(HttpResponse::text(415, "send a form (application/x-www-form-urlencoded)\n"));
    }
    if req.body.len() > MAX_FORM {
        return Err(HttpResponse::text(413, "too large\n"));
    }
    Ok(Pairs::parse(&String::from_utf8_lossy(&req.body)))
}

/// A cookie's value.
pub fn cookie(req: &HttpRequest, name: &str) -> Option<String> {
    req.headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, v)| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.trim().to_string())
}

/// A `Set-Cookie` value. `max_age` 0 removes it.
pub fn set_cookie(cx: &Ctx, name: &str, value: &str, max_age: u64, strict: bool) -> String {
    let same_site = if strict { "Strict" } else { "Lax" };
    format!("{name}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite={same_site}{}", if cx.secure { "; Secure" } else { "" })
}

/// A place on this site to go to after signing in: a path (not `//host`, not a backslash trick, no
/// control characters), else `/`.
pub fn safe_next(raw: &str) -> String {
    let ok =
        raw.starts_with('/') && !raw.starts_with("//") && raw.len() <= 2000 && !raw.chars().any(|c| c == '\\' || c.is_control() || c.is_whitespace());
    if ok { raw.to_string() } else { "/".to_string() }
}

/// The CSRF value of a form that is shown before there is a session: the cookie's (made on the
/// way if the browser has none) and the cookie to set. A form must send it back as a field.
pub fn form_csrf(cx: &Ctx, req: &HttpRequest) -> (String, Option<String>) {
    match cookie(req, cx.csrf_cookie())
        .filter(|v| (16..=64).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    {
        Some(v) => (v, None),
        None => {
            let v = random_id().unwrap_or_default();
            let c = set_cookie(cx, cx.csrf_cookie(), &v, 3600, true);
            (v, Some(c))
        }
    }
}

/// Whether a submitted form's CSRF field is the cookie's.
pub fn form_csrf_ok(cx: &Ctx, req: &HttpRequest, field: &str) -> bool {
    cookie(req, cx.csrf_cookie()).is_some_and(|c| !c.is_empty() && same_secret(&c, field))
}

/// The one layout. `body` is HTML the caller has escaped; `title` is plain text.
pub fn page(status: u16, title: &str, body: &str) -> HttpResponse {
    page_to(status, title, body, "'self'")
}

/// [`page`] whose forms may also send their answer on to `form_action` (a CSP source list): a
/// browser checks where a form's redirect leads against it, so a consent page that ends in a
/// redirect to the client names the client's origin.
pub fn page_to(status: u16, title: &str, body: &str, form_action: &str) -> HttpResponse {
    let title = escape(title);
    let (style, name, wordmark) = (theme::style(), theme::PRODUCT_NAME, theme::wordmark_svg());
    let html = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"light dark\"><link rel=\"icon\" href=\"/favicon.svg\" type=\"image/svg+xml\">\
         <title>{title} - {name}</title><style>{css}</style></head>\
         <body><main>{wordmark}<h1>{title}</h1>{body}</main></body></html>\n",
        css = style.css,
    );
    HttpResponse::new(status, "text/html; charset=utf-8", html).with("Cache-Control", "no-store").with(
        "Content-Security-Policy",
        &format!(
            "default-src 'none'; style-src 'sha256-{}'; img-src 'self'; form-action {form_action}; base-uri 'none'; frame-ancestors 'none'",
            style.hash
        ),
    )
}

/// A labelled input.
pub fn input(label: &str, name: &str, kind: &str, autocomplete: &str, value: &str) -> String {
    let (label, name, kind, autocomplete, value) = (escape(label), escape(name), escape(kind), escape(autocomplete), escape(value));
    let extra = if kind == "email" { " autocapitalize=\"none\" spellcheck=\"false\"" } else { "" };
    format!(
        "<div class=\"f\"><label for=\"{name}\">{label}</label>\
         <input id=\"{name}\" name=\"{name}\" type=\"{kind}\" autocomplete=\"{autocomplete}\" value=\"{value}\" required{extra}></div>"
    )
}

/// A hidden field.
pub fn hidden(name: &str, value: &str) -> String {
    format!("<input type=\"hidden\" name=\"{}\" value=\"{}\">", escape(name), escape(value))
}

/// A message with a mark in front, so it does not rest on colour: a circle holding "!" or "i".
fn message(kind: &str, mark: &str, role: &str, text: &str) -> String {
    format!("<p class=\"msg {kind}\" role=\"{role}\"><span class=\"mark\" aria-hidden=\"true\">{mark}</span><span>{}</span></p>", escape(text))
}

/// An error message a screen reader announces.
pub fn error(text: &str) -> String {
    if text.is_empty() { String::new() } else { message("err", "!", "alert", text) }
}

/// A note about what just happened, which a screen reader announces politely.
pub fn notice(text: &str) -> String {
    if text.is_empty() { String::new() } else { message("info", "i", "status", text) }
}

/// The `Set-Cookie` header of a response, when there is one.
pub fn with_cookie(r: HttpResponse, cookie: Option<String>) -> HttpResponse {
    match cookie {
        Some(c) => r.with("Set-Cookie", &c),
        None => r,
    }
}
