//! The address of a server, from whatever a person typed: `host`, `host:port`, `http://…`,
//! `https://…` (and the `ws://` / `wss://` address Preferences keep for online sharing).

/// A server's origin: scheme, host and port, nothing else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerUrl {
    origin: String,
    plain: bool,
}

impl ServerUrl {
    /// The origin `input` names. A bare host is `https`, except this machine (`localhost`,
    /// `127.…`, `::1`), which is `http`: a server run for a try-out has no certificate. A path,
    /// query or fragment is dropped; a name and password in the address are refused.
    pub fn parse(input: &str) -> Result<Self, String> {
        let input = input.trim();
        let (scheme, rest) = match input.split_once("://") {
            Some((s, rest)) => match s.to_ascii_lowercase().as_str() {
                "http" | "ws" => (Some("http"), rest),
                "https" | "wss" => (Some("https"), rest),
                _ => return Err("the server's address starts with http:// or https://".into()),
            },
            None => (None, input),
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.contains('@') {
            return Err("leave the name and password out of the address: they are asked for separately".into());
        }
        let (host, port) = split_host(authority)?;
        let scheme = scheme.unwrap_or(if loopback(&host) { "http" } else { "https" });
        let default = if scheme == "http" { 80 } else { 443 };
        let port = port.filter(|p| *p != default).map(|p| format!(":{p}")).unwrap_or_default();
        Ok(ServerUrl { origin: format!("{scheme}://{host}{port}"), plain: scheme == "http" })
    }

    /// `https://host[:port]`.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The password and the files go over this address unencrypted.
    pub fn is_plain_http(&self) -> bool {
        self.plain
    }

    /// The address of `path` (which starts with `/`) on this server.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    /// `endpoint` (a `ws://` or `wss://` address) is this server: the same scheme (`ws` is `http`,
    /// `wss` is `https`), host and port.
    pub fn is_endpoint(&self, endpoint: &crate::invite::Endpoint) -> bool {
        let default = if self.plain { ":80" } else { ":443" };
        let mine = self.host().strip_suffix(default).unwrap_or(self.host());
        let theirs = endpoint.host.strip_suffix(default).unwrap_or(&endpoint.host);
        endpoint.secure != self.plain && mine.eq_ignore_ascii_case(theirs) && endpoint.cert.is_none()
    }

    /// `host[:port]`, for messages.
    pub fn host(&self) -> &str {
        self.origin.split_once("://").map_or(&self.origin, |(_, h)| h)
    }
}

fn loopback(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost") || host.starts_with("127.") || host == "[::1]"
}

/// The lower-cased host and the port of `authority`.
fn split_host(authority: &str) -> Result<(String, Option<u16>), String> {
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (addr, after) = v6.split_once(']').ok_or("the address has an unclosed [")?;
        if addr.is_empty() || !addr.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.') {
            return Err("that isn't an IPv6 address".into());
        }
        (format!("[{addr}]"), after.strip_prefix(':').or(after.is_empty().then_some("")))
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (authority.to_string(), Some("")),
        }
    };
    let port = match port {
        None => return Err("the address has something after the host that isn't a port".into()),
        Some("") => None,
        Some(p) => Some(p.parse::<u16>().ok().filter(|p| *p != 0).ok_or("the port is a number from 1 to 65535")?),
    };
    let plain_name = host.starts_with('[') || host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    if host.is_empty() || host.len() > 253 || !plain_name || host.starts_with(['.', '-']) {
        return Err("enter the server's address, such as reissbrett.example.com".into());
    }
    Ok((host.to_ascii_lowercase(), port))
}

/// `s` for a URL's query: everything but letters, digits and `-._~` as `%XX`.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `s` from a URL's query (`+` is a space); invalid escapes stay as written.
pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        let hex = |x: Option<&u8>| x.and_then(|x| char::from(*x).to_digit(16));
        match (c, hex(b.get(i + 1)), hex(b.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b'+', ..) => {
                out.push(b' ');
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
