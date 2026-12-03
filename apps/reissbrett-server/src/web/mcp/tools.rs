//! The tools only this server has: the account's files. They take the place of the standard
//! `open_file` and `save_file` (which name a path: there is no file system here) and
//! `sync_mappings` (a code repository: there is none).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reissbrett_mcp::{Backend, Extension, ToolResult};
use serde_json::{Value, json};

use super::{AccountFiles, FileRef};
use crate::accounts::Account;

/// How long opening a file waits for the live session to be up.
const JOIN: Duration = Duration::from_secs(20);
/// Longest file name taken.
const MAX_NAME: usize = 120;

pub struct AccountTools {
    account: Account,
    files: Arc<dyn AccountFiles>,
    local: SocketAddr,
    hello: String,
    /// The account's files this workspace has open: file id → the engine's document id.
    open: HashMap<String, u64>,
}

impl AccountTools {
    pub fn new(account: Account, files: Arc<dyn AccountFiles>, local: SocketAddr, hello: String) -> AccountTools {
        AccountTools { account, files, local, hello, open: HashMap::new() }
    }

    fn mine(&self) -> Result<Vec<FileRef>, String> {
        self.files.list(&self.account.id)
    }

    fn list(&self) -> Result<ToolResult, String> {
        let files: Vec<Value> = self.mine()?.iter().map(file_json).collect();
        Ok(ToolResult::json(&json!({"files": files})))
    }

    fn create(&mut self, b: &mut dyn Backend, args: &Value) -> Result<ToolResult, String> {
        let name: String = string_arg(args, "name")?.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
        let name = name.trim();
        if name.is_empty() {
            return Err("`name` is empty".into());
        }
        let file = self.files.create(&self.account.id, name)?;
        self.open_file(b, &file)
    }

    fn open(&mut self, b: &mut dyn Backend, args: &Value) -> Result<ToolResult, String> {
        let file = self.file_of(string_arg(args, "file")?)?;
        self.open_file(b, &file)
    }

    /// One of the account's files by id. A file that isn't there and one that is someone else's
    /// look the same.
    fn file_of(&self, wanted: &str) -> Result<FileRef, String> {
        self.mine()?.into_iter().find(|f| f.id == wanted).ok_or_else(|| format!("no file `{wanted}` in this account (list_files has them)"))
    }

    /// `file` open in this workspace and in front, joining it first when it isn't open.
    fn open_file(&mut self, b: &mut dyn Backend, file: &FileRef) -> Result<ToolResult, String> {
        let (document, reused) = self.ensure_open(b, file)?;
        let docs = run(b, "doc.list", json!({}))?;
        if let Some(i) =
            docs.as_array().and_then(|d| d.iter().find(|x| x.get("id").and_then(Value::as_u64) == Some(document))).and_then(|x| x.get("index"))
        {
            run(b, "doc.switch", json!({"index": i}))?;
        }
        Ok(ToolResult::json(&json!({"file": file_json(file), "document": document, "live": true, "reused": reused})))
    }

    /// The engine's document for `file`: the one already open here, or a new live join. The file in
    /// front changes only when a join makes a new one.
    fn ensure_open(&mut self, b: &mut dyn Backend, file: &FileRef) -> Result<(u64, bool), String> {
        if let Some(&document) = self.open.get(&file.id) {
            let docs = run(b, "doc.list", json!({}))?;
            if docs.as_array().is_some_and(|d| d.iter().any(|x| x.get("id").and_then(Value::as_u64) == Some(document))) {
                return Ok((document, true));
            }
            self.open.remove(&file.id);
        }
        let document = self.join(b, file)?;
        self.open.insert(file.id.clone(), document);
        Ok((document, false))
    }

    /// Join `file` (one of the account's) and wait until it is live in this session: its document.
    fn join(&self, b: &mut dyn Backend, file: &FileRef) -> Result<u64, String> {
        let link = self.files.link(&self.account, &file.id, self.local, &self.hello)?;
        let joined = run(b, "collab.join", json!({"link": link}))?;
        let session = joined.get("session").and_then(Value::as_u64).ok_or("the join didn't start")?;
        let started = Instant::now();
        loop {
            let peers = run(b, "collab.peers", json!({}))?;
            let mine = peers
                .get("sessions")
                .and_then(Value::as_array)
                .and_then(|s| s.iter().find(|x| x.get("session").and_then(Value::as_u64) == Some(session)));
            match mine.and_then(|s| s.get("status").and_then(Value::as_str)) {
                Some("live") => break,
                Some("failed") => {
                    let why = mine.and_then(|s| s.get("reason")).and_then(Value::as_str).unwrap_or("the server refused");
                    return Err(format!("couldn't open `{}`: {why}", file.name));
                }
                _ if started.elapsed() > JOIN => return Err(format!("couldn't open `{}` in time: try again", file.name)),
                _ => std::thread::sleep(Duration::from_millis(25)),
            }
        }
        let docs = run(b, "doc.list", json!({}))?;
        let front = docs.as_array().and_then(|d| d.iter().find(|x| x.get("active").and_then(Value::as_bool) == Some(true)));
        front.and_then(|d| d.get("id")).and_then(Value::as_u64).ok_or_else(|| "the opened file has no document".to_string())
    }

    /// Leave `file` and close its tab here; the file itself is untouched on the server.
    fn close(&mut self, b: &mut dyn Backend, args: &Value) -> Result<ToolResult, String> {
        let file = self.file_of(string_arg(args, "file")?)?;
        let Some(document) = self.open.remove(&file.id) else {
            return Ok(ToolResult::json(&json!({"file": file_json(&file), "closed": false, "reason": "it wasn't open"})));
        };
        let docs = run(b, "doc.list", json!({}))?;
        let index = docs
            .as_array()
            .and_then(|d| d.iter().find(|x| x.get("id").and_then(Value::as_u64) == Some(document)))
            .and_then(|x| x.get("index"))
            .cloned();
        let closed = index.is_some();
        if let Some(i) = index {
            run(b, "file.close", json!({"index": i, "force": true}))?;
        }
        Ok(ToolResult::json(&json!({"file": file_json(&file), "closed": closed})))
    }

    /// What this workspace holds: the account and the files it has open.
    fn status(&mut self, b: &mut dyn Backend) -> Result<ToolResult, String> {
        let docs = run(b, "doc.list", json!({}))?;
        let docs = docs.as_array().cloned().unwrap_or_default();
        // A file whose tab is gone is no longer open.
        self.open.retain(|_, d| docs.iter().any(|x| x.get("id").and_then(Value::as_u64) == Some(*d)));
        let names: HashMap<String, String> = self.mine()?.into_iter().map(|f| (f.id, f.name)).collect();
        let mut open: Vec<Value> = self
            .open
            .iter()
            .map(|(file, document)| {
                let front = docs
                    .iter()
                    .any(|x| x.get("id").and_then(Value::as_u64) == Some(*document) && x.get("active").and_then(Value::as_bool) == Some(true));
                json!({"file": file, "name": names.get(file), "document": document, "live": true, "front": front})
            })
            .collect();
        open.sort_by_key(|o| o["file"].as_str().unwrap_or_default().to_string());
        Ok(ToolResult::json(&json!({"account": self.account.name, "open": open})))
    }
}

fn file_json(f: &FileRef) -> Value {
    json!({"id": f.id, "name": f.name, "bytes": f.bytes, "updated": f.updated})
}

fn string_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key).and_then(Value::as_str).ok_or_else(|| format!("`{key}` is required (a string)"))
}

/// A command, as the engine runs it.
fn run(b: &mut dyn Backend, command: &str, params: Value) -> Result<Value, String> {
    b.call("engine.execute", json!({"command": command, "params": params}))
}

fn definition(name: &str, title: &str, description: &str, properties: Value, required: &[&str], read_only: bool) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required},
        "annotations": {"title": title, "readOnlyHint": read_only, "destructiveHint": false, "openWorldHint": false},
    })
}

impl Extension for AccountTools {
    fn tools(&self) -> Vec<Value> {
        vec![
            definition(
                "list_files",
                "List files",
                "The files in the signed-in account: {files: [{id, name, bytes, updated}]}. Open one with open_file.",
                json!({}),
                &[],
                true,
            ),
            definition(
                "create_file",
                "Create file",
                "Make a new, empty file in the account and open it (like open_file). The people who have the file open see it appear.",
                json!({"name": {"type": "string", "description": "The file's name"}}),
                &["name"],
                false,
            ),
            definition(
                "open_file",
                "Open file",
                "Open one of the account's files (an `id` from list_files) as the file in front. It is a live session: whoever has it open in the browser sees your edits as you make them, and you see theirs. Returns the file and its `document` id for the tools that take one. There are no paths on this server: files are saved as you edit, and exports (export, screenshot) come back as data.",
                json!({"file": {"type": "string", "description": "A file id from list_files"}}),
                &["file"],
                false,
            ),
            definition(
                "close_file",
                "Close file",
                "Leave one of the account's files this workspace has open and close its tab here. The file stays as it is on the server. Files stay open between calls on their own: close one only to let go of it.",
                json!({"file": {"type": "string", "description": "A file id from list_files"}}),
                &["file"],
                false,
            ),
            definition(
                "workspace_status",
                "Workspace status",
                "Which account this is and which files this workspace has open ({account, open: [{file, name, document, live, front}]}). The workspace belongs to your app, not to one connection: it keeps its open files across calls and reconnects until it has been idle for half an hour, so a new connection finds them as you left them. Read this when a call says a file isn't open.",
                json!({}),
                &[],
                true,
            ),
        ]
    }

    fn removed(&self) -> &[&'static str] {
        &["save_file", "sync_mappings"]
    }

    fn call(&mut self, backend: &mut dyn Backend, name: &str, args: &Value) -> ToolResult {
        let r = match name {
            "list_files" => self.list(),
            "create_file" => self.create(backend, args),
            "open_file" => self.open(backend, args),
            "close_file" => self.close(backend, args),
            "workspace_status" => self.status(backend),
            other => Err(format!("unknown tool `{other}`")),
        };
        r.unwrap_or_else(ToolResult::error)
    }

    fn file_schema(&self) -> Option<Value> {
        Some(
            json!({"type": "string", "description": "The account's file to act on: an `id` from list_files. The server opens it when it isn't open (live, as open_file does) and acts on it whether or not it is in front. Name it in every call: it needs no earlier open_file, and it works the same after a reconnect. Use this in place of `document`"}),
        )
    }

    fn document_of(&mut self, backend: &mut dyn Backend, file: &str) -> Result<Value, String> {
        let file = self.file_of(file)?;
        let (document, _) = self.ensure_open(backend, &file)?;
        Ok(json!(document))
    }

    fn instructions(&self) -> String {
        "This is Reißbrett on a server, signed in as one account: you can reach only that account's files (list_files, open_file, \
         create_file; changes are live for everyone who has the file open and are saved as you make them). Pass `file` (an id from \
         list_files) to any tool that acts on a file: it opens the file when needed, so it works after a reconnect too (workspace_status \
         shows what is open; the workspace belongs to your app, not to one connection). There is no file system: \
         anything that names a path is refused, and exports come back as data (screenshot, export without a path). Network and \
         other sessions are off."
            .into()
    }
}
