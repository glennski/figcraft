use serde_json::json;

use super::*;
use crate::params::id_of;
use reissbrett_doc::{Style, StyleRun, TextStyle};

const GONE: &str = "Reissbrett Replace Gone";

fn text(s: &mut Session, family: &str) -> NodeId {
    let id = id_of(&s.execute("text.create", &json!({"text": "Hamburgefonstiv", "x": 0, "y": 0})).unwrap()["id"]).unwrap();
    if let NodeKind::Text(t) = &mut s.doc_mut().unwrap().get_mut(id).unwrap().kind {
        t.style.font_family = family.into();
    }
    id
}

fn family_of(s: &Session, id: NodeId) -> String {
    let NodeKind::Text(t) = &s.doc().unwrap().get(id).unwrap().kind else { return String::new() };
    t.style.font_family.clone()
}

/// An installed family to replace with (none: this machine has no fonts, and the test stops).
fn installed() -> Option<String> {
    reissbrett_text::scan_system_fonts();
    reissbrett_text::family_names().into_iter().find(|f| !f.eq_ignore_ascii_case(GONE))
}

#[test]
fn replaces_layers_ranges_styles_and_variables_and_undo_brings_them_back() {
    let Some(with) = installed() else { return };
    let mut s = Session::new();
    let a = text(&mut s, GONE);
    let b = text(&mut s, &GONE.to_uppercase());
    let other = text(&mut s, "Reissbrett Replace Other");
    if let NodeKind::Text(t) = &mut s.doc_mut().unwrap().get_mut(other).unwrap().kind {
        let style = TextStyle { font_family: GONE.into(), ..t.style.clone() };
        t.runs.push(StyleRun { start: 0, end: 3, style });
    }
    s.doc_mut().unwrap().styles.push(Style {
        id: "S:1".into(),
        name: "Heading".into(),
        description: String::new(),
        kind: StyleKind::Text { style: TextStyle { font_family: GONE.into(), ..TextStyle::default() }, paragraph: Default::default() },
        bound: Default::default(),
    });
    s.execute("variable.createCollection", &json!({"name": "Type", "modes": ["Light"]})).unwrap();
    s.execute("variable.create", &json!({"collection": "Type", "name": "Family", "type": "string", "value": GONE})).unwrap();
    let var = s.doc().unwrap().variables.get("Family").unwrap().id.clone();
    s.doc_mut().unwrap().get_mut(a).unwrap().bound.insert("fontFamily".into(), var);

    let r = s.execute("font.replace", &json!({"family": GONE, "with": with})).unwrap();
    assert_eq!(r["layers"].as_array().map(Vec::len), Some(3), "{r}");
    assert_eq!((r["styles"].as_u64(), r["variables"].as_u64()), (Some(1), Some(1)), "{r}");
    assert_eq!(family_of(&s, a), with);
    assert_eq!(family_of(&s, b), with, "any case");
    assert_eq!(family_of(&s, other), "Reissbrett Replace Other");
    // Nothing of the document names the family any more, in any place.
    assert!(missing(s.doc().unwrap()).iter().all(|m| !m.family.eq_ignore_ascii_case(GONE)), "{:?}", missing(s.doc().unwrap()));

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(family_of(&s, a), GONE, "one undo step brings the family back");
    assert!(missing(s.doc().unwrap()).iter().any(|m| m.family == GONE));
}

#[test]
fn ids_limit_it_to_those_layers_and_leave_text_styles_alone() {
    let Some(with) = installed() else { return };
    let mut s = Session::new();
    let a = text(&mut s, GONE);
    let b = text(&mut s, GONE);
    s.doc_mut().unwrap().styles.push(Style {
        id: "S:1".into(),
        name: "Heading".into(),
        description: String::new(),
        kind: StyleKind::Text { style: TextStyle { font_family: GONE.into(), ..TextStyle::default() }, paragraph: Default::default() },
        bound: Default::default(),
    });
    let r = s.execute("font.replace", &json!({"family": GONE, "with": with, "ids": [a.0]})).unwrap();
    assert_eq!(r["layers"], json!([a.0]));
    assert_eq!(family_of(&s, a), with);
    assert_eq!(family_of(&s, b), GONE);
    assert_eq!(r["styles"], json!(0));
    // The rest still counts as missing, with what it needs.
    assert_eq!(r["missing"][0]["family"], json!(GONE));
}

#[test]
fn refuses_a_replacement_that_is_not_installed_or_the_family_itself() {
    let mut s = Session::new();
    let a = text(&mut s, GONE);
    let e = s.execute("font.replace", &json!({"family": GONE, "with": "Reissbrett Replace Also Gone"})).unwrap_err().to_string();
    assert!(e.contains("not installed"), "{e}");
    assert_eq!(family_of(&s, a), GONE, "nothing changed");
    assert!(s.execute("font.replace", &json!({"family": GONE, "with": GONE.to_lowercase()})).is_err());
    assert!(s.execute("font.replace", &json!({"family": GONE})).is_err());
    assert!(s.execute("font.replace", &json!({"with": "Inter"})).is_err());
}

#[test]
fn a_family_the_document_does_not_use_changes_nothing() {
    let Some(with) = installed() else { return };
    let mut s = Session::new();
    text(&mut s, "Reissbrett Replace Other");
    let r = s.execute("font.replace", &json!({"family": GONE, "with": with})).unwrap();
    assert_eq!(r["layers"], json!([]));
}

#[test]
fn results_say_when_a_font_is_missing_and_stay_quiet_otherwise() {
    reissbrett_text::scan_system_fonts();
    let mut s = Session::new();
    text(&mut s, GONE);
    let path = std::env::temp_dir().join(format!("reissbrett-replace-note-{}.svg", std::process::id()));
    let r = s.execute("file.export", &json!({"format": "svg", "path": path.to_string_lossy()})).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(r["missingFonts"][0]["family"], json!(GONE), "{r}");
    let hint = r["fontWarning"].as_str().unwrap();
    assert!(hint.contains(GONE) && hint.contains("font.replace"), "{hint}");

    let Some(with) = installed() else { return };
    s.execute("font.replace", &json!({"family": GONE, "with": with})).unwrap();
    let r = s.execute("file.export", &json!({"format": "svg"})).unwrap();
    assert!(r.get("missingFonts").is_none() && r.get("fontWarning").is_none(), "{r}");
}

#[test]
fn missing_hint_names_every_family() {
    let list = |f: &str| Missing { family: f.into(), layers: 1, source: None };
    assert_eq!(missing_hint(&[]), None);
    let hint = missing_hint(&[list("A"), list("B")]).unwrap();
    assert!(hint.contains("\"A\"") && hint.contains("\"B\""));
}
