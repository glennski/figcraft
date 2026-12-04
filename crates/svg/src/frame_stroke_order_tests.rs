//! A frame that doesn't clip its content exports its stroke before its children, as the renderer
//! paints it; one that clips strokes over them.

use reissbrett_color::{Color, Paint};
use reissbrett_doc::{Document, NodeKind, StrokeAlign};

use crate::{SvgOptions, export_svg};

/// Where the frame's black stroke and its red child's fill start in the SVG of a frame, clipping
/// its content or not.
fn order(clip: bool) -> (usize, usize) {
    let mut d = Document::new("stroke order");
    let p = d.first_page().unwrap();
    let f = d.create(p, NodeKind::Frame, "F", 0.0, 0.0, 100.0, 100.0).unwrap();
    let c = d.create(f, NodeKind::Rectangle, "C", 20.0, -10.0, 60.0, 20.0).unwrap();
    d.get_mut(c).unwrap().fills = vec![Paint::solid(Color::from_hex("FF0000").unwrap())];
    let n = d.get_mut(f).unwrap();
    (n.clip, n.fills, n.strokes) = (clip, vec![], vec![Paint::solid(Color::from_hex("00AA00").unwrap())]);
    (n.stroke.weight, n.stroke.align) = (4.0, StrokeAlign::Inside);
    let svg = export_svg(&d, &[f], &SvgOptions::default()).unwrap().to_lowercase();
    (svg.find("#00aa00").expect(&svg), svg.find("#ff0000").expect(&svg))
}

#[test]
fn an_unclipped_frames_stroke_is_written_before_its_children() {
    let (stroke, child) = order(false);
    assert!(stroke < child);
}

#[test]
fn a_clipping_frames_stroke_is_written_after_its_children() {
    let (stroke, child) = order(true);
    assert!(child < stroke);
}
