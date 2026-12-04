//! The font manager without the network: this crate's tests use a font store folder of their own
//! (see `download::store_dir`), and the fonts they add are copies of a font the machine has.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::file_access::{Roots, confined};

/// The tests that add fonts share one own-fonts folder and one stand-in font, and removing a family
/// removes every file of it: they run one at a time.
static ADDING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    ADDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A scratch folder for one test.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("reissbrett-font-manager-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
    fn p(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The bytes and file extension of a small font file this machine has (none: the test has no font
/// to add).
fn stand_in() -> Option<(Vec<u8>, String)> {
    reissbrett_text::scan_system_fonts();
    reissbrett_text::family_origins().into_iter().flat_map(|(_, f)| f.files).find_map(|path| {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let small = std::fs::metadata(&path).ok()?.len() < 8 << 20;
        (small && ["ttf", "otf"].contains(&ext.as_str())).then(|| std::fs::read(&path).ok().map(|b| (b, ext)))?
    })
}

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd} {p}: {e}"))
}

fn own_listed(s: &mut Session, family: &str) -> bool {
    let r = run(s, "font.installed", json!({"source": "own", "query": family}));
    r["families"].as_array().unwrap().iter().any(|f| f["family"] == family)
}

#[test]
fn an_added_font_file_is_the_users_own_and_goes_with_its_files() {
    let _one = one_at_a_time();
    let Some((bytes, ext)) = stand_in() else { return eprintln!("skipped: no font file on this machine") };
    let d = Dir::new("add");
    let name = format!("rsb112-added-{}.{ext}", std::process::id());
    std::fs::write(d.0.join(&name), &bytes).unwrap();
    let mut s = Session::new();

    let r = run(&mut s, "font.add", json!({"path": d.p(&name)}));
    let family = r["families"][0].as_str().unwrap().to_string();
    assert_eq!(r["files"][0]["state"], "added");
    assert!(own_dir().unwrap().join(&name).exists(), "copied into the folder every Craft app scans");
    assert!(reissbrett_text::has_family(&family));
    assert!(own_listed(&mut s, &family));
    let listed = run(&mut s, "font.installed", json!({"query": &family}));
    let row = listed["families"].as_array().unwrap().iter().find(|f| f["family"] == family).unwrap().clone();
    assert!(row["removable"].as_bool().unwrap() && row["sources"].as_array().unwrap().contains(&json!("own")));

    // The same file again changes nothing.
    assert_eq!(run(&mut s, "font.add", json!({"path": d.p(&name)}))["files"][0]["state"], "unchanged");

    // What a person decides on before putting it in an export: where it comes from and its licence.
    let info = run(&mut s, "font.info", json!({"family": &family}));
    assert!(info["sources"].as_array().unwrap().contains(&json!("own")));
    assert!(!info["styles"].as_array().unwrap().is_empty());
    let embedding = info["embedding"]["embedding"].as_str().unwrap();
    assert!(["allowed", "preview-print", "restricted", "unflagged"].contains(&embedding), "{info}");
    assert!(info["embedding"]["note"].as_str().is_some_and(|n| n.contains("font")));

    let removed = run(&mut s, "font.remove", json!({"family": &family}));
    assert!(removed["removed"].as_array().unwrap().contains(&json!(family)));
    assert!(!own_dir().unwrap().join(&name).exists(), "its file is gone");
    assert!(!own_listed(&mut s, &family));
    // Nothing of the user's own is left to remove.
    assert!(s.execute("font.remove", &json!({"family": &family})).is_err());
}

#[test]
fn a_folder_adds_its_fonts_and_says_what_it_skipped() {
    let _one = one_at_a_time();
    let Some((bytes, ext)) = stand_in() else { return eprintln!("skipped: no font file on this machine") };
    let d = Dir::new("folder");
    let good = format!("rsb112-folder-{}.{ext}", std::process::id());
    std::fs::write(d.0.join(&good), &bytes).unwrap();
    std::fs::write(d.0.join("rsb112-broken.ttf"), b"not a font").unwrap();
    std::fs::write(d.0.join("notes.txt"), b"text").unwrap();
    let mut s = Session::new();

    let r = run(&mut s, "font.add", json!({"path": d.p("")}));
    let state = |file: &str| r["files"].as_array().unwrap().iter().find(|f| f["file"] == file).map(|f| f["state"].clone());
    assert_eq!(state(&good), Some(json!("added")));
    assert_eq!(state("rsb112-broken.ttf"), Some(json!("skipped")));
    assert_eq!(state("notes.txt"), None, "other files aren't even looked at");
    assert!(!own_dir().unwrap().join("rsb112-broken.ttf").exists(), "a broken file is never copied");

    // A file named on its own that isn't a font is an error, not a quiet skip.
    let e = s.execute("font.add", &json!({"path": d.p("rsb112-broken.ttf")})).unwrap_err().to_string();
    assert!(e.contains("not a usable font file"), "{e}");
    assert!(s.execute("font.add", &json!({"path": d.p("missing.ttf")})).is_err());

    let family = r["families"][0].as_str().unwrap();
    run(&mut s, "font.remove", json!({"family": family}));
}

#[test]
fn adding_reads_only_inside_the_automation_roots() {
    let _one = one_at_a_time();
    let Some((bytes, ext)) = stand_in() else { return eprintln!("skipped: no font file on this machine") };
    let (outside, inside) = (Dir::new("outside"), Dir::new("inside"));
    let name = format!("rsb112-roots-{}.{ext}", std::process::id());
    std::fs::write(outside.0.join(&name), &bytes).unwrap();
    std::fs::write(inside.0.join(&name), &bytes).unwrap();
    let roots = Arc::new(Roots::new(&[inside.p("")], &[]).unwrap());
    let mut s = Session::new();

    let refused = confined(Some(&roots), || s.execute("font.add", &json!({"path": outside.p(&name)})));
    assert!(refused.is_err(), "a font outside the roots is not read");
    assert!(!own_dir().unwrap().join(&name).exists());

    // Inside the roots it is added, though the folder it goes to is not.
    let added = confined(Some(&roots), || s.execute("font.add", &json!({"path": inside.p(&name)}))).unwrap();
    assert_eq!(added["files"][0]["state"], "added");
    let family = added["families"][0].as_str().unwrap().to_string();
    run(&mut s, "font.remove", json!({"family": family}));
}

#[test]
fn only_fonts_the_app_installed_or_added_are_removed() {
    let _one = one_at_a_time();
    let mut s = Session::new();
    let e = s.execute("font.remove", &json!({"family": "Reissbrett Not Installed"})).unwrap_err().to_string();
    assert!(e.contains("isn't installed"), "{e}");
    reissbrett_text::scan_system_fonts();
    let system_only = installed("").into_iter().find(|f| f.origins == vec![Origin::System]);
    if let Some(f) = system_only {
        let e = s.execute("font.remove", &json!({"family": f.family})).unwrap_err().to_string();
        assert!(e.contains("system or built-in"), "{e}");
        assert!(reissbrett_text::has_family(&f.family), "refused, so still there");
    }
}

#[test]
fn a_font_the_store_installed_is_removed_with_its_files() {
    let dir = store_dir().unwrap();
    let (family, folder, file) = ("Reissbrett Fake Store Font", "reissbrett-fake-store", "FakeStore-Regular.ttf");
    std::fs::create_dir_all(dir.join(folder)).unwrap();
    std::fs::write(dir.join(folder).join(file), b"x").unwrap();
    let manifest = json!({"version": 1, "families": [{
        "family": family, "source": "google/fonts", "dir": folder, "license": "OFL", "license_file": null,
        "files": [{"name": file, "path": "ofl/fake.ttf", "size": 1, "sha256": "00", "commit": "c", "postscript": []}],
    }]});
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
    let mut s = Session::new();

    let r = run(&mut s, "font.remove", json!({"family": family.to_lowercase()}));
    assert_eq!(r["removed"], json!([family]));
    assert!(!dir.join(folder).join(file).exists());
    assert!(!store(Caller::Agent).unwrap().installed().iter().any(|f| f.family == family));
}

#[test]
fn the_font_store_is_searched_without_a_request() {
    let mut s = Session::new();
    let r = run(&mut s, "font.search", json!({"query": " LATO "}));
    let found = r["families"].as_array().unwrap();
    assert!(found.iter().all(|f| f["family"].as_str().unwrap().to_lowercase().contains("lato")));
    let lato = found.iter().find(|f| f["family"] == "Lato").expect("Lato is in the index");
    assert_eq!(lato["source"], "Google Fonts");
    assert!(lato["files"].as_u64().unwrap() > 0 && lato["bytes"].as_u64().unwrap() > 0);
    assert_eq!(r["downloadsAllowed"], false, "downloading is the user's to turn on");

    let some = run(&mut s, "font.search", json!({"limit": 3}));
    assert_eq!(some["families"].as_array().unwrap().len(), 3);
    assert!(some["total"].as_u64().unwrap() > 3, "the total is of all matches, not of the page");
    assert_eq!(run(&mut s, "font.search", json!({"query": "Reissbrett Not A Store Font"}))["total"], 0);
}

#[test]
fn the_fonts_window_opens_on_the_tab_asked_for() {
    let mut s = Session::new();
    assert_eq!(run(&mut s, "font.manager", json!({"tab": "store"}))["tab"], "store");
    assert!(s.ui_requests.iter().any(|r| r.kind == "dialog.fonts" && r.data["tab"] == "store"));
    assert!(s.execute("font.manager", &json!({"tab": "nope"})).is_err());
    assert_eq!(run(&mut s, "font.manager", json!({}))["tab"], "installed");
}

#[test]
fn the_installed_list_filters_by_name_and_origin() {
    reissbrett_text::scan_system_fonts();
    let mut s = Session::new();
    let all = run(&mut s, "font.installed", json!({}));
    let Some(first) = all["families"].as_array().unwrap().first().map(|f| f["family"].as_str().unwrap().to_string()) else {
        return eprintln!("skipped: no fonts on this machine");
    };
    let named = run(&mut s, "font.installed", json!({"query": first.to_uppercase()}));
    assert!(named["families"].as_array().unwrap().iter().any(|f| f["family"] == first.as_str()));
    assert!(named["count"].as_u64() <= all["count"].as_u64());
    let system = run(&mut s, "font.installed", json!({"source": "system"}));
    assert!(system["families"].as_array().unwrap().iter().all(|f| f["sources"].as_array().unwrap().contains(&json!("system"))));
}
