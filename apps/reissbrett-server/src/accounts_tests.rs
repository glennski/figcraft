//! Accounts and credentials: what is kept on disk, how long each credential lives, and what ends it.

use crate::accounts::{ACCOUNTS, Accounts, SESSIONS, SETUP_TOKEN};
use crate::store::hash;
use crate::test_util::TempDir;

const DAY: u64 = 86_400;
const T0: u64 = 1_800_000_000;
const PASSWORD: &str = "correct horse battery";

fn with_ada(dir: &TempDir) -> (Accounts, crate::accounts::Account) {
    let accounts = Accounts::open(dir.path()).unwrap();
    let ada = accounts.add("Ada", "Ada@Example.com", PASSWORD, true, T0).unwrap();
    (accounts, ada)
}

#[test]
fn emails_are_unique_whatever_their_case_and_passwords_are_checked() {
    let dir = TempDir::new("acct-email");
    let (accounts, ada) = with_ada(&dir);
    assert_eq!(ada.email, "ada@example.com");
    assert!(accounts.add("Other", " ADA@example.COM ", PASSWORD, false, T0).unwrap_err().contains("already"));
    assert!(accounts.add("Bo", "not-an-email", PASSWORD, false, T0).is_err());
    assert!(accounts.add("Bo", "bo@example.com", "short", false, T0).unwrap_err().contains("at least"));
    assert!(accounts.add("  ", "bo@example.com", PASSWORD, false, T0).is_err());
    assert_eq!(accounts.verify("ADA@example.com", PASSWORD).map(|a| a.id), Some(ada.id));
    assert!(accounts.verify("ada@example.com", "wrong password").is_none());
    assert!(accounts.verify("nobody@example.com", PASSWORD).is_none());
    // Two first-time setups at once make one account.
    assert!(accounts.add_first("Cy", "cy@example.com", PASSWORD, T0).unwrap_err().contains("already"));
}

#[test]
fn only_hashes_reach_the_disk() {
    let dir = TempDir::new("acct-disk");
    let (accounts, ada) = with_ada(&dir);
    let session = accounts.create_session(&ada, T0).unwrap();
    let pair = accounts.issue(&ada, "desktop", T0).unwrap();
    let ticket = accounts.ticket(&ada, &hash(&session), T0).unwrap();
    let sessions = std::fs::read_to_string(dir.path().join(SESSIONS)).unwrap();
    for token in [&session, &pair.access, &pair.refresh, &ticket] {
        assert!(!sessions.contains(token.as_str()), "a token is on disk");
        assert!(sessions.contains(&hash(token)), "its hash is");
    }
    let stored = std::fs::read_to_string(dir.path().join(ACCOUNTS)).unwrap();
    assert!(!stored.contains(PASSWORD) && stored.contains("$argon2id$"), "{stored}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in [ACCOUNTS, SESSIONS] {
            let mode = std::fs::metadata(dir.path().join(name)).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{name} is readable by others");
        }
    }
    // A new process finds the same people and sessions.
    let again = Accounts::open(dir.path()).unwrap();
    assert!(again.find("ada@example.com").is_some() && again.session(&session, T0 + 1).is_some());
}

#[test]
fn a_session_slides_while_used_and_ends_when_not() {
    let dir = TempDir::new("acct-slide");
    let (accounts, ada) = with_ada(&dir);
    let used = accounts.create_session(&ada, T0).unwrap();
    let idle = accounts.create_session(&ada, T0).unwrap();
    assert!(accounts.session(&used, T0 + 20 * DAY).is_some(), "still good after 20 days");
    // 40 days in: the one used on day 20 lives on, the one nobody used ended on day 30.
    assert!(accounts.session(&used, T0 + 40 * DAY).is_some());
    assert!(accounts.session(&idle, T0 + 40 * DAY).is_none());
    assert!(accounts.session("fcs_nonsense", T0).is_none() && accounts.session("", T0).is_none());
    // The extension was written: a restart keeps it.
    let again = Accounts::open(dir.path()).unwrap();
    assert!(again.session(&used, T0 + 45 * DAY).is_some());
    accounts.cleanup(T0 + 100 * DAY);
    assert!(!std::fs::read_to_string(dir.path().join(SESSIONS)).unwrap().contains(&hash(&used)), "expired ones are forgotten");
}

#[test]
fn revoking_ends_a_session_and_a_family() {
    let dir = TempDir::new("acct-revoke");
    let (accounts, ada) = with_ada(&dir);
    let session = accounts.create_session(&ada, T0).unwrap();
    assert!(accounts.revoke(&session, T0));
    assert!(accounts.session(&session, T0).is_none());
    assert!(!accounts.revoke(&session, T0), "nothing left to revoke");
    // Revoking the access token takes its refresh token with it.
    let pair = accounts.issue(&ada, "desktop", T0).unwrap();
    assert!(accounts.revoke(&pair.access, T0));
    assert!(accounts.refresh(&pair.refresh, T0).unwrap().is_none());
}

#[test]
fn access_and_refresh_tokens_live_their_lives_and_rotate() {
    let dir = TempDir::new("acct-pair");
    let (accounts, ada) = with_ada(&dir);
    let first = accounts.issue(&ada, "desktop", T0).unwrap();
    assert!(first.access.starts_with("fct_") && first.refresh.starts_with("fcr_"));
    assert_eq!(accounts.access(&first.access, T0 + 10).map(|a| a.id), Some(ada.id.clone()));
    assert!(accounts.access(&first.access, T0 + 3601).is_none(), "an hour");
    assert!(accounts.access(&first.refresh, T0 + 10).is_none(), "a refresh token isn't an access token");
    // Used, the refresh token is replaced: the old pair stops working.
    let second = accounts.refresh(&first.refresh, T0 + 3700).unwrap().unwrap();
    assert!(accounts.refresh(&first.refresh, T0 + 3701).unwrap().is_none(), "once");
    assert!(accounts.access(&first.access, T0 + 3701).is_none());
    assert!(accounts.access(&second.access, T0 + 3701).is_some());
    // A refresh token outlives the access token by months, not forever.
    assert!(accounts.refresh(&second.refresh, T0 + 3700 + 89 * DAY).unwrap().is_some());
    let third = accounts.issue(&ada, "desktop", T0).unwrap();
    assert!(accounts.refresh(&third.refresh, T0 + 91 * DAY).unwrap().is_none());
}

#[test]
fn a_ticket_is_good_once_and_briefly() {
    let dir = TempDir::new("acct-ticket");
    let (accounts, ada) = with_ada(&dir);
    let session = accounts.create_session(&ada, T0).unwrap();
    let (_, origin) = accounts.origin(&session, T0).unwrap();
    let ticket = accounts.ticket(&ada, &origin, T0).unwrap();
    assert!(ticket.starts_with("fcw_"));
    let (who, from) = accounts.redeem_ticket(&ticket, T0 + 5).unwrap();
    assert_eq!((who.id, from), (ada.id.clone(), origin.clone()));
    assert!(accounts.redeem_ticket(&ticket, T0 + 6).is_none(), "once");
    let late = accounts.ticket(&ada, &origin, T0).unwrap();
    assert!(accounts.redeem_ticket(&late, T0 + 61).is_none(), "a minute");
    assert!(accounts.redeem_ticket(&session, T0).is_none(), "a session isn't a ticket");
}

#[test]
fn what_is_connected_stands_while_its_credential_does() {
    let dir = TempDir::new("acct-origin");
    let (accounts, ada) = with_ada(&dir);
    let session = accounts.create_session(&ada, T0).unwrap();
    let (_, from_session) = accounts.origin(&session, T0).unwrap();
    assert_eq!(accounts.origin_account(&from_session, T0 + 10), Some(ada.id.clone()));
    // A ticket made from a session that is signed out before it is used is no good.
    let ticket = accounts.ticket(&ada, &from_session, T0).unwrap();
    accounts.revoke(&session, T0 + 1);
    assert!(accounts.origin_account(&from_session, T0 + 2).is_none());
    assert!(accounts.redeem_ticket(&ticket, T0 + 3).is_none());
    // An access token's connection outlives the token itself, and a refresh, but not signing out.
    let pair = accounts.issue(&ada, "desktop", T0).unwrap();
    let (_, family) = accounts.origin(&pair.access, T0).unwrap();
    assert_eq!(accounts.origin_account(&family, T0 + 7200), Some(ada.id.clone()), "the access token ran out, the refresh token didn't");
    let next = accounts.refresh(&pair.refresh, T0 + 7200).unwrap().unwrap();
    assert_eq!(accounts.origin(&next.access, T0 + 7200).map(|(_, f)| f), Some(family.clone()), "a refresh keeps what hangs on it");
    accounts.revoke(&next.access, T0 + 7201);
    assert!(accounts.origin_account(&family, T0 + 7202).is_none());
    // A new password ends it as well.
    let pair = accounts.issue(&ada, "desktop", T0).unwrap();
    let (_, family) = accounts.origin(&pair.access, T0).unwrap();
    accounts.set_password("ada@example.com", "a brand new passphrase").unwrap();
    assert!(accounts.origin_account(&family, T0 + 1).is_none());
}

#[test]
fn a_new_password_or_a_removed_account_ends_what_it_signed_in_even_from_another_process() {
    let dir = TempDir::new("acct-change");
    let (server, ada) = with_ada(&dir);
    let bo = server.add("Bo", "bo@example.com", PASSWORD, false, T0).unwrap();
    let (ada_session, bo_session) = (server.create_session(&ada, T0).unwrap(), server.create_session(&bo, T0).unwrap());
    let ada_pair = server.issue(&ada, "desktop", T0).unwrap();
    // The `user` command is another process, with its own copy of the files.
    let command = Accounts::open(dir.path()).unwrap();
    command.set_password("ada@example.com", "a brand new passphrase").unwrap();
    command.remove("bo@example.com").unwrap();
    assert!(server.session(&ada_session, T0 + 1).is_none() && server.access(&ada_pair.access, T0 + 1).is_none());
    assert!(server.refresh(&ada_pair.refresh, T0 + 1).unwrap().is_none());
    assert!(server.session(&bo_session, T0 + 1).is_none());
    assert!(server.verify("ada@example.com", PASSWORD).is_none());
    assert!(server.verify("ada@example.com", "a brand new passphrase").is_some());
    assert!(server.find("bo@example.com").is_none());
    // Signing in again works.
    assert!(server.session(&server.create_session(&server.find("ada@example.com").unwrap(), T0 + 2).unwrap(), T0 + 3).is_some());
}

#[test]
fn the_setup_token_exists_only_until_there_is_an_account() {
    let dir = TempDir::new("acct-setup");
    let accounts = Accounts::open(dir.path()).unwrap();
    let token = accounts.setup_token().unwrap().unwrap();
    assert_eq!(accounts.setup_token().unwrap().as_deref(), Some(token.as_str()), "kept across restarts");
    assert_eq!(Accounts::open(dir.path()).unwrap().setup_token().unwrap().as_deref(), Some(token.as_str()));
    assert!(accounts.check_setup(&token) && accounts.check_setup(&format!(" {token}\n")));
    assert!(!accounts.check_setup("fcu_wrong") && !accounts.check_setup(""));
    accounts.add_first("Ada", "ada@example.com", PASSWORD, T0).unwrap();
    assert!(!dir.path().join(SETUP_TOKEN).exists());
    assert!(accounts.setup_token().unwrap().is_none() && !accounts.check_setup(&token));
}

#[test]
fn a_damaged_account_file_stops_the_server_and_is_never_overwritten() {
    let dir = TempDir::new("acct-damaged");
    std::fs::write(dir.path().join(ACCOUNTS), "{ not json").unwrap();
    assert!(Accounts::open(dir.path()).is_err());
    assert_eq!(std::fs::read_to_string(dir.path().join(ACCOUNTS)).unwrap(), "{ not json");
}
