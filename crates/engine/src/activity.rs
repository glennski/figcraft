//! Where other people and an attached AI agent are changing the document, for the canvas to show
//! (the agent cursor swarm, see [`crate::swarm`]): a short list of recent change regions, each with
//! who made it, the rectangle it changed (page coordinates), the page and when.
//!
//! The list is fed by the real change notifications: a command an attached agent ran
//! ([`Session::note_agent`](crate::Session)), and the batches other people of a live session send
//! (the same path that shows their edits; agents that join a session over MCP-over-HTTP are
//! people there). Your own edits never enter it. It is display state: no undo step, never saved,
//! nothing sent to others. Times are seconds on the session's own clock ([`Activity::now`]) so the
//! model and everything built on it are plain data that tests drive with made-up times.

use std::collections::BTreeMap;

use reissbrett_doc::{Document, NodeId};
use reissbrett_geom::Rect;
use web_time::Instant;

/// How long a region stays on the list (seconds): the swarm has this long to get to it.
pub const TTL: f64 = 20.0;
/// Most regions kept; the oldest go first.
pub const MAX_REGIONS: usize = 96;
/// Most rectangles one notification adds (a large generation is a few dozen places, not hundreds).
pub const MAX_PER_CALL: usize = 64;
/// Changes this close (page units) to a region add to it.
const GAP: f64 = 8.0;

/// Who made a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ActorKey {
    /// The AI agent attached to this app ([`crate::agent`]).
    Agent,
    /// Another person (or an agent that joined as one) of a live session, by client id.
    Peer(u32),
}

/// What the canvas says about an actor: the name it signs with and, for a person of a live
/// session, the colour the session gave them (`#RRGGBB`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Actor {
    pub name: String,
    pub color: Option<String>,
}

/// One place that was changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    /// Its number: stays when more changes land in it, so a visitor can tell it was seen already.
    pub seq: u64,
    pub actor: ActorKey,
    /// The file (`DocState::uid`) and page it is on.
    pub doc: u64,
    pub page: NodeId,
    pub rect: Rect,
    /// When it was first and last changed.
    pub first: f64,
    pub at: f64,
    /// How many changes landed in it: a busier place keeps a visitor longer.
    pub hits: u32,
}

/// The recent change regions of a session.
#[derive(Clone, Debug)]
pub struct Activity {
    epoch: Instant,
    regions: Vec<Region>,
    actors: BTreeMap<ActorKey, Actor>,
    next: u64,
}

impl Default for Activity {
    fn default() -> Self {
        Self { epoch: Instant::now(), regions: Vec::new(), actors: BTreeMap::new(), next: 1 }
    }
}

/// A rectangle with finite corners, `x0 <= x1` and `y0 <= y1` (`None` for one that can't be placed).
fn tidy(r: Rect) -> Option<Rect> {
    let r = r.abs();
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()).then_some(r)
}

/// Whether `a` and `b` overlap or touch.
fn touches(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

impl Activity {
    /// Seconds on the session's clock.
    pub fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    /// Note that `actor` (shown as `info`) changed `rects` of page `page` in file `doc` at `now`.
    /// A rectangle that lands in or next to one of the actor's regions there adds to it, unless
    /// that would make it much larger than the two together.
    pub fn note(&mut self, now: f64, actor: ActorKey, info: Actor, doc: u64, page: NodeId, rects: impl IntoIterator<Item = Rect>) {
        self.prune(now);
        let mut any = false;
        for rect in rects.into_iter().filter_map(tidy).take(MAX_PER_CALL) {
            any = true;
            let near = rect.inflate(GAP, GAP);
            let host = self.regions.iter_mut().find(|r| {
                let same = (r.actor, r.doc, r.page) == (actor, doc, page);
                same && touches(near, r.rect) && {
                    let both = r.rect.union(rect);
                    // Generous for small places, so neighbouring small layers share a region.
                    both.area() <= 4.0 * (r.rect.area() + rect.area()) + 400.0
                }
            });
            match host {
                Some(r) => {
                    r.rect = r.rect.union(rect);
                    r.at = now;
                    r.hits = r.hits.saturating_add(1);
                }
                None => {
                    self.regions.push(Region { seq: self.next, actor, doc, page, rect, first: now, at: now, hits: 1 });
                    self.next += 1;
                }
            }
        }
        if any {
            self.actors.insert(actor, info);
        }
        let over = self.regions.len().saturating_sub(MAX_REGIONS);
        if over > 0 {
            self.regions.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.seq.cmp(&b.seq)));
            self.regions.drain(..over);
            self.regions.sort_by_key(|r| r.seq);
        }
    }

    /// [`note`](Self::note) for rectangles on several pages: `places` pairs each with its page.
    pub fn note_places(&mut self, now: f64, actor: ActorKey, info: Actor, doc: u64, places: Vec<(NodeId, Rect)>) {
        let mut pages: Vec<NodeId> = Vec::new();
        for (p, _) in &places {
            if !pages.contains(p) {
                pages.push(*p);
            }
        }
        for page in pages {
            let rects = places.iter().filter(|(p, _)| *p == page).map(|(_, r)| *r);
            self.note(now, actor, info.clone(), doc, page, rects);
        }
    }

    /// Drop what is older than [`TTL`] at `now`.
    pub fn prune(&mut self, now: f64) {
        self.regions.retain(|r| now - r.at < TTL);
        let actors = &mut self.actors;
        actors.retain(|k, _| self.regions.iter().any(|r| r.actor == *k));
    }

    /// The regions of page `page` of file `doc` that are still on the list at `now`, oldest first.
    pub fn regions(&self, now: f64, doc: u64, page: NodeId) -> Vec<Region> {
        self.regions.iter().filter(|r| r.doc == doc && r.page == page && now - r.at < TTL).cloned().collect()
    }

    /// How `actor` is shown.
    pub fn actor(&self, actor: ActorKey) -> Option<&Actor> {
        self.actors.get(&actor)
    }

    /// Whether nothing is on the list.
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }
}

/// The page-space rectangles of `ids` in `doc`, one per layer, each with the page it is on. The
/// innermost layers only (a parent whose child list changed is no place of its own), pages and
/// layers that are gone left out; `fallback` measures a layer that `doc` no longer holds (a
/// deleted one, in the version before).
pub fn places(doc: &Document, ids: &[NodeId], fallback: Option<&Document>) -> Vec<(NodeId, Rect)> {
    let parents: std::collections::HashSet<NodeId> =
        ids.iter().filter_map(|i| doc.node(*i).or_else(|| fallback?.node(*i))).filter_map(|n| n.parent).collect();
    let mut out = Vec::new();
    for id in ids.iter().filter(|i| !parents.contains(i)) {
        let from = if doc.contains(*id) { doc } else { fallback.filter(|d| d.contains(*id)).unwrap_or(doc) };
        let Some(n) = from.node(*id).filter(|n| !n.is_page()) else { continue };
        let (Some(page), Some(r)) = (from.page_of(n.id), from.world_bounds(n.id)) else { continue };
        out.push((page, r));
    }
    out
}
