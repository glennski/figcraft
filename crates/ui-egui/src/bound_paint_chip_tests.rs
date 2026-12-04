//! A paint whose colour is bound to a variable shows the variable's name in a chip; a click or the
//! keyboard on it opens a picker to change it: the only paint of a list the style picker (styles
//! and colour variables), one of several the variable picker for that paint. Either marks the
//! variable the paint uses now and opens scrolled to it.

use egui::accesskit::{Role, Toggled};
use egui::{Event, Key, Modifiers, Pos2, pos2};
use reissbrett_doc::NodeId;
use reissbrett_engine::Session;
use serde_json::json;

use crate::layers_drag_tests::Ui;

/// A selected rectangle with `fills` solid fills, the top one bound to the colour variable
/// "text/secondary" (beside "text/primary").
fn bound_rect(fills: usize) -> (Ui, NodeId) {
    let mut s = Session::new();
    let r = NodeId(s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap());
    for _ in 1..fills {
        s.execute("fill.add", &json!({"ids": [r]})).unwrap();
    }
    s.execute("variable.createCollection", &json!({"name": "Theme"})).unwrap();
    s.execute("variable.create", &json!({"collection": "Theme", "name": "text/primary", "type": "color", "value": "#000000"})).unwrap();
    let v = s.execute("variable.create", &json!({"collection": "Theme", "name": "text/secondary", "type": "color", "value": "#808080"})).unwrap();
    let key = if fills == 1 { "fill".to_string() } else { format!("fills/{}/color", fills - 1) };
    s.execute("variable.bind", &json!({"ids": [r], "field": key, "variable": v["id"]})).unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    let mut u = Ui::new(s);
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    (u, r)
}

fn nodes(u: &mut Ui) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
    u.frame(vec![]);
    u.frame_output(vec![]).platform_output.accesskit_update.expect("an AccessKit update").nodes
}

/// The middle of the chip showing the variable `name`.
fn chip(u: &mut Ui, name: &str) -> Pos2 {
    let nodes = nodes(u);
    let n = nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() == Role::ComboBox && n.value() == Some(name))
        .unwrap_or_else(|| panic!("no chip showing {name:?}"));
    let b = n.bounds().expect("bounds");
    pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
}

/// Whether the open picker's row of the variable `name` is marked as the one in use.
fn marked(u: &mut Ui, name: &str) -> bool {
    let nodes = u.frame_output(vec![]).platform_output.accesskit_update.expect("an AccessKit update").nodes;
    let row = nodes.iter().map(|(_, n)| n).find(|n| n.role() == Role::RadioButton && n.label() == Some(name));
    row.unwrap_or_else(|| panic!("no picker row {name:?}")).toggled() == Some(Toggled::True)
}

/// The open picker's row of the variable `name` and the search field above its list, as
/// `(row top, row bottom, search bottom)`.
fn row_under_search(u: &mut Ui, name: &str) -> (f64, f64, f64) {
    let nodes = u.frame_output(vec![]).platform_output.accesskit_update.expect("an AccessKit update").nodes;
    let row = nodes.iter().map(|(_, n)| n).find(|n| n.role() == Role::RadioButton && n.label() == Some(name)).expect("the row");
    let search = nodes.iter().map(|(_, n)| n).find(|n| n.role() == Role::TextInput).expect("the search field");
    let (r, s) = (row.bounds().expect("row bounds"), search.bounds().expect("search bounds"));
    (r.y0, r.y1, s.y1)
}

fn click(u: &mut Ui, p: Pos2) {
    u.button(p, true);
    u.button(p, false);
    u.frame(vec![]);
}

#[test]
fn the_chip_of_the_only_fill_opens_the_style_picker() {
    let (mut u, _) = bound_rect(1);
    let p = chip(&mut u, "text/secondary");
    click(&mut u, p);
    assert!(u.app.ui.style_picker.is_some(), "the style picker opens");
    assert!(!crate::variable_ui::picker_open(&u.ctx));
    assert!(marked(&mut u, "text/secondary"), "the variable in use is marked");
    assert!(!marked(&mut u, "text/primary"));
}

#[test]
fn the_chip_of_one_of_several_fills_opens_the_variable_picker_and_changes_only_that_fill() {
    let (mut u, r) = bound_rect(2);
    let before = u.app.session.doc().unwrap().node(r).unwrap().clone();
    let p = chip(&mut u, "text/secondary");
    click(&mut u, p);
    assert!(crate::variable_ui::picker_open(&u.ctx), "the variable picker opens");
    assert!(u.app.ui.style_picker.is_none());
    assert_eq!(u.app.session.doc().unwrap().node(r).unwrap().bound, before.bound, "opening it changes nothing");
    assert!(marked(&mut u, "text/secondary"), "the variable in use is marked");
    assert!(!marked(&mut u, "text/primary"));
    // Picking another variable rebinds that paint and leaves the other one as it was.
    let other = nodes(&mut u)
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() == Role::RadioButton && n.label() == Some("text/primary"))
        .and_then(|n| n.bounds())
        .map(|b| pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
        .expect("the other variable's row");
    click(&mut u, other);
    let n = u.app.session.doc().unwrap().node(r).unwrap().clone();
    assert_eq!(n.bound.len(), 1, "one binding: {:?}", n.bound);
    assert_ne!(n.bound, before.bound, "the paint follows the picked variable");
    assert_eq!(n.fills[0], before.fills[0], "the fill below is left alone");
}

#[test]
fn the_keyboard_opens_the_picker_from_the_chip() {
    let (mut u, _) = bound_rect(1);
    let press = |u: &mut Ui, key| {
        let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        u.frame(vec![ev(true), ev(false)]);
    };
    // F6 goes to the Design panel, Tab walks its controls to the chip (named by its text), Enter opens it.
    u.frame(vec![Event::Key { key: Key::F6, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
    let mut reached = false;
    for _ in 0..200 {
        if crate::a11y::focused_name(&u.ctx) == "secondary" {
            reached = true;
            break;
        }
        press(&mut u, Key::Tab);
    }
    assert!(reached, "Tab reaches the chip");
    press(&mut u, Key::Enter);
    u.frame(vec![]);
    assert!(u.app.ui.style_picker.is_some(), "Enter on the chip opens the style picker");
    assert!(marked(&mut u, "text/secondary"));
}

#[test]
fn the_picker_opens_scrolled_to_the_variable_in_use() {
    let (mut u, _) = bound_rect(1);
    for i in 0..40 {
        u.app.run("style.create", json!({"type": "paint", "name": format!("Swatch {i:02}"), "value": "#00ff00"}));
    }
    let p = chip(&mut u, "text/secondary");
    click(&mut u, p);
    u.frame(vec![]);
    let (top, bottom, search) = row_under_search(&mut u, "text/secondary");
    assert!(top > search && bottom < search + 360.0, "the row in use is in view below the search field: {top}..{bottom}, search ends at {search}");
    assert!(marked(&mut u, "text/secondary"));
}

#[test]
fn the_chip_of_the_page_background_opens_the_variable_picker() {
    let mut s = Session::new();
    s.execute("variable.createCollection", &json!({"name": "Theme"})).unwrap();
    s.execute("variable.create", &json!({"collection": "Theme", "name": "canvas/base", "type": "color", "value": "#101010"})).unwrap();
    let v = s.execute("variable.create", &json!({"collection": "Theme", "name": "canvas/alt", "type": "color", "value": "#202020"})).unwrap();
    let page = s.page().unwrap();
    s.execute("variable.bind", &json!({"ids": [page], "field": "background", "variable": v["id"]})).unwrap();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let mut u = Ui::new(s);
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let p = chip(&mut u, "canvas/alt");
    click(&mut u, p);
    assert!(crate::variable_ui::picker_open(&u.ctx), "the variable picker opens");
    assert!(marked(&mut u, "canvas/alt"));
    assert!(!marked(&mut u, "canvas/base"));
}
