//! `login`, `logout`, `whoami` and `files`: the CLI signed in to a reissbrett-server account
//! (`docs/cli.md`). The sign-in is a device code (RFC 8628): nothing here needs a browser on this
//! machine, so it works in a container. Only the refresh token is kept, in a file of its own (not
//! the desktop app's, so the two never fight over a token the server rotates).

use std::cell::RefCell;
use std::path::PathBuf;

use reissbrett_collab_net::account::{Accounts, DeviceCode};
use reissbrett_collab_net::remote::Remote;
use reissbrett_engine::account::{AccountInfo, AccountReq};
use reissbrett_engine::live::{FilesReply, FilesReq};
use serde_json::{Value, json};

use crate::args::{FilesCommand, FilesCreateArgs, FilesListArgs, FilesRunArgs, LoginArgs, WhoamiArgs};
use crate::{CliError, CliResult, Io, confined, files as docs, live};

/// The file the sign-in is kept in: `REISSBRETT_CLI_ACCOUNT_FILE`, else `cli-account.json` in the
/// settings folder (`REISSBRETT_CONFIG_DIR` moves that).
fn store_path() -> CliResult<PathBuf> {
    if let Some(p) = std::env::var_os("REISSBRETT_CLI_ACCOUNT_FILE").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    live::settings_dir()
        .map(|d| d.join("cli-account.json"))
        .ok_or_else(|| CliError::Failed("no settings folder to keep the sign-in in: set REISSBRETT_CLI_ACCOUNT_FILE or REISSBRETT_CONFIG_DIR".into()))
}

fn accounts() -> CliResult<Accounts> {
    Ok(Accounts::new(Some(store_path()?), None))
}

/// The account when this computer has a sign-in, else the way to get one.
fn signed_in() -> CliResult<(Accounts, AccountInfo)> {
    let a = accounts()?;
    let info = a.info().ok_or_else(|| CliError::Failed("not signed in: run `reissbrett-cli login SERVER`".into()))?;
    Ok((a, info))
}

fn account_json(i: &AccountInfo) -> Value {
    json!({"server": i.server, "id": i.id, "name": i.name, "email": i.email, "files": i.files})
}

pub(crate) fn login(a: &LoginArgs, io: &mut Io) -> CliResult<i32> {
    let accounts = accounts()?;
    // The code goes to the diagnostics stream, so `--json` and pipes get only the result.
    let err = RefCell::new(&mut *io.err);
    let show = |c: &DeviceCode| {
        let mut e = err.borrow_mut();
        drop(writeln!(e, "To sign in, open {} on any device and enter the code\n\n    {}\n", c.verification_uri, c.user_code));
        drop(writeln!(e, "or open {} directly. Waiting for you to allow it (up to {} minutes)…", c.verification_uri_complete, c.expires_in / 60));
    };
    let info = accounts
        .sign_in_device(&a.server, &show, &|| false, None)
        .map_err(CliError::Failed)?
        .ok_or_else(|| CliError::Failed("the sign-in gave no account".into()))?;
    if a.json {
        outln!(io, "{}", account_json(&info));
    } else {
        outln!(io, "Signed in as {} <{}> on {}", info.name, info.email, info.server);
        if info.plain_http {
            errln!(io, "warning: this server is reached over plain http: files and the sign-in travel unencrypted");
        }
    }
    Ok(0)
}

pub(crate) fn logout(io: &mut Io) -> CliResult<i32> {
    let accounts = accounts()?;
    if accounts.info().is_none() {
        outln!(io, "Not signed in.");
        return Ok(0);
    }
    accounts.disconnect();
    outln!(io, "Signed out.");
    Ok(0)
}

pub(crate) fn whoami(a: &WhoamiArgs, io: &mut Io) -> CliResult<i32> {
    let (accounts, _) = signed_in()?;
    let info = accounts.handle(AccountReq::Status { refresh: true }).map_err(CliError::Failed)?;
    let info = info.ok_or_else(|| CliError::Failed("not signed in: run `reissbrett-cli login SERVER`".into()))?;
    if a.json {
        outln!(io, "{}", account_json(&info));
    } else {
        outln!(io, "{} <{}> on {}", info.name, info.email, info.server);
    }
    Ok(0)
}

pub(crate) fn files(command: &FilesCommand, io: &mut Io) -> CliResult<i32> {
    match command {
        FilesCommand::List(a) => list(a, io),
        FilesCommand::Create(a) => create(a, io),
        FilesCommand::Export(a) => confined(&a.roots, || {
            let target = docs::Target {
                print: a.print(),
                vd_compat: a.vd_compat,
                scale: a.scale.scale,
                format: a.format.clone(),
                page: a.page.clone(),
                node: a.node.clone(),
                strict: a.strict,
                layout: a.layout.clone(),
            };
            let remote = open_remote(&a.file, io)?;
            let doc = remote.doc().map_err(CliError::Failed)?;
            docs::export_doc(&doc, &a.out, &target, io)
        }),
        FilesCommand::Render(a) => confined(&a.roots, || {
            let remote = open_remote(&a.file, io)?;
            let doc = remote.doc().map_err(CliError::Failed)?;
            docs::render_doc(&doc, &a.out, a.scale.scale, a.page.as_deref(), io)
        }),
        FilesCommand::Run(a) => run(a, io),
    }
}

/// The account's file `wanted` (id or exact name), open live in a session without a window.
fn open_remote(wanted: &str, io: &mut Io) -> CliResult<Remote> {
    let (accounts, _) = signed_in()?;
    let remote = Remote::open(accounts, wanted).map_err(CliError::Failed)?;
    errln!(io, "opened {} ({})", remote.name, remote.id);
    Ok(remote)
}

fn run(a: &FilesRunArgs, io: &mut Io) -> CliResult<i32> {
    confined(&a.roots, || {
        let steps = docs::read_script(&a.script)?;
        let mut remote = open_remote(&a.file, io)?;
        let code = docs::run_steps(&mut remote.session, &a.script, &steps, None, a.out.as_deref(), a.strict, io)?;
        remote.settle();
        Ok(code)
    })
}

fn list(a: &FilesListArgs, io: &mut Io) -> CliResult<i32> {
    let (accounts, _) = signed_in()?;
    let files = accounts.files().map_err(CliError::Failed)?;
    if a.json {
        let list: Vec<Value> =
            files.iter().map(|f| json!({"id": f.id, "name": f.name, "bytes": f.bytes, "updated": f.updated, "shared": f.shared})).collect();
        outln!(io, "{}", json!({"files": list}));
    } else {
        for f in &files {
            outln!(io, "{}\t{}\t{} bytes", f.id, f.name, f.bytes);
        }
    }
    Ok(0)
}

fn create(a: &FilesCreateArgs, io: &mut Io) -> CliResult<i32> {
    let (accounts, _) = signed_in()?;
    let FilesReply::File(f) = accounts.files_request(FilesReq::Create { name: a.name.clone() }).map_err(CliError::Failed)? else {
        return Err(CliError::Failed("the server's answer isn't a file".into()));
    };
    if a.json {
        outln!(io, "{}", json!({"id": f.id, "name": f.name, "bytes": f.bytes}));
    } else {
        outln!(io, "{}\t{}", f.id, f.name);
    }
    Ok(0)
}

/// `mcp --server`: stdio MCP (one JSON message per line) carried to the server's `/mcp` as the
/// signed-in account, for AI clients that don't speak MCP over HTTP. The server keeps no state of
/// this connection, so a line is all it takes; a line it can't answer gets a JSON-RPC error, so the
/// client sees why instead of waiting.
pub(crate) fn mcp_bridge(io: &mut Io) -> CliResult<i32> {
    let (accounts, info) = signed_in()?;
    errln!(io, "reissbrett MCP bridge to {} as {} on stdio", info.server, info.email);
    let stdin = std::io::stdin();
    bridge(&accounts, stdin.lock(), io)?;
    Ok(0)
}

fn bridge(accounts: &Accounts, input: impl std::io::BufRead, io: &mut Io) -> CliResult<()> {
    for line in input.lines() {
        let line = line.map_err(|e| CliError::Failed(format!("stdin: {e}")))?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            outln!(io, "{}", json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error: not JSON"}}));
            continue;
        };
        match accounts.mcp_request(&message) {
            Ok(Some(answer)) => outln!(io, "{answer}"),
            Ok(None) => {}
            Err(why) => {
                // Only a request (it has an id) is waiting for an answer.
                if let Some(id) = message.get("id") {
                    outln!(io, "{}", json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": why}}));
                }
                errln!(io, "error: {why}");
            }
        }
        drop(io.out.flush());
    }
    Ok(())
}
