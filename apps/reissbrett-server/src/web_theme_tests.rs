//! What the server's pages look like: readable colours in both schemes, a style sheet the policy
//! pins on every page, labelled fields, no script, the wordmark, and the public icon.

use base64::Engine as _;
use sha2::{Digest, Sha256};

use crate::oauth_tests::{Browser, REDIRECT, VERIFIER, authorize_target, challenge, connect, hidden_fields, request, serve};
use crate::test_util::{TempDir, config};
use crate::web::theme::{Colours, DARK, LIGHT, PRODUCT_NAME, style};

/// The relative luminance of `#rrggbb` (WCAG 2.x).
fn luminance(hex: &str) -> f64 {
    let channel = |i: usize| {
        let v = f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap()) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(1) + 0.7152 * channel(3) + 0.0722 * channel(5)
}

fn contrast(a: &str, b: &str) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// What a pair is for, its foreground and its background.
type Pair = (&'static str, &'static str, &'static str);

/// The text pairs and the graphic (outline, ring, fill) pairs a scheme puts on screen.
fn pairs(c: &Colours) -> (Vec<Pair>, Vec<Pair>) {
    let text = vec![
        ("text on the card", c.fg, c.card),
        ("text on the page", c.fg, c.page),
        ("text in a field", c.fg, c.field),
        ("plain button under the pointer", c.fg, c.hover),
        ("secondary text on the card", c.muted, c.card),
        ("link on the card", c.link, c.card),
        ("primary button", c.on_accent, c.accent),
        ("primary button under the pointer", c.on_accent, c.accent_hover),
        ("error", c.err_fg, c.err_bg),
        ("note", c.info_fg, c.info_bg),
        ("wordmark", c.logo, c.card),
    ];
    let graphic = vec![
        ("field outline on the card", c.control, c.card),
        ("field outline on its fill", c.control, c.field),
        ("focus ring on the card", c.focus, c.card),
        ("focus ring on the page", c.focus, c.page),
        ("button on the card", c.accent, c.card),
    ];
    (text, graphic)
}

#[test]
fn the_colour_pairs_are_readable_in_light_and_dark() {
    for (scheme, colours) in [("light", &LIGHT), ("dark", &DARK)] {
        let (text, graphic) = pairs(colours);
        for (what, fg, bg) in text {
            assert!(contrast(fg, bg) >= 4.5, "{scheme}: {what} {fg} on {bg} is {:.2}:1", contrast(fg, bg));
        }
        for (what, fg, bg) in graphic {
            assert!(contrast(fg, bg) >= 3.0, "{scheme}: {what} {fg} on {bg} is {:.2}:1", contrast(fg, bg));
        }
    }
}

#[test]
fn the_style_sheet_takes_its_colours_from_the_custom_properties_alone() {
    let css = &style().css;
    // Every colour literal is a property's value, once in each scheme.
    assert_eq!(css.matches('#').count(), LIGHT.properties().len() + DARK.properties().len());
    let used: Vec<&str> = css.split("var(--").skip(1).filter_map(|rest| rest.split(')').next()).collect();
    assert!(!used.is_empty());
    for scheme in [&LIGHT, &DARK] {
        let defined: Vec<&str> = scheme.properties().iter().map(|(name, _)| *name).collect();
        for name in &used {
            assert!(defined.contains(name), "--{name} is used but not defined");
        }
        for name in &defined {
            assert!(used.contains(name), "--{name} is defined but never used");
        }
    }
    // The dark scheme follows the browser's setting.
    assert!(css.contains("@media (prefers-color-scheme:dark)"));
}

/// The text between `<style>` and `</style>`.
fn inline_style(html: &str) -> &str {
    html.split_once("<style>").and_then(|(_, rest)| rest.split_once("</style>")).map(|(css, _)| css).expect("an inline style sheet")
}

/// What every page of the server must be, whichever page it is.
fn check_page(name: &str, r: &crate::oauth_tests::Resp) {
    let html = r.text();
    let csp = r.header("content-security-policy").unwrap_or_default();
    let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(inline_style(&html).as_bytes()));
    assert!(csp.contains(&format!("style-src 'sha256-{hash}'")), "{name}: the policy pins the style sheet served: {csp}");
    assert!(csp.contains("default-src 'none'"), "{name}: {csp}");
    assert!(csp.contains("img-src 'self'") && !html.contains("<img"), "{name}: only the page icon is an image: {csp}");
    let lower = html.to_ascii_lowercase();
    assert!(!lower.contains("<script") && !lower.contains(" onclick=") && !lower.contains("javascript:"), "{name}: no script");
    assert!(!lower.contains(" style=\""), "{name}: the policy would refuse an inline style attribute");
    assert!(lower.contains("<link rel=\"icon\" href=\"/favicon.svg\""), "{name}: the icon");
    let title = html.split_once("<title>").and_then(|(_, t)| t.split_once("</title>")).map(|(t, _)| t).unwrap_or_default();
    assert!(title.ends_with(PRODUCT_NAME), "{name}: the title names the product: {title}");
    // The wordmark names the product to a screen reader.
    assert!(html.contains(&format!("<svg class=\"logo\" role=\"img\" aria-label=\"{PRODUCT_NAME}\"")), "{name}: the wordmark");
    assert!(html.contains("<path d=\"M"), "{name}: the wordmark is drawn");
    // Every field has a label that points at it.
    for tag in html.split("<input ").skip(1).map(|t| t.split('>').next().unwrap()) {
        if tag.contains("type=\"hidden\"") {
            continue;
        }
        let id = tag.split("id=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or_else(|| panic!("{name}: a field without an id: {tag}"));
        assert!(html.contains(&format!("<label for=\"{id}\">")), "{name}: no label for {id}");
    }
}

#[test]
fn every_page_is_pinned_labelled_and_without_script() {
    // The first-run setup, before there is an account.
    let dir = TempDir::new("theme-setup");
    let cfg = crate::config::Config { accounts: true, ..config(dir.path()) };
    let server = crate::start(&cfg).unwrap();
    let r = request(server.addr(), "GET", "/setup", &[], b"");
    assert_eq!(r.status, 200);
    check_page("setup", &r);
    drop(server);

    let dir = TempDir::new("theme-pages");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let mut anon = Browser::new(addr);
    let login = anon.get("/login");
    check_page("login", &login);
    let csrf = hidden_fields(&login.text()).into_iter().find(|(k, _)| k == "csrf").unwrap().1;
    let wrong = anon.post("/login", &[("csrf", &csrf), ("email", "ada@example.com"), ("password", "not the password"), ("next", "")]);
    assert_eq!(wrong.status, 401);
    check_page("login with a problem", &wrong);
    assert!(wrong.text().contains("role=\"alert\"") && wrong.text().contains("class=\"mark\""), "an error says so without its colour");
    let expired = anon.post("/login", &[("csrf", "stale-stale-stale-stale"), ("email", "x"), ("password", "y")]);
    check_page("login expired", &expired);

    // Signed in: the account page, the consent page, the refusal, the connected apps and their notice.
    let (_tokens, client, mut ada) = connect(addr, "");
    check_page("signed in", &ada.get("/login"));
    let consent = ada.get(&authorize_target(&client, REDIRECT, "", "s", &challenge(VERIFIER)));
    assert_eq!(consent.status, 200);
    check_page("consent", &consent);
    assert!(consent.text().contains("class=\"scopes\"") && consent.text().contains("name=\"decision\" value=\"deny\""));
    let unknown = ada.get(&authorize_target("no-such-client", REDIRECT, "", "s", &challenge(VERIFIER)));
    assert_eq!(unknown.status, 400);
    check_page("refused app", &unknown);
    let apps = ada.get("/account/connections");
    assert!(apps.text().contains("class=\"apps\""));
    check_page("connected apps", &apps);
    let fields = hidden_fields(&apps.text());
    let refs: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let done = ada.post("/account/connections/revoke", &refs);
    assert!(done.text().contains("class=\"msg info\"") && done.text().contains("role=\"status\""), "{}", done.text());
    check_page("revoked", &done);
    check_page("not revoked", &ada.post("/account/connections/revoke", &[("csrf", "forged"), ("client", &client)]));
}

#[test]
fn the_icon_is_public_and_cacheable_and_nothing_else_is() {
    let dir = TempDir::new("theme-icon");
    let (server, _cfg) = serve(&dir);
    let addr = server.addr();
    let r = request(addr, "GET", "/favicon.svg", &[], b"");
    assert_eq!(r.status, 200, "without a session");
    assert_eq!(r.header("content-type"), Some("image/svg+xml"));
    assert!(r.header("cache-control").unwrap().contains("public") && r.header("cache-control").unwrap().contains("max-age"));
    assert!(r.text().contains("<svg") && !r.text().contains("<script"));
    assert_eq!(request(addr, "POST", "/favicon.svg", &[], b"").status, 405);
    // The rest of what the server holds stays behind the session.
    assert_eq!(request(addr, "GET", "/favicon.ico", &[], b"").status, 303);
    assert_eq!(request(addr, "GET", "/favicon.svg/x", &[], b"").status, 303);
    // Before there is an account the icon is there too, for the setup page that asks for it.
    let dir = TempDir::new("theme-icon-setup");
    let cfg = crate::config::Config { accounts: true, ..config(dir.path()) };
    let server = crate::start(&cfg).unwrap();
    assert_eq!(request(server.addr(), "GET", "/favicon.svg", &[], b"").status, 200);
}
