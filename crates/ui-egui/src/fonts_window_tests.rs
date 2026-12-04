use reissbrett_engine::Session;
use serde_json::{Value, json};

use crate::layers_drag_tests::Ui;

fn state(u: &Ui) -> Value {
    u.app.inspect()["fonts"].clone()
}

/// A copy of a small font file this machine has, in a folder of its own (none: nothing to add).
fn stand_in(name: &str) -> Option<std::path::PathBuf> {
    reissbrett_text::scan_system_fonts();
    let (bytes, ext) = reissbrett_text::family_origins().into_iter().flat_map(|(_, f)| f.files).find_map(|path| {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let small = std::fs::metadata(&path).ok()?.len() < 8 << 20;
        (small && ["ttf", "otf"].contains(&ext.as_str())).then(|| std::fs::read(&path).ok().map(|b| (b, ext)))?
    })?;
    let dir = std::env::temp_dir().join(format!("reissbrett-fonts-window-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let file = dir.join(format!("rsb112-window.{ext}"));
    std::fs::write(&file, bytes).ok()?;
    Some(file)
}

#[test]
fn the_fonts_window_opens_on_its_tab_and_lists_added_fonts_as_the_users_own() {
    reissbrett_engine::fonts::download::use_store_dir(std::env::temp_dir().join(format!("reissbrett-ui-font-store-{}", std::process::id())));
    let Some(file) = stand_in("own") else { return eprintln!("skipped: no font file on this machine") };
    let mut u = Ui::new(Session::new());
    assert_eq!(state(&u), Value::Null);
    u.app.run_user("font.manager", json!({"tab": "store"}));
    u.frame(vec![]);
    assert_eq!(state(&u)["tab"], "store");
    assert!(!state(&u)["store"].as_array().unwrap().is_empty(), "the font store's index is searched without a request");

    let added = u.app.run("font.add", json!({"path": file.to_string_lossy()})).expect("font.add");
    let family = added["families"][0].as_str().unwrap().to_string();
    u.app.ui.fonts = None;
    u.app.run_user("font.manager", json!({"tab": "installed"}));
    for _ in 0..3 {
        u.frame(vec![]);
    }
    let row =
        state(&u)["installed"].as_array().unwrap().iter().find(|f| f["family"] == family.as_str()).cloned().expect("the added family is listed");
    assert!(row["sources"].as_array().unwrap().contains(&json!("own")));
    assert_eq!(row["removable"], false, "the user's own font isn't deleted from here");
    assert!(file.exists());

    u.app.run("font.forget", json!({"path": file.to_string_lossy()}));
    assert!(file.exists(), "forgetting never deletes the user's file");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}
