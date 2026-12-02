//! What the server's pages look like: the product's name, its wordmark and icon, and the one style
//! sheet.
//!
//! The colours are the app's (`crates/ui-egui/src/theme.rs`): Tailwind v3.4's gray neutrals and the
//! cyan signature colour, mapped the same way (white and gray-100 surfaces with gray-900 text in
//! light; gray-800 and gray-900 with gray-50 text in dark; cyan-600 buttons under gray-950 ink in
//! light, cyan-400 in dark). They are written down once, in [`LIGHT`] and [`DARK`], and the CSS custom
//! properties are generated from them, so a test can measure the pairs the style sheet uses.
//!
//! The style sheet is pinned in the `Content-Security-Policy` by its hash ([`Style::hash`]), which is
//! computed from the exact text served.

use std::sync::LazyLock;

use base64::Engine as _;
use reissbrett_collab_net::hub::HttpResponse;
use sha2::{Digest, Sha256};

use super::{Ctx, Req};

/// The product's name, as every page says it. The only place that spells it.
pub const PRODUCT_NAME: &str = "Reißbrett";

/// The wordmark's master: one filled path per letter, drawn for a light background.
const WORDMARK: &str = include_str!("../../../../docs/reissbrett_brand/logo_reissbrett-dark.svg");
/// The app icon, served as the favicon.
const ICON: &str = include_str!("../../../../assets/app-icon/reissbrett.svg");

/// The colours of one scheme, each the value of the custom property of the same name. Contrast
/// pairs are listed in the tests; the comments say what each is for.
pub struct Colours {
    /// Behind the card.
    pub page: &'static str,
    /// The card, and the text on it.
    pub card: &'static str,
    pub fg: &'static str,
    /// Secondary text.
    pub muted: &'static str,
    /// The card's outline and the dividers inside it: decoration, not a control.
    pub edge: &'static str,
    /// A text field's and a plain button's outline: 3:1 against what is behind it.
    pub control: &'static str,
    /// A text field's fill, and a code span's.
    pub field: &'static str,
    /// A plain button under the pointer.
    pub hover: &'static str,
    /// The primary button's fill, under the pointer, and its ink.
    pub accent: &'static str,
    pub accent_hover: &'static str,
    pub on_accent: &'static str,
    /// Links.
    pub link: &'static str,
    /// The ring round the control with the keyboard.
    pub focus: &'static str,
    /// The wordmark.
    pub logo: &'static str,
    /// Error text on its fill, and the note's.
    pub err_fg: &'static str,
    pub err_bg: &'static str,
    pub info_fg: &'static str,
    pub info_bg: &'static str,
}

impl Colours {
    /// `(name, value)` of each custom property.
    pub fn properties(&self) -> [(&'static str, &'static str); 18] {
        [
            ("page", self.page),
            ("card", self.card),
            ("fg", self.fg),
            ("muted", self.muted),
            ("edge", self.edge),
            ("control", self.control),
            ("field", self.field),
            ("hover", self.hover),
            ("accent", self.accent),
            ("accent-hover", self.accent_hover),
            ("on-accent", self.on_accent),
            ("link", self.link),
            ("focus", self.focus),
            ("logo", self.logo),
            ("err-fg", self.err_fg),
            ("err-bg", self.err_bg),
            ("info-fg", self.info_fg),
            ("info-bg", self.info_bg),
        ]
    }

    fn declarations(&self) -> String {
        self.properties().iter().map(|(name, value)| format!("--{name}:{value}")).collect::<Vec<_>>().join(";")
    }
}

/// Tailwind gray: 50 `#f9fafb`, 100 `#f3f4f6`, 200 `#e5e7eb`, 300 `#d1d5db`, 400 `#9ca3af`,
/// 500 `#6b7280`, 600 `#4b5563`, 700 `#374151`, 800 `#1f2937`, 900 `#111827`, 950 `#030712`;
/// cyan 50 `#ecfeff`, 100 `#cffafe`, 300 `#67e8f9`, 400 `#22d3ee`, 600 `#0891b2`, 650 (the app's
/// midpoint) `#0c82a1`, 700 `#0e7490`, 900 `#164e63`, 950 `#083344`; red 50 `#fef2f2`, 200 `#fecaca`,
/// 700 `#b91c1c`, 950 `#450a0a`. Tailwind CSS v3.4.17, MIT, Copyright (c) Tailwind Labs, Inc.
pub const LIGHT: Colours = Colours {
    page: "#f3f4f6",
    card: "#ffffff",
    fg: "#111827",
    muted: "#4b5563",
    edge: "#e5e7eb",
    control: "#6b7280",
    field: "#f9fafb",
    hover: "#f3f4f6",
    accent: "#0891b2",
    accent_hover: "#0c82a1",
    on_accent: "#030712",
    link: "#0e7490",
    focus: "#0e7490",
    logo: "#030712",
    err_fg: "#b91c1c",
    err_bg: "#fef2f2",
    info_fg: "#164e63",
    info_bg: "#ecfeff",
};

pub const DARK: Colours = Colours {
    page: "#111827",
    card: "#1f2937",
    fg: "#f9fafb",
    muted: "#d1d5db",
    edge: "#374151",
    control: "#9ca3af",
    field: "#111827",
    hover: "#374151",
    accent: "#22d3ee",
    accent_hover: "#67e8f9",
    on_accent: "#030712",
    link: "#67e8f9",
    focus: "#22d3ee",
    logo: "#f9fafb",
    err_fg: "#fecaca",
    err_bg: "#450a0a",
    info_fg: "#cffafe",
    info_bg: "#083344",
};

/// Everything after the colours. Colours are only ever `var(--name)`.
const RULES: &str = "\
*{box-sizing:border-box}\
html{-webkit-text-size-adjust:100%}\
body{margin:0;min-height:100vh;display:flex;padding:2rem 1rem;background:var(--page);color:var(--fg);\
font:16px/1.5 system-ui,-apple-system,'Segoe UI',Roboto,'Helvetica Neue',Arial,sans-serif}\
main{margin:auto;width:100%;max-width:26rem;padding:1.5rem;background:var(--card);border:1px solid var(--edge);border-radius:.75rem}\
@media (min-width:30rem){main{padding:2rem}}\
.logo{display:block;height:1.75rem;width:auto;margin:0 0 1.5rem;color:var(--logo)}\
h1{margin:0 0 1rem;font-size:1.5rem;line-height:1.25;font-weight:650;letter-spacing:-.01em}\
p{margin:0 0 1rem}\
main>:last-child{margin-bottom:0}\
a{color:var(--link)}\
code{padding:.1em .35em;border-radius:.25rem;background:var(--field);font:.9em ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}\
.muted{color:var(--muted)}\
.f{margin:0 0 1rem}\
label{display:block;margin:0 0 .25rem;font-weight:600}\
input:not([type=hidden]){display:block;width:100%;min-height:2.75rem;padding:.5rem .75rem;font:inherit;color:var(--fg);background:var(--field);\
border:1px solid var(--control);border-radius:.5rem}\
button,.btn{display:inline-block;min-height:2.75rem;padding:.5rem 1.25rem;font:inherit;font-weight:600;text-align:center;text-decoration:none;cursor:pointer;\
color:var(--on-accent);background:var(--accent);border:1px solid var(--accent);border-radius:.5rem}\
button:hover,.btn:hover{background:var(--accent-hover);border-color:var(--accent-hover)}\
button.plain,.btn.plain{color:var(--fg);background:transparent;border-color:var(--control)}\
button.plain:hover,.btn.plain:hover{background:var(--hover);border-color:var(--control)}\
button.block{width:100%}\
:focus-visible{outline:3px solid var(--focus);outline-offset:2px}\
input:focus-visible{border-color:var(--focus)}\
.actions{display:flex;flex-wrap:wrap;gap:.75rem;margin:0 0 1rem}\
.actions>*{flex:1 1 8rem}\
.actions form{display:flex}\
.actions form>button{flex:1}\
.msg{display:flex;gap:.625rem;align-items:flex-start;margin:0 0 1rem;padding:.75rem .875rem;font-weight:500;border:1px solid currentColor;border-radius:.5rem}\
.msg.err{color:var(--err-fg);background:var(--err-bg)}\
.msg.info{color:var(--info-fg);background:var(--info-bg)}\
.mark{display:grid;place-items:center;flex:none;width:1.25rem;height:1.25rem;margin-top:.125rem;font-size:.8rem;font-weight:700;line-height:1;border:2px solid currentColor;border-radius:50%}\
ul.scopes,ul.apps{margin:0 0 1rem;padding:0;list-style:none;border:1px solid var(--edge);border-radius:.5rem}\
ul.scopes li,ul.apps li{padding:.75rem 1rem}\
ul.scopes li+li,ul.apps li+li{border-top:1px solid var(--edge)}\
ul.scopes li{display:flex;gap:.75rem}\
ul.scopes li::before{content:'';flex:none;width:.5rem;height:.5rem;margin-top:.5rem;background:var(--accent);border-radius:1px}\
ul.apps li{display:flex;flex-wrap:wrap;gap:.5rem 1rem;align-items:center;justify-content:space-between}\
ul.apps li>div{flex:1 1 12rem;min-width:0;overflow-wrap:anywhere}\
";

/// The style sheet and its hash, as the `Content-Security-Policy` names it.
pub struct Style {
    pub css: String,
    /// Base64 of the SHA-256 of `css`.
    pub hash: String,
}

/// The style sheet, built once.
pub fn style() -> &'static Style {
    static STYLE: LazyLock<Style> = LazyLock::new(|| {
        let css = format!(
            ":root{{color-scheme:light dark;{}}}@media (prefers-color-scheme:dark){{:root{{{}}}}}{RULES}",
            LIGHT.declarations(),
            DARK.declarations()
        );
        let hash = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(css.as_bytes()));
        Style { css, hash }
    });
    &STYLE
}

/// The wordmark, inline, named for a screen reader. It is drawn in the text colour of `--logo`
/// (`currentColor`), so one copy is dark ink on a light page and bright ink on a dark one.
pub fn wordmark_svg() -> &'static str {
    static SVG: LazyLock<String> = LazyLock::new(|| {
        let paths: String = WORDMARK
            .split("<path")
            .skip(1)
            .filter_map(|p| p.split_once("/>").map(|(attrs, _)| format!("<path{}/>", attrs.replace(" class=\"cls-1\"", ""))))
            .collect();
        format!(
            "<svg class=\"logo\" role=\"img\" aria-label=\"{PRODUCT_NAME}\" xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1286.33 256\" \
             width=\"141\" height=\"28\" fill=\"currentColor\" focusable=\"false\">{paths}</svg>"
        )
    });
    &SVG
}

/// `GET /favicon.svg`: the app icon, public (a browser asks before anyone has signed in) and cacheable.
pub fn favicon(_cx: &Ctx, req: &Req) -> Option<HttpResponse> {
    if req.http.path != "/favicon.svg" {
        return None;
    }
    if !req.is_get() {
        return Some(HttpResponse::text(405, "use GET\n"));
    }
    Some(
        HttpResponse::new(200, "image/svg+xml", ICON)
            .with("Cache-Control", "public, max-age=86400")
            // The icon's own `<style>` is the one inline thing a document of its own needs.
            .with("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    )
}
