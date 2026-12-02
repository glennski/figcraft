//! The agent cursor swarm on the canvas: a few arrow cursors glide to where an AI agent or another
//! person is changing the file and work there ([`reissbrett_engine::swarm`] decides where each is;
//! this module maps it to the screen and draws it). Display only: nothing here changes the file,
//! the undo history or what others see.
//!
//! The positions are page coordinates, mapped by the view every frame, so panning and zooming keep
//! each cursor on what it works on. A cursor outside the canvas shows as a small badge on the
//! canvas edge, in its colour with its initials, on the side it is. People who send a pointer of
//! their own (anyone hovering the canvas in a live session) get no swarm cursor: theirs is the
//! real one. With reduced motion nothing travels: a still cursor marks each actor's latest place.
//! Frames are asked for only while something is on screen, so an idle canvas costs nothing.

use std::time::Duration;

use egui::epaint::Mesh;
use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use reissbrett_doc::NodeId;
use reissbrett_engine::activity::{ActorKey, Region};
use reissbrett_engine::swarm::{Phase, Swarm, View};
use serde_json::{Value, json};

use crate::FigApp;
use crate::a11y;
use crate::i18n::tr;
use crate::theme::{AGENT, Tokens, semibold};

/// Fixed so a run is the same every time.
const SEED: u64 = 0x00A6_E27C;
/// A cursor this far (points) inside the canvas edge shows as itself; further out as a badge.
const EDGE: f32 = 6.0;
/// How far the badge sits from the canvas edge.
const BADGE_INSET: f32 = 20.0;
const BADGE_RADIUS: f32 = 10.0;

/// The pointer's outline, in points from its tip (it points up and to the left).
const ARROW: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 17.0), (4.3, 13.2), (7.3, 20.0), (10.2, 18.8), (7.3, 12.2), (12.6, 12.2)];
/// The pointer cut into triangles (indices into [`ARROW`]).
const ARROW_FILL: [[u32; 3]; 5] = [[0, 1, 2], [0, 2, 5], [0, 5, 6], [2, 3, 4], [2, 4, 5]];

/// What the window keeps of the swarm.
pub struct SwarmUi {
    swarm: Swarm,
    /// The file and page the cursors belong to: another one in front starts again.
    of: Option<(u64, NodeId)>,
    /// What was drawn last (`ui.inspect`).
    placed: Vec<Placed>,
}

impl Default for SwarmUi {
    fn default() -> Self {
        Self { swarm: Swarm::new(SEED), of: None, placed: Vec::new() }
    }
}

/// A cursor on the screen.
#[derive(Clone, Debug)]
pub(crate) struct Placed {
    pub view: View,
    pub name: String,
    pub fill: Color32,
    /// Where it is drawn (the tip, or the badge's centre).
    pub at: Pos2,
    /// Outside the canvas: a badge at its edge, pointing `toward` where the cursor is.
    pub edge: Option<egui::Vec2>,
}

/// The cursors for `now` (seconds on the engine's activity clock), placed on the screen.
pub(crate) fn frame(app: &mut FigApp, now: f64, reduce: bool) -> Vec<Placed> {
    let Ok(ds) = app.session.ds() else {
        app.ui.live.swarm.swarm.clear();
        return Vec::new();
    };
    let (uid, page, on) = (ds.uid, ds.page, ds.view.agent_cursors);
    let swarm = &mut app.ui.live.swarm;
    if swarm.of != on.then_some((uid, page)) {
        swarm.swarm.clear();
        swarm.of = on.then_some((uid, page));
    }
    if !on {
        swarm.placed.clear();
        return Vec::new();
    }
    // Someone with a pointer of their own is shown by it.
    let live = app.session.live_of(uid);
    let regions: Vec<Region> = app
        .session
        .activity
        .regions(now, uid, page)
        .into_iter()
        .filter(|r| match r.actor {
            ActorKey::Agent => true,
            ActorKey::Peer(id) => live.presence.get(&id).is_none_or(|p| p.cursor.is_none()),
        })
        .collect();
    let swarm = &mut app.ui.live.swarm;
    swarm.swarm.step(now, &regions, reduce);
    let views = swarm.swarm.views(now);
    let canvas = app.canvas.rect;
    let placed: Vec<Placed> = views.into_iter().map(|v| place(app, canvas, v)).collect();
    app.ui.live.swarm.placed.clone_from(&placed);
    placed
}

/// `v` on the screen, with its name and colour.
fn place(app: &FigApp, canvas: Rect, v: View) -> Placed {
    let info = app.session.activity.actor(v.actor);
    let name = info.map(|a| a.name.as_str()).filter(|n| !n.is_empty()).map_or_else(|| tr("Someone").to_string(), str::to_string);
    let fill = match (v.actor, info.and_then(|a| a.color.as_deref())) {
        (_, Some(c)) => crate::live::color(c),
        (ActorKey::Agent, None) => AGENT,
        (ActorKey::Peer(id), None) => crate::live::people(id as usize),
    };
    let screen = app.to_screen(v.pos.0, v.pos.1);
    let (at, edge) = if canvas.shrink(EDGE).contains(screen) {
        (screen, None)
    } else {
        let inner = canvas.shrink(BADGE_INSET.min(canvas.width() / 4.0).min(canvas.height() / 4.0));
        let at = pos2(screen.x.clamp(inner.min.x, inner.max.x), screen.y.clamp(inner.min.y, inner.max.y));
        (at, Some(screen - at))
    };
    Placed { view: v, name, fill, at, edge }
}

/// Draw the swarm over the canvas.
pub fn draw(app: &mut FigApp, ui: &mut Ui, painter: &Painter, ctx: &egui::Context) {
    let reduce = app.reduce_motion();
    let now = app.session.activity.now();
    let placed = frame(app, now, reduce);
    let t = Tokens::get(ctx);
    for p in &placed {
        let alpha = p.view.alpha;
        match p.edge {
            None => {
                arrow(painter, p.at, alpha, &t);
                let chip = chip(painter, p.at + vec2(14.0, 20.0), &p.name, p.fill, alpha);
                // Screen readers hear who is making changes, under the name that is shown.
                let key = ("agent_cursor", p.view.actor);
                let resp = ui.interact(chip, ui.scope_id().with(key), Sense::hover());
                a11y::announced(&resp, &p.name, tr("is making changes"));
            }
            Some(toward) => badge(painter, p, toward, alpha, &t),
        }
    }
    if app.ui.live.swarm.swarm.animating() {
        ctx.request_repaint();
    } else if !placed.is_empty() {
        // Still markers (reduced motion) go a while after the last change.
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

/// Our pointer: a black arrow edged in white with a soft shadow, its tip at `tip`.
fn arrow(painter: &Painter, tip: Pos2, alpha: f32, t: &Tokens) {
    let points = |off: egui::Vec2| ARROW.map(|(x, y)| tip + off + vec2(x, y));
    let mesh = |c: Color32, off: egui::Vec2| {
        let mut m = Mesh::default();
        for p in points(off) {
            m.colored_vertex(p, c);
        }
        for [a, b, c] in ARROW_FILL {
            m.add_triangle(a, b, c);
        }
        Shape::mesh(m)
    };
    painter.add(mesh(t.shadow.gamma_multiply(alpha), vec2(1.0, 2.0)));
    painter.add(mesh(Color32::BLACK.gamma_multiply(alpha), vec2(0.0, 0.0)));
    painter.add(Shape::closed_line(points(vec2(0.0, 0.0)).to_vec(), Stroke::new(1.5, Color32::WHITE.gamma_multiply(alpha))));
}

/// A name chip in the actor's colour with its text; returns where it is.
fn chip(painter: &Painter, anchor: Pos2, name: &str, fill: Color32, alpha: f32) -> Rect {
    let ink = crate::live::text_on(fill).gamma_multiply(alpha);
    let galley = painter.layout_no_wrap(name.to_string(), semibold(11.0), ink);
    let r = Align2::LEFT_TOP.anchor_size(anchor, galley.size() + vec2(12.0, 6.0));
    painter.rect_filled(r, CornerRadius::same(4), fill.gamma_multiply(alpha));
    painter.galley(r.min + vec2(6.0, 3.0), galley, ink);
    r
}

/// A cursor out of view: a disc with the actor's initials on the canvas edge, and a small triangle
/// on its far side pointing the way to the cursor.
fn badge(painter: &Painter, p: &Placed, toward: egui::Vec2, alpha: f32, t: &Tokens) {
    let dir = if toward.length() > 1e-3 { toward.normalized() } else { vec2(0.0, -1.0) };
    let c = p.at;
    painter.circle_filled(c + vec2(0.0, 1.5), BADGE_RADIUS, t.shadow.gamma_multiply(alpha));
    crate::live::avatar(painter, c, BADGE_RADIUS, &p.name, p.fill.gamma_multiply(alpha));
    painter.circle_stroke(c, BADGE_RADIUS + 0.75, Stroke::new(1.5, Color32::WHITE.gamma_multiply(alpha)));
    let (base, side) = (c + dir * (BADGE_RADIUS + 2.0), vec2(-dir.y, dir.x) * 4.5);
    let tip = c + dir * (BADGE_RADIUS + 8.0);
    painter.add(Shape::convex_polygon(
        vec![tip, base + side, base - side],
        p.fill.gamma_multiply(alpha),
        Stroke::new(1.0, Color32::WHITE.gamma_multiply(alpha)),
    ));
}

/// The swarm for `ui.inspect`: who, where on the screen, and what each cursor is doing.
pub(crate) fn inspect(app: &FigApp) -> Value {
    let phase = |p: Phase| match p {
        Phase::Arriving => "arriving",
        Phase::Working => "working",
        Phase::Travelling => "travelling",
        Phase::Idle => "idle",
        Phase::Leaving => "leaving",
        Phase::Marker => "marker",
    };
    let list: Vec<Value> = app
        .ui
        .live
        .swarm
        .placed
        .iter()
        .map(
            |p| json!({"name": p.name, "x": p.at.x, "y": p.at.y, "phase": phase(p.view.phase), "offScreen": p.edge.is_some(), "alpha": p.view.alpha}),
        )
        .collect();
    Value::Array(list)
}

#[cfg(test)]
mod tests {
    use reissbrett_engine::Session;
    use serde_json::json;

    use super::{Placed, frame};
    use crate::FigApp;
    use crate::present_tests::Ui;
    use reissbrett_engine::swarm::Phase;

    /// An agent makes a rectangle near the middle of the view.
    fn agent_edit(u: &mut Ui) {
        let p = json!({"x": -60, "y": -40, "width": 120, "height": 80});
        u.app.session.execute_as(Some("Claude"), "shape.rectangle", &p).unwrap();
    }

    /// Step the swarm from `from` to `to` seconds (50 ms apart): what is drawn at the end.
    fn step(app: &mut FigApp, from: f64, to: f64) -> Vec<Placed> {
        let (mut t, mut last) = (from, Vec::new());
        while t <= to {
            last = frame(app, t, false);
            t += 0.05;
        }
        last
    }

    fn near(a: reissbrett_geom::Point, b: (f64, f64)) -> bool {
        (a.x - b.0).abs() < 0.05 && (a.y - b.1).abs() < 0.05
    }

    #[test]
    fn a_cursor_stays_on_its_place_when_the_view_zooms_and_pans() {
        let mut u = Ui::new(Session::new());
        let t0 = u.app.session.activity.now();
        agent_edit(&mut u);
        // Step until a cursor is working on the new layer.
        let (mut t, mut c) = (t0, None);
        while c.is_none() && t < t0 + 5.0 {
            c = frame(&mut u.app, t, false).into_iter().find(|p| p.view.phase == Phase::Working);
            t += 0.05;
        }
        let c = c.expect("a cursor works on the new layer");
        assert!(c.edge.is_none() && u.app.canvas.rect.contains(c.at), "in view it is drawn where the page point is");
        assert!(near(u.app.to_page(c.at), c.view.pos));
        // Zooming and panning move it on the screen, but not off its place on the page.
        let view = &mut u.app.session.ds_mut().unwrap().view;
        (view.zoom, view.cx, view.cy) = (1.5, c.view.pos.0 + 30.0, c.view.pos.1 + 20.0);
        let after = frame(&mut u.app, t, false);
        let moved = after.iter().find(|p| p.view.id == c.view.id).expect("the same cursor");
        assert!(near(u.app.to_page(moved.at), moved.view.pos), "still mapped by the view");
        assert!((moved.at - c.at).length() > 1.0, "so it is elsewhere on the screen");
    }

    #[test]
    fn a_cursor_out_of_view_waits_on_the_canvas_edge() {
        let mut u = Ui::new(Session::new());
        let t0 = u.app.session.activity.now();
        agent_edit(&mut u);
        step(&mut u.app, t0, t0 + 2.0);
        u.app.session.ds_mut().unwrap().view.cx = 50_000.0;
        let placed = step(&mut u.app, t0 + 2.05, t0 + 2.1);
        let c = placed.iter().find(|p| p.edge.is_some()).expect("it is off screen");
        assert!(u.app.canvas.rect.contains(c.at), "its badge is on the canvas");
        assert!(c.edge.is_some_and(|d| d.x < 0.0), "on the side it is on (to the left: the view moved right)");
    }

    #[test]
    fn the_setting_turns_the_cursors_off_and_on() {
        let mut u = Ui::new(Session::new());
        let t0 = u.app.session.activity.now();
        agent_edit(&mut u);
        assert!(!step(&mut u.app, t0, t0 + 2.0).is_empty());
        u.app.session.execute("view.agentCursors", &json!({"on": false})).unwrap();
        assert!(step(&mut u.app, t0 + 2.05, t0 + 3.0).is_empty(), "off: nothing is drawn");
        u.app.session.execute("view.agentCursors", &json!({"on": true})).unwrap();
        agent_edit(&mut u);
        let t1 = u.app.session.activity.now() + 3.0;
        assert!(!step(&mut u.app, t1, t1 + 2.0).is_empty(), "on again");
    }

    #[test]
    fn with_reduced_motion_a_still_marker_stands_where_the_agent_works() {
        let mut u = Ui::new(Session::new());
        let t0 = u.app.session.activity.now();
        agent_edit(&mut u);
        let marked = |u: &mut Ui, t: f64| frame(&mut u.app, t, true);
        let (a, b) = (marked(&mut u, t0 + 0.1), marked(&mut u, t0 + 2.0));
        assert_eq!(a.len(), 1);
        assert!(a.iter().all(|p| p.view.phase == Phase::Marker));
        assert_eq!(a[0].at, b[0].at, "it does not travel");
        assert_eq!(a[0].name, "Claude (agent)");
    }
}
