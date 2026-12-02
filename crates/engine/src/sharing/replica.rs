//! The local copy of a file of the server account (`docs/unified-files.md`): what the app keeps on
//! this computer so the file opens without the server, and what was done to it meanwhile is not
//! lost.
//!
//! A replica is two documents and who the app was: the file **as the server last confirmed it**
//! (`base`), the file **as it is here** (`local`, only when it differs), and the client the app was
//! in the file's session (`resume`: session, client id, last sequence number, and the secret that
//! client id resumes with, which the server gave this client and nothing else). Opening it later
//! joins the session as that client and merges `local` into what the server has now, the way two
//! people's edits merge (`reissbrett_collab::merge`, as for "Try again" on a session that was lost).
//!
//! The engine never opens a file here: the app gives it a [`ReplicaStore`] (the desktop app's is
//! `reissbrett_collab_net::replicas`, a folder in the settings folder), and everything below is
//! bytes in and out. No password and no token is ever part of a replica.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use reissbrett_doc::Document;
use serde::{Deserialize, Serialize};

use crate::live::Resume;

/// Whose files a store keeps: the server (its address as the app knows it, `https://host[:port]`)
/// and the account's id on it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Scope {
    pub server: String,
    pub account: String,
}

/// The two things kept per file: a small description (listed without reading the file's content)
/// and the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// [`Meta`], as JSON.
    Meta,
    /// [`Data`], as the container [`encode`] makes.
    Data,
    /// The account's list of files as the server last gave it, as JSON (`file` is empty).
    List,
}

/// Where the app keeps replicas. Bytes only; every call may be made from any thread.
pub trait ReplicaStore: Send + Sync {
    /// Keep `bytes` as `part` of `file` (an id from the server, or a draft's), whole or not at all.
    fn put(&self, scope: &Scope, file: &str, part: Part, bytes: &[u8]) -> Result<(), String>;
    /// What is kept, if anything.
    fn get(&self, scope: &Scope, file: &str, part: Part) -> Option<Vec<u8>>;
    /// Forget `file` with everything kept of it.
    fn remove(&self, scope: &Scope, file: &str);
    /// Forget everything kept for the account.
    fn remove_all(&self, scope: &Scope);
    /// The ids of the files that have a replica.
    fn files(&self, scope: &Scope) -> Vec<String>;
    /// What `file` takes on disk (0: nothing).
    fn size(&self, scope: &Scope, file: &str) -> u64;
}

/// A store in memory, for tests and for a session that keeps nothing on disk.
#[derive(Default)]
pub struct MemoryReplicas {
    kept: Mutex<BTreeMap<(Scope, String, u8), Vec<u8>>>,
}

fn slot(part: Part) -> u8 {
    match part {
        Part::Meta => 0,
        Part::Data => 1,
        Part::List => 2,
    }
}

impl MemoryReplicas {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    fn with<R>(&self, f: impl FnOnce(&mut BTreeMap<(Scope, String, u8), Vec<u8>>) -> R) -> R {
        f(&mut self.kept.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl ReplicaStore for MemoryReplicas {
    fn put(&self, scope: &Scope, file: &str, part: Part, bytes: &[u8]) -> Result<(), String> {
        self.with(|m| m.insert((scope.clone(), file.to_string(), slot(part)), bytes.to_vec()));
        Ok(())
    }

    fn get(&self, scope: &Scope, file: &str, part: Part) -> Option<Vec<u8>> {
        self.with(|m| m.get(&(scope.clone(), file.to_string(), slot(part))).cloned())
    }

    fn remove(&self, scope: &Scope, file: &str) {
        self.with(|m| m.retain(|(s, f, _), _| !(s == scope && f == file)));
    }

    fn remove_all(&self, scope: &Scope) {
        self.with(|m| m.retain(|(s, ..), _| s != scope));
    }

    fn files(&self, scope: &Scope) -> Vec<String> {
        self.with(|m| m.keys().filter(|(s, f, p)| s == scope && !f.is_empty() && *p == slot(Part::Meta)).map(|(_, f, _)| f.clone()).collect())
    }

    fn size(&self, scope: &Scope, file: &str) -> u64 {
        self.with(|m| m.iter().filter(|((s, f, _), _)| s == scope && f == file).map(|(_, v)| v.len() as u64).sum())
    }
}

/// How the app was in the file's session: what [`Resume`] holds. (The secret is the one the server
/// gave this client id; it proves the client is the same one, and is no credential of the account.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Who {
    pub session: u64,
    pub client: u32,
    pub seq: u64,
    pub secret: u64,
}

impl From<Resume> for Who {
    fn from(r: Resume) -> Self {
        Who { session: r.session, client: r.client_id, seq: r.seq, secret: r.secret }
    }
}

impl From<Who> for Resume {
    fn from(w: Who) -> Self {
        Resume { session: w.session, client_id: w.client, seq: w.seq, secret: w.secret }
    }
}

/// What is known of a replica without reading its content.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    pub version: u32,
    /// The file's name when it was last confirmed (for a draft: its name).
    pub name: String,
    /// A file that isn't on the server yet: made here while offline, or put here to be imported.
    #[serde(default)]
    pub draft: bool,
    /// Seconds since 1970 when the file was last opened here: what the eviction rule goes by.
    #[serde(default)]
    pub opened: u64,
    /// Seconds since 1970 when the server last confirmed everything this replica has (`0`: never,
    /// or not since it holds changes of its own).
    #[serde(default)]
    pub synced: u64,
    /// The file's size and change time on the server when it was last listed.
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub updated: u64,
    /// The replica holds changes the server doesn't have (never evicted).
    #[serde(default)]
    pub unsent: bool,
}

/// The newest [`Meta::version`] this app writes.
pub const VERSION: u32 = 1;

/// The content of a replica.
#[derive(Clone, Default)]
pub struct Data {
    pub who: Option<Who>,
    /// The file as the server last confirmed it (`None` for a draft).
    pub base: Option<Document>,
    /// The file as it is here, when it differs from `base` (always for a draft).
    pub local: Option<Document>,
}

const MAGIC: &[u8; 6] = b"FCRP1\n";

/// The largest part a replica is read with: what a document of the server may be (twice the
/// app's own limit for a file it opens, since two documents are kept in one).
const MAX_PART: u64 = 16 << 30;

fn put_part(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// `data` as one blob: a replica is kept whole or not at all, so what was confirmed and what is
/// here always belong together.
pub fn encode(data: &Data) -> Result<Vec<u8>, String> {
    let doc = |d: &Option<Document>| -> Result<Vec<u8>, String> {
        d.as_ref().map_or(Ok(Vec::new()), |d| reissbrett_format::save_bytes(d, None).map_err(|e| e.to_string()))
    };
    let who = serde_json::to_vec(&data.who).map_err(|e| e.to_string())?;
    let mut out = MAGIC.to_vec();
    put_part(&mut out, &who);
    put_part(&mut out, &doc(&data.base)?);
    put_part(&mut out, &doc(&data.local)?);
    Ok(out)
}

/// What [`encode`] made, or `None` when `bytes` isn't a whole replica (cut off, or from another
/// version: it is then not used, and what it held is the server's again).
pub fn decode(bytes: &[u8]) -> Option<Data> {
    let mut rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let mut part = || -> Option<&[u8]> {
        let (len, tail) = rest.split_first_chunk::<8>()?;
        let len = u64::from_le_bytes(*len);
        let len = usize::try_from(len).ok().filter(|l| u64::try_from(*l).is_ok_and(|l| l <= MAX_PART))?;
        let (part, tail) = tail.split_at_checked(len)?;
        rest = tail;
        Some(part)
    };
    let (who, base, local) = (part()?, part()?, part()?);
    let doc = |b: &[u8]| -> Option<Option<Document>> {
        if b.is_empty() { Some(None) } else { reissbrett_format::load_bytes(b).ok().map(|(d, _)| Some(d)) }
    };
    Some(Data { who: serde_json::from_slice(who).ok()?, base: doc(base)?, local: doc(local)? })
}

impl Meta {
    /// `bytes` as a description (`None`: unreadable, or written by a newer version).
    pub fn parse(bytes: &[u8]) -> Option<Meta> {
        serde_json::from_slice::<Meta>(bytes).ok().filter(|m| m.version <= VERSION)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }
}
