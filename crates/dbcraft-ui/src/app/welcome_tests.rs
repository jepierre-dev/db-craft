//! The start page in windows of any width.

use egui::{Modifiers, Pos2, Rect, Shape, Vec2};

use super::tests::Harness;
use crate::views::welcome::SHORTCUTS;

#[test]
fn every_shortcut_is_seen_whole() {
    // The smallest window is of 860, and zoom leaves less.
    for width in [430.0, 573.0, 690.0, 860.0, 960.0, 1100.0, 1280.0, 1920.0] {
        let mut h = Harness::in_memory();
        h.screen = Vec2::new(width, 900.0);
        for _ in 0..5 {
            h.frame(Vec::new(), Modifiers::NONE);
        }
        let output = h.frame(Vec::new(), Modifiers::NONE);
        let window = Rect::from_min_size(Pos2::ZERO, h.screen);
        let seen = |label: &str| {
            let found = output.shapes.iter().any(|clipped| match &clipped.shape {
                Shape::Text(text) if text.galley.text() == label => {
                    let place = text.visual_bounding_rect();
                    let sight = window.intersect(clipped.clip_rect);
                    assert!(
                        sight.contains_rect(place),
                        "{label} is cut at {width}: {place} in {sight}"
                    );
                    true
                }
                _ => false,
            });
            found
        };
        for (key, label) in SHORTCUTS {
            assert!(seen(key) && seen(label), "{key} at {width}");
        }
    }
}
