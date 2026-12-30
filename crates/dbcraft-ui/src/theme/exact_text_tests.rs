use egui::text::LayoutJob;
use egui::{Color32, FontId, Galley, RawInput, Ui};
use unicode_segmentation::UnicodeSegmentation as _;

use super::{is_exact, layout, paragraphs};
use crate::test_frames::draw;
use crate::theme::sql_highlight::highlight_sql;
use crate::theme::Palette;

fn in_a_frame(mut test: impl FnMut(&Ui)) {
    let ctx = crate::test_frames::context();
    crate::theme::fonts::install_fonts(&ctx);
    // The fonts are there from the second frame on.
    for ready in [false, true] {
        let _ = draw(&ctx, RawInput::default(), |ui| {
            if ready {
                test(ui);
            }
        });
    }
}

/// Every glyph is of the character in its place. Marks can say they are of the letter
/// before them.
fn assert_in_order(galley: &Galley, case: &str) {
    let wrong = paragraphs(galley).find(|p| !p.is_exact());
    if let Some(p) = wrong {
        let text = &galley.text()[p.bytes];
        panic!(
            "{case}: {} glyphs, {} characters in {text:?}",
            p.glyphs, p.chars
        );
    }
    let mut rows = galley.rows.iter();
    for paragraph in paragraphs(galley) {
        let mut glyphs = Vec::with_capacity(paragraph.chars);
        for row in rows.by_ref() {
            glyphs.extend(row.glyphs.iter().map(|g| g.chr));
            if row.ends_with_newline {
                break;
            }
        }
        let text = &galley.text()[paragraph.bytes];
        let (mut glyphs, mut before) = (glyphs.into_iter(), ["", ""]);
        for cluster in text.graphemes(true) {
            for _ in cluster.chars() {
                let drawn = glyphs.next().unwrap();
                let fits = cluster.contains(drawn) || before.concat().contains(drawn);
                assert!(fits, "{case}: {drawn:?} in {text:?}");
            }
            before = [before[1], cluster];
        }
    }
}

fn plain(text: &str, font: &FontId, width: f32) -> LayoutJob {
    LayoutJob::simple(text.to_owned(), font.clone(), Color32::WHITE, width)
}

/// Those that the fonts have, those that they do not, and those that egui draws in pieces.
fn check_characters(range: std::ops::Range<u32>) {
    let all: Vec<char> = range
        .filter_map(char::from_u32)
        .filter(|c| *c != '\n')
        .collect();
    in_a_frame(|ui| {
        for font in [FontId::monospace(14.0), FontId::proportional(13.0)] {
            for some in all.chunks(512) {
                let lines = some
                    .iter()
                    .map(|c| format!("{c}'a{c}b{c}{c}é{c}\u{301}'\n"));
                let text: String = lines.collect();
                let case = format!("{:?} from U+{:04X}", font.family, some[0] as u32);
                assert_in_order(&layout(ui, plain(&text, &font, f32::INFINITY)), &case);
            }
        }
    });
}

#[test]
fn letters_and_signs_have_one_glyph_each() {
    check_characters(1..0x1000);
}

#[test]
fn more_letters_and_signs_have_one_glyph_each() {
    check_characters(0x1000..0x3000);
}

#[test]
fn compatibility_forms_have_one_glyph_each() {
    check_characters(0xF900..0x1_0000);
}

#[test]
fn emoji_have_one_glyph_each() {
    check_characters(0x1_F000..0x1_FB00);
}

#[test]
#[ignore = "measures all of them, for a minute: the CI does the usual ones"]
fn every_character_has_one_glyph() {
    let step = 0x4000;
    std::thread::scope(|s| {
        for lane in 0..4 {
            s.spawn(move || {
                let starts = (lane * step..0x3_4000).step_by(4 * step as usize);
                starts.for_each(|from| check_characters(from..from + step));
            });
        }
    });
    check_characters(0xE_0000..0xE_0200);
}

/// Mixed at random, in colors and in rows of any width.
#[test]
fn mixtures_have_one_glyph_for_each_character() {
    const PIECES: [&str; 26] = [
        "SELECT ",
        "'",
        "''",
        "\"",
        "a",
        " ",
        "\n",
        "\r\n",
        "\t",
        "-- ",
        "/*",
        "*/",
        "12.5",
        ";",
        "عربي",
        "مُحَمَّد",
        "שלום",
        "שָׁ",
        "\u{344}",
        "ḍ",
        "≰",
        "x\u{301}",
        "\u{301}",
        "👩\u{200d}👧",
        "ñ漢",
        "\u{202e}\u{200f}",
    ];
    let mut seed = 7_u32;
    let mut random = move |below: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % below
    };
    let palette = Palette::dark();
    in_a_frame(|ui| {
        for _ in 0..1_500 {
            let count = random(30);
            let text: String = (0..count).map(|_| PIECES[random(PIECES.len())]).collect();
            let width = [1.0, 30.0, 90.0, 400.0, f32::INFINITY][random(5)];
            let mono = FontId::monospace(14.0);
            let colored = highlight_sql(&text, mono, &palette, width);
            let mut one_line = plain(&text, &FontId::proportional(13.0), width);
            one_line.break_on_newline = false;
            for job in [colored, one_line] {
                let galley = layout(ui, job);
                assert_eq!(galley.text(), text);
                assert_in_order(&galley, &format!("{text:?} in {width}"));
            }
        }
    });
}

/// Nothing is lost from what is seen, nor moved.
#[test]
fn only_the_count_changes() {
    in_a_frame(|ui| {
        let job = || plain("ḍ \u{344} ⊬ fin", &FontId::monospace(14.0), f32::INFINITY);
        let (before, after) = (ui.fonts_mut(|f| f.layout_job(job())), layout(ui, job()));
        assert!(!is_exact(&before) && is_exact(&after));
        assert_eq!(before.size(), after.size());
        assert_eq!(before.num_vertices, after.num_vertices);
        assert_eq!(before.mesh_bounds, after.mesh_bounds);
    });
}

#[test]
fn what_does_not_change_is_done_once() {
    let ctx = crate::test_frames::context();
    let mut seen = Vec::new();
    for text in ["ḍ 1", "ḍ 1", "ḍ 2"] {
        let _ = draw(&ctx, RawInput::default(), |ui| {
            seen.push(layout(ui, plain(text, &FontId::monospace(14.0), 90.0)));
        });
    }
    // The first frame still has other fonts.
    let _ = draw(&ctx, RawInput::default(), |ui| {
        let again = layout(ui, plain("ḍ 2", &FontId::monospace(14.0), 90.0));
        assert!(std::sync::Arc::ptr_eq(&again, &seen[2]));
        assert_eq!((seen[1].text(), seen[2].text()), ("ḍ 1", "ḍ 2"));
    });
}
