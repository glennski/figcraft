//! The server's HTTP API, one blocking request at a time. No redirect is followed (a sign-in
//! must not travel to an address the person didn't type), a body is read up to a limit, and
//! nothing in a message carries a token or a password: those only go in headers and bodies.

use std::io::Read;
use std::time::Duration;

use serde_json::Value;

/// Most of an answer read.
const MAX_BODY: u64 = 1 << 20;

pub(super) struct Http {
    agent: ureq::Agent,
}

/// An answer: its status and its body as JSON (`Null` when it isn't).
pub(super) struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// What to tell the person about a failed answer.
    pub fn problem(&self) -> String {
        let said = |key: &str| self.body.get(key).and_then(Value::as_str).map(clean).filter(|s| !s.is_empty());
        let detail = said("message").or_else(|| said("error_description")).or_else(|| said("error"));
        match (self.status, detail) {
            (300..=399, _) => "the server sent the request to another address: connect to that address instead (https://… if it was http://…)".into(),
            (404, _) => "that address isn't a Reißbrett server with accounts".into(),
            (429, d) => format!("too many attempts: wait a little and try again{}", d.map(|d| format!(" ({d})")).unwrap_or_default()),
            (s, Some(d)) => format!("the server refused ({s}): {d}"),
            (s, None) => format!("the server answered {s}"),
        }
    }
}

/// `s` as one short line of printable text (it came from a server).
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(200).collect()
}

impl Http {
    pub fn new() -> Self {
        let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(15)))
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .user_agent(concat!("Reissbrett/", env!("CARGO_PKG_VERSION"), " (desktop)"))
            .build()
            .new_agent();
        Http { agent }
    }

    pub fn get(&self, url: &str, bearer: Option<&str>) -> Result<Reply, String> {
        let mut r = self.agent.get(url);
        if let Some(t) = bearer {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        read(r.call(), url)
    }

    pub fn delete(&self, url: &str, bearer: Option<&str>) -> Result<Reply, String> {
        let mut r = self.agent.delete(url);
        if let Some(t) = bearer {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        read(r.call(), url)
    }

    pub fn post_json(&self, url: &str, bearer: Option<&str>, body: &Value) -> Result<Reply, String> {
        self.post(url, bearer, "application/json", &body.to_string())
    }

    pub fn patch_json(&self, url: &str, bearer: Option<&str>, body: &Value) -> Result<Reply, String> {
        let mut r = self.agent.patch(url).header("Content-Type", "application/json");
        if let Some(t) = bearer {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        read(r.send(body.to_string()), url)
    }

    /// `body` as it is (a file being put in the account), with the time a large one may take.
    pub fn post_bytes(&self, url: &str, bearer: Option<&str>, content_type: &str, body: &[u8], within: Duration) -> Result<Reply, String> {
        let mut r = self.agent.post(url).config().timeout_global(Some(within)).build().header("Content-Type", content_type);
        if let Some(t) = bearer {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        read(r.send(body), url)
    }

    /// `application/x-www-form-urlencoded`, as the OAuth token endpoint takes it.
    pub fn post_form(&self, url: &str, fields: &[(&str, &str)]) -> Result<Reply, String> {
        let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}={}", super::address::encode(k), super::address::encode(v))).collect();
        self.post(url, None, "application/x-www-form-urlencoded", &body.join("&"))
    }

    fn post(&self, url: &str, bearer: Option<&str>, content_type: &str, body: &str) -> Result<Reply, String> {
        let mut r = self.agent.post(url).header("Content-Type", content_type);
        if let Some(t) = bearer {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        read(r.send(body), url)
    }
}

fn read(sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>, url: &str) -> Result<Reply, String> {
    let mut resp = sent.map_err(|e| match e {
        ureq::Error::Timeout(_) => format!("{} didn't answer in time", host(url)),
        e => format!("couldn't reach {}: {e}", host(url)),
    })?;
    let status = resp.status().as_u16();
    let mut text = String::new();
    // Past the limit it is not an answer of ours: what was read is parsed as far as it goes.
    let _ = resp.body_mut().with_config().reader().take(MAX_BODY).read_to_string(&mut text);
    Ok(Reply { status, body: serde_json::from_str(&text).unwrap_or(Value::Null) })
}

/// The host of `url`, for a message (never its path or query).
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or_default()
}
