//! `document` names an open file by its id or its path (RSB-100): an id sent as text, which
//! clients do, reaches the same file as the number.

use crate::common::Client;
use serde_json::json;

#[test]
fn an_id_sent_as_text_names_the_same_file_as_the_number() {
    let mut c = Client::new();
    let path = std::env::temp_dir().join(format!("reissbrett-doc-target-{}.figcraft", std::process::id()));
    let path = path.to_string_lossy().into_owned();
    c.ok("save_file", json!({"path": path}));
    let id = c.ok("open_file", json!({"path": path}))["document"]["id"].clone();
    assert!(id.is_u64(), "{id}");
    c.run("file.new", json!({}));

    // The new, empty file is in front. The call must land in the saved one, however `document` is spelled.
    for (spelling, document) in [("number", id.clone()), ("text", json!(id.to_string())), ("path", json!(path))] {
        let frame = c.ok("create_node", json!({"document": document, "type": "frame", "width": 10, "height": 10, "name": spelling}));
        assert!(frame["id"].is_u64(), "{spelling}: {frame}");
    }
    let saved = c.ok("inspect_document", json!({"document": id, "depth": 1}));
    assert_eq!(saved["pages"][0]["children"].as_array().map(Vec::len), Some(3), "{saved}");
    let front = c.ok("inspect_document", json!({"depth": 1}));
    assert!(front["pages"][0].get("children").is_none(), "the file in front is untouched: {front}");

    // Text that is neither an open file's path nor its id is still refused.
    let e = c.err("inspect_document", json!({"document": "7777"}));
    assert!(e.contains("no open document"), "{e}");
    let _ = std::fs::remove_file(&path);
}
