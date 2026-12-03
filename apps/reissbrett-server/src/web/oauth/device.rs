//! Device authorization (RFC 8628): how a program with no browser of its own, such as
//! `reissbrett-cli` in a container, gets a token. The program asks for a *device code* (which only
//! it knows) and a short *user code*; the person types the user code into the server's own page,
//! signed in as they always are, and sees what is asked for. Codes live in memory and run out.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use crate::accounts::random_id;
use crate::store::hash;

/// How long a device code can be answered, in seconds.
pub const LIFE: u64 = 600;
/// Seconds a program waits between asks (it is told to wait longer when it asks sooner).
pub const INTERVAL: u64 = 5;
/// Most requests waiting to be answered.
const MAX_WAITING: usize = 2000;
/// The letters of a user code: no vowels (no words) and nothing that looks like another character.
const ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

/// What a device code stands for.
#[derive(Clone, Debug)]
struct Request {
    client: String,
    /// Space-separated scopes.
    scope: String,
    user_code: String,
    expires: u64,
    /// When the program last asked (for `slow_down`).
    asked: u64,
    answer: Answer,
}

#[derive(Clone, Debug, PartialEq)]
enum Answer {
    Waiting,
    Allowed { account: String },
    Denied,
}

/// What asking for a device code's token finds.
#[derive(Debug, PartialEq)]
pub enum Polled {
    Pending,
    /// The program asked again before [`INTERVAL`] had passed.
    SlowDown,
    Denied,
    /// Not a device code of this server, or one that ran out.
    Expired,
    /// Allowed by `account`, for `client` and `scope`; the request is used up.
    Allowed {
        account: String,
        client: String,
        scope: String,
    },
}

/// What the person's page shows for a user code.
#[derive(Debug, PartialEq)]
pub struct Shown {
    pub client: String,
    pub scope: String,
}

#[derive(Default)]
struct State {
    /// Device code hash → its request.
    by_device: HashMap<String, Request>,
    /// User code (without the dash) → device code hash.
    by_user: HashMap<String, String>,
}

/// The device requests waiting for a person.
#[derive(Default)]
pub struct Devices(Mutex<State>);

/// A user code as it is shown: `BCDF-GHJK`.
pub fn display(code: &str) -> String {
    let c = normal(code);
    if c.len() == 8 { format!("{}-{}", &c[..4], &c[4..]) } else { c }
}

/// A user code as it is compared: capital letters only, whatever was typed around them.
pub fn normal(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphabetic).map(|c| c.to_ascii_uppercase()).collect()
}

fn user_code() -> Result<String, String> {
    // 8 letters out of 20: 2.5e10 codes; trying them is throttled by the endpoint.
    let mut out = String::new();
    while out.len() < 8 {
        for b in random_id()?.bytes() {
            // 240 is the largest multiple of 20 below 256: the rest would favour some letters.
            let n = b as usize;
            if n < 240 && out.len() < 8 {
                out.push(ALPHABET[n % ALPHABET.len()] as char);
            }
        }
    }
    Ok(out)
}

impl Devices {
    /// A new request: its device code (for the program) and user code (for the person).
    pub fn start(&self, client: &str, scope: &str, now: u64) -> Result<(String, String), String> {
        let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if g.by_device.len() >= MAX_WAITING {
            g.by_device.retain(|_, r| r.expires > now);
            let live: Vec<String> = g.by_device.values().map(|r| r.user_code.clone()).collect();
            g.by_user.retain(|u, _| live.contains(u));
            if g.by_device.len() >= MAX_WAITING {
                return Err("too many sign-ins are waiting; try again in a few minutes".into());
            }
        }
        let user = loop {
            let u = user_code()?;
            if !g.by_user.contains_key(&u) {
                break u;
            }
        };
        let device = format!("fcd_{}", random_id()?);
        let key = hash(&device);
        g.by_user.insert(user.clone(), key.clone());
        g.by_device.insert(
            key,
            Request { client: client.into(), scope: scope.into(), user_code: user.clone(), expires: now + LIFE, asked: 0, answer: Answer::Waiting },
        );
        Ok((device, display(&user)))
    }

    /// What the page says about `user_code`, when it is a request still waiting.
    pub fn show(&self, user_code: &str, now: u64) -> Option<Shown> {
        let g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let r = g.by_device.get(g.by_user.get(&normal(user_code))?)?;
        (r.expires > now && r.answer == Answer::Waiting).then(|| Shown { client: r.client.clone(), scope: r.scope.clone() })
    }

    /// The person's answer to `user_code`: false when no such request waits.
    pub fn decide(&self, user_code: &str, account: &str, allow: bool, now: u64) -> bool {
        let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(key) = g.by_user.get(&normal(user_code)).cloned() else { return false };
        let Some(r) = g.by_device.get_mut(&key) else { return false };
        if r.expires <= now || r.answer != Answer::Waiting {
            return false;
        }
        r.answer = if allow { Answer::Allowed { account: account.into() } } else { Answer::Denied };
        true
    }

    /// The program asks about `device_code`. An answer other than pending ends the request.
    pub fn poll(&self, device_code: &str, client: &str, now: u64) -> Polled {
        let key = hash(device_code);
        let mut g = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(r) = g.by_device.get_mut(&key) else { return Polled::Expired };
        if r.client != client {
            return Polled::Expired;
        }
        if r.expires <= now {
            let user = r.user_code.clone();
            g.by_device.remove(&key);
            g.by_user.remove(&user);
            return Polled::Expired;
        }
        let done = match r.answer.clone() {
            // The person hasn't answered: the program is told to wait, and to wait longer when it
            // asks too soon. Once they have, the answer is given at once.
            Answer::Waiting => {
                let soon = r.asked != 0 && now.saturating_sub(r.asked) < INTERVAL;
                r.asked = now;
                return if soon { Polled::SlowDown } else { Polled::Pending };
            }
            Answer::Denied => Polled::Denied,
            Answer::Allowed { account } => Polled::Allowed { account, client: r.client.clone(), scope: r.scope.clone() },
        };
        let user = r.user_code.clone();
        g.by_device.remove(&key);
        g.by_user.remove(&user);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_code_is_typed_without_care_and_found() {
        let d = Devices::default();
        let (device, user) = d.start("c", "files", 100).unwrap();
        assert_eq!(user.len(), 9, "{user}");
        let typed = user.to_ascii_lowercase().replace('-', " ");
        assert!(d.show(&typed, 101).is_some(), "found as typed: {typed}");
        assert!(d.show("ZZZZ-ZZZZ", 101).is_none() || user == "ZZZZ-ZZZZ");
        assert_eq!(d.poll(&device, "c", 101), Polled::Pending);
    }

    #[test]
    fn asking_again_too_soon_is_told_to_slow_down_but_an_answer_comes_at_once() {
        let d = Devices::default();
        let (device, user) = d.start("c", "files mcp", 100).unwrap();
        assert_eq!(d.poll(&device, "c", 100), Polled::Pending);
        assert_eq!(d.poll(&device, "c", 101), Polled::SlowDown);
        assert_eq!(d.poll(&device, "c", 101 + INTERVAL), Polled::Pending);
        assert!(d.decide(&user, "acct", true, 102));
        assert_eq!(d.poll(&device, "c", 102), Polled::Allowed { account: "acct".into(), client: "c".into(), scope: "files mcp".into() });
        assert_eq!(d.poll(&device, "c", 103), Polled::Expired, "an answer is given once");
    }

    #[test]
    fn a_request_ends_when_denied_when_it_runs_out_and_for_other_clients() {
        let d = Devices::default();
        let (device, user) = d.start("c", "files", 0).unwrap();
        assert_eq!(d.poll(&device, "other", 1), Polled::Expired, "another client's code is nothing");
        assert!(d.decide(&user, "acct", false, 1));
        assert!(!d.decide(&user, "acct", true, 2), "answered once");
        assert_eq!(d.poll(&device, "c", 2), Polled::Denied);
        let (late, user) = d.start("c", "files", 0).unwrap();
        assert!(d.show(&user, LIFE + 1).is_none());
        assert!(!d.decide(&user, "acct", true, LIFE + 1));
        assert_eq!(d.poll(&late, "c", LIFE + 1), Polled::Expired);
    }
}
