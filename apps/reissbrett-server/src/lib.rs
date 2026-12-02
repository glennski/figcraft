//! `reissbrett-server`: Reißbrett's standalone collaboration server (milestone M9, step 5 of
//! `docs/collab-protocol.md`; running it: `docs/server.md`).
//!
//! It keeps many files in a data directory ([`store`]), each with share links that let people
//! edit or only view, and serves their live sessions through the same hub the desktop app hosts
//! with ([`reissbrett_collab_net::hub`]). Files persist as a snapshot plus an append-only log of what
//! changed ([`disk`]), compacted into a new snapshot from time to time, so a restart loses nothing
//! that was confirmed and clients resume where they were. Share links are the access to a file, and
//! the server key manages files; with `accounts` or `web_dir` set it also has accounts, a sign-in
//! and a web client ([`accounts`], [`web`]; `docs/server-accounts.md`).

pub mod abuse;
pub mod accounts;
pub mod cli;
pub mod codes;
pub mod config;
pub mod directory;
pub mod disk;
pub mod store;
pub mod web;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::sync::Arc;

use reissbrett_collab_net::hub::Hosting;

use crate::accounts::Accounts;
use crate::config::Config;
use crate::store::{SharedStore, Store};
use crate::web::WebService;
use crate::web::mcp::{AccountFiles, StoreFiles};
use crate::web::oauth::Origin;

/// A running server. Dropping it stops it: open files are saved, everyone is told the server is
/// restarting (their apps reconnect once it is back).
pub struct Running {
    hosting: Hosting,
}

impl Running {
    /// Where it listens.
    pub fn addr(&self) -> SocketAddr {
        self.hosting.addr()
    }

    /// Open connections.
    pub fn connections(&self) -> usize {
        self.hosting.connections()
    }

    /// Bytes waiting to be sent to clients, all connections together.
    pub fn queued_bytes(&self) -> usize {
        self.hosting.queued_bytes()
    }

    /// Blocks of addresses the server keeps counters for (see [`Hosting::blocks_remembered`]).
    pub fn blocks_remembered(&self) -> usize {
        self.hosting.blocks_remembered()
    }

    /// Stop (see the type's docs).
    pub fn stop(&mut self) {
        self.hosting.stop();
    }
}

/// While there is no account, tell the operator where to make the first one and with what. Like
/// the server key, the setup token is the operator's to read (here and in `setup.token`).
fn announce_setup(accounts: &Accounts, cfg: &Config, listen: SocketAddr) -> Result<(), String> {
    let Some(token) = accounts.setup_token()? else { return Ok(()) };
    // The address people use (`public_url`), else the one this machine listens on.
    let base = match cfg.public()? {
        Some(e) => format!("{}://{}", if e.secure { "https" } else { "http" }, e.host),
        None if listen.ip().is_unspecified() => format!("http://localhost:{}", listen.port()),
        None => format!("http://{listen}"),
    };
    log::warn!("no account yet: open {base}/setup and enter the setup token {token} (or run `reissbrett-server user add EMAIL --admin`)");
    Ok(())
}

/// How this machine reaches the server that listens on `addr` (an agent's session joins files
/// through it): the address itself, or this machine's own for "every interface".
fn loopback(addr: SocketAddr) -> SocketAddr {
    let ip = match addr.ip() {
        IpAddr::V4(v4) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v6) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, addr.port())
}

/// Start serving `cfg.data` on `cfg.listen`. Files that can't be read are skipped and logged.
pub fn start(cfg: &Config) -> Result<Running, String> {
    launch(cfg, None, None)
}

/// [`start`] with `agent_files` as the account files MCP agents list, create and open, in place of
/// the server's own (tests that stand in for them).
#[cfg(test)]
fn start_with(cfg: &Config, agent_files: Arc<dyn AccountFiles>) -> Result<Running, String> {
    launch(cfg, None, Some(agent_files))
}

/// [`start`], checking people connected through an account this often when `recheck` says
/// (tests; the default is a few seconds).
#[cfg(test)]
fn start_checking(cfg: &Config, recheck: Option<std::time::Duration>) -> Result<Running, String> {
    launch(cfg, recheck, None)
}

fn launch(cfg: &Config, recheck: Option<std::time::Duration>, agent_files: Option<Arc<dyn AccountFiles>>) -> Result<Running, String> {
    cfg.check()?;
    let mut store = Store::open(&cfg.data, cfg.store())?;
    for p in store.problems() {
        log::warn!("{p}");
    }
    for w in cfg.warnings() {
        log::warn!("{w}");
    }
    let files = store.len();
    let addr = cfg.addr()?;
    let listener = TcpListener::bind(addr).map_err(|e| format!("can't listen on {addr}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    cli::write_running(&cfg.data, addr)?;
    let public = cli::public_endpoint(cfg, addr)?;
    let hosting = if cfg.accounts_enabled() {
        let accounts = Arc::new(Accounts::open(&cfg.data)?);
        announce_setup(&accounts, cfg, addr)?;
        store.use_accounts(accounts.clone());
        if let Some(every) = recheck {
            store.set_recheck(every);
        }
        // The web API and the MCP tools change files too: they and the hub share the store.
        let store = SharedStore::new(store);
        let scheme = if public.secure { "https" } else { "http" };
        let origin = Origin::new(cfg.public()?.map(|e| format!("{scheme}://{}", e.host)), format!("{scheme}://{}", public.host), addr);
        let files = agent_files.unwrap_or_else(|| Arc::new(StoreFiles::new(store.clone())));
        let web = WebService::new(accounts, store.clone(), cfg.web_dir.clone(), public.secure).with_agents(origin, files, loopback(addr));
        Hosting::serve_with_http(listener, store, cfg.net(), Arc::new(web))
    } else {
        Hosting::serve(listener, store, cfg.net())
    }
    .map_err(|e| format!("can't start serving: {e}"))?;
    log::info!(
        "reissbrett-server {}: {files} file{} in {}; listening on {addr}; links name {}",
        env!("CARGO_PKG_VERSION"),
        if files == 1 { "" } else { "s" },
        cfg.data.display(),
        public.url()
    );
    if addr.ip().is_loopback() && cfg.public_url.is_none() {
        log::info!("only this machine can connect: listen on 0.0.0.0:{} (or behind a reverse proxy) to share", addr.port());
    }
    Ok(Running { hosting })
}

#[cfg(test)]
mod account_files_tests;
#[cfg(test)]
mod accounts_tests;
#[cfg(test)]
mod admin_budget_tests;
#[cfg(test)]
mod background_tests;
#[cfg(test)]
mod cli_tests;
#[cfg(test)]
mod codes_tests;
#[cfg(test)]
mod comment_link_tests;
#[cfg(test)]
mod desktop_client_tests;
#[cfg(test)]
mod directory_tests;
#[cfg(test)]
mod download_burst_tests;
#[cfg(test)]
mod dst_crash_tests;
#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod hardening_tests;
#[cfg(test)]
mod idle_io_tests;
#[cfg(test)]
mod library_actions_tests;
#[cfg(test)]
mod library_assets_tests;
#[cfg(test)]
mod library_detach_tests;
#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod oauth_tests;
#[cfg(test)]
mod owned_tests;
#[cfg(test)]
mod public_tests;
#[cfg(test)]
mod server_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod team_library_tests;
#[cfg(test)]
mod team_tests;
#[cfg(test)]
mod test_util;
#[cfg(test)]
mod unified_files_tests;
#[cfg(test)]
mod web_tests;
#[cfg(test)]
mod web_theme_tests;
