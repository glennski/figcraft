//! The files that belong to accounts (`docs/server-accounts.md`): the account's list, making,
//! renaming and removing them, and what lets an account's credentials into one.
//!
//! A file whose `meta.json` names an account is opened only with that account's credentials, as
//! `acct.<ticket or access token>` in a hello, and gets no share links unless its owner makes
//! some. A credential that stops working (signed out, run out, the password changed, the account
//! removed) stops admitting new connections at once, and ends the ones it opened within
//! [`RECHECK`](super::RECHECK) ([`Backend::still_valid`](super::Backend::still_valid)).

use std::sync::Arc;

use reissbrett_collab::{Change, Document, Replica};
use serde::Serialize;

use super::{Access, Admission, Store, clean_name, now};
use crate::accounts::Accounts;

/// What a hello's token starts with when it is an account's.
pub const ACCT: &str = "acct.";

/// What an open connection's link starts with when an account's credential let it in.
const LINK: &str = "acct:";

/// What a file the account doesn't have, or doesn't exist, is told; one answer for both.
const NOT_YOURS: &str = "this file isn't on the server (it may have been removed)";

/// What a credential that doesn't work is told. "isn't valid" is what clients take for final.
const NOT_VALID: &str = "your sign-in isn't valid (it may have expired): sign in again";

/// A file of an account, as the API lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountFile {
    pub id: String,
    pub name: String,
    /// Its size on disk.
    pub bytes: u64,
    /// When it last changed (seconds since 1970).
    pub updated: u64,
    /// Its owner made share links to it that still work.
    pub shared: bool,
}

/// Why an account's request about its files wasn't done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountError {
    /// No such file of the account's (it may belong to someone else: the same answer).
    Missing,
    /// The account has as many files as it may.
    Limit(String),
    /// Refused or failed, for this reason.
    Refused(String),
}

impl Store {
    /// Let `accounts` admit `acct.` hellos.
    pub fn use_accounts(&mut self, accounts: Arc<Accounts>) {
        self.accounts = Some(accounts);
    }

    /// How often connections made through an account are checked (tests make it short).
    pub fn set_recheck(&mut self, every: std::time::Duration) {
        self.recheck = every;
    }

    fn account_file(&self, id: &str) -> Option<AccountFile> {
        let e = self.files.get(id)?;
        Some(AccountFile {
            id: id.to_string(),
            name: e.meta.name.clone(),
            bytes: self.bytes(id),
            updated: e.meta.updated,
            shared: !e.links.is_empty(),
        })
    }

    /// `account`'s file `id`, if it is theirs.
    fn account_owns(&self, account: &str, id: &str) -> Option<AccountFile> {
        self.files.get(id).filter(|e| e.meta.account.as_deref() == Some(account)).and_then(|_| self.account_file(id))
    }

    /// The files of `account`, the last changed first.
    pub fn account_files(&self, account: &str) -> Vec<AccountFile> {
        let mut list: Vec<AccountFile> =
            self.files.iter().filter(|(_, e)| e.meta.account.as_deref() == Some(account)).filter_map(|(id, _)| self.account_file(id)).collect();
        list.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.name.cmp(&b.name)));
        list
    }

    /// The most a file may take on this server's disk (a document put in an account may not be
    /// larger).
    pub fn max_file_bytes(&self) -> u64 {
        self.cfg.max_file_bytes
    }

    /// A new, empty file for `account` (named `Untitled` when `name` has no characters to show).
    pub fn create_account_file(&mut self, account: &str, name: &str) -> Result<AccountFile, AccountError> {
        self.create_account_file_from(account, name, None)
    }

    /// A new file for `account` that starts as `snapshot` (the changes that build a document, with
    /// its ids as they are), or empty without one. It counts against the account's files and the
    /// server's caps like any, and is checked as a file published to the server is.
    pub fn create_account_file_from(&mut self, account: &str, name: &str, snapshot: Option<&[Change]>) -> Result<AccountFile, AccountError> {
        let have = self.files.values().filter(|e| e.meta.account.as_deref() == Some(account)).count();
        if have >= self.cfg.max_account_files {
            return Err(AccountError::Limit(format!(
                "this server keeps at most {} files for an account: remove one first",
                self.cfg.max_account_files
            )));
        }
        let name = match clean_name(name) {
            n if n.is_empty() => "Untitled".to_string(),
            n => n,
        };
        let empty;
        let snapshot = match snapshot {
            Some(s) => s,
            None => {
                empty = Replica::new(Document::new(&name)).snapshot().map_err(|e| AccountError::Refused(e.to_string()))?;
                &empty
            }
        };
        let (info, ..) = self.keep(&name, snapshot, None, Some(account), &|_| Ok(())).map_err(AccountError::Refused)?;
        self.account_file(&info.id).ok_or_else(|| AccountError::Refused("the file vanished".into()))
    }

    /// Rename `account`'s file `id` in its list.
    pub fn rename_account_file(&mut self, account: &str, id: &str, name: &str) -> Result<AccountFile, AccountError> {
        self.account_owns(account, id).ok_or(AccountError::Missing)?;
        self.rename(id, name).map_err(AccountError::Refused)?;
        self.account_file(id).ok_or(AccountError::Missing)
    }

    /// Remove `account`'s file `id`. Whoever is in it is disconnected within the recheck time.
    pub fn remove_account_file(&mut self, account: &str, id: &str) -> Result<(), AccountError> {
        self.account_owns(account, id).ok_or(AccountError::Missing)?;
        self.remove(id).map_err(AccountError::Refused)
    }

    /// A hello for `file` with the token `acct.<token>` hands: full access when the credential is
    /// good and the file is its account's, else no more than any other refusal says.
    pub(super) fn admit_account(&mut self, file: &str, token: &str) -> Result<Admission, String> {
        let owner = self.entry(file)?.meta.account.clone();
        let accounts = self.accounts.clone().ok_or(NOT_VALID)?;
        let (account, origin) = accounts.admit(token, now()).ok_or(NOT_VALID)?;
        if owner.as_deref() != Some(account.id.as_str()) {
            return Err(NOT_YOURS.into());
        }
        Ok(Admission { access: Access::Edit, link: Some(format!("{LINK}{origin}")) })
    }

    /// Whether the connection `link` made to `file` may go on ([`Backend::still_valid`]): the file
    /// is still there and, for an account's credential, still its account's and still good.
    pub(super) fn still_admitted(&self, file: &str, link: &str) -> Result<(), String> {
        let Some(entry) = self.files.get(file) else { return Err(NOT_YOURS.into()) };
        let Some(origin) = link.strip_prefix(LINK) else { return Ok(()) };
        let account = self.accounts.as_ref().and_then(|a| a.origin_account(origin, now()));
        match account {
            Some(a) if entry.meta.account.as_deref() == Some(a.as_str()) => Ok(()),
            _ => Err("you were signed out of this file: sign in again".into()),
        }
    }
}
