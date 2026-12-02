//! What stays on this computer of a server account: the server, who it is, and the refresh token,
//! in one file in the settings folder that only you can read (on Unix; Windows keeps the
//! settings folder to your own profile). The access token and the password are never written.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// The saved sign-in.
#[derive(Clone, PartialEq, Eq)]
pub struct Stored {
    pub server: String,
    pub refresh_token: String,
    /// The account's id (empty in a sign-in saved before ids were kept).
    pub id: String,
    pub name: String,
    pub email: String,
}

impl std::fmt::Debug for Stored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stored").field("server", &self.server).field("email", &self.email).finish_non_exhaustive()
    }
}

/// The file the sign-in is kept in.
#[derive(Clone, Debug)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Store { path: path.into() }
    }

    /// The saved sign-in, if there is a whole one.
    pub fn load(&self) -> Option<Stored> {
        let v: Value = serde_json::from_slice(&std::fs::read(&self.path).ok()?).ok()?;
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let s = Stored {
            server: text("server")?,
            refresh_token: text("refreshToken")?,
            id: text("id").unwrap_or_default(),
            name: text("name").unwrap_or_default(),
            email: text("email").unwrap_or_default(),
        };
        (!s.server.is_empty() && !s.refresh_token.is_empty()).then_some(s)
    }

    /// Replace the saved sign-in: a temporary file renamed over the old one, so a crash leaves
    /// either whole.
    pub fn save(&self, s: &Stored) -> std::io::Result<()> {
        let body = json!({"server": s.server, "refreshToken": s.refresh_token, "id": s.id, "name": s.name, "email": s.email}).to_string();
        let tmp = self.path.with_extension("json.tmp");
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_private(&tmp, body.as_bytes())?;
        std::fs::rename(&tmp, &self.path)
    }

    /// Forget the sign-in.
    pub fn clear(&self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("server account: couldn't remove {}: {e}", self.path.display());
        }
    }
}

/// Write `bytes` to `path`, readable by the owner only on Unix from before the first byte (a
/// leftover file's mode is narrowed too: the mode given at open only applies to new files).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path)?;
    #[cfg(unix)]
    f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    f.write_all(bytes)
}
