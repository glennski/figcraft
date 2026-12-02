//! A host's tools: added to the list, replacing a standard tool of the same name, hiding the ones
//! that mean nothing there, and saying what it is in `initialize`.

use reissbrett_mcp::{Backend, Extension, Server, ToolResult};
use serde_json::{Value, json};

struct Host;

impl Extension for Host {
    fn tools(&self) -> Vec<Value> {
        vec![
            json!({"name": "hello", "description": "Greets", "inputSchema": {"type": "object"}}),
            json!({"name": "open_file", "description": "Opens by id", "inputSchema": {"type": "object"}}),
        ]
    }

    fn removed(&self) -> &[&'static str] {
        &["save_file"]
    }

    fn call(&mut self, _: &mut dyn Backend, name: &str, args: &Value) -> ToolResult {
        ToolResult::text(format!("{name} {args}"))
    }

    fn instructions(&self) -> String {
        "You are on a host.".into()
    }
}

#[test]
fn a_host_adds_replaces_and_removes_tools() {
    let mut s = Server::headless().with_extension(Box::new(Host));
    let ask = |s: &mut Server, method: &str, params: Value| -> Value {
        let line = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
        serde_json::from_str(&s.handle_line(&line).unwrap()).unwrap()
    };
    let tools = ask(&mut s, "tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone();
    let named = |n: &str| tools.iter().filter(|t| t["name"] == n).count();
    assert_eq!((named("hello"), named("open_file"), named("save_file"), named("create_node")), (1, 1, 0, 1));
    let open = tools.iter().find(|t| t["name"] == "open_file").unwrap();
    assert_eq!(open["description"], "Opens by id", "the host's own, not the standard one");

    let r = ask(&mut s, "tools/call", json!({"name": "open_file", "arguments": {"file": "f1"}}));
    assert!(r["result"]["content"][0]["text"].as_str().unwrap().starts_with("open_file"), "{r}");
    let r = ask(&mut s, "tools/call", json!({"name": "save_file", "arguments": {}}));
    assert!(r["error"]["message"].as_str().unwrap().contains("unknown tool"), "{r}");
    let r = ask(&mut s, "tools/call", json!({"name": "create_node", "arguments": {"type": "rectangle"}}));
    assert_eq!(r["result"]["isError"], false, "the standard tools go on working: {r}");

    let hello = ask(&mut s, "initialize", json!({}))["result"]["instructions"].as_str().unwrap().to_string();
    assert!(hello.contains("You are on a host."), "{hello}");
}
