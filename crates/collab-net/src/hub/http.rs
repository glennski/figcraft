//! Plain HTTP on the hub's port.
//!
//! A server that has accounts, sign-in pages, OAuth endpoints and its own web client answers more
//! than WebSockets. The transport looks at the start of every connection: a WebSocket handshake
//! goes on to the hub untouched, and any other HTTP request is read here (bounded in size and in
//! time), handed to the [`HttpService`] the host gave, and answered with `Connection: close`.
//! What the service does with it (cookies, forms, static files) is the service's; this file only
//! keeps the transport's promises: nothing is read past a limit or a deadline, a header the
//! service sets can't smuggle in another, and a service that panics costs one connection.

use std::io::{Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::limits::{PerAddress, ip_key};
use crate::limits::ProxyRange;

/// Largest request head (request line and headers) taken.
const MAX_HEAD: usize = 16 << 10;

/// Headers a request may have.
const MAX_HEADERS: usize = 64;

/// Requests answered at once, all addresses together; the rest get a 503.
const MAX_ACTIVE: usize = 128;

/// One request, as the service sees it.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    /// `GET`, `POST`, …, as sent.
    pub method: String,
    /// The path, without the query.
    pub path: String,
    /// The query string, without the `?` (empty when there is none).
    pub query: String,
    /// Headers in the order sent, names as sent.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The client's address ([`ip_key`]); behind the configured reverse proxy, the one its
    /// `X-Forwarded-For` names.
    pub client: IpAddr,
}

impl HttpRequest {
    /// The first header called `name` (names compare without case).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// An answer. The transport adds `Content-Length`, `Connection: close` and `X-Content-Type-Options`.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        HttpResponse { status, headers: vec![("Content-Type".into(), content_type.into())], body: body.into() }
    }

    pub fn text(status: u16, body: &str) -> Self {
        Self::new(status, "text/plain; charset=utf-8", body)
    }

    /// A `303 See Other` to `to`.
    pub fn redirect(to: &str) -> Self {
        let mut r = Self::new(303, "text/plain; charset=utf-8", "");
        r.headers.push(("Location".into(), to.into()));
        r
    }

    /// With one more header.
    pub fn with(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// What answers the HTTP requests of a hub's port.
pub trait HttpService: Send + Sync + 'static {
    /// Most bytes of body a request may carry; a longer one is refused (413) before it is read.
    fn max_body(&self) -> usize {
        1 << 20
    }

    /// [`max_body`](Self::max_body) for a request with this `method` and `path` (no query): a
    /// service that takes a file in one request says so for that request only.
    fn max_body_for(&self, _method: &str, _path: &str) -> usize {
        self.max_body()
    }

    /// Answer `req`. Runs on the connection's own thread, so it may block (briefly).
    fn handle(&self, req: HttpRequest) -> HttpResponse;
}

/// Requests being answered right now.
#[derive(Clone, Default)]
pub(super) struct Active(Arc<AtomicUsize>);

struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What the transport knows about the connection a request came on.
pub(super) struct Origin {
    pub peer: IpAddr,
    pub trusted_proxy: Option<ProxyRange>,
    /// How long the head may take to arrive.
    pub head_timeout: Duration,
    /// How long the body may take (a sign-in is tiny; an upload isn't).
    pub body_timeout: Duration,
    /// Connections per client address, shared with the WebSocket connections, and their caps
    /// (0: no cap).
    pub per_address: PerAddress,
    pub max_per_address: usize,
    pub max_connections: usize,
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// A header value or name that could end the header and start another.
fn unsafe_header(s: &str) -> bool {
    s.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
}

/// Write `r`, without its body when it answers a `HEAD`.
fn write_response(stream: &mut TcpStream, r: &HttpResponse, head_only: bool) {
    let mut head = format!("HTTP/1.1 {} {}\r\n", r.status, reason(r.status));
    for (n, v) in &r.headers {
        if unsafe_header(n) || unsafe_header(v) || n.is_empty() || n.contains(':') {
            log::warn!("http: dropped a response header that isn't one");
            continue;
        }
        if n.eq_ignore_ascii_case("content-length") || n.eq_ignore_ascii_case("connection") || n.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        head.push_str(n);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str(&format!("Content-Length: {}\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\n\r\n", r.body.len()));
    let _ = stream.write_all(head.as_bytes());
    if !head_only {
        let _ = stream.write_all(&r.body);
    }
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

/// The client a trusted proxy names: the last address of its last `X-Forwarded-For`.
fn forwarded(headers: &[(String, String)]) -> Option<IpAddr> {
    let last = headers.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case("x-forwarded-for"))?;
    let entry = last.1.rsplit(',').next()?.trim();
    entry.parse::<IpAddr>().ok().or_else(|| entry.parse::<SocketAddr>().ok().map(|a| a.ip()))
}

/// Read until `stream` has delivered `want` bytes into `buf` or `until` passes.
fn read_exact_by(stream: &mut TcpStream, buf: &mut [u8], until: Instant) -> bool {
    let mut got = 0;
    while got < buf.len() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
            return false;
        }
        match stream.read(buf.get_mut(got..).unwrap_or_default()) {
            Ok(0) | Err(_) => return false,
            Ok(n) => got += n,
        }
    }
    true
}

/// Look at the start of a new connection: when it is a plain HTTP request (not a WebSocket
/// handshake), answer it and say so (`true`: the connection is done). Anything else is only peeked
/// at, so the handshake goes on untouched.
pub(super) fn serve(stream: &mut TcpStream, service: &Arc<dyn HttpService>, active: &Active, origin: &Origin) -> bool {
    let until = Instant::now() + origin.head_timeout;
    let mut buf = vec![0u8; MAX_HEAD];
    let parsed = loop {
        let n = match stream.peek(&mut buf) {
            Ok(0) | Err(_) => return false,
            Ok(n) => n,
        };
        let seen = buf.get(..n).unwrap_or_default();
        if !seen.first().is_some_and(u8::is_ascii_uppercase) {
            return false;
        }
        let mut slots = [httparse::EMPTY_HEADER; MAX_HEADERS];
        let mut req = httparse::Request::new(&mut slots);
        match req.parse(seen) {
            Ok(httparse::Status::Complete(head_len)) => {
                let headers: Vec<(String, String)> =
                    req.headers.iter().map(|h| (h.name.to_string(), String::from_utf8_lossy(h.value).into_owned())).collect();
                let target = req.path.unwrap_or("/").to_string();
                break (req.method.unwrap_or("GET").to_string(), target, headers, head_len);
            }
            Ok(httparse::Status::Partial) if n < buf.len() && Instant::now() < until => {
                // The rest is on its way (it nearly always arrives in one piece).
                std::thread::sleep(Duration::from_millis(10));
            }
            // Too big, too slow or not HTTP: not ours (the WebSocket path closes it).
            _ => return false,
        }
    };
    let (method, target, headers, head_len) = parsed;
    let upgrade = headers.iter().any(|(n, v)| n.eq_ignore_ascii_case("upgrade") && v.to_ascii_lowercase().contains("websocket"));
    if upgrade {
        return false;
    }
    // From here the request is ours: take its head off the socket.
    let mut head = vec![0u8; head_len];
    if !read_exact_by(stream, &mut head, until) {
        return true;
    }
    let head_only = method == "HEAD";
    let reply = |stream: &mut TcpStream, status: u16, why: &str| write_response(stream, &HttpResponse::text(status, why), head_only);
    let proxied = origin.trusted_proxy.is_some_and(|p| p.contains(origin.peer));
    let client = ip_key(proxied.then(|| forwarded(&headers)).flatten().unwrap_or(origin.peer));
    // Counted with the WebSocket connections, so slow requests from one address can't take every slot.
    let Some(_counted) = origin.per_address.enter_all(client, origin.max_per_address, origin.max_connections) else {
        log::info!("event=refused ip={client} reason=connections_per_address");
        reply(stream, 429, "too many connections from your address\n");
        return true;
    };
    let slot = {
        active.0.fetch_add(1, Ordering::SeqCst);
        Slot(active.0.clone())
    };
    if active.0.load(Ordering::SeqCst) > MAX_ACTIVE {
        reply(stream, 503, "busy\n");
        return true;
    }
    let has = |name: &str| headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim());
    if has("transfer-encoding").is_some() {
        reply(stream, 411, "send a Content-Length\n");
        return true;
    }
    // Every Content-Length must name the same number (two that differ are a smuggling attempt).
    let lengths: Vec<Option<usize>> =
        headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().parse::<usize>().ok()).collect();
    let length = match lengths.first() {
        None => 0,
        Some(Some(n)) if lengths.iter().all(|l| *l == Some(*n)) => *n,
        Some(_) => {
            reply(stream, 400, "bad Content-Length\n");
            return true;
        }
    };
    if length > service.max_body_for(&method, target.split('?').next().unwrap_or_default()) {
        reply(stream, 413, "too large\n");
        return true;
    }
    if length > 0 && has("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
    }
    let mut body = vec![0u8; length];
    if !read_exact_by(stream, &mut body, Instant::now() + origin.body_timeout) {
        reply(stream, 408, "request timed out\n");
        return true;
    }
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    let req = HttpRequest { method, path, query, headers, body, client };
    let service = service.clone();
    // A service that panics costs this connection, not the server (its thread unwinds, `slot` drops).
    let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| service.handle(req)));
    drop(slot);
    match answer {
        Ok(r) => write_response(stream, &r, head_only),
        Err(_) => {
            log::error!("http: the service panicked while answering a request");
            reply(stream, 500, "internal error\n");
        }
    }
    true
}
