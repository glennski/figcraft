//! `outputSchema` of the read tools (MCP 2025-06-18): the JSON each one returns, so a client that
//! wraps tools as typed functions (Code Mode, programmatic tool calling) need not guess the shape.
//! Only the stable keys are described; every object allows more, because `fields` and `outline`
//! change which layer keys appear and new keys are added without a version change.

use serde_json::{Value, json};

/// The tools whose result is also returned as `structuredContent`, with their schemas.
pub const OUTPUT_TOOLS: &[&str] = &["list_commands", "inspect_document", "get_node", "design_context", "inspect_ui"];

fn object_of(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

fn node_ref() -> Value {
    json!({"type": "integer", "description": "The layer's id"})
}

/// The schema for tool `name`, if it has one.
pub fn output_schema(name: &str) -> Option<Value> {
    Some(match name {
        "list_commands" => object_of(
            json!({"commands": {"type": "array", "description": "The commands that match, in registry order", "items": object_of(json!({
                "id": {"type": "string", "description": "Pass to run_command"},
                "label": {"type": "string"},
                "menu": {"type": ["string", "null"], "description": "Menu path, null when the command has no menu item"},
                "shortcut": {"type": ["string", "null"]},
                "undoable": {"type": "boolean"},
                "params": {"type": "string", "description": "Parameter description; absent with brief"},
            }), &["id", "label"])}}),
            &["commands"],
        ),
        "inspect_document" => object_of(
            json!({
                "id": {"type": "integer", "description": "The document id: pass it as `document` to act on this file"},
                "name": {"type": "string"},
                "kind": {"type": "string"},
                "path": {"type": ["string", "null"], "description": "Where the file is on disk; null until it has been saved"},
                "currentPage": node_ref(),
                "dirty": {"type": "boolean"},
                "colorProfile": {"type": "string"},
                "images": {"type": "integer"},
                "variables": {"type": "integer"},
                "pages": {"type": "array", "items": object_of(json!({
                    "id": node_ref(),
                    "name": {"type": "string"},
                    "type": {"type": "string"},
                    "background": {"type": "string"},
                    "children": {"type": "array", "items": {"type": "object"}},
                }), &["id"])},
                "selection": {"type": "array", "items": {"type": "integer"}},
                "styles": {"type": "array"},
                "history": object_of(json!({"undo": {"type": "array", "items": {"type": "string"}}, "redo": {"type": "integer"}}), &[]),
                "truncated": {"type": "object", "description": "Present when the tree was cut to fit maxBytes: says what was asked, what is shown and how to read the rest"},
            }),
            &["id", "pages"],
        ),
        "get_node" => object_of(
            json!({
                "id": node_ref(),
                "name": {"type": "string"},
                "type": {"type": "string"},
                "x": {"type": "number"}, "y": {"type": "number"}, "width": {"type": "number"}, "height": {"type": "number"},
                "children": {"type": "array", "items": {"type": "object"}},
                "childCount": {"type": "integer"},
                "truncated": {"type": "object", "description": "Present when depth or a window over the children was applied: includes the offset to ask for next"},
            }),
            &["id"],
        ),
        "design_context" => object_of(
            json!({
                "version": {"type": "integer"},
                "document": object_of(json!({"name": {"type": "string"}, "page": object_of(json!({"id": node_ref(), "name": {"type": "string"}}), &[]), "colorProfile": {"type": "string"}}), &[]),
                "target": object_of(json!({"source": {"type": "string", "enum": ["selection", "ids", "page", "document"]}, "ids": {"type": "array", "items": {"type": "integer"}}, "layers": {"type": "integer"}}), &["source"]),
                "nodes": {"type": "array", "items": {"type": "object"}},
                "variables": {"type": "object"},
                "styles": {"type": "object"},
                "components": {"type": "object"},
                "fonts": {"type": "array", "items": {"type": "object"}},
                "assets": {"type": ["object", "array"]},
                "responsive": {"type": "object"},
                "missing": {"type": "array", "items": object_of(json!({"what": {"type": "string"}, "why": {"type": "string"}}), &[])},
                "truncated": {"type": "object"},
            }),
            &["target", "nodes"],
        ),
        "inspect_ui" => object_of(
            json!({
                "windows": {"type": "array", "description": "Attached app only: the app's windows", "items": {"type": "object"}},
                "backend": {"type": "string", "description": "Headless only"},
            }),
            &[],
        ),
        _ => return None,
    })
}

/// `structuredContent` for a finished call: the first text block parsed, when it is a JSON object.
pub fn structured(name: &str, first_text: &str) -> Option<Value> {
    if !OUTPUT_TOOLS.contains(&name) {
        return None;
    }
    serde_json::from_str::<Value>(first_text).ok().filter(Value::is_object)
}
