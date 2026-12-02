//! Plain HTTP on the hub's port: the service answers requests, WebSocket handshakes still reach the
//! hub, and what a request or a service does can't get past the transport's limits.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use reissbrett_collab::Server;
use tungstenite::Message;

use super::{Admission, Backend, Closing, Hosting, HttpRequest, HttpResponse, HttpService};
use crate::limits::ProxyRange;
use crate::net::NetLimits;

struct Nobody;

impl Backend for Nobody {
    fn admit(&mut self, _file: &str, _token: &str) -> Result<Admission, String> {
        Err("no".into())
    }

    fn open(&mut self, _file: &str) -> Result<Server, String> {
        Err("no".into())
    }

    fn closing(&self) -> Closing {
        Closing::Ended
    }
}

/// Echoes what it saw; `/boom` panics, `/inject` sets a header that tries to end the header.
struct Echo;

impl HttpService for Echo {
    fn max_body(&self) -> usize {
        64
    }

    fn handle(&self, req: HttpRequest) -> HttpResponse {
        match req.path.as_str() {
            "/boom" => std::panic::panic_any("a bug in the service"),
            "/inject" => HttpResponse::text(200, "ok").with("X-Evil", "a\r\nSet-Cookie: session=stolen"),
            _ => HttpResponse::text(
                200,
                &format!("{} {} q={} body={} client={}", req.method, req.path, req.query, String::from_utf8_lossy(&req.body), req.client),
            ),
        }
    }
}

fn serve(limits: NetLimits) -> Hosting {
    let service: Arc<dyn HttpService> = Arc::new(Echo);
    Hosting::serve_with_http(TcpListener::bind("127.0.0.1:0").unwrap(), Nobody, limits, service).unwrap()
}

/// Send `raw`, return everything the server answers until it hangs up.
fn exchange(addr: SocketAddr, raw: &[u8]) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(raw).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn a_plain_request_reaches_the_service_with_its_query_and_body() {
    let mut hosting = serve(NetLimits::default());
    let reply = exchange(hosting.addr(), b"POST /login?next=%2Fhome HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\n\r\nhello");
    hosting.stop();
    assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
    assert!(reply.contains("POST /login q=next=%2Fhome body=hello"), "{reply}");
}

#[test]
fn a_websocket_handshake_still_reaches_the_hub() {
    let mut hosting = serve(NetLimits::default());
    let addr = hosting.addr();
    let s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (mut ws, _) = tungstenite::client::client(format!("ws://{addr}/"), s).expect("the handshake isn't taken by the HTTP service");
    let _ = ws.send(Message::Ping(Vec::new().into()));
    hosting.stop();
}

#[test]
fn a_body_over_the_service_s_limit_is_refused_before_it_is_read() {
    let mut hosting = serve(NetLimits::default());
    let reply = exchange(hosting.addr(), b"POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 100000\r\n\r\n");
    hosting.stop();
    assert!(reply.starts_with("HTTP/1.1 413"), "{reply}");
}

#[test]
fn a_chunked_body_is_refused() {
    let mut hosting = serve(NetLimits::default());
    let reply = exchange(hosting.addr(), b"POST /x HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n");
    hosting.stop();
    assert!(reply.starts_with("HTTP/1.1 411"), "{reply}");
}

#[test]
fn a_header_the_service_sets_cant_smuggle_in_another() {
    let mut hosting = serve(NetLimits::default());
    let reply = exchange(hosting.addr(), b"GET /inject HTTP/1.1\r\nHost: x\r\n\r\n");
    hosting.stop();
    assert!(!reply.contains("Set-Cookie"), "{reply}");
    assert!(!reply.contains("X-Evil"), "{reply}");
}

#[test]
fn a_panicking_service_costs_one_request_not_the_server() {
    let mut hosting = serve(NetLimits::default());
    let addr = hosting.addr();
    let reply = exchange(addr, b"GET /boom HTTP/1.1\r\nHost: x\r\n\r\n");
    let after = exchange(addr, b"GET /fine HTTP/1.1\r\nHost: x\r\n\r\n");
    hosting.stop();
    assert!(reply.starts_with("HTTP/1.1 500"), "{reply}");
    assert!(after.starts_with("HTTP/1.1 200"), "{after}");
}

#[test]
fn the_client_comes_from_the_proxy_only_when_it_is_trusted() {
    let behind = NetLimits { trusted_proxy: ProxyRange::parse("127.0.0.1"), ..NetLimits::default() };
    let mut hosting = serve(behind);
    let named = exchange(hosting.addr(), b"GET /who HTTP/1.1\r\nHost: x\r\nX-Forwarded-For: 203.0.113.9\r\n\r\n");
    hosting.stop();
    assert!(named.contains("client=203.0.113.9"), "{named}");

    let mut hosting = serve(NetLimits::default());
    let ignored = exchange(hosting.addr(), b"GET /who HTTP/1.1\r\nHost: x\r\nX-Forwarded-For: 203.0.113.9\r\n\r\n");
    hosting.stop();
    assert!(ignored.contains("client=127.0.0.1"), "a forged header is believed: {ignored}");
}

#[test]
fn without_a_service_a_plain_request_is_not_answered_as_http() {
    let mut hosting = Hosting::serve(TcpListener::bind("127.0.0.1:0").unwrap(), Nobody, NetLimits::default()).unwrap();
    let reply = exchange(hosting.addr(), b"GET /login HTTP/1.1\r\nHost: x\r\n\r\n");
    hosting.stop();
    assert!(!reply.starts_with("HTTP/1.1 200"), "{reply}");
}

#[test]
fn a_head_request_gets_no_body() {
    let mut hosting = serve(NetLimits::default());
    let reply = exchange(hosting.addr(), b"HEAD /who HTTP/1.1\r\nHost: x\r\n\r\n");
    hosting.stop();
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.ends_with("\r\n\r\n"), "a body followed the head: {reply}");
}

#[test]
fn content_lengths_that_disagree_are_refused() {
    let mut hosting = serve(NetLimits::default());
    let reply = exchange(hosting.addr(), b"POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\nContent-Length: 5\r\n\r\nhello");
    hosting.stop();
    assert!(reply.starts_with("HTTP/1.1 400"), "{reply}");
}

#[test]
fn slow_requests_from_one_address_count_against_its_connections() {
    let limits = NetLimits { max_per_address: 1, ..NetLimits::default() };
    let mut hosting = serve(limits);
    let addr = hosting.addr();
    // One request that holds its connection: its body never comes.
    let mut slow = TcpStream::connect(addr).unwrap();
    slow.write_all(b"POST /x HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let second = exchange(addr, b"GET /who HTTP/1.1\r\nHost: x\r\n\r\n");
    drop(slow);
    hosting.stop();
    assert!(second.starts_with("HTTP/1.1 429"), "{second}");
}
