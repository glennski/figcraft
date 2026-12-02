//! The agent cursor swarm: while an AI agent (or any remote person) changes the document, a few
//! cursors glide to where it changes and work there, then glide on to the next place, so people
//! see that something is being made. Pure choreography: it reads the change regions of
//! [`crate::activity`] and a clock, owns a pool of cursors in page coordinates, and says where each
//! is and how visible. It draws nothing and has no UI types; the canvas maps the positions to the
//! screen (so panning and zooming keep the cursors on what they work on).
//!
//! Rules:
//! - Cursors belong to the actor whose regions they visit. An active actor has at least one; the
//!   number grows with the places waiting to be visited, up to [`PER_ACTOR`] each and [`TOTAL`] in all.
//! - A free cursor takes the most recent unclaimed region (the nearest of the latest few) and
//!   glides there along a slight arc with a critically damped ease. Two cursors never share one.
//! - At a region it works for a time that grows with how much changed there, moving gently inside
//!   the region's rectangle (never out of it), then moves on to the next unclaimed region, else
//!   rests near where it was and fades out after [`IDLE_HOLD`] seconds without work.
//! - With reduced motion nothing travels: each active actor shows one still marker on its latest
//!   region.
//!
//! Everything is a function of the seed, the regions and the times given, so a test replays it
//! exactly. Positions depend on the time only, not on how often [`Swarm::step`] runs.

use std::collections::{BTreeMap, BTreeSet};

use reissbrett_geom::Rect;

use crate::activity::{ActorKey, Region};

/// Most cursors one actor has, and most in all.
pub const PER_ACTOR: usize = 6;
pub const TOTAL: usize = 12;
/// Fastest a cursor moves (page units per second); long trips take longer to stay under it.
pub const MAX_SPEED: f64 = 6000.0;
/// How long a cursor rests without work before it fades out (seconds).
pub const IDLE_HOLD: f64 = 3.0;
/// A cursor without work beyond the actor's first leaves after this long.
const SURPLUS_HOLD: f64 = 0.8;
/// How long a still marker (reduced motion) stays after the actor's last change.
pub const MARKER_HOLD: f64 = 6.0;
/// Fades.
const FADE_IN: f64 = 0.35;
const FADE_OUT: f64 = 0.6;
/// Least time between two cursors of one actor appearing.
const SPAWN_GAP: f64 = 0.3;
/// A visit lasts `WORK_BASE` plus `WORK_PER_HIT` for each change after the first, at most `WORK_MAX`.
const WORK_BASE: f64 = 0.9;
const WORK_PER_HIT: f64 = 0.25;
const WORK_MAX: f64 = 4.0;
/// The working motion eases in over this long, so a cursor never jumps on arrival.
const SETTLE: f64 = 0.4;
/// How fast it moves about (radians per second).
const TEMPO: f64 = 3.0;
/// Most a cursor moves inside a region (page units), and the share of the region's size.
const AMPLITUDE: f64 = 30.0;
const AMPLITUDE_SHARE: f64 = 0.2;
/// Of the newest regions, the nearest is picked.
const LATEST: usize = 3;
/// The arc's bow, as a share of the trip's length.
const BOW: f64 = 0.18;
/// How far a new cursor comes from, and how far a resting one drifts (page units).
const ENTRY: f64 = 160.0;
const DRIFT: f64 = 36.0;
/// `ωτ` at which the critically damped ease counts as arrived (it is rescaled to end exactly there).
const SETTLED: f64 = 7.0;

/// What a cursor is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// New: fading in while it glides to its first place.
    Arriving,
    /// At its place, moving about in it.
    Working,
    /// Gliding to the next place.
    Travelling,
    /// Nothing to do: resting near its last place.
    Idle,
    /// Fading out.
    Leaving,
    /// A still marker (reduced motion).
    Marker,
}

/// One cursor as the canvas draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub id: u64,
    pub actor: ActorKey,
    /// Page coordinates.
    pub pos: (f64, f64),
    /// Opacity, 0 to 1.
    pub alpha: f32,
    pub phase: Phase,
    /// The region (`Region::seq`) it is going to or working in.
    pub target: Option<u64>,
}

/// A glide: a quadratic arc from `from` over `ctrl` to `to`, eased by a critically damped spring.
#[derive(Clone, Copy, Debug)]
struct Trip {
    from: (f64, f64),
    ctrl: (f64, f64),
    to: (f64, f64),
    t0: f64,
    dur: f64,
}

/// A visit to a region: where in it the cursor works, and how it moves about there.
#[derive(Clone, Copy, Debug)]
struct Plan {
    region: u64,
    area: Rect,
    spot: (f64, f64),
    amp: (f64, f64),
    /// The region's changes when the cursor set off.
    hits: u32,
    phases: [f64; 4],
}

/// A visit under way.
#[derive(Clone, Copy, Debug)]
struct Work {
    plan: Plan,
    t0: f64,
    until: f64,
}

#[derive(Clone, Debug)]
struct Cursor {
    id: u64,
    actor: ActorKey,
    pos: (f64, f64),
    phase: Phase,
    born: f64,
    /// When it started resting or leaving.
    since: f64,
    trip: Option<Trip>,
    /// The visit it is on its way to.
    plan: Option<Plan>,
    work: Option<Work>,
    visits: u32,
}

impl Cursor {
    /// The region it is going to or working in.
    fn region(&self) -> Option<u64> {
        self.work.map(|w| w.plan.region).or(self.plan.map(|p| p.region))
    }
}

/// The cursors of one canvas.
#[derive(Clone, Debug)]
pub struct Swarm {
    seed: u64,
    cursors: Vec<Cursor>,
    /// A region's changes when a cursor last left it: it is visited again when it has more.
    visited: BTreeMap<u64, u32>,
    spawned: BTreeMap<ActorKey, f64>,
    markers: Vec<View>,
    next: u64,
}

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn centre(r: &Rect) -> (f64, f64) {
    ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0)
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The weight of the trip's end at `t` seconds into a glide of `dur`: a critically damped spring
/// from rest, rescaled so it is 1 exactly at the end.
fn ease(t: f64, dur: f64) -> f64 {
    let x = (t / dur).clamp(0.0, 1.0) * SETTLED;
    let u = |x: f64| 1.0 - (1.0 + x) * (-x).exp();
    (u(x) / u(SETTLED)).clamp(0.0, 1.0)
}

impl Trip {
    fn at(&self, now: f64) -> (f64, f64) {
        let s = ease(now - self.t0, self.dur);
        let (a, b, c) = ((1.0 - s) * (1.0 - s), 2.0 * (1.0 - s) * s, s * s);
        (a * self.from.0 + b * self.ctrl.0 + c * self.to.0, a * self.from.1 + b * self.ctrl.1 + c * self.to.1)
    }

    fn end(&self) -> f64 {
        self.t0 + self.dur
    }
}

impl Work {
    /// Where the cursor is `now`: its spot, moved about by a slow wandering that eases in.
    fn at(&self, now: f64) -> (f64, f64) {
        let t = now - self.t0;
        let k = smooth(t / SETTLE);
        let [p0, p1, p2, p3] = self.plan.phases;
        let wander = |a: f64, w: f64, p: f64, q: f64| a * k * (0.7 * (TEMPO * w * t + p).sin() + 0.3 * (2.3 * TEMPO * w * t + q).sin());
        let (x, y) = (self.plan.spot.0 + wander(self.plan.amp.0, 1.0, p0, p1), self.plan.spot.1 + wander(self.plan.amp.1, 0.7, p2, p3));
        let r = self.plan.area;
        (x.clamp(r.x0, r.x1), y.clamp(r.y0, r.y1))
    }
}

/// How long a visit lasts when `hits` changes landed in the region.
fn linger(hits: u32) -> f64 {
    (WORK_BASE + WORK_PER_HIT * f64::from(hits.saturating_sub(1))).min(WORK_MAX)
}

/// What the cursors share while they move: the regions someone has, how many cursors each actor
/// has, and how many each may have.
type Books<'a> = (&'a mut BTreeSet<u64>, &'a mut BTreeMap<ActorKey, usize>, usize);

/// How many cursors each of the actors with regions may have, so every one gets some.
fn fair_cap(regions: &[Region]) -> usize {
    let actors: BTreeSet<ActorKey> = regions.iter().map(|r| r.actor).collect();
    (TOTAL / actors.len().max(1)).clamp(1, PER_ACTOR)
}

impl Swarm {
    pub fn new(seed: u64) -> Self {
        Self { seed, cursors: Vec::new(), visited: BTreeMap::new(), spawned: BTreeMap::new(), markers: Vec::new(), next: 1 }
    }

    /// A number in `[0, 1)` that depends only on the seed and `k`.
    fn unit(&self, k: [u64; 3]) -> f64 {
        let h = k.iter().fold(self.seed, |h, v| mix(h ^ mix(*v)));
        (h >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Forget everything (another file or page came to the front, or the cursors were turned off).
    pub fn clear(&mut self) {
        self.cursors.clear();
        self.visited.clear();
        self.spawned.clear();
        self.markers.clear();
    }

    /// Whether anything is shown or about to fade (the canvas keeps asking for frames then).
    pub fn animating(&self) -> bool {
        !self.cursors.is_empty()
    }

    /// What to draw at `now`, the oldest cursor first.
    pub fn views(&self, now: f64) -> Vec<View> {
        let mut out: Vec<View> = self.cursors.iter().map(|c| self.view(c, now)).collect();
        out.extend(self.markers.iter().copied());
        out
    }

    fn view(&self, c: &Cursor, now: f64) -> View {
        let alpha = match c.phase {
            Phase::Leaving => 1.0 - ((now - c.since) / FADE_OUT).clamp(0.0, 1.0),
            _ => ((now - c.born) / FADE_IN).clamp(0.0, 1.0),
        };
        View { id: c.id, actor: c.actor, pos: c.pos, alpha: alpha as f32, phase: c.phase, target: c.region() }
    }

    /// Move everything on to `now` (seconds), given the regions that are on the list now (the
    /// ones of the page in front). With `reduce_motion` nothing travels: see the module docs.
    pub fn step(&mut self, now: f64, regions: &[Region], reduce_motion: bool) {
        if reduce_motion {
            self.cursors.clear();
            self.markers = Self::markers_at(now, regions);
            return;
        }
        self.markers.clear();
        let live: BTreeSet<u64> = regions.iter().map(|r| r.seq).collect();
        self.visited.retain(|k, _| live.contains(k));
        self.advance(now, regions);
        self.spawn(now, regions);
    }

    /// One still marker per actor that changed something lately, on its latest region.
    fn markers_at(now: f64, regions: &[Region]) -> Vec<View> {
        let mut latest: BTreeMap<ActorKey, &Region> = BTreeMap::new();
        for r in regions.iter().filter(|r| now - r.at < MARKER_HOLD) {
            if latest.get(&r.actor).is_none_or(|l| (r.at, r.seq) > (l.at, l.seq)) {
                latest.insert(r.actor, r);
            }
        }
        let marker = |i: usize, actor: ActorKey, r: &Region| View {
            id: i as u64 + 1,
            actor,
            pos: centre(&r.rect),
            alpha: 1.0,
            phase: Phase::Marker,
            target: Some(r.seq),
        };
        latest.into_iter().enumerate().map(|(i, (actor, r))| marker(i, actor, r)).collect()
    }

    /// The nearest of the latest few regions of `actor` that nobody has and that changed since it
    /// was last visited.
    fn pick<'a>(&self, actor: ActorKey, from: (f64, f64), regions: &'a [Region], claimed: &BTreeSet<u64>) -> Option<&'a Region> {
        let mut open: Vec<&Region> = regions
            .iter()
            .filter(|r| r.actor == actor && !claimed.contains(&r.seq) && self.visited.get(&r.seq).is_none_or(|h| r.hits > *h))
            .collect();
        open.sort_by(|a, b| b.at.total_cmp(&a.at).then(b.seq.cmp(&a.seq)));
        open.truncate(LATEST);
        let dist = |r: &Region| {
            let c = centre(&r.rect);
            (c.0 - from.0).hypot(c.1 - from.1)
        };
        open.into_iter().min_by(|a, b| dist(a).total_cmp(&dist(b)).then(b.seq.cmp(&a.seq)))
    }

    /// A glide of `c` from `from` at `t0` to `to`.
    fn glide(&self, c: &Cursor, from: (f64, f64), to: (f64, f64), t0: f64) -> Trip {
        let d = (to.0 - from.0).hypot(to.1 - from.1);
        let dur = (0.6 + 0.6 * (1.0 + d / 150.0).ln()).clamp(0.6, 4.0).max(3.2 * d / MAX_SPEED);
        let side = if self.unit([c.id, u64::from(c.visits), 77]) < 0.5 { -1.0 } else { 1.0 };
        let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        let (nx, ny) = if d > 1e-9 { (-(to.1 - from.1) / d, (to.0 - from.0) / d) } else { (0.0, 0.0) };
        Trip { from, ctrl: (mid.0 + nx * side * BOW * d, mid.1 + ny * side * BOW * d), to, t0, dur }
    }

    /// `c` sets off at `t0` from where it is for region `r`.
    fn go(&self, c: &mut Cursor, r: &Region, t0: f64) {
        let (w, h) = (r.rect.width().max(0.0), r.rect.height().max(0.0));
        let amp = ((AMPLITUDE_SHARE * w).min(AMPLITUDE), (AMPLITUDE_SHARE * h).min(AMPLITUDE));
        let at = |lo: f64, hi: f64, k: u64| lo + (hi - lo) * self.unit([c.id, r.seq, u64::from(c.visits) * 8 + k]);
        let spot = (at(r.rect.x0 + amp.0, r.rect.x1 - amp.0, 1), at(r.rect.y0 + amp.1, r.rect.y1 - amp.1, 2));
        let phases = [0, 1, 2, 3].map(|k| self.unit([c.id, r.seq, 100 + k]) * std::f64::consts::TAU);
        c.trip = Some(self.glide(c, c.pos, spot, t0));
        c.plan = Some(Plan { region: r.seq, area: r.rect, spot, amp, hits: r.hits, phases });
        c.work = None;
        c.visits += 1;
        if c.phase != Phase::Arriving {
            c.phase = Phase::Travelling;
        }
    }

    /// Let go of `c`'s visit: the region counts as seen with the changes it has now.
    fn finish(&mut self, c: &mut Cursor, regions: &[Region], claimed: &mut BTreeSet<u64>) {
        let Some(region) = c.region() else { return };
        let seen = regions.iter().find(|r| r.seq == region).map(|r| r.hits).or(c.work.map(|w| w.plan.hits)).unwrap_or(0);
        self.visited.insert(region, seen);
        claimed.remove(&region);
        c.work = None;
        c.plan = None;
    }

    /// Move every cursor on to `now`: arrivals, visits that end, next places, rests and exits.
    fn advance(&mut self, now: f64, regions: &[Region]) {
        let mut cursors = std::mem::take(&mut self.cursors);
        let mut claimed: BTreeSet<u64> = cursors.iter().filter_map(Cursor::region).collect();
        let mut count: BTreeMap<ActorKey, usize> = BTreeMap::new();
        for c in cursors.iter().filter(|c| c.phase != Phase::Leaving) {
            *count.entry(c.actor).or_default() += 1;
        }
        let fair = fair_cap(regions);
        for c in &mut cursors {
            // A step may span several changes of state (a long pause between frames).
            for _ in 0..8 {
                if !self.settle(c, now, regions, (&mut claimed, &mut count, fair)) {
                    break;
                }
            }
        }
        cursors.retain(|c| c.phase != Phase::Leaving || now - c.since < FADE_OUT);
        self.cursors = cursors;
    }

    /// One change of `c`'s state if its time has come (true), else just its position at `now`.
    fn settle(&mut self, c: &mut Cursor, now: f64, regions: &[Region], (claimed, count, fair): Books<'_>) -> bool {
        match c.phase {
            Phase::Arriving | Phase::Travelling => {
                let Some(trip) = c.trip else { return false };
                if now < trip.end() {
                    c.pos = trip.at(now);
                    return false;
                }
                c.pos = trip.to;
                c.trip = None;
                if let Some(plan) = c.plan {
                    let hits = regions.iter().find(|r| r.seq == plan.region).map_or(plan.hits, |r| r.hits);
                    c.work = Some(Work { plan, t0: trip.end(), until: trip.end() + linger(hits) });
                }
                c.phase = Phase::Working;
                true
            }
            Phase::Working => {
                let Some(mut w) = c.work else {
                    c.phase = Phase::Idle;
                    c.since = now;
                    return true;
                };
                // More changes in the place keep it longer.
                if let Some(r) = regions.iter().find(|r| r.seq == w.plan.region) {
                    w.until = w.until.max(w.t0 + linger(r.hits));
                    c.work = Some(w);
                }
                if now < w.until {
                    c.pos = w.at(now);
                    return false;
                }
                c.pos = w.at(w.until);
                self.finish(c, regions, claimed);
                // Over its share (another actor needs the room): it goes instead of moving on.
                if count.get(&c.actor).is_some_and(|n| *n > fair) {
                    c.phase = Phase::Leaving;
                    c.since = w.until;
                    if let Some(n) = count.get_mut(&c.actor) {
                        *n -= 1;
                    }
                    return true;
                }
                self.next_place(c, w.until, regions, claimed);
                true
            }
            Phase::Idle => {
                if let Some(r) = self.pick(c.actor, c.pos, regions, claimed) {
                    claimed.insert(r.seq);
                    self.go(c, r, now);
                    return true;
                }
                if let Some(trip) = c.trip {
                    c.pos = trip.at(now);
                    if now >= trip.end() {
                        c.trip = None;
                    }
                }
                let surplus = count.get(&c.actor).is_some_and(|n| *n > 1);
                let hold = if surplus { SURPLUS_HOLD } else { IDLE_HOLD };
                if now - c.since >= hold {
                    c.phase = Phase::Leaving;
                    c.since += hold;
                    if let Some(n) = count.get_mut(&c.actor) {
                        *n = n.saturating_sub(1);
                    }
                }
                false
            }
            Phase::Leaving | Phase::Marker => false,
        }
    }

    /// `c` is free at `t0`: it goes to the next region, else rests near where it is.
    fn next_place(&mut self, c: &mut Cursor, t0: f64, regions: &[Region], claimed: &mut BTreeSet<u64>) {
        if let Some(r) = self.pick(c.actor, c.pos, regions, claimed) {
            claimed.insert(r.seq);
            self.go(c, r, t0);
            return;
        }
        c.phase = Phase::Idle;
        c.since = t0;
        let angle = self.unit([c.id, u64::from(c.visits), 55]) * std::f64::consts::TAU;
        let rest = (c.pos.0 + DRIFT * angle.cos(), c.pos.1 + DRIFT * angle.sin());
        c.trip = Some(self.glide(c, c.pos, rest, t0));
    }

    /// New cursors for places nobody is going to: one at a time per actor, while there is room.
    fn spawn(&mut self, now: f64, regions: &[Region]) {
        let mut actors: Vec<ActorKey> = regions.iter().map(|r| r.actor).collect::<BTreeSet<_>>().into_iter().collect();
        // Whoever has the fewest goes first.
        actors.sort_by_key(|a| self.cursors.iter().filter(|c| c.actor == *a && c.phase != Phase::Leaving).count());
        let fair = fair_cap(regions);
        for actor in actors {
            let mut claimed: BTreeSet<u64> = self.cursors.iter().filter_map(Cursor::region).collect();
            let mine: Vec<&Cursor> = self.cursors.iter().filter(|c| c.actor == actor && c.phase != Phase::Leaving).collect();
            let total = self.cursors.iter().filter(|c| c.phase != Phase::Leaving).count();
            if mine.len() >= fair || total >= TOTAL || self.spawned.get(&actor).is_some_and(|t| now - t < SPAWN_GAP) {
                continue;
            }
            let anchor = mine.last().map(|c| c.pos);
            let Some(r) = self.pick(
                actor,
                anchor.unwrap_or_else(|| centre(&regions.iter().find(|r| r.actor == actor).map_or(Rect::ZERO, |r| r.rect))),
                regions,
                &claimed,
            ) else {
                continue;
            };
            let id = self.next;
            self.next += 1;
            // It comes in from the side of its first place, or from where its sibling is.
            let angle = self.unit([id, r.seq, 9]) * std::f64::consts::TAU;
            let at = centre(&r.rect);
            let from = |p: (f64, f64), d: f64| (p.0 + d * angle.cos(), p.1 + d * angle.sin());
            let pos = from(anchor.unwrap_or(at), if anchor.is_some() { ENTRY / 4.0 } else { ENTRY });
            let mut c = Cursor { id, actor, pos, phase: Phase::Arriving, born: now, since: now, trip: None, plan: None, work: None, visits: 0 };
            claimed.insert(r.seq);
            self.go(&mut c, r, now);
            self.spawned.insert(actor, now);
            self.cursors.push(c);
        }
    }
}
