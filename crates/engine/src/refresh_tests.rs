//! A file saved by another window or app reaches the tabs showing it, and none of them saves over
//! it without being told to (`file.refresh`, and the conflict checks of every save path).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use reissbrett_doc::NodeId;

use crate::Session;

/// A fresh folder for a test's files, removed when the test ends, a failing one too.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("reissbrett-refresh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A file with one rectangle, and the id of the rectangle.
fn make_file(path: &str) -> NodeId {
    let mut s = Session::new();
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap());
    s.execute("file.save", &json!({"path": path})).unwrap();
    id
}

fn open(path: &str) -> Session {
    let mut s = Session::new();
    s.execute("file.open", &json!({"path": path})).unwrap();
    s
}

/// Another window renames the file's page and saves.
fn rename_page_elsewhere(path: &str, name: &str) {
    let mut other = open(path);
    other.execute("page.rename", &json!({"name": name})).unwrap();
    other.execute("file.save", &json!({})).unwrap();
}

fn page_name(s: &Session) -> String {
    let ds = s.ds().unwrap();
    ds.doc.node(ds.page).unwrap().name.clone()
}

fn status(result: &Value) -> Vec<String> {
    result["tabs"].as_array().unwrap().iter().map(|t| t["status"].as_str().unwrap().to_string()).collect()
}

#[test]
fn refresh_reads_what_another_window_saved_and_keeps_the_tab_as_it_was() {
    let dir = Folder::new("clean");
    let path = dir.file("a.figcraft");
    let rect = make_file(&path);
    let mut app = open(&path);
    let uid = app.ds().unwrap().uid;
    app.set_selection(vec![rect]);
    app.ds_mut().unwrap().view.zoom = 3.25;
    assert_eq!(status(&app.execute("file.refresh", &json!({})).unwrap()), ["unchanged"]);
    rename_page_elsewhere(&path, "Renamed in another window");
    assert_ne!(page_name(&app), "Renamed in another window", "nothing is read until asked");
    let r = app.execute("file.refresh", &json!({})).unwrap();
    assert_eq!(status(&r), ["refreshed"]);
    assert_eq!(page_name(&app), "Renamed in another window");
    let ds = app.ds().unwrap();
    assert_eq!(ds.uid, uid, "the same tab");
    assert_eq!(ds.view.zoom, 3.25, "its view is where it was");
    assert_eq!(ds.selection, vec![rect], "what is still there stays selected");
    assert!(!ds.is_dirty());
    // Read again: the tab is the file's, so there is nothing to refresh and a save goes through.
    assert_eq!(status(&app.execute("file.refresh", &json!({})).unwrap()), ["unchanged"]);
    app.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
    app.execute("file.save", &json!({})).unwrap();
}

#[test]
fn refresh_keeps_unsaved_edits_and_says_so_once() {
    let dir = Folder::new("dirty");
    let path = dir.file("a.figcraft");
    make_file(&path);
    let mut app = open(&path);
    app.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
    let before = page_name(&app);
    rename_page_elsewhere(&path, "Renamed in another window");
    let r = app.execute("file.refresh", &json!({"auto": true})).unwrap();
    assert_eq!(status(&r), ["conflict"]);
    assert_eq!(r["tabs"][0]["new"], json!(true));
    assert_eq!(page_name(&app), before, "the tab keeps what it has");
    assert!(app.ds().unwrap().is_dirty(), "its edit is still unsaved");
    assert!(app.execute("file.save", &json!({})).is_err(), "and saving doesn't replace the other window's file");
    // The app's polling doesn't repeat itself; asked again, the answer is the same but not new.
    assert!(status(&app.execute("file.refresh", &json!({"auto": true})).unwrap()).is_empty());
    let again = app.execute("file.refresh", &json!({})).unwrap();
    assert_eq!((status(&again), again["tabs"][0]["new"].clone()), (vec!["conflict".to_string()], json!(false)));
    // Another change to the file is news again.
    rename_page_elsewhere(&path, "Renamed twice");
    assert_eq!(app.execute("file.refresh", &json!({"auto": true})).unwrap()["tabs"][0]["new"], json!(true));
    // Reverting takes the file's version, and the tab is clean.
    app.execute("file.revert", &json!({})).unwrap();
    assert_eq!(page_name(&app), "Renamed twice");
}

#[test]
fn a_file_that_cannot_be_read_leaves_the_tab_alone_and_is_tried_again() {
    let dir = Folder::new("damaged");
    let path = dir.file("a.figcraft");
    make_file(&path);
    let mut app = open(&path);
    let good = std::fs::read(&path).unwrap();
    // Replaced by something that isn't a file of ours (a sync tool's half-written copy, say).
    std::fs::write(&path, b"this is not a design file, and it has another length").unwrap();
    let r = app.execute("file.refresh", &json!({})).unwrap();
    assert_eq!(status(&r), ["failed"]);
    assert!(r["tabs"][0]["error"].as_str().unwrap().contains("tried again"));
    assert!(!app.ds().unwrap().is_dirty());
    assert!(app.execute("file.save", &json!({})).is_err(), "the broken file is someone else's change, not replaced silently");
    assert!(status(&app.execute("file.refresh", &json!({"auto": true})).unwrap()).is_empty(), "polling reports it once");
    // The file is whole again (new content, so its stamp moves): the next refresh reads it.
    std::fs::write(&path, &good).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(status(&app.execute("file.refresh", &json!({"auto": true})).unwrap()), ["refreshed"]);
}

#[test]
fn a_file_removed_from_its_path_is_reported_and_saving_writes_it_again() {
    let dir = Folder::new("gone");
    let path = dir.file("a.figcraft");
    make_file(&path);
    let mut app = open(&path);
    let tabs = app.docs.len();
    std::fs::remove_file(&path).unwrap();
    let r = app.execute("file.refresh", &json!({})).unwrap();
    assert_eq!(status(&r), ["missing"]);
    assert_eq!(app.docs.len(), tabs, "the tab stays open");
    assert!(status(&app.execute("file.refresh", &json!({"auto": true})).unwrap()).is_empty());
    app.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
    app.execute("file.save", &json!({})).unwrap();
    assert!(Path::new(&path).exists());
}

#[test]
fn every_save_path_that_names_the_open_file_checks_for_changes() {
    let dir = Folder::new("paths");
    let path = dir.file("a.figcraft");
    make_file(&path);
    let mut app = open(&path);
    rename_page_elsewhere(&path, "Renamed in another window");
    app.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
    for (cmd, params) in [("file.save", json!({"path": path})), ("file.saveAs", json!({"path": path}))] {
        let e = app.execute(cmd, &params).unwrap_err().to_string();
        assert!(e.contains("changed on disk"), "{cmd}: {e}");
    }
    assert_eq!(page_name(&open(&path)), "Renamed in another window", "the other window's file is untouched");
    // Asked to, the save goes through, and the tab is the file's again.
    app.execute("file.save", &json!({"path": path, "overwrite": true})).unwrap();
    app.execute("file.save", &json!({})).unwrap();
}

#[test]
fn save_as_never_replaces_the_file_of_another_open_tab() {
    let dir = Folder::new("other-tab");
    let (a, b) = (dir.file("a.figcraft"), dir.file("b.figcraft"));
    make_file(&a);
    make_file(&b);
    let mut app = open(&a);
    let tabs = app.docs.len() + 1;
    app.execute("file.open", &json!({"path": b})).unwrap();
    app.execute("file.open", &json!({"path": a})).unwrap();
    app.execute("page.rename", &json!({"name": "Only in a"})).unwrap();
    let before = std::fs::read(&b).unwrap();
    for cmd in ["file.saveAs", "file.save"] {
        let e = app.execute(cmd, &json!({"path": b, "overwrite": true})).unwrap_err().to_string();
        assert!(e.contains("another open file"), "{cmd}: {e}");
    }
    assert_eq!(std::fs::read(&b).unwrap(), before);
    assert_eq!(app.docs.len(), tabs);
    // A name no tab has is fine.
    app.execute("file.saveAs", &json!({"path": dir.file("c.figcraft")})).unwrap();
}

#[cfg(unix)]
#[test]
fn another_name_for_an_open_file_opens_its_tab() {
    let dir = Folder::new("alias");
    let path = dir.file("a.figcraft");
    make_file(&path);
    let link = dir.file("link.figcraft");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let mut app = Session::new();
    let first = app.execute("file.open", &json!({"path": path})).unwrap()["index"].clone();
    let tabs = app.docs.len();
    let r = app.execute("file.open", &json!({"path": link})).unwrap();
    assert_eq!(r["index"], first);
    assert_eq!(app.docs.len(), tabs, "one file, one tab");
}

#[cfg(unix)]
#[test]
fn a_file_replaced_by_a_copy_with_the_same_size_and_time_is_still_a_change() {
    let dir = Folder::new("replaced");
    let path = dir.file("a.figcraft");
    make_file(&path);
    let mut app = open(&path);
    app.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 10, "height": 10})).unwrap();
    let copy = dir.file("copy.figcraft");
    std::fs::copy(&path, &copy).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    std::fs::File::options().write(true).open(&copy).unwrap().set_modified(modified).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    let e = app.execute("file.save", &json!({})).unwrap_err().to_string();
    assert!(e.contains("changed on disk"), "{e}");
}
