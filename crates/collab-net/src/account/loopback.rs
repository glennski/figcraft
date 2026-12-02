//! The redirect listener of the browser sign-in (RFC 8252, loopback redirect): a server socket on
//! `127.0.0.1` at a port the system picks, which takes **one** callback, the one with the `state`
//! this sign-in made, and then goes away. Anything else that connects (another path, another
//! method, a wrong or missing `state`, a stalled or oversize request) is answered and ignored, so a
//! stray page or program can neither end the sign-in nor feed it a code.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

use super::address::decode;

/// The path the server sends the browser back to.
pub const CALLBACK_PATH: &str = "/callback";

/// Longest request head read (a code and a state are far smaller).
const MAX_HEAD: usize = 8 << 10;

/// How long one connection may take to send its request head: a connection that says nothing
/// holds up the one behind it for this long, no more.
const HEAD_TIME: Duration = Duration::from_secs(2);

const STYLE: &str =
    "<!doctype html><meta charset=utf-8><title>Reißbrett</title><body style=\"font:16px system-ui;margin:3em auto;max-width:28em;padding:0 1em\">";
const DONE: &str = "<h1>You can close this window</h1><p>Reißbrett is signed in. Go back to the app.</p>";
const DECLINED: &str = "<h1>Sign-in was not completed</h1><p>You can close this window and try again in Reißbrett.</p>";
const STRAY: &str = "<p>This address isn't part of a Reißbrett sign-in.</p>";

/// A bound listener, waiting to be used once.
pub struct Loopback {
    listener: TcpListener,
    port: u16,
}

/// What one connection came to.
enum Heard {
    /// Not the callback: answered, and the wait goes on.
    Ignored,
    /// The callback with our `state`: its code, or why the server sent none.
    Callback(Result<String, String>),
}

impl Loopback {
    pub fn bind() -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|e| format!("couldn't listen for the browser's answer: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        Ok(Loopback { listener, port })
    }

    /// Where the server sends the browser back to.
    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{CALLBACK_PATH}", self.port)
    }

    /// Wait for the callback with `state`: its authorization code. Gives up after `timeout`, or as
    /// soon as `cancelled` says so.
    pub fn wait(self, state: &str, timeout: Duration, cancelled: impl Fn() -> bool) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if cancelled() {
                return Err("sign-in cancelled".into());
            }
            if Instant::now() >= deadline {
                return Err("the browser sign-in wasn't completed in time".into());
            }
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Heard::Callback(result) = hear(stream, state) {
                        return result;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => return Err(format!("the listener for the browser's answer failed: {e}")),
            }
        }
    }
}

fn hear(mut stream: TcpStream, state: &str) -> Heard {
    // An accepted socket may inherit the listener's non-blocking mode.
    if stream.set_nonblocking(false).is_err() || stream.set_read_timeout(Some(HEAD_TIME)).is_err() {
        return Heard::Ignored;
    }
    let Some(head) = read_head(&mut stream) else { return answer(&mut stream, 400, STRAY, Heard::Ignored) };
    let line = head.lines().next().unwrap_or_default();
    let mut parts = line.split(' ');
    let (method, target) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" {
        return answer(&mut stream, 405, STRAY, Heard::Ignored);
    }
    if path != CALLBACK_PATH {
        return answer(&mut stream, 404, STRAY, Heard::Ignored);
    }
    let param = |name: &str| query.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| decode(v));
    if !param("state").is_some_and(|s| same(&s, state)) {
        return answer(&mut stream, 400, STRAY, Heard::Ignored);
    }
    if let Some(error) = param("error") {
        let error: String = error.chars().filter(|c| c.is_ascii_graphic()).take(80).collect();
        return answer(&mut stream, 200, DECLINED, Heard::Callback(Err(format!("the server didn't sign you in ({error})"))));
    }
    match param("code").filter(|c| !c.is_empty() && c.len() <= 2048) {
        Some(code) => answer(&mut stream, 200, DONE, Heard::Callback(Ok(code))),
        None => answer(&mut stream, 400, STRAY, Heard::Ignored),
    }
}

/// The request head (up to the blank line) as text, if it arrived whole and small.
fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).ok().filter(|n| *n > 0)?;
        buf.extend_from_slice(chunk.get(..n)?);
        if buf.len() > MAX_HEAD {
            return None;
        }
    }
    String::from_utf8(buf).ok()
}

fn answer(stream: &mut TcpStream, status: u16, body: &str, heard: Heard) -> Heard {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Bad Request",
    };
    let body = format!("{STYLE}{body}");
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    );
    // The browser may have gone already: the answer is a courtesy.
    let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body.as_bytes()));
    heard
}

/// Equal without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
