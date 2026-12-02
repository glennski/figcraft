//! A join that has the file's copy to work on keeps trying from its first connection, as a live
//! one does; any other join that can't reach its host stops with the reason.

use std::sync::Arc;

use crate::inbox::Inbox;
use crate::invite::Invite;
use crate::join::{GuestConfig, Next, Outcome, after};

fn cfg(keep_trying: bool) -> GuestConfig {
    GuestConfig { keep_trying, ..GuestConfig::new(Invite::new("127.0.0.1:1", "f", "t"), "Ada".into()) }
}

fn next(outcome: Outcome, keep_trying: bool) -> Next {
    after(outcome, &cfg(keep_trying), false, &mut 0, &Inbox::new(Arc::new(|| {})))
}

#[test]
fn a_join_with_a_copy_to_work_on_tries_again_where_any_other_stops() {
    assert!(matches!(next(Outcome::Retry("no answer".into()), false), Next::Stop(Some(_))), "a first join that can't reach the host stops");
    assert!(matches!(next(Outcome::Retry("no answer".into()), true), Next::Reconnect(_)), "with a copy it goes on trying");
    // A refusal that may pass (the server is busy) is tried again with a copy, and final without.
    assert!(matches!(next(Outcome::Refused("the session is full".into()), false), Next::Stop(Some(_))));
    assert!(matches!(next(Outcome::Refused("the session is full".into()), true), Next::Reconnect(_)));
    // What is for good is final either way: the file is gone, or the sign-in is over.
    assert!(matches!(next(Outcome::Refused("this file isn't on the server (it may have been removed)".into()), true), Next::Stop(Some(_))));
    assert!(matches!(next(Outcome::Failed("the server ended this sign-in: connect again".into()), true), Next::Stop(Some(_))));
}
