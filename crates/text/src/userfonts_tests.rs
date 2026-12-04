use std::path::{Path, PathBuf};

use craft_font_catalog::{FontEnv, Os};

use super::*;

fn env(os: Os) -> FontEnv {
    FontEnv { os, home: Some("/home/u".into()), local_app_data: Some("/win/local".into()), ..FontEnv::default() }
}

#[test]
fn the_font_cache_is_a_reissbrett_folder_in_the_systems_cache_folder() {
    let under = |os, xdg: Option<&str>| font_cache_dir_in(&env(os), xdg.map(Path::new));
    let reissbrett = PathBuf::from("reissbrett").join("Fonts");
    assert_eq!(under(Os::MacOs, None), Some(PathBuf::from("/home/u/Library/Caches").join(&reissbrett)));
    assert_eq!(under(Os::Windows, None), Some(PathBuf::from("/win/local").join(&reissbrett)));
    assert_eq!(under(Os::Unix, None), Some(PathBuf::from("/home/u/.cache").join(&reissbrett)));
    assert_eq!(under(Os::Unix, Some("/xdg/cache")), Some(PathBuf::from("/xdg/cache").join(&reissbrett)));
    assert_eq!(under(Os::Unix, Some("relative")), Some(PathBuf::from("/home/u/.cache").join(&reissbrett)), "a relative XDG_CACHE_HOME is ignored");
    assert_eq!(under(Os::None, None), None);
}

#[test]
fn the_users_font_list_keeps_paths_where_they_are() {
    // The list is process-wide: this is the only test that uses it, in a folder of its own.
    let dir = std::env::temp_dir().join(format!("reissbrett-userfonts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    use_cache_dir(dir.clone());
    if font_cache_dir().as_deref() != Some(dir.as_path()) {
        return eprintln!("skipped: another test chose the cache folder first");
    }
    let (file, folder) = (PathBuf::from("/fonts/a/One.ttf"), PathBuf::from("/fonts/b"));

    assert_eq!(add_user_font_path(&file), Ok(true));
    assert_eq!(add_user_font_path(&file), Ok(false), "listed once");
    assert_eq!(add_user_font_path(&folder), Ok(true));
    assert_eq!(add_user_font_path(&folder.join("Two.otf")), Ok(false), "a folder already holds its files");
    assert!(add_user_font_path(Path::new("relative/Three.ttf")).is_err());
    assert!(is_user_font(&folder.join("deep/Two.otf")) && is_user_font(&file));
    assert_eq!(user_entry_of(&folder.join("Two.otf")), Some(folder.clone()));
    assert!(!is_user_font(Path::new("/fonts/c/Four.ttf")));

    // What was added is there after a restart: the list is a file, read again.
    *PATHS.write().unwrap() = None;
    assert_eq!(user_font_paths(), vec![file.clone(), folder.clone()]);

    // A folder added over listed files takes them over.
    assert_eq!(add_user_font_path(Path::new("/fonts")), Ok(true));
    assert_eq!(user_font_paths(), vec![PathBuf::from("/fonts")]);
    assert_eq!(remove_user_font_path(Path::new("/fonts")), Ok(true));
    assert_eq!(remove_user_font_path(Path::new("/fonts")), Ok(false));
    assert!(user_font_paths().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
