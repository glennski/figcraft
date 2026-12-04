use reissbrett_engine::Session;
use serde_json::{Value, json};

use crate::import_report::Report;
use crate::layers_drag_tests::Ui;

/// A saved file with text in `families` (the first two layers share the first family).
fn saved(name: &str, families: &[&str]) -> String {
    let mut s = Session::new();
    for (i, f) in families.iter().chain(families.first()).enumerate() {
        s.execute("text.create", &json!({"text": "Hamburgefonstiv", "x": 0, "y": 40 * i, "props": {"fontFamily": f}})).unwrap();
    }
    let path = std::env::temp_dir().join(format!("reissbrett-missing-fonts-{name}-{}.figcraft", std::process::id()));
    let path = path.to_string_lossy().into_owned();
    s.execute("file.saveAs", &json!({"path": path})).unwrap();
    path
}

/// The installed fonts are indexed, as the desktop app does at startup.
fn fonts_indexed() -> bool {
    reissbrett_text::scan_system_fonts();
    reissbrett_text::installed_fonts_known()
}

fn listed(u: &Ui) -> Value {
    u.app.inspect()["missingFonts"].clone()
}

#[test]
fn opening_a_file_lists_its_missing_fonts_and_not_the_installed_ones() {
    if !fonts_indexed() {
        eprintln!("skipped: system fonts opted out");
        return;
    }
    let installed = reissbrett_text::family_names().into_iter().next();
    let mut families = vec!["Reissbrett Missing UI"];
    families.extend(installed.as_deref());
    let path = saved("open", &families);
    let mut u = Ui::new(Session::new());
    // Programmatic opens (control channel, MCP, scripts) never open the window.
    u.app.run("file.open", json!({"path": path}));
    u.frame(vec![]);
    assert_eq!(listed(&u), Value::Null);
    u.app.run("file.close", json!({}));

    u.app.run_user("file.open", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    u.frame(vec![]);
    assert_eq!(
        listed(&u),
        json!({"families": [{"family": "Reissbrett Missing UI", "layers": 2, "source": null}], "indexing": false, "consent": null})
    );
    u.frame(vec![]);
    let shown = u.frame_output(vec![]).shapes;
    assert!(crate::import_report_tests::shown_texts(shown).iter().any(|t| t == "2 text layers"));

    // It goes with its file.
    u.app.run("file.close", json!({}));
    u.frame(vec![]);
    assert_eq!(listed(&u), Value::Null);
}

#[test]
fn a_file_without_missing_fonts_opens_no_window() {
    if !fonts_indexed() {
        eprintln!("skipped: system fonts opted out");
        return;
    }
    let Some(installed) = reissbrett_text::family_names().into_iter().next() else {
        eprintln!("skipped: no fonts on this machine");
        return;
    };
    let path = saved("clean", &[&installed]);
    let mut u = Ui::new(Session::new());
    u.app.run_user("file.open", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    u.frame(vec![]);
    assert_eq!(listed(&u), Value::Null);
    assert!(u.app.ui.font_checks.is_empty(), "the check ran");
}

#[test]
fn it_waits_for_the_import_report_to_close() {
    if !fonts_indexed() {
        eprintln!("skipped: system fonts opted out");
        return;
    }
    let path = saved("report", &["Reissbrett Missing Report"]);
    let mut u = Ui::new(Session::new());
    u.app.run_user("file.open", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    let mut report =
        Report::from_result("file.open", &json!({}), &json!({"warnings": ["Synthetic note"], "summary": {"name": "Synthetic"}})).unwrap();
    report.uid = u.app.session.ds().unwrap().uid;
    u.app.ui.import_report = Some(report);
    u.frame(vec![]);
    assert_eq!(listed(&u), Value::Null, "the import report comes first");
    u.app.ui.import_report = None;
    u.frame(vec![]);
    assert_eq!(listed(&u)["families"][0]["family"], "Reissbrett Missing Report");
}

#[test]
fn text_menu_shows_the_window_for_the_file_in_front_even_with_nothing_missing() {
    assert!(fonts_indexed());
    let mut u = Ui::new(Session::new());
    assert!(u.app.run("text.missingFonts", json!({})).is_some());
    assert_eq!(listed(&u), json!({"families": [], "indexing": false, "consent": null}));
    u.frame(vec![]);
    let shown = u.frame_output(vec![]).shapes;
    assert!(crate::import_report_tests::shown_texts(shown).iter().any(|t| t == "All the fonts this file uses are installed"));
    let escape =
        vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }];
    u.frame(escape);
    assert_eq!(listed(&u), Value::Null, "Escape closes it");
}

#[test]
fn asked_for_before_the_fonts_are_indexed_it_lists_them_once_they_are() {
    assert!(fonts_indexed());
    let path = saved("indexing", &["Reissbrett Missing Indexing"]);
    let mut u = Ui::new(Session::new());
    u.app.run("file.open", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    // As Text ▸ Missing fonts leaves it while the startup scan is still running.
    let uid = u.app.session.ds().unwrap().uid;
    u.app.ui.missing_fonts = Some(crate::missing_fonts::Shown::new(uid, Vec::new(), true));
    u.frame(vec![]);
    assert_eq!(
        listed(&u),
        json!({"families": [{"family": "Reissbrett Missing Indexing", "layers": 2, "source": null}], "indexing": false, "consent": null})
    );
}

#[test]
fn placing_images_or_clearing_recents_does_not_bring_it_back() {
    assert!(fonts_indexed());
    let path = saved("place", &["Reissbrett Missing Place"]);
    let svg = std::env::temp_dir().join(format!("reissbrett-missing-fonts-place-{}.svg", std::process::id()));
    std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#).unwrap();
    let mut u = Ui::new(Session::new());
    u.app.run_user("file.open", json!({"path": path}));
    u.frame(vec![]);
    assert_eq!(listed(&u)["families"][0]["family"], "Reissbrett Missing Place");
    u.app.ui.missing_fonts = None;
    // A placed SVG, the same file opened again (it only comes to the front), Clear recent.
    assert!(u.app.run_user("file.import", json!({"path": svg.to_string_lossy()})).is_some());
    assert!(u.app.run_user("file.open", json!({"path": path})).is_some());
    u.app.run_user("file.openRecent", json!({"clear": true}));
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_file(&svg).unwrap();
    u.frame(vec![]);
    assert!(u.app.ui.font_checks.is_empty());
    assert_eq!(listed(&u), Value::Null);
}

/// The middle of the button labelled `label` in the window, from the AccessKit tree.
pub(crate) fn click_button(u: &mut Ui, label: &str) {
    u.ctx.enable_accesskit();
    u.frame(vec![]);
    let update = u.frame_output(vec![]).platform_output.accesskit_update.expect("an AccessKit update");
    let node = update.nodes.iter().map(|(_, n)| n).find(|n| n.label() == Some(label)).unwrap_or_else(|| panic!("no {label:?} button"));
    let b = node.bounds().unwrap();
    let at = egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32);
    u.button(at, true);
    u.button(at, false);
    u.frame(vec![]);
}

#[test]
fn a_family_the_font_store_has_offers_download_and_asks_before_any_download() {
    // A store folder of the tests' own, where downloading was never turned on.
    reissbrett_engine::fonts::download::use_store_dir(std::env::temp_dir().join(format!("reissbrett-ui-font-store-{}", std::process::id())));
    assert!(fonts_indexed());
    let Some(store) = ["Lato", "Merriweather"].into_iter().find(|f| !reissbrett_text::has_family(f)) else {
        eprintln!("skipped: these fonts are installed");
        return;
    };
    let path = saved("download", &["Reissbrett Missing Download", store]);
    let mut u = Ui::new(Session::new());
    u.app.run_user("file.open", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    u.frame(vec![]);
    // By name, whatever the case: the store's family comes before the made-up one.
    assert_eq!(
        listed(&u)["families"],
        json!([{"family": store, "layers": 1, "source": "Google Fonts"}, {"family": "Reissbrett Missing Download", "layers": 2, "source": null}])
    );
    let shown = crate::import_report_tests::shown_texts(u.frame_output(vec![]).shapes);
    assert_eq!(shown.iter().filter(|t| *t == "Download").count(), 1, "only the family the store has: {shown:?}");

    click_button(&mut u, "Download");
    assert_eq!(listed(&u)["consent"], store, "downloading is off: the user is asked first");
    let shown = crate::import_report_tests::shown_texts(u.frame_output(vec![]).shapes);
    assert!(shown.iter().any(|t| t == "Allow downloading fonts?"), "{shown:?}");
    assert!(reissbrett_engine::fonts::downloads().is_empty(), "nothing downloads before the user allows it");

    click_button(&mut u, "Not now");
    assert_eq!(listed(&u)["consent"], Value::Null);
    assert!(!reissbrett_engine::fonts::downloads_allowed() && reissbrett_engine::fonts::downloads().is_empty());
}

#[test]
fn picking_a_font_the_store_has_opens_the_window_on_its_download() {
    reissbrett_engine::fonts::download::use_store_dir(std::env::temp_dir().join(format!("reissbrett-ui-font-store-{}", std::process::id())));
    assert!(fonts_indexed());
    let Some(store) = ["Bungee Shade", "Merriweather", "Lato"].into_iter().find(|f| !reissbrett_text::has_family(f)) else {
        eprintln!("skipped: these fonts are installed");
        return;
    };
    let mut u = Ui::new(Session::new());
    u.app.run("text.create", json!({"text": "Hamburgefonstiv", "props": {"fontFamily": "Reissbrett Missing Pick"}}));
    // A family the store doesn't have, or one that is installed, opens nothing.
    crate::missing_fonts::fetch(&mut u.app, "Reissbrett Missing Pick");
    if let Some(installed) = reissbrett_text::family_names().first() {
        crate::missing_fonts::fetch(&mut u.app, installed);
    }
    assert_eq!(listed(&u), Value::Null);

    u.app.run("text.style", json!({"fontFamily": store}));
    crate::missing_fonts::fetch(&mut u.app, store);
    assert_eq!(listed(&u)["consent"], store, "downloading is off: the user is asked first");
    assert!(listed(&u)["families"].as_array().unwrap().iter().any(|f| f["family"] == store));
    assert!(reissbrett_engine::fonts::downloads().is_empty(), "nothing downloads before the user allows it");
}

/// The family of the first text layer of the open file.
fn first_text_family(u: &Ui) -> String {
    use reissbrett_doc::NodeKind;
    let doc = &u.app.session.ds().unwrap().doc;
    doc.nodes()
        .find_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.style.font_family.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn replace_runs_font_replace_and_the_family_stays_listed_as_missing() {
    if !fonts_indexed() {
        eprintln!("skipped: system fonts opted out");
        return;
    }
    let Some(with) = reissbrett_text::family_names().into_iter().next() else {
        eprintln!("skipped: no fonts on this machine");
        return;
    };
    let path = saved("replace", &["Reissbrett Missing Replace"]);
    let mut u = Ui::new(Session::new());
    u.app.run_user("file.open", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    u.frame(vec![]);
    assert_eq!(listed(&u)["families"][0]["family"], "Reissbrett Missing Replace");

    // Nothing is chosen yet: Replace does nothing.
    click_button(&mut u, "Replace");
    assert_eq!(first_text_family(&u), "Reissbrett Missing Replace");

    u.app.ui.missing_fonts.as_mut().unwrap().choice.insert("reissbrett missing replace".into(), with.clone());
    click_button(&mut u, "Replace");
    assert_eq!(first_text_family(&u), with, "the file's text uses the replacement");
    let shown = listed(&u);
    assert_eq!(shown["families"][0]["family"], "Reissbrett Missing Replace", "it stays listed as missing: {shown}");
    assert_eq!(shown["replaced"][0]["with"], json!(with));
    assert_eq!(shown["choice"], Value::Null, "the choice was used");

    // One undo step takes it back; the window can simply be closed.
    u.app.run("edit.undo", json!({}));
    assert_eq!(first_text_family(&u), "Reissbrett Missing Replace");
    click_button(&mut u, "Close");
    assert_eq!(listed(&u), Value::Null);
    assert_eq!(first_text_family(&u), "Reissbrett Missing Replace", "closing changes nothing");
}

#[test]
fn a_replaced_family_that_is_installed_now_can_be_used_again_on_its_layers() {
    if !fonts_indexed() {
        eprintln!("skipped: system fonts opted out");
        return;
    }
    let names = reissbrett_text::family_names();
    let [original, stand_in, ..] = names.as_slice() else {
        eprintln!("skipped: fewer than two fonts on this machine");
        return;
    };
    let path = saved("again", &[stand_in]);
    let mut u = Ui::new(Session::new());
    u.app.run("file.open", json!({"path": path}));
    std::fs::remove_file(&path).unwrap();
    let uid = u.app.session.ds().unwrap().uid;
    let layers = u.app.session.ds().unwrap().doc.nodes().filter(|n| matches!(n.kind, reissbrett_doc::NodeKind::Text(_))).map(|n| n.id).collect();
    // As if `original` was missing and replaced by `stand_in`, and has been downloaded since.
    let mut shown = crate::missing_fonts::Shown::new(uid, Vec::new(), false);
    shown.replaced.push(crate::missing_fonts::Replacement { family: original.clone(), with: stand_in.clone(), layers });
    u.app.ui.missing_fonts = Some(shown);
    u.app.run("text.missingFonts", json!({}));
    u.frame(vec![]);
    assert_eq!(listed(&u)["families"][0]["family"], json!(original), "still listed");

    click_button(&mut u, &format!("Use {original} again"));
    assert_eq!(first_text_family(&u), *original, "its layers use it again");
    assert_eq!(listed(&u)["replaced"], Value::Null);
}
