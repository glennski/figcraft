//! The read tools declare an `outputSchema` and return their result as `structuredContent` too
//! (RSB-104); what they return validates against their own schema.

use crate::common::Client;
use serde_json::{Value, json};

const READ_TOOLS: [&str; 5] = ["list_commands", "inspect_document", "get_node", "design_context", "inspect_ui"];

/// The subset of JSON Schema the output schemas use: type, enum, properties, required, items.
fn check(schema: &Value, v: &Value, at: &str) -> Result<(), String> {
    if let Some(t) = schema.get("type") {
        let types: Vec<&str> = match t {
            Value::String(s) => vec![s.as_str()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        let ok = types.iter().any(|t| match *t {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "integer" => v.is_i64() || v.is_u64(),
            "number" => v.is_number(),
            "boolean" => v.is_boolean(),
            "null" => v.is_null(),
            _ => true,
        });
        if !ok {
            return Err(format!("{at}: {v} is not {types:?}"));
        }
    }
    if let Some(e) = schema.get("enum").and_then(Value::as_array)
        && !e.contains(v)
    {
        return Err(format!("{at}: {v} is not one of {e:?}"));
    }
    if let (Some(props), Some(obj)) = (schema.get("properties").and_then(Value::as_object), v.as_object()) {
        for (k, sub) in props {
            if let Some(x) = obj.get(k) {
                check(sub, x, &format!("{at}.{k}"))?;
            }
        }
    }
    if let (Some(req), Some(obj)) = (schema.get("required").and_then(Value::as_array), v.as_object()) {
        for k in req.iter().filter_map(Value::as_str) {
            if !obj.contains_key(k) {
                return Err(format!("{at}: missing `{k}`"));
            }
        }
    }
    if let (Some(items), Some(arr)) = (schema.get("items"), v.as_array()) {
        for (i, x) in arr.iter().enumerate() {
            check(items, x, &format!("{at}[{i}]"))?;
        }
    }
    Ok(())
}

fn schemas(c: &mut Client) -> Vec<Value> {
    c.rpc("tools/list", json!({}))["result"]["tools"].as_array().unwrap().clone()
}

#[test]
fn only_the_read_tools_declare_an_output_schema() {
    let mut c = Client::new();
    for t in schemas(&mut c) {
        let name = t["name"].as_str().unwrap();
        assert_eq!(t.get("outputSchema").is_some(), READ_TOOLS.contains(&name), "{name}");
        if let Some(s) = t.get("outputSchema") {
            assert_eq!(s["type"], "object", "{name}: the root of an outputSchema is an object");
        }
    }
}

#[test]
fn results_validate_against_their_own_schema_and_keep_the_text_block() {
    let mut c = Client::new();
    let frame = c.create(json!({"type": "frame", "x": 0, "y": 0, "width": 200, "height": 100, "name": "Card"}));
    c.create(json!({"type": "text", "parent": frame, "text": "Hello", "x": 10, "y": 10}));
    let list = schemas(&mut c);
    let schema = |name: &str| list.iter().find(|t| t["name"] == name).unwrap()["outputSchema"].clone();
    let calls = [
        ("list_commands", json!({"filter": "align"})),
        ("list_commands", json!({"brief": true})),
        ("list_commands", json!({"filter": "no such command anywhere"})),
        ("inspect_document", json!({})),
        ("inspect_document", json!({"allPages": true, "depth": 8})),
        ("inspect_document", json!({"outline": true})),
        ("inspect_document", json!({"fields": []})),
        ("inspect_document", json!({"maxBytes": 1024})),
        ("get_node", json!({"id": frame, "depth": 2})),
        ("get_node", json!({"id": frame, "fields": ["name"]})),
        ("design_context", json!({"ids": [frame]})),
        ("design_context", json!({"scope": "page"})),
        ("inspect_ui", json!({})),
    ];
    for (tool, args) in calls {
        let r = c.call(tool, args.clone());
        assert_eq!(r["isError"], false, "{tool} {args}: {r}");
        assert_eq!(r["content"][0]["type"], "text", "{tool}: the text block stays for clients without structuredContent");
        let s = &r["structuredContent"];
        assert!(s.is_object(), "{tool} {args}: no structuredContent in {r}");
        if let Err(e) = check(&schema(tool), s, "$") {
            panic!("{tool} {args} does not match its outputSchema: {e}\n{s}");
        }
    }
    // The commands that match the filter are the ones the text lists.
    let r = c.call("list_commands", json!({"filter": "align.left"}));
    assert!(r["structuredContent"]["commands"].as_array().unwrap().iter().any(|x| x["id"] == "align.left"));
    // Writing tools and errors carry none.
    assert!(c.call("run_command", json!({"command": "edit.undo"}))["structuredContent"].is_null());
    assert!(c.call("get_node", json!({"id": 999999}))["structuredContent"].is_null());
}
