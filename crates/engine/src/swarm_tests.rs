//! The agent cursor swarm's choreography ([`crate::swarm`]): where cursors go, how many there are,
//! how they move and when they leave. Times are made up (seconds), so every run is the same.

use std::collections::BTreeSet;

use reissbrett_doc::NodeId;
use reissbrett_geom::Rect;

use crate::activity::{ActorKey, Region};
use crate::swarm::{IDLE_HOLD, MARKER_HOLD, MAX_SPEED, PER_ACTOR, Phase, Swarm, TOTAL, View};

const DT: f64 = 1.0 / 60.0;

fn region(seq: u64, actor: ActorKey, rect: (f64, f64, f64, f64), at: f64, hits: u32) -> Region {
    Region { seq, actor, doc: 1, page: NodeId(1), rect: Rect::new(rect.0, rect.1, rect.0 + rect.2, rect.1 + rect.3), first: at, at, hits }
}

/// `n` regions of one actor spread over a page, all noted at `at`.
fn spread(actor: ActorKey, first: u64, n: u64, at: f64) -> Vec<Region> {
    (0..n).map(|i| region(first + i, actor, ((i % 6) as f64 * 400.0, (i / 6) as f64 * 300.0, 120.0, 80.0), at, 1)).collect()
}

/// Step `swarm` over `regions` from `from` to `to`, handing every frame's views to `each`.
fn run(swarm: &mut Swarm, regions: &[Region], from: f64, to: f64, dt: f64, mut each: impl FnMut(f64, &[View])) {
    let mut t = from;
    while t <= to {
        swarm.step(t, regions, false);
        each(t, &swarm.views(t));
        t += dt;
    }
}

fn inside(r: &Rect, p: (f64, f64)) -> bool {
    p.0 >= r.x0 && p.0 <= r.x1 && p.1 >= r.y0 && p.1 <= r.y1
}

const A: ActorKey = ActorKey::Agent;
const B: ActorKey = ActorKey::Peer(7);
const C: ActorKey = ActorKey::Peer(9);

#[test]
fn a_working_cursor_never_leaves_its_region() {
    // Big, small, thin and a point: the room to move about differs, the rule doesn't.
    let regions = vec![
        region(1, A, (0.0, 0.0, 800.0, 500.0), 0.0, 3),
        region(2, A, (1000.0, 0.0, 12.0, 9.0), 0.0, 1),
        region(3, A, (0.0, 700.0, 600.0, 2.0), 0.0, 5),
        region(4, A, (1200.0, 700.0, 0.0, 0.0), 0.0, 1),
    ];
    let mut s = Swarm::new(3);
    let mut worked = 0;
    run(&mut s, &regions, 0.0, 40.0, DT, |_, views| {
        for v in views.iter().filter(|v| v.phase == Phase::Working) {
            let r = regions.iter().find(|r| Some(r.seq) == v.target).expect("it works in a region of the list");
            assert!(inside(&r.rect, v.pos), "{:?} at {:?} left {:?}", v.id, v.pos, r.rect);
            worked += 1;
        }
    });
    assert!(worked > 0);
}

#[test]
fn more_places_at_once_bring_more_cursors_up_to_the_caps() {
    let most = |n: u64| {
        let regions = spread(A, 1, n, 0.0);
        let mut s = Swarm::new(1);
        let mut most = 0;
        run(&mut s, &regions, 0.0, 12.0, DT, |_, views| most = most.max(views.len()));
        most
    };
    let (one, three, twenty, many) = (most(1), most(3), most(20), most(60));
    assert!(one >= 1, "an active actor has a cursor");
    assert!(one <= three && three <= twenty, "more places, more cursors: {one} {three} {twenty}");
    assert!(twenty > one, "a crowd of places brings more than one cursor");
    assert!(many <= PER_ACTOR, "one actor stays under its cap: {many}");

    // Several actors share the total, and each still has one.
    let mut regions = spread(A, 1, 30, 0.0);
    regions.extend(spread(B, 100, 30, 0.0));
    regions.extend(spread(C, 200, 30, 0.0));
    let mut s = Swarm::new(1);
    let mut seen: BTreeSet<ActorKey> = BTreeSet::new();
    run(&mut s, &regions, 0.0, 12.0, DT, |_, views| {
        assert!(views.len() <= TOTAL, "{} cursors", views.len());
        seen.extend(views.iter().map(|v| v.actor));
    });
    assert_eq!(seen.len(), 3, "everyone gets a cursor");
}

#[test]
fn a_cursor_visits_every_place_given_time_and_only_its_own_actors() {
    let mut regions = spread(A, 1, 10, 0.0);
    regions.extend(spread(B, 100, 3, 0.0));
    let mut s = Swarm::new(5);
    let mut worked: BTreeSet<u64> = BTreeSet::new();
    run(&mut s, &regions, 0.0, 90.0, DT, |_, views| {
        for v in views {
            if let Some(seq) = v.target {
                assert_eq!(regions.iter().find(|r| r.seq == seq).map(|r| r.actor), Some(v.actor), "a cursor goes to its own actor's places");
            }
            if v.phase == Phase::Working {
                worked.extend(v.target);
            }
        }
    });
    let all: BTreeSet<u64> = regions.iter().map(|r| r.seq).collect();
    assert_eq!(worked, all);
}

#[test]
fn two_cursors_never_claim_the_same_place() {
    let regions = spread(A, 1, 25, 0.0);
    let mut s = Swarm::new(11);
    run(&mut s, &regions, 0.0, 60.0, DT, |t, views| {
        let claimed: Vec<u64> = views.iter().filter_map(|v| v.target).collect();
        let distinct: BTreeSet<u64> = claimed.iter().copied().collect();
        assert_eq!(claimed.len(), distinct.len(), "at {t}: {claimed:?}");
    });
}

#[test]
fn motion_is_continuous_and_never_faster_than_the_limit() {
    // Near and far places, and a frame rate from smooth to choppy.
    let regions = vec![
        region(1, A, (0.0, 0.0, 100.0, 80.0), 0.0, 1),
        region(2, A, (900.0, 400.0, 100.0, 80.0), 0.5, 1),
        region(3, A, (60_000.0, -40_000.0, 100.0, 80.0), 1.0, 1),
        region(4, A, (-300.0, 200.0, 100.0, 80.0), 1.5, 2),
    ];
    for dt in [DT, 1.0 / 20.0] {
        let mut s = Swarm::new(2);
        let mut last: std::collections::BTreeMap<u64, (f64, f64)> = Default::default();
        run(&mut s, &regions, 0.0, 60.0, dt, |t, views| {
            for v in views {
                if let Some(p) = last.get(&v.id) {
                    let step = (v.pos.0 - p.0).hypot(v.pos.1 - p.1);
                    assert!(step <= MAX_SPEED * dt * 1.001 + 1e-6, "cursor {} moved {step} in {dt} s at {t}", v.id);
                }
                last.insert(v.id, v.pos);
            }
        });
    }
}

#[test]
fn cursors_fade_out_once_there_is_nothing_left_to_do() {
    // The places stay on the list, but have all been seen: the cursors rest, then go.
    let regions = spread(A, 1, 4, 0.0);
    let mut s = Swarm::new(4);
    let mut last_seen = 0.0;
    run(&mut s, &regions, 0.0, 40.0, DT, |t, views| {
        if !views.is_empty() {
            last_seen = t;
        }
    });
    assert!(last_seen > 1.0, "they came");
    assert!(!s.animating(), "and went again");
    assert!(last_seen < 40.0 - 1.0, "with time to spare ({last_seen})");
    // Well before the end they were already fading: nothing lingers beyond rest and fade.
    let mut s = Swarm::new(4);
    let mut worked_until = 0.0;
    run(&mut s, &regions, 0.0, 40.0, DT, |t, views| {
        if views.iter().any(|v| matches!(v.phase, Phase::Working | Phase::Travelling | Phase::Arriving)) {
            worked_until = t;
        }
    });
    assert!(last_seen <= worked_until + IDLE_HOLD + 1.5, "{last_seen} vs {worked_until}");

    // The places vanish from the list: the cursors don't stay either.
    let mut s = Swarm::new(4);
    run(&mut s, &regions, 0.0, 2.0, DT, |_, _| {});
    assert!(s.animating());
    run(&mut s, &[], 2.0, 12.0, DT, |_, _| {});
    assert!(!s.animating(), "no places: no cursors, soon");
}

#[test]
fn more_changes_in_a_place_bring_a_cursor_back_to_it() {
    let mut regions = spread(A, 1, 1, 0.0);
    let mut s = Swarm::new(6);
    run(&mut s, &regions, 0.0, 10.0, DT, |_, _| {});
    // It has been seen and the cursor is resting or gone.
    let mut again = false;
    regions[0].hits += 1;
    regions[0].at = 10.0;
    run(&mut s, &regions, 10.0, 20.0, DT, |_, views| again |= views.iter().any(|v| v.phase == Phase::Working && v.target == Some(1)));
    assert!(again);
}

#[test]
fn a_busier_place_keeps_a_cursor_longer() {
    let stay = |hits: u32| {
        let regions = vec![region(1, A, (0.0, 0.0, 300.0, 300.0), 0.0, hits)];
        let mut s = Swarm::new(8);
        let mut working = 0.0;
        run(&mut s, &regions, 0.0, 30.0, DT, |_, views| {
            if views.iter().any(|v| v.phase == Phase::Working) {
                working += DT;
            }
        });
        working
    };
    assert!(stay(8) > stay(1));
}

#[test]
fn the_same_seed_replays_exactly_and_another_differs() {
    let regions = spread(A, 1, 12, 0.0);
    let record = |seed: u64| {
        let mut s = Swarm::new(seed);
        let mut out = Vec::new();
        run(&mut s, &regions, 0.0, 20.0, DT, |_, views| out.push(views.to_vec()));
        out
    };
    assert_eq!(record(42), record(42));
    assert_ne!(record(42), record(43));
}

#[test]
fn reduced_motion_shows_one_still_marker_per_actor() {
    let mut regions = spread(A, 1, 6, 0.0);
    regions.extend(spread(B, 100, 6, 0.0));
    // The newest places are the ones that change.
    regions[5].at = 1.0;
    let mut s = Swarm::new(1);
    let mut at: Option<Vec<View>> = None;
    for k in 0..300 {
        let t = f64::from(k) * 0.01;
        s.step(t, &regions, true);
        let views = s.views(t);
        assert_eq!(views.len(), 2, "one marker each");
        assert!(views.iter().all(|v| v.phase == Phase::Marker && v.alpha == 1.0));
        match &at {
            Some(first) => {
                assert_eq!(first.iter().map(|v| v.pos).collect::<Vec<_>>(), views.iter().map(|v| v.pos).collect::<Vec<_>>(), "it never moves")
            }
            None => at = Some(views),
        }
    }
    let marked = at.unwrap_or_default();
    let latest = regions.iter().find(|r| r.seq == 6).expect("the newest place of the first actor");
    let m = marked.iter().find(|v| v.actor == A).expect("the first actor's marker");
    assert!(inside(&latest.rect, m.pos), "on its latest place");
    // And the markers go once nothing changes any more.
    s.step(1.0 + MARKER_HOLD + 1.0, &regions, true);
    assert!(s.views(8.0).is_empty());
    // Back to motion: no marker stays on.
    s.step(0.5, &regions, false);
    assert!(s.views(0.5).iter().all(|v| v.phase != Phase::Marker));
}
