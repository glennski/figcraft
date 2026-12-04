//! Where Reißbrett keeps fonts and which font files and folders the user added (RSB-112, RSB-113).
//! Desktop only: the browser has no folders.
//!
//! - The **font cache** holds the fonts the font store downloaded: `reissbrett/Fonts` in the
//!   operating system's cache folder (`~/Library/Caches` on macOS, `%LOCALAPPDATA%` on Windows,
//!   `$XDG_CACHE_HOME` or `~/.cache` elsewhere). The scan reads it with the system's font folders.
//! - The user's **own fonts** stay where they are: a font file or folder the user added is only
//!   *listed* here, in a file of its own beside the app's data, and the scan reads it too. Nothing
//!   is copied into the cache, and nothing the user owns is ever deleted.

use std::path::{Path, PathBuf};
use std::sync::{OnceLock, PoisonError, RwLock};

use craft_font_catalog::{FontEnv, Os, font_store_dir};

/// The file name of the list of the user's font files and folders.
const LIST_FILE: &str = "user-fonts.txt";

/// Set by [`use_cache_dir`].
static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();
/// The user's font files and folders, read from the list file on first use.
static PATHS: RwLock<Option<Vec<PathBuf>>> = RwLock::new(None);

/// Use `dir` as the font cache instead of the system's, for this process (a Nightly's profile,
/// tests: they never touch the user's folders). The list of the user's fonts goes inside it. The
/// first call wins.
pub fn use_cache_dir(dir: PathBuf) {
    if CACHE_DIR.set(dir).is_ok() {
        // Whatever was read before came from the real list.
        *PATHS.write().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// The font cache folder under `env`'s platform: `reissbrett/Fonts` in the cache folder.
/// `xdg_cache_home` is `$XDG_CACHE_HOME`; a relative one is ignored, as the XDG specification says.
pub fn font_cache_dir_in(env: &FontEnv, xdg_cache_home: Option<&Path>) -> Option<PathBuf> {
    let base = match env.os {
        Os::MacOs => env.home.as_ref()?.join("Library/Caches"),
        Os::Windows => env.local_app_data.clone()?,
        Os::Unix | Os::Haiku => {
            xdg_cache_home.filter(|p| p.is_absolute()).map(Path::to_path_buf).or_else(|| env.home.as_ref().map(|h| h.join(".cache")))?
        }
        Os::None => return None,
    };
    Some(base.join("reissbrett").join("Fonts"))
}

/// The folder the fonts the font store downloads go into; `None` where there is none.
pub fn font_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = CACHE_DIR.get() {
        return Some(dir.clone());
    }
    font_cache_dir_in(&FontEnv::from_process(), std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).as_deref())
}

/// The list of the user's fonts. It is user data, not cache: beside the app's own data folder
/// (where the icons are), or inside the folder [`use_cache_dir`] names.
fn list_file() -> Option<PathBuf> {
    if let Some(dir) = CACHE_DIR.get() {
        return Some(dir.join(LIST_FILE));
    }
    font_store_dir(&FontEnv::from_process()).map(|d| d.with_file_name("Reissbrett").join(LIST_FILE))
}

fn read_list() -> Vec<PathBuf> {
    let Some(text) = list_file().and_then(|f| std::fs::read_to_string(f).ok()) else { return Vec::new() };
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute()).collect()
}

/// The font files and folders the user added, in the order added.
pub fn user_font_paths() -> Vec<PathBuf> {
    if let Some(paths) = PATHS.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
        return paths.clone();
    }
    let mut guard = PATHS.write().unwrap_or_else(PoisonError::into_inner);
    guard.get_or_insert_with(read_list).clone()
}

/// Whether `path` is a user's font file or inside a user's font folder.
pub fn is_user_font(path: &Path) -> bool {
    user_font_paths().iter().any(|p| path.starts_with(p))
}

/// The entry of the user's list that holds the font file `path`.
pub fn user_entry_of(path: &Path) -> Option<PathBuf> {
    user_font_paths().into_iter().find(|p| path.starts_with(p))
}

fn write_list(paths: &[PathBuf]) -> Result<(), String> {
    let file = list_file().ok_or("this system has no folder for app data")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut text = String::new();
    for p in paths {
        text.push_str(&p.to_string_lossy());
        text.push('\n');
    }
    std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
}

/// Add the font file or folder `path` (absolute) to the user's list; false when it is listed
/// already, or is inside a listed folder. The list is saved.
pub fn add_user_font_path(path: &Path) -> Result<bool, String> {
    if !path.is_absolute() {
        return Err(format!("{} isn't an absolute path", path.display()));
    }
    if path.to_string_lossy().contains('\n') {
        return Err("a path with a line break can't be listed".into());
    }
    let mut paths = user_font_paths();
    if paths.iter().any(|p| path.starts_with(p)) {
        return Ok(false);
    }
    // A folder that holds entries listed before takes them over.
    paths.retain(|p| !p.starts_with(path));
    paths.push(path.to_path_buf());
    write_list(&paths)?;
    *PATHS.write().unwrap_or_else(PoisonError::into_inner) = Some(paths);
    Ok(true)
}

/// Take `path` off the user's list (the file or folder itself stays); false when it isn't listed.
pub fn remove_user_font_path(path: &Path) -> Result<bool, String> {
    let mut paths = user_font_paths();
    let before = paths.len();
    paths.retain(|p| p != path);
    if paths.len() == before {
        return Ok(false);
    }
    write_list(&paths)?;
    *PATHS.write().unwrap_or_else(PoisonError::into_inner) = Some(paths);
    Ok(true)
}

#[cfg(test)]
#[path = "userfonts_tests.rs"]
mod tests;
