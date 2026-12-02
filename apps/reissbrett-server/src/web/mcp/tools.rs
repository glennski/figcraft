//! The tools only this server has: the account's files. They take the place of the standard
//! `open_file` and `save_file` (which name a path: there is no file system here) and
//! `sync_mappings` (a code repository: there is none).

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
}

impl AccountTools {
    pub fn new(account: Account, files: Arc<dyn AccountFiles>, local: SocketAddr, hello: String) -> AccountTools {
        AccountTools { account, files, local, hello }
    }

    fn mine(&self) -> Result<Vec<FileRef>, String> {
        self.files.list(&self.account.id)
    }

    fn list(&self) -> Result<ToolResult, String> {
        let files: Vec<Value> = self.mine()?.iter().map(file_json).collect();
        Ok(ToolResult::json(&json!({"files": files})))
    }

    fn create(&self, b: &mut dyn Backend, args: &Value) -> Result<ToolResult, String> {
        let name: String = string_arg(args, "name")?.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
        let name = name.trim();
        if name.is_empty() {
            return Err("`name` is empty".into());
        }
        let file = self.files.create(&self.account.id, name)?;
        self.open_file(b, &file)
    }

    fn open(&self, b: &mut dyn Backend, args: &Value) -> Result<ToolResult, String> {
        let wanted = string_arg(args, "file")?;
        // A file that isn't there and one that is someone else's look the same.
        let file =
            self.mine()?.into_iter().find(|f| f.id == wanted).ok_or_else(|| format!("no file `{wanted}` in this account (list_files has them)"))?;
        self.open_file(b, &file)
    }

    /// Join `file` (one of the account's) and wait until it is live in this session.
    fn open_file(&self, b: &mut dyn Backend, file: &FileRef) -> Result<ToolResult, String> {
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
        let document = front.and_then(|d| d.get("id")).cloned().unwrap_or(Value::Null);
        Ok(ToolResult::json(&json!({"file": file_json(file), "document": document, "live": true})))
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
            other => Err(format!("unknown tool `{other}`")),
        };
        r.unwrap_or_else(ToolResult::error)
    }

    fn instructions(&self) -> String {
        "This is Reißbrett on a server, signed in as one account: you can reach only that account's files (list_files, open_file, \
         create_file; changes are live for everyone who has the file open and are saved as you make them). There is no file system: \
         anything that names a path is refused, and exports come back as data (screenshot, export without a path). Network and \
         other sessions are off."
            .into()
    }
}
