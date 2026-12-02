//! The browser's requests to its own server's JSON API (`/api/v1`, `docs/server-accounts.md`), for
//! a page served by a `reissbrett-server` with accounts: who is signed in, the account's files, and
//! the tickets that sign a WebSocket hello in. The page's session cookie goes with each request
//! (this site only), and every request that changes something carries the `X-CSRF` value the
//! server gave for the session. A `401` means the sign-in is over: the page goes to `/login` and
//! comes back to where it was.

use reissbrett_engine::live::{FilesReply, FilesReq};
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, RequestCache, RequestCredentials, RequestInit, RequestMode, Response};

use crate::account_api::{self as account, SIGNED_OUT};

/// Where the API lives on the page's own server.
const API: &str = "/api/v1";

/// What the server answered.
struct Answer {
    status: u16,
    body: String,
}

fn js(e: JsValue) -> String {
    e.dyn_ref::<js_sys::Error>().map_or_else(|| format!("{e:?}"), |e| String::from(e.message()))
}

/// One request to the API (`path` after `/api/v1`), with the JSON `body` and CSRF value if it has
/// them.
async fn call(method: &str, path: &str, body: Option<String>, csrf: Option<&str>) -> Result<Answer, String> {
    let window = web_sys::window().ok_or("no window")?;
    let init = RequestInit::new();
    init.set_method(method);
    // This site only, its cookie with it; nothing about the account is kept by the browser.
    init.set_mode(RequestMode::SameOrigin);
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_cache(RequestCache::NoStore);
    let headers = Headers::new().map_err(js)?;
    headers.set("Accept", "application/json").map_err(js)?;
    if let Some(b) = &body {
        headers.set("Content-Type", "application/json").map_err(js)?;
        init.set_body(&JsValue::from_str(b));
    }
    if let Some(c) = csrf {
        headers.set("X-CSRF", c).map_err(js)?;
    }
    init.set_headers(&headers);
    let sent = JsFuture::from(window.fetch_with_str_and_init(&format!("{API}{path}"), &init)).await;
    let response: Response = sent.map_err(|_| "couldn't reach the server".to_string())?.dyn_into().map_err(js)?;
    let status = response.status();
    let text = JsFuture::from(response.text().map_err(js)?).await.map_err(js)?;
    Ok(Answer { status, body: text.as_string().unwrap_or_default() })
}

/// The page goes to the sign-in, which brings it back here.
fn sign_in_again() {
    let Some(w) = web_sys::window() else { return };
    let l = w.location();
    let here = format!("{}{}{}", l.pathname().unwrap_or_default(), l.search().unwrap_or_default(), l.hash().unwrap_or_default());
    let _ = l.set_href(&account::login_url(&here));
}

/// `a` when the request went through; else the page is sent to sign in again (a `401`), and why.
fn through(a: Answer) -> Result<String, String> {
    if a.status == 401 {
        sign_in_again();
        return Err(SIGNED_OUT.to_string());
    }
    if (200..300).contains(&a.status) { Ok(a.body) } else { Err(account::failure(a.status, &a.body)) }
}

/// Who the page is signed in to: the account's name and email, when the server that serves the
/// page has accounts and the page's session is one (`None`: any other server, or not signed in).
pub async fn signed_in() -> Option<(String, String)> {
    let answer = call("GET", "/me", None, None).await.ok().filter(|a| a.status == 200)?;
    let v: serde_json::Value = serde_json::from_str(&answer.body).ok()?;
    // A server of another kind may answer anything at this address (a page, say): only an account is one.
    v.get("id")?.as_str()?;
    let text = |key: &str| v.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    Some((text("name"), text("email")))
}

/// The value the server wants in `X-CSRF` for requests that change something.
async fn csrf() -> Result<String, String> {
    account::csrf(&through(call("GET", "/me", None, None).await?)?)
}

/// A ticket to say a WebSocket hello with (good once, for a minute).
pub async fn ticket() -> Result<String, String> {
    account::ticket(&through(call("GET", "/ws-ticket", None, None).await?)?)
}

/// What the engine asked about the account's files.
pub async fn files(req: FilesReq) -> Result<FilesReply, String> {
    match req {
        FilesReq::Import { .. } => Err("putting a file from a computer in your account needs the desktop app".into()),
        FilesReq::List => Ok(FilesReply::Files(account::files(&through(call("GET", "/files", None, None).await?)?)?)),
        FilesReq::Create { name } => {
            let body = serde_json::json!({"name": name}).to_string();
            let token = csrf().await?;
            Ok(FilesReply::File(account::one(&through(call("POST", "/files", Some(body), Some(&token)).await?)?)?))
        }
        FilesReq::Rename { id, name } => {
            let body = serde_json::json!({"name": name}).to_string();
            let token = csrf().await?;
            Ok(FilesReply::File(account::one(&through(call("PATCH", &format!("/files/{id}"), Some(body), Some(&token)).await?)?)?))
        }
        FilesReq::Remove { id } => {
            let token = csrf().await?;
            through(call("DELETE", &format!("/files/{id}"), None, Some(&token)).await?)?;
            Ok(FilesReply::Done)
        }
    }
}
