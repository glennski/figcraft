//! What every page shares: escaping, forms, cookies, redirects and the one page layout.
//!
//! Pages are server-rendered HTML with no JavaScript and one inline style sheet, which the
//! `Content-Security-Policy` pins by its hash, so a page can load nothing else and run nothing.

use base64::Engine as _;
use figcraft_collab::same_secret;
use figcraft_collab_net::hub::{HttpRequest, HttpResponse};
use sha2::{Digest, Sha256};

use super::Ctx;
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

const CSS: &str = "\
:root{color-scheme:light dark;--bg:#fff;--fg:#1b1b1f;--muted:#55555e;--line:#6b6b78;--accent:#1d4ed8;--on-accent:#fff;--err:#b42318;--card:#f4f4f7}\
@media (prefers-color-scheme:dark){:root{--bg:#16161a;--fg:#ececf1;--muted:#b4b4c0;--line:#8a8a98;--accent:#8ab4ff;--on-accent:#0b0b0f;--err:#ff8a80;--card:#202026}}\
*{box-sizing:border-box}\
body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.5 system-ui,-apple-system,'Segoe UI',sans-serif}\
main{max-width:26rem;margin:0 auto;padding:2rem 1rem}\
h1{font-size:1.5rem;margin:0 0 1rem}\
p{margin:0 0 1rem}\
.muted{color:var(--muted)}\
.f{margin:0 0 1rem}\
label{display:block;font-weight:600;margin:0 0 .25rem}\
input{display:block;width:100%;min-height:2.75rem;padding:.5rem .75rem;font:inherit;color:var(--fg);background:var(--bg);border:2px solid var(--line);border-radius:.5rem}\
button,.btn{display:inline-block;min-height:2.75rem;padding:.5rem 1.25rem;font:inherit;font-weight:600;color:var(--on-accent);background:var(--accent);border:2px solid var(--accent);border-radius:.5rem;text-decoration:none;cursor:pointer}\
button.plain{color:var(--fg);background:transparent;border-color:var(--line)}\
:focus-visible{outline:3px solid var(--fg);outline-offset:2px}\
.err{color:var(--err);font-weight:600}\
form.inline{display:inline}\
";

/// The one layout. `body` is HTML the caller has escaped; `title` is plain text.
pub fn page(status: u16, title: &str, body: &str) -> HttpResponse {
    page_to(status, title, body, "'self'")
}

/// [`page`] whose forms may also send their answer on to `form_action` (a CSP source list): a
/// browser checks where a form's redirect leads against it, so a consent page that ends in a
/// redirect to the client names the client's origin.
pub fn page_to(status: u16, title: &str, body: &str, form_action: &str) -> HttpResponse {
    let title = escape(title);
    let html = format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"light dark\"><title>{title} - FigCraft</title><style>{CSS}</style></head>\
         <body><main><h1>{title}</h1>{body}</main></body></html>\n"
    );
    let style = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(CSS.as_bytes()));
    HttpResponse::new(status, "text/html; charset=utf-8", html).with("Cache-Control", "no-store").with(
        "Content-Security-Policy",
        &format!("default-src 'none'; style-src 'sha256-{style}'; form-action {form_action}; base-uri 'none'; frame-ancestors 'none'"),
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

/// An error message a screen reader announces.
pub fn error(text: &str) -> String {
    if text.is_empty() { String::new() } else { format!("<p class=\"err\" role=\"alert\">{}</p>", escape(text)) }
}

/// The `Set-Cookie` header of a response, when there is one.
pub fn with_cookie(r: HttpResponse, cookie: Option<String>) -> HttpResponse {
    match cookie {
        Some(c) => r.with("Set-Cookie", &c),
        None => r,
    }
}
