//! The font manager's view of a font file and of where a family's faces come from.

use std::collections::BTreeMap;

use super::{FontDb, Pending, scan_dir, system_font_dirs};
use crate::fontfile::{Embedding, embedding_rights, read_faces};

/// A bare sfnt holding only an OS/2 table whose `fsType` is `fs_type`: all the licence flags
/// are read from.
fn font_with_fs_type(fs_type: u16) -> Vec<u8> {
    let mut os2 = vec![0u8; 96];
    os2[0..2].copy_from_slice(&4u16.to_be_bytes());
    os2[8..10].copy_from_slice(&fs_type.to_be_bytes());
    let mut file = Vec::new();
    file.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    file.extend_from_slice(&[0, 1, 0, 16, 0, 0, 0, 0]);
    file.extend_from_slice(b"OS/2");
    file.extend_from_slice(&0u32.to_be_bytes());
    file.extend_from_slice(&28u32.to_be_bytes());
    file.extend_from_slice(&u32::try_from(os2.len()).unwrap_or(0).to_be_bytes());
    file.extend_from_slice(&os2);
    file
}

#[test]
fn the_licence_flags_say_whether_a_design_may_carry_the_font() {
    let rights = |fs| embedding_rights(&font_with_fs_type(fs), 0).unwrap();
    assert_eq!(rights(0).embedding, Embedding::Allowed);
    assert_eq!(rights(0x0008).embedding, Embedding::Allowed);
    assert_eq!(rights(0x0004).embedding, Embedding::PreviewPrint);
    assert_eq!(rights(0x0002).embedding, Embedding::Restricted);
    // Several bits: the least restrictive counts.
    assert_eq!(rights(0x0006).embedding, Embedding::PreviewPrint);
    assert!(rights(0x0100).no_subsetting && !rights(0).no_subsetting);
    assert!(rights(0x0200).bitmap_only);
    assert_eq!(rights(0x0002).fs_type, Some(2));
    // The strictest of a family's faces holds for the family.
    assert_eq!(rights(0).strictest(rights(0x0002)).embedding, Embedding::Restricted);
    assert_eq!(rights(0x0002).strictest(rights(0)).embedding, Embedding::Restricted);
    assert!(rights(0).strictest(rights(0x0100)).no_subsetting);
    // Not a font.
    assert!(embedding_rights(b"not a font", 0).is_none());
    assert!(read_faces(b"not a font").is_empty());
}

/// A face's file and family: the first font file the machine has (none: the test has nothing to
/// read).
fn installed_file() -> Option<(std::path::PathBuf, String, String)> {
    let mut found = BTreeMap::new();
    for dir in system_font_dirs() {
        scan_dir(&dir, 0, &mut found);
    }
    found.into_values().find_map(|(family, v)| v.into_iter().next().map(|p| (p.path, family, p.style)))
}

#[test]
fn a_family_lists_its_files_and_forgets_them_when_they_are_deleted() {
    let Some((path, family, style)) = installed_file() else {
        eprintln!("skipping: no installed font");
        return;
    };
    let entry = Pending { path: path.clone(), index: 0, style: style.clone(), postscript: None, local: None };
    let mut db = FontDb::default();
    db.merge_scan(BTreeMap::from([(family.to_lowercase(), (family.clone(), vec![entry]))]));
    // Known by its file before any face is read, and after.
    assert_eq!(db.files_of(&family).files, vec![path.clone()]);
    assert!(db.find(&family, &style).is_some());
    let origin = db.files_of(&family);
    assert_eq!(origin.files, vec![path.clone()]);
    assert!(!origin.built_in && !origin.session);

    db.forget_files(std::slice::from_ref(&path));
    assert!(!db.has_family(&family), "a family whose only file went is gone");
    assert!(db.files_of(&family).files.is_empty());
    assert!(db.find(&family, &style).is_none());

    // The same file put back is offered by the next walk.
    let entry = Pending { path, index: 0, style, postscript: None, local: None };
    let rescan = db.merge_rescan(BTreeMap::from([(family.to_lowercase(), (family.clone(), vec![entry]))]));
    assert!(rescan.added.contains(&family));
    assert!(db.has_family(&family));
}

#[test]
fn forgetting_one_file_keeps_the_families_other_files() {
    let Some((path, family, style)) = installed_file() else {
        eprintln!("skipping: no installed font");
        return;
    };
    let other = std::path::PathBuf::from("no-such-dir/Other.ttf");
    let mut db = FontDb::default();
    let one = Pending { path: path.clone(), index: 0, style: style.clone(), postscript: None, local: None };
    let two = Pending { path: other.clone(), index: 0, style: "Other".into(), postscript: None, local: None };
    db.merge_scan(BTreeMap::from([(family.to_lowercase(), (family.clone(), vec![one, two]))]));
    db.forget_files(&[other]);
    assert_eq!(db.files_of(&family).files, vec![path]);
    assert!(db.has_family(&family));
}
