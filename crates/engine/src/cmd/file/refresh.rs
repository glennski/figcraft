//! `file.refresh`: read open files again that another window or app saved since this tab read or
//! wrote them, without losing what the tab holds that the file doesn't.

use super::load::load_path;
use serde_json::{Value, json};

use crate::params::{boolean, string};
use crate::{DocState, EngineError, Result, Session, bad};

/// Which tabs `file.refresh` looks at: every open file, the one named by `path`, or the active one.
fn targets_of(s: &Session, p: &Value) -> Result<Vec<usize>> {
    if boolean(p, "all").unwrap_or(false) {
        return Ok((0..s.docs.len()).collect());
    }
    if let Some(path) = string(p, "path") {
        let tab = s.docs.iter().position(|d| d.branch_of.is_none() && d.path.as_deref().is_some_and(|own| crate::file_access::same_file(own, &path)));
        return tab.map(|i| vec![i]).ok_or_else(|| bad("file.refresh", format!("{path} isn't open")));
    }
    s.docs.get(crate::branches::file_tab(s)).ok_or(EngineError::NoDocument)?;
    Ok(vec![crate::branches::file_tab(s)])
}

/// Why the tab keeps what it has instead of reading its file again, if it does.
fn keeps_local_work(s: &Session, i: usize) -> Option<&'static str> {
    let ds = &s.docs[i];
    if ds.is_dirty() {
        return Some("it has unsaved changes");
    }
    if ds.preview.is_some() {
        return Some("a version is shown");
    }
    if s.live().doc_uid == Some(ds.uid) {
        return Some("it is in a live session");
    }
    if s.docs.iter().any(|d| d.branch_of.as_ref().is_some_and(|(main, _)| *main == ds.uid)) {
        return Some("a branch of it is open");
    }
    None
}

/// Whether the tab is in the middle of an edit: it is looked at again on the next call.
fn is_busy(ds: &DocState) -> bool {
    ds.interaction.is_some() || ds.text_edit.is_some() || ds.text_preview.is_some()
}

pub(super) fn refresh(s: &mut Session, p: &Value) -> Result<Value> {
    // `auto`: the app's own polling. It skips what it already reported for the file's present state
    // (a failed read, a conflict) until the file changes again; an explicit call tries again.
    let auto = boolean(p, "auto").unwrap_or(false);
    let mut tabs = Vec::new();
    let mut refreshed = 0;
    for i in targets_of(s, p)? {
        let ds = &s.docs[i];
        let (Some(path), Some(was)) = (ds.path.clone(), ds.on_disk.clone()) else { continue };
        if ds.branch_of.is_some() {
            continue;
        }
        let entry = |status: &str, new: bool| json!({"index": i, "path": path, "status": status, "new": new});
        let now = match crate::library::stat(&path) {
            Ok(now) => now,
            Err(_) => {
                let new = s.docs[i].refresh_noted != Some(None);
                s.docs[i].refresh_noted = Some(None);
                if !auto || new {
                    let mut e = entry("missing", new);
                    e["error"] =
                        json!(format!("{} is gone from {path}: it was moved, renamed or deleted. Saving writes it there again.", s.docs[i].doc.name));
                    tabs.push(e);
                }
                continue;
            }
        };
        if now == was {
            s.docs[i].refresh_noted = None;
            if !auto {
                tabs.push(entry("unchanged", false));
            }
            continue;
        }
        if is_busy(&s.docs[i]) {
            tabs.push(entry("busy", false));
            continue;
        }
        let noted = s.docs[i].refresh_noted == Some(Some(now.clone()));
        if auto && noted {
            continue;
        }
        if let Some(why) = keeps_local_work(s, i) {
            s.docs[i].refresh_noted = Some(Some(now));
            let mut e = entry("conflict", !noted);
            e["error"] = json!(format!(
                "{} changed on disk, but it stays as it is here because {why}. Save with overwrite to replace the file, or Revert to saved to take the file's version.",
                s.docs[i].doc.name
            ));
            tabs.push(e);
            continue;
        }
        // `now` was taken before reading: a change made during the read is found by the next refresh.
        match load_path(&path, None) {
            Ok((loaded, _)) => {
                let old = &s.docs[i];
                let mut fresh = DocState::new(loaded.doc, Some(path.clone()))
                    .with_versions(loaded.versions)
                    .with_branches(loaded.branches)
                    .with_images_left_in_file(&path, loaded.images_past_budget);
                fresh.on_disk = Some(now);
                fresh.adopt_view_of(old);
                s.docs[i] = fresh;
                refreshed += 1;
                tabs.push(entry("refreshed", true));
            }
            Err(e) => {
                s.docs[i].refresh_noted = Some(Some(now));
                let mut t = entry("failed", !noted);
                t["error"] = json!(format!("{} changed on disk but couldn't be read again: {e}. It is tried again.", s.docs[i].doc.name));
                tabs.push(t);
            }
        }
    }
    Ok(json!({"refreshed": refreshed, "tabs": tabs}))
}
