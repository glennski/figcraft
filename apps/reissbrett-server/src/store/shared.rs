//! A [`Store`] the hub and the HTTP side use together.
//!
//! The hub owns its backend; the web API (`web/api.rs`) lists, makes, renames and removes an
//! account's files from the connections' own threads. Both go through one lock, so a file is never
//! changed from two places at once. The hub holds it for one call at a time, as it always had the
//! store to itself; a request waits for the call in progress.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::{
    Access, Admin, Admission, Backend, ClientMsg, Closing, Handled, HostInfo, IpAddr, LibraryReply, LibraryReq, OpenFile, PluginReply, PluginReq,
    Server, Store,
};

/// A [`Store`] behind a lock, cloned to share it. It is the [`Backend`] the hub serves from.
#[derive(Clone)]
pub struct SharedStore(Arc<Mutex<Store>>);

impl SharedStore {
    pub fn new(store: Store) -> SharedStore {
        SharedStore(Arc::new(Mutex::new(store)))
    }

    /// Run `f` on the store.
    pub fn with<R>(&self, f: impl FnOnce(&mut Store) -> R) -> R {
        // A panic in a call poisons the lock; the store is as it was left, which the hub's own
        // guard around every call has already reported.
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Backend for SharedStore {
    fn admit(&mut self, file: &str, token: &str) -> Result<Admission, String> {
        self.with(|s| s.admit(file, token))
    }

    fn recheck_every(&self) -> Option<Duration> {
        self.with(|s| s.recheck_every())
    }

    fn still_valid(&mut self, file: &str, link: &str) -> Result<(), String> {
        self.with(|s| s.still_valid(file, link))
    }

    fn open(&mut self, file: &str) -> Result<Server, String> {
        self.with(|s| s.open(file))
    }

    fn changed(&mut self, file: &str, server: &mut Server) {
        self.with(|s| s.changed(file, server));
    }

    fn flush(&mut self) -> Vec<String> {
        self.with(|s| s.flush())
    }

    fn room(&mut self, file: &str, server: &Server, bytes: usize) -> Result<(), String> {
        self.with(|s| s.room(file, server, bytes))
    }

    fn idle(&mut self, file: &str, server: &mut Server) -> bool {
        self.with(|s| s.idle(file, server))
    }

    fn stop(&mut self, open: Vec<(&str, &mut Server)>) {
        self.with(|s| s.stop(open));
    }

    fn manage(&mut self, key: &str) -> Result<(), String> {
        self.with(|s| s.manage(key))
    }

    fn admin(&mut self, ip: IpAddr, req: Admin, open: &dyn Fn(&str) -> Option<OpenFile>) -> Handled {
        self.with(|s| s.admin(ip, req, open))
    }

    fn library(&mut self, ip: IpAddr, file: &str, access: Access, req: LibraryReq) -> LibraryReply {
        self.with(|s| s.library(ip, file, access, req))
    }

    fn plugins(&mut self, ip: IpAddr, publisher: bool, req: PluginReq) -> PluginReply {
        self.with(|s| s.plugins(ip, publisher, req))
    }

    fn connect(&mut self, ip: IpAddr) -> Result<(), String> {
        self.with(|s| s.connect(ip))
    }

    fn message(&mut self, ip: IpAddr, msg: &ClientMsg) -> bool {
        self.with(|s| s.message(ip, msg))
    }

    fn hosting(&mut self, file: &str) -> Option<HostInfo> {
        self.with(|s| s.hosting(file))
    }

    fn open_hosting(&mut self, ip: IpAddr, file: &str, owner: &str) -> Result<HostInfo, String> {
        self.with(|s| s.open_hosting(ip, file, owner))
    }

    fn hosted(&mut self, ip: IpAddr, owns: Option<&str>, req: Admin, open: &dyn Fn(&str) -> Option<OpenFile>) -> Handled {
        self.with(|s| s.hosted(ip, owns, req, open))
    }

    fn report(&mut self, file: &str, link: Option<&str>, ip: IpAddr, reason: &str) -> Result<(), String> {
        self.with(|s| s.report(file, link, ip, reason))
    }

    fn resolve(&mut self, ip: IpAddr, code: &str) -> Result<(String, String), String> {
        self.with(|s| s.resolve(ip, code))
    }

    fn resolve_team(&mut self, ip: IpAddr, file: &str) -> Result<String, String> {
        self.with(|s| s.resolve_team(ip, file))
    }

    fn closing(&self) -> Closing {
        self.with(|s| s.closing())
    }
}
