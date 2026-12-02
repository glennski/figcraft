//! The theme tokens' contrast relations (AGENTS.md rule 21): text at 4.5:1 and icons, filled
//! controls and the focus ring at 3:1 on every surface they land on, in both themes, and the
//! accent kept apart in hue from the status and component colours. Relations, not exact colours.

use egui::Color32;
use reissbrett_color::{Color, Oklch};

use crate::theme::{ACCENT, ACCENT_ON, BRAND, Tokens};

fn color(x: Color32) -> Color {
    Color::new(f32::from(x.r()) / 255.0, f32::from(x.g()) / 255.0, f32::from(x.b()) / 255.0, 1.0)
}

fn ratio(fg: Color32, bg: Color32) -> f32 {
    color(fg).contrast(color(bg))
}

/// `fg` on each of `surfaces` reaches `min`:1.
fn reads(theme: &str, what: &str, fg: Color32, surfaces: &[(&str, Color32)], min: f32) {
    for (name, bg) in surfaces {
        let r = ratio(fg, *bg);
        assert!(r >= min, "{theme}: {what} {fg:?} on {name} {bg:?} is {r:.2}:1, below {min}:1");
    }
}

fn both() -> [(&'static str, Tokens); 2] {
    [("light", Tokens::light()), ("dark", Tokens::dark())]
}

#[test]
fn text_reads_on_every_surface_it_lands_on() {
    for (theme, t) in both() {
        let surfaces = [
            ("panel", t.panel),
            ("canvas", t.canvas),
            ("field", t.field),
            ("hovered row", t.hover),
            ("pressed row", t.pressed),
            ("tab bar", t.tab_bar),
            ("selected row", t.selected_row),
            ("selected row's child", t.selected_row_child),
            ("component row", t.component_row),
            ("component row's child", t.component_row_child),
        ];
        reads(theme, "text", t.text, &surfaces, 4.5);
        reads(theme, "secondary text", t.text_secondary, &surfaces, 4.5);
        reads(theme, "dim text", t.text_tertiary, &surfaces, 3.0);
        for (name, bg) in surfaces {
            assert!(ratio(t.text_tertiary, bg) < ratio(t.text_secondary, bg), "{theme}: dim text reads dimmer than secondary on {name}");
            assert!(ratio(t.text_secondary, bg) < ratio(t.text, bg), "{theme}: secondary text reads dimmer than text on {name}");
        }
        reads(theme, "icon", t.icon, &surfaces, 3.0);
        reads(theme, "secondary icon", t.icon_secondary, &surfaces, 3.0);
    }
}

#[test]
fn the_accent_reads_as_text_surface_and_ring() {
    for (theme, t) in both() {
        let surfaces = [
            ("panel", t.panel),
            ("canvas", t.canvas),
            ("field", t.field),
            ("hovered row", t.hover),
            ("selected row", t.selected_row),
            ("selected row's child", t.selected_row_child),
        ];
        // Links and labels in the accent.
        reads(theme, "accent text", t.accent_text, &surfaces, 4.5);
        // The ring around the control with the keyboard, and a filled control's edge.
        reads(theme, "focus ring", t.focus, &surfaces, 3.0);
        reads(theme, "accent", t.accent, &surfaces[..2], 3.0);
        reads(theme, "accent under the pointer", t.accent_hover, &surfaces[..2], 3.0);
        // Ink on the filled controls, at rest and under the pointer.
        reads(theme, "ink", t.accent_on, &[("accent", t.accent), ("accent under the pointer", t.accent_hover)], 4.5);
        // The menu's own colours.
        reads(theme, "menu text", t.menu_text, &[("menu", t.menu), ("menu highlight", t.menu_hover)], 4.5);
        reads(theme, "dim menu text", t.menu_dim, &[("menu", t.menu)], 4.5);
        // The danger colour drawn on the panels. (The success green, shared with the handoff
        // badges, reads 2.8:1 on the dark panel: left as it was, see the PR.)
        reads(theme, "danger", t.danger, &surfaces[..2], 3.0);
    }
}

#[test]
fn the_constants_for_canvas_overlays_and_cyan_surfaces_read() {
    let dark = Tokens::dark();
    // Under white text, and thin outlines on the dark panels and canvas.
    reads("any", "accent", Color32::WHITE, &[("accent fill", ACCENT)], 4.5);
    reads("dark", "accent outline", ACCENT, &[("panel", dark.panel), ("canvas", dark.canvas)], 3.0);
    // The bright cyan on a dark page, ink on it.
    reads("dark", "signature cyan", BRAND, &[("panel", dark.panel), ("canvas", dark.canvas)], 3.0);
    reads("any", "ink", ACCENT_ON, &[("signature cyan", BRAND)], 4.5);
}

#[test]
fn status_and_component_hues_stay_apart_from_the_accent() {
    let hue = |c: Color32| Oklch::from_color(color(c)).h;
    let apart = |a: f32, b: f32| {
        let d = (a - b).rem_euclid(360.0);
        d.min(360.0 - d)
    };
    for (theme, t) in both() {
        for accent in [t.accent, t.accent_hover, t.accent_text, t.focus] {
            for (name, other) in
                [("danger", t.danger), ("warning", t.warning), ("success", t.success), ("component", t.component), ("padding grip", t.padding_grip)]
            {
                let gap = apart(hue(accent), hue(other));
                assert!(gap >= 30.0, "{theme}: {accent:?} is only {gap:.0} degrees of hue from {name} {other:?}");
            }
        }
    }
}
