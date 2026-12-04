//! Icon libraries without the network: an archive shaped like the real one is unpacked into this
//! crate's own icons folder, where downloading was never turned on.

use reissbrett_color::PaintKind;
use serde_json::json;

use sha2::{Digest, Sha256};

use super::{LIBRARIES, Library, dir, downloads_allowed, install, unpack};
use crate::automation::file_access as fa;
use crate::{EngineError, Session};

const SQUARE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M0,0H256V256H0Z"/></svg>"#;

/// A gzipped tar of `files` (path, contents), as npm packs one.
fn tgz(files: &[(&str, &str)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (path, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, path, text.as_bytes()).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

#[test]
fn archive_paths_map_to_variants_and_names_and_nothing_else_gets_out() {
    let [phosphor, bootstrap] = &LIBRARIES;
    assert_eq!((phosphor.place)("package/assets/regular/star.svg").as_deref(), Some("regular/star.svg"));
    assert_eq!((phosphor.place)("package/assets/bold/star-four-bold.svg").as_deref(), Some("bold/star-four.svg"));
    assert_eq!((bootstrap.place)("package/icons/heart.svg").as_deref(), Some("regular/heart.svg"));
    assert_eq!((bootstrap.place)("package/icons/heart-fill.svg").as_deref(), Some("fill/heart.svg"));
    for outside in [
        "package/assets/bold/../../evil-bold.svg",
        "package/assets/heavy/star-heavy.svg",
        "package/assets/bold/star.svg",
        "package/dist/index.mjs",
        "package/icons/sub/x.svg",
        "package/icons/Upper.svg",
    ] {
        assert_eq!((phosphor.place)(outside).or((bootstrap.place)(outside)), None, "{outside}");
    }
}

#[test]
fn a_downloaded_library_is_searched_and_its_icons_placed_at_any_size_colour_and_variant() {
    let lib = &LIBRARIES[0];
    let archive = tgz(&[
        ("package/LICENSE", "MIT"),
        ("package/assets/regular/star.svg", SQUARE),
        ("package/assets/regular/star-four.svg", SQUARE),
        ("package/assets/regular/house.svg", SQUARE),
        ("package/assets/bold/star-bold.svg", SQUARE),
        ("package/dist/index.mjs", "export {}"),
    ]);
    assert_eq!(unpack(lib, &archive, &dir().unwrap()), Ok(4));
    assert!(fa::exists(dir().unwrap().join("phosphor/LICENSE")), "the licence travels with the icons");

    let mut s = Session::new();
    let found = s.execute("icons.search", &json!({"library": "phosphor", "query": "Star"})).unwrap();
    assert_eq!(found["total"], 2, "{found}");
    let bold = s.execute("icons.search", &json!({"library": "phosphor", "variant": "bold", "query": "star"})).unwrap();
    assert_eq!(bold["icons"], json!([{"library": "phosphor", "variant": "bold", "name": "star"}]));
    let one = s.execute("icons.search", &json!({"library": "phosphor", "limit": 1})).unwrap();
    assert!(one["icons"].as_array().unwrap().len() < one["total"].as_u64().unwrap() as usize, "a limit shortens the list, not the total");

    let r = s
        .execute("icons.insert", &json!({"library": "phosphor", "name": "star", "variant": "bold", "size": 48, "color": "red", "x": 100, "y": 100}))
        .unwrap();
    let id = serde_json::from_value(r["id"].clone()).unwrap();
    assert_eq!(s.selection(), [id]);
    let doc = s.doc().unwrap();
    let icon = doc.node(id).unwrap();
    assert_eq!((icon.width, icon.height), (48.0, 48.0));
    assert_eq!(icon.name, "star");
    let red = doc
        .subtree(id)
        .iter()
        .filter_map(|i| doc.node(*i)?.fills.first().cloned())
        .any(|p| matches!(p.kind, PaintKind::Solid { color } if color.r > 0.99 && color.g < 0.01 && color.b < 0.01));
    assert!(red, "drawn in the colour asked for");

    for bad in [
        json!({"library": "phosphor", "name": "../../secret"}),
        json!({"library": "phosphor", "name": "missing"}),
        json!({"library": "phosphor", "name": "star", "variant": "heavy"}),
        json!({"library": "phosphor", "name": "star", "size": 0}),
        json!({"library": "phosphor", "name": "star", "color": "not a colour"}),
        json!({"library": "nope", "name": "star"}),
        json!({"name": "star"}),
    ] {
        assert!(matches!(s.execute("icons.insert", &bad), Err(EngineError::BadParams { .. })), "{bad}");
    }
}

#[test]
fn nothing_downloads_until_the_user_turns_downloading_on() {
    let mut s = Session::new();
    assert!(!downloads_allowed(), "off by default");
    let refused = s.execute("icons.download", &json!({"library": "bootstrap"})).unwrap_err();
    assert!(matches!(&refused, EngineError::Disabled(cmd, _) if cmd == "icons.download"), "{refused}");
    let listed = s.execute("icons.libraries", &json!({})).unwrap();
    assert_eq!(listed["allowed"], false);
    assert!(listed["libraries"].as_array().unwrap().iter().all(|l| l.get("state").is_none()), "no download started: {listed}");
}

#[test]
fn an_archive_without_icons_installs_nothing() {
    let into = dir().unwrap().join("empty-archive");
    let refused = unpack(&LIBRARIES[1], &tgz(&[("package/README.md", "hi")]), &into);
    assert!(refused.is_err());
    assert!(!fa::exists(into.join("bootstrap")));
}

/// A library pinned to exactly `archive`.
fn pinned_to(archive: &[u8]) -> Library {
    Library {
        id: "pinned",
        name: "Pinned",
        licence: "MIT",
        variants: &["regular"],
        url: "",
        size: archive.len() as u64,
        sha256: Box::leak(format!("{:x}", Sha256::digest(archive)).into_boxed_str()),
        place: |path| path.strip_prefix("package/icons/").and_then(|f| f.strip_suffix(".svg")).map(|n| format!("regular/{n}.svg")),
    }
}

#[test]
fn an_archive_that_is_not_the_pinned_file_is_refused_and_installs_nothing() {
    let archive = tgz(&[("package/icons/star.svg", SQUARE)]);
    let lib = pinned_to(&archive);
    let into = dir().unwrap().join("pinned-check");

    // One byte changed (the same size) and a truncated copy both fail the check.
    let mut flipped = archive.clone();
    *flipped.last_mut().unwrap() ^= 1;
    let truncated = &archive[..archive.len() - 1];
    for wrong in [&flipped[..], truncated] {
        let refused = install(&lib, wrong, &into).unwrap_err();
        assert!(refused.contains("checksum"), "{refused}");
        assert!(!fa::exists(into.join("pinned")), "nothing was unpacked");
        assert!(!fa::exists(into.join("pinned.part")), "no half-installed folder is left");
    }

    // The pinned file itself installs.
    assert_eq!(install(&lib, &archive, &into), Ok(1));
    assert!(fa::exists(into.join("pinned/regular/star.svg")));
}

#[test]
fn the_pinned_archives_of_the_shipped_libraries_name_a_version_and_a_digest() {
    for lib in &LIBRARIES {
        assert!(lib.url.starts_with("https://registry.npmjs.org/"), "{}", lib.id);
        assert!(lib.url.ends_with(".tgz") && lib.url.contains(|c: char| c.is_ascii_digit()), "{}: a pinned version", lib.id);
        assert_eq!(lib.sha256.len(), 64, "{}", lib.id);
        assert!(lib.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", lib.id);
        assert!(lib.size > 0);
    }
}
