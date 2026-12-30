//! The buttons of the approval dialog in every window and with every zoom: each one in its place, and
//! none to press if the dialog does not fit.

use egui::{pos2, vec2, FullOutput, Modifiers, Rect, Shape, Vec2};

use super::tests::Harness;
use super::write_dialog_tests::{is_painted, open, try_to_approve};
use crate::state::write_review::samples::Sample;

const NONE: Modifiers = Modifiers::NONE;
const LABELS: [&str; 3] = [
    "Rechazar",
    "Rechazar y quitar la escritura",
    "Aprobar y ejecutar",
];
const NOTICE: &str = "No cabe todo";
/// In pixels. The first one is the smallest that there can be.
const WINDOWS: [(f32, f32); 7] = [
    (860.0, 540.0),
    (860.0, 1000.0),
    (960.0, 1040.0),
    (1080.0, 1900.0),
    (1280.0, 720.0),
    (1280.0, 860.0),
    (1920.0, 1040.0),
];

fn opened(screen: Vec2) -> Harness {
    let mut h = open(Sample::default());
    h.screen = screen;
    for _ in 0..10 {
        h.frame(Vec::new(), NONE);
    }
    h
}

/// Where that text is painted, whole, whether it is in sight or not.
fn place(output: &FullOutput, says: impl Fn(&str) -> bool) -> Option<Rect> {
    let texts = output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) if says(text.galley.text()) => {
                Some(text.galley.rect.translate(text.pos.to_vec2()))
            }
            _ => None,
        });
    texts.last()
}

fn check(h: &mut Harness, zoom: f32) {
    let output = h.frame(Vec::new(), NONE);
    let size = h.screen;
    let padding = h.ctx.global_style().spacing.button_padding;
    let buttons = LABELS.map(|label| {
        // Scrolled away it is not painted, and then it covers nothing.
        let text = place(&output, |text| text == label);
        text.map_or(Rect::NOTHING, |text| text.expand2(padding))
    });
    for (i, one) in buttons.iter().enumerate() {
        for (j, other) in buttons.iter().enumerate().skip(i + 1) {
            let shared = one.intersect(*other);
            let (a, b) = (LABELS[i], LABELS[j]);
            assert!(!shared.is_positive(), "{size} at {zoom}: «{a}» and «{b}»");
        }
    }
    let screen = Rect::from_min_size(pos2(0.0, 0.0), size);
    let title = place(&output, |text| text.starts_with("Un agente quiere"));
    let mut all = buttons
        .iter()
        .filter(|rect| rect.is_positive())
        .chain(&title);
    let is_inside = |rect: &Rect| screen.x_range().contains(rect.left()) && rect.right() <= size.x;
    let fits = all.all(is_inside);
    let notice = place(&output, |text| text.starts_with(NOTICE));
    assert!(
        fits || notice.is_some(),
        "{size} at {zoom}: out of the window"
    );
    if let Some(notice) = notice {
        assert!(is_inside(&notice), "{size} at {zoom}: {notice}");
    }
}

#[test]
fn the_buttons_are_never_one_over_another() {
    std::thread::scope(|s| {
        for (width, height) in WINDOWS {
            s.spawn(move || {
                for zoom in [0.8, 1.0, 1.25, 1.5, 1.75, 2.0, 2.2, 2.5, 3.0, 4.0, 5.0] {
                    let mut h = opened(vec2(width, height) / zoom);
                    check(&mut h, zoom);
                }
            });
        }
    });
}

/// Point by point, where the buttons go from one row to another.
#[test]
fn no_width_leaves_a_button_out() {
    std::thread::scope(|s| {
        for part in 0..4 {
            s.spawn(move || {
                let mut h = opened(vec2(560.0, 1000.0));
                for width in (170 + part * 100..270 + part * 100).step_by(3) {
                    h.screen.x = width as f32;
                    for _ in 0..6 {
                        h.frame(Vec::new(), NONE);
                    }
                    check(&mut h, 1.0);
                }
            });
        }
    });
}

/// Narrower than any real one: something does not get as narrow as that.
#[test]
fn a_dialog_that_goes_out_to_the_sides_says_so_and_cannot_be_approved() {
    let mut h = opened(vec2(130.0, 6000.0));
    assert!(is_painted(&mut h, NOTICE));
    h.pause(2.0);
    assert!(!is_painted(&mut h, " por ver."), "all of it has been seen");
    assert_eq!(try_to_approve(&mut h), 0);
}
