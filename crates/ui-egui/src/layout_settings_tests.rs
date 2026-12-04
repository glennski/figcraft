//! The auto layout's settings popover, off the gap row's dots button, driven through egui
//! headless: it edits only the layers it was opened for, and a new selection, another file or
//! another panel in front closes it.

use egui::accesskit::{Node, Role};
use egui::{Event, Key};
use reissbrett_doc::NodeId;
use reissbrett_engine::Session;
use serde_json::json;

use crate::component_swap_default_tests::{centre, click, tree};
use crate::layers_drag_tests::Ui;

const NAME: &str = "Layout settings";

fn id(v: serde_json::Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn label(n: &Node) -> String {
    n.label().or(n.value()).unwrap_or_default().to_string()
}

/// Two auto layout frames, the first selected.
fn two_frames() -> (Ui, NodeId, NodeId) {
    let mut s = Session::new();
    let mut frame = |x: u32| {
        let f = id(s.execute("frame.create", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap());
        s.execute("layout.add", &json!({"ids": [f]})).unwrap();
        f
    };
    let (a, b) = (frame(0), frame(300));
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let u = Ui::new(s);
    u.ctx.enable_accesskit();
    (u, a, b)
}

fn press(u: &mut Ui, key: Key) {
    let ev = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    u.frame(vec![ev(true), ev(false)]);
    u.frame(vec![]);
}

fn open(u: &mut Ui) {
    let nodes = tree(u);
    let dots = nodes.iter().find(|n| label(n) == NAME && n.bounds().is_some()).expect("the gap row's settings button");
    click(u, centre(dots));
    // The popover lays itself out on its first frame and shows on the next.
    u.frame(vec![]);
    u.frame(vec![]);
}

fn layout(u: &Ui, f: NodeId) -> reissbrett_doc::AutoLayout {
    u.app.session.doc().unwrap().node(f).unwrap().layout.clone().unwrap()
}

/// Click the popover's row `name` (a dropdown) and then its menu item `item`.
fn pick(u: &mut Ui, name: &str, item: &str) {
    let nodes = tree(u);
    let row = nodes.iter().find(|n| n.role() == Role::ComboBox && label(n) == name).unwrap_or_else(|| panic!("a {name} row"));
    click(u, centre(row));
    u.frame(vec![]);
    let nodes = tree(u);
    let it = nodes.iter().find(|n| label(n) == item && n.bounds().is_some()).unwrap_or_else(|| panic!("menu item {item}"));
    click(u, centre(it));
    u.frame(vec![]);
}

#[test]
fn the_button_toggles_the_popover_and_its_rows_edit_the_frame() {
    let (mut u, a, b) = two_frames();
    open(&mut u);
    assert!(u.app.ui.layout_settings.is_some(), "the dots button opens the settings");
    assert_eq!(u.app.ui.layout_settings.as_ref().unwrap().ids(), [a], "bound to the selection it opened for");
    assert!(layout(&u, a).strokes_included);
    pick(&mut u, "Strokes", "Excluded from layout");
    assert!(!layout(&u, a).strokes_included, "the row edits the frame");
    assert!(layout(&u, b).strokes_included, "and no other frame");
    pick(&mut u, "Canvas stacking", "First on top");
    assert!(layout(&u, a).reverse_z);
    assert!(u.app.ui.layout_settings.is_some(), "picking keeps it open");
    // Undo reverts the last change (one step each).
    u.app.run("edit.undo", json!({}));
    u.frame(vec![]);
    assert!(!layout(&u, a).reverse_z, "undo reverts the edit");
    // The button again toggles it shut.
    let nodes = tree(&mut u);
    let dots = nodes.iter().find(|n| label(n) == NAME && n.bounds().is_some()).expect("the button");
    click(&mut u, centre(dots));
    u.frame(vec![]);
    assert!(u.app.ui.layout_settings.is_none(), "the button toggles it shut");
}

#[test]
fn baselines_are_set_in_the_popover_and_not_in_the_panel() {
    let (mut u, a, _) = two_frames();
    u.app.run("node.set", json!({"ids": [a], "props": {"layout": "horizontal"}}));
    u.frame(vec![]);
    assert!(!tree(&mut u).iter().any(|n| label(n) == "Align text baselines"), "no baselines row in the panel");
    open(&mut u);
    let nodes = tree(&mut u);
    let cb = nodes.iter().find(|n| label(n) == "Align text baselines" && n.bounds().is_some()).expect("the popover's baselines row");
    click(&mut u, centre(cb));
    u.frame(vec![]);
    assert_eq!(layout(&u, a).cross_align, reissbrett_doc::CrossAlign::Baseline);
}

#[test]
fn a_new_selection_another_file_or_escape_closes_it() {
    let (mut u, a, b) = two_frames();
    open(&mut u);
    // Another auto layout frame selected by a command: the popover must not go on to edit it.
    u.app.run("select.set", json!({"ids": [b]}));
    u.frame(vec![]);
    assert!(u.app.ui.layout_settings.is_none(), "a new selection closes it");
    assert!(layout(&u, b).strokes_included && layout(&u, a).strokes_included, "and nothing was edited");
    // Escape closes it and keeps the selection.
    open(&mut u);
    assert!(u.app.ui.layout_settings.is_some());
    press(&mut u, Key::Escape);
    assert!(u.app.ui.layout_settings.is_none(), "Escape closes it");
    assert_eq!(u.app.session.selection(), [b], "and keeps the selection");
    // Another file in front.
    open(&mut u);
    assert!(u.app.ui.layout_settings.is_some());
    u.app.run("file.new", json!({}));
    u.frame(vec![]);
    assert!(u.app.ui.layout_settings.is_none(), "another document closes it");
}

#[test]
fn leaving_the_design_panel_closes_it() {
    let (mut u, ..) = two_frames();
    open(&mut u);
    assert!(u.app.ui.layout_settings.is_some());
    // The selection is gone: the panel no longer draws the button.
    u.app.run("select.set", json!({"ids": []}));
    u.frame(vec![]);
    assert!(u.app.ui.layout_settings.is_none());
}

#[test]
fn an_instance_keeps_the_baselines_settable_but_not_strokes_and_stacking() {
    let mut s = Session::new();
    let f = id(s.execute("frame.create", &json!({"x": 0, "y": 0, "width": 120, "height": 40})).unwrap());
    s.execute("layout.add", &json!({"ids": [f]})).unwrap();
    s.execute("node.set", &json!({"ids": [f], "props": {"layout": "horizontal"}})).unwrap();
    let c = id(s.execute("component.create", &json!({"ids": [f]})).unwrap());
    let inst = id(s.execute("instance.create", &json!({"component": c, "x": 300, "y": 0})).unwrap());
    s.execute("select.set", &json!({"ids": [inst]})).unwrap();
    let mut u = Ui::new(s);
    u.ctx.enable_accesskit();
    open(&mut u);
    assert!(u.app.ui.layout_settings.is_some(), "an instance opens the settings");
    let nodes = tree(&mut u);
    let cb = nodes.iter().find(|n| label(n) == "Align text baselines" && n.bounds().is_some()).expect("baselines row");
    click(&mut u, centre(cb));
    u.frame(vec![]);
    assert_eq!(layout(&u, inst).cross_align, reissbrett_doc::CrossAlign::Baseline, "the instance's own baselines");
    let nodes = tree(&mut u);
    let strokes = nodes.iter().find(|n| n.role() == Role::ComboBox && label(n) == "Strokes").expect("strokes row");
    assert!(strokes.is_disabled(), "strokes come from the main component");
}
