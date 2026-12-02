//! What the server's JSON API (`/api/v1`, `docs/server-accounts.md`) says about the signed-in
//! account's files, read into the engine's types. The browser build asks over `fetch` (`web.rs`);
//! this file is the part that doesn't need a browser: what to ask and how to read the answers.

use reissbrett_engine::live::AccountFile;
use serde_json::Value;

/// What the server says when the sign-in is over (a `401`): the page goes to the sign-in again.
pub const SIGNED_OUT: &str = "Your sign-in ended: sign in again";

/// The address of the sign-in page that comes back to `here` (the page's path, query and
/// fragment) once the person is signed in.
pub fn login_url(here: &str) -> String {
    let mut next = String::new();
    for b in here.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            next.push(char::from(b));
        } else {
            next.push_str(&format!("%{b:02X}"));
        }
    }
    format!("/login?next={next}")
}

/// A name as a person reads it: no control characters, at most 256 characters.
fn clean_name(s: &str) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(256).collect()
}

/// A file as the API gives it (`{id, name, bytes, updated, shared}`).
pub fn file(v: &Value) -> Result<AccountFile, String> {
    let id = v.get("id").and_then(Value::as_str).filter(|id| (1..=64).contains(&id.len())).ok_or("the server listed a file without an id")?;
    Ok(AccountFile {
        id: id.to_string(),
        name: clean_name(v.get("name").and_then(Value::as_str).unwrap_or_default()),
        bytes: v.get("bytes").and_then(Value::as_u64).unwrap_or(0),
        updated: v.get("updated").and_then(Value::as_u64).unwrap_or(0),
    })
}

/// The answer to `GET /files`: an array of files.
pub fn files(body: &str) -> Result<Vec<AccountFile>, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "the server's list of files couldn't be read")?;
    v.as_array().ok_or("the server's list of files isn't a list")?.iter().map(file).collect()
}

/// One file in an answer's body.
pub fn one(body: &str) -> Result<AccountFile, String> {
    file(&serde_json::from_str::<Value>(body).map_err(|_| "the server's answer couldn't be read")?)
}

/// The id a `ws-ticket` answer carries.
pub fn ticket(body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "the server's ticket couldn't be read")?;
    v.get("ticket")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty() && t.len() <= 200)
        .map(str::to_string)
        .ok_or_else(|| "the server made no ticket".into())
}

/// The csrf value a `me` answer carries.
pub fn csrf(body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "the server's answer couldn't be read")?;
    v.get("csrf")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty() && t.len() <= 200)
        .map(str::to_string)
        .ok_or_else(|| "the server gave no CSRF value".into())
}

/// What the page is told when the server answered `status` with `body` and that isn't success: the
/// server's own words when it gave some, else the status.
pub fn failure(status: u16, body: &str) -> String {
    if status == 401 {
        return SIGNED_OUT.to_string();
    }
    let said =
        serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("message").and_then(Value::as_str).map(clean_name)).filter(|m| !m.is_empty());
    said.unwrap_or_else(|| format!("the server answered {status}"))
}
