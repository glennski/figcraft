//! Where the desktop app keeps the local copies of a server account's files
//! (`docs/unified-files.md`): a folder in the settings folder,
//! `<root>/<server>/<account>/<file>/{meta.json, data.bin}` and `<root>/<server>/<account>/list.json`.
//!
//! `<server>` is a hash of the server's address (so the folder says nothing a path shouldn't, and
//! two servers never share one), `<account>` and `<file>` are the ids the server gave. Every file is
//! written whole through a temporary file and one rename, so a crash leaves the copy before it, and
//! on Unix folders are readable by their owner only (Windows keeps the settings folder to your own
//! profile). Nothing here knows what a copy holds: it is bytes, and there is no token or password
//! among them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use reissbrett_engine::replica::{Part, ReplicaStore, Scope};

/// The copies kept under one folder.
#[derive(Clone, Debug)]
pub struct FileReplicas {
    root: PathBuf,
}

/// An id as servers make them: nothing that could name another place.
fn safe(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// FNV-1a: a stable name for a server's address (not a secret, only a folder).
fn hash(s: &str) -> String {
    let h = s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}")
}

impl FileReplicas {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FileReplicas { root: root.into() }
    }

    /// The folder of the account's copies (`None`: an id that isn't one).
    fn account(&self, scope: &Scope) -> Option<PathBuf> {
        safe(&scope.account).then(|| self.root.join(hash(&scope.server)).join(&scope.account))
    }

    fn file(&self, scope: &Scope, file: &str) -> Option<PathBuf> {
        safe(file).then(|| self.account(scope)).flatten().map(|d| d.join(file))
    }
}

fn name(part: Part) -> &'static str {
    match part {
        Part::Meta => "meta.json",
        Part::Data => "data.bin",
        Part::List => "list.json",
    }
}

/// A folder that only its owner may enter, made with the folders above it.
fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path)
}

/// Write `bytes` to `path` whole or not at all, readable by its owner only on Unix.
fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!("tmp{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let done = (|| {
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

impl ReplicaStore for FileReplicas {
    fn put(&self, scope: &Scope, file: &str, part: Part, bytes: &[u8]) -> Result<(), String> {
        let dir = if file.is_empty() { self.account(scope) } else { self.file(scope, file) }.ok_or("that isn't a file of a server account")?;
        private_dir(&dir).map_err(|e| format!("can't make the folder for the copies: {e}"))?;
        write_whole(&dir.join(name(part)), bytes).map_err(|e| format!("can't write a copy: {e}"))
    }

    fn get(&self, scope: &Scope, file: &str, part: Part) -> Option<Vec<u8>> {
        let dir = if file.is_empty() { self.account(scope) } else { self.file(scope, file) }?;
        std::fs::read(dir.join(name(part))).ok()
    }

    fn remove(&self, scope: &Scope, file: &str) {
        if let Some(dir) = self.file(scope, file)
            && let Err(e) = std::fs::remove_dir_all(&dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("local copies: couldn't remove a copy: {e}");
        }
    }

    fn remove_all(&self, scope: &Scope) {
        if let Some(dir) = self.account(scope)
            && let Err(e) = std::fs::remove_dir_all(&dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("local copies: couldn't remove the copies: {e}");
        }
    }

    fn files(&self, scope: &Scope) -> Vec<String> {
        let Some(dir) = self.account(scope) else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        entries.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| safe(n)).collect()
    }

    fn size(&self, scope: &Scope, file: &str) -> u64 {
        let Some(dir) = self.file(scope, file) else { return 0 };
        let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
        entries.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
    }
}

#[cfg(test)]
mod tests;
