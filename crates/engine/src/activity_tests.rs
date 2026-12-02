//! Where others change the document ([`crate::activity`]): regions come from an attached agent's
//! edits and from the batches other people of a live session send, each attributed to who made
//! it, and they go after a while. Your own edits and an agent's looks make none.

use reissbrett_doc::NodeId;
use reissbrett_geom::Rect;
use serde_json::{Value, json};

use crate::Session;
use crate::activity::{Activity, Actor, ActorKey, TTL};
use crate::collab_live_tests::{Room, frame_and_rect};
use crate::collab_tests::base;

fn id(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn here(s: &Session) -> (u64, NodeId, f64) {
    let ds = s.ds().unwrap();
    (ds.uid, ds.page, s.activity.now())
}

fn rect(s: &mut Session, agent: Option<&str>, x: i32, y: i32) -> NodeId {
    id(&s.execute_as(agent, "shape.rectangle", &json!({"x": x, "y": y, "width": 40, "height": 40})).unwrap())
}

fn named(n: &str) -> Actor {
    Actor { name: n.into(), color: None }
}

#[test]
fn old_regions_go_and_each_belongs_to_its_actor() {
    let mut a = Activity::default();
    let page = NodeId(1);
    let r = Rect::new(0.0, 0.0, 50.0, 50.0);
    a.note(0.0, ActorKey::Agent, named("Claude (agent)"), 1, page, [r]);
    a.note(5.0, ActorKey::Peer(3), named("Ada"), 1, page, [Rect::new(900.0, 0.0, 950.0, 50.0)]);
    let now = TTL - 1.0;
    let list = a.regions(now, 1, page);
    assert_eq!(list.len(), 2);
    assert_eq!(a.actor(ActorKey::Agent).map(|x| x.name.as_str()), Some("Claude (agent)"));
    assert_eq!(a.actor(ActorKey::Peer(3)).map(|x| x.name.as_str()), Some("Ada"));
    assert!(list.iter().find(|x| x.actor == ActorKey::Peer(3)).is_some_and(|x| x.rect.x0 > 800.0), "Ada's is the far one");
    // The first has aged out, the second hasn't; another file or page has none.
    let later = TTL + 1.0;
    assert_eq!(a.regions(later, 1, page).iter().map(|x| x.actor).collect::<Vec<_>>(), vec![ActorKey::Peer(3)]);
    assert!(a.regions(now, 2, page).is_empty() && a.regions(now, 1, NodeId(2)).is_empty());
    a.prune(later);
    assert!(a.actor(ActorKey::Agent).is_none(), "an actor with nothing left is forgotten");
    a.prune(later + TTL);
    assert!(a.is_empty());
}

#[test]
fn changes_next_to_each_other_share_a_place_and_far_ones_do_not() {
    let mut a = Activity::default();
    let page = NodeId(1);
    a.note(0.0, ActorKey::Agent, named("A"), 1, page, [Rect::new(0.0, 0.0, 40.0, 40.0)]);
    a.note(1.0, ActorKey::Agent, named("A"), 1, page, [Rect::new(44.0, 0.0, 84.0, 40.0)]);
    a.note(2.0, ActorKey::Agent, named("A"), 1, page, [Rect::new(5000.0, 0.0, 5040.0, 40.0)]);
    // Someone else's change on the same spot is theirs.
    a.note(2.0, ActorKey::Peer(1), named("B"), 1, page, [Rect::new(0.0, 0.0, 40.0, 40.0)]);
    let list = a.regions(2.0, 1, page);
    assert_eq!(list.len(), 3);
    let first = list.iter().find(|r| r.actor == ActorKey::Agent && r.rect.x0 < 100.0).unwrap();
    assert!(first.hits > 1 && first.at > first.first, "the second change landed in it");
    assert!(first.rect.width() > 40.0, "and it grew to hold it");
}

#[test]
fn an_agents_edit_makes_a_place_on_what_it_changed_and_a_look_makes_none() {
    let mut s = Session::new();
    let mine = rect(&mut s, None, 0, 0);
    assert!(s.activity.is_empty(), "your own edit makes none");
    let (doc, page, _) = here(&s);
    let theirs = rect(&mut s, Some("Claude"), 600, 300);
    let (_, _, now) = here(&s);
    let list = s.activity.regions(now, doc, page);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].actor, ActorKey::Agent);
    let bounds = s.doc().unwrap().world_bounds(theirs).unwrap();
    assert!(
        list[0].rect.x0 <= bounds.x0 && list[0].rect.x1 >= bounds.x1 && list[0].rect.y0 <= bounds.y0 && list[0].rect.y1 >= bounds.y1,
        "it covers the layer"
    );
    assert!(list[0].rect.x0 > 400.0, "and not the one you made");
    assert_eq!(s.activity.actor(ActorKey::Agent).map(|a| a.name.as_str()), Some("Claude (agent)"));
    // Selecting is no change.
    s.execute_as(Some("Claude"), "select.set", &json!({"ids": [mine]})).unwrap();
    assert_eq!(s.activity.regions(s.activity.now(), doc, page).len(), 1);
    // Another edit elsewhere is another place.
    rect(&mut s, Some("Claude"), 2000, 900);
    assert_eq!(s.activity.regions(s.activity.now(), doc, page).len(), 2);
}

#[test]
fn what_others_change_in_a_live_session_is_theirs_and_your_own_edits_are_not() {
    let mut room = Room::new(base(), 2, 7);
    let (_, r) = frame_and_rect(room.server.document());
    let (mine, theirs) = (room.id(0), room.id(1));
    room.s(1).execute("transform.move", &json!({"ids": [r], "dx": 250, "dy": 0})).unwrap();
    room.settle();
    let (doc, page, now) = here(room.s(0));
    let list = room.s(0).activity.regions(now, doc, page);
    assert!(!list.is_empty());
    assert!(list.iter().all(|x| x.actor == ActorKey::Peer(theirs)), "attributed to who moved it");
    let bounds = room.s(0).doc().unwrap().world_bounds(r).unwrap();
    assert!(list.iter().any(|x| x.rect.x0 <= bounds.x0 && x.rect.x1 >= bounds.x1), "where it is now");
    // The mover's own session shows nothing of its own edit.
    let (doc1, page1, now1) = here(room.s(1));
    assert!(room.s(1).activity.regions(now1, doc1, page1).is_empty());
    // And person 0 editing makes none for person 0, but one for person 1.
    room.s(0).execute("transform.move", &json!({"ids": [r], "dx": 0, "dy": 300})).unwrap();
    room.settle();
    let (doc, page, now) = here(room.s(0));
    assert!(room.s(0).activity.regions(now, doc, page).iter().all(|x| x.actor != ActorKey::Peer(mine)));
    let (doc1, page1, now1) = here(room.s(1));
    assert!(room.s(1).activity.regions(now1, doc1, page1).iter().any(|x| x.actor == ActorKey::Peer(mine)));
}
