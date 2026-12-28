//! What the fonts really do with every character that the dialog shows as it is. Two different
//! texts must not look the same.

use std::collections::BTreeMap;

use dbcraft_core::{visible_sql, EngineKind};
use egui::epaint::text::UvRect;
use egui::{Color32, Context};

use super::text::{can_draw, font};

/// Identical where a name is expected. Known, and not marked.
const SAME_IN_CODE: [&str; 1] = ["Ð\u{110}"];

/// The same inside of a string or a comment, even next to Latin letters. The ones that are only
/// identical to a Latin letter in a word of their own alphabet are not here.
const SAME_IN_TEXT: [&str; 31] = [
    ",\u{375}",
    "-\u{2010}\u{2212}",
    ".\u{2024}",
    ":\u{2236}",
    ";\u{37e}",
    "{\u{ff5b}",
    "}\u{ff5d}",
    "~\u{223c}",
    "\u{af}\u{2c9}",
    "\u{b5}\u{3bc}",
    "\u{b7}\u{387}",
    "Ï\u{3aa}",
    "Ð\u{110}",
    "Ö\u{4e6}",
    "ö\u{4e7}",
    "ü\u{3cb}",
    "ħ\u{45b}",
    "Ÿ\u{3ab}",
    "\u{190}\u{25b}",
    "\u{393}\u{413}",
    "\u{394}\u{2206}",
    "\u{3a0}\u{41f}",
    "\u{3a6}\u{424}",
    "\u{3d5}\u{444}",
    "\u{1fbd}\u{1fbf}",
    "\u{2044}\u{2215}",
    "\u{2229}\u{22c2}",
    "\u{222a}\u{22c3}",
    "\u{2299}\u{2a00}",
    "\u{239c}\u{239f}\u{23a2}\u{23a5}\u{23aa}",
    "\u{25cb}\u{25ef}",
];

struct Fonts(Context);

impl Fonts {
    fn new() -> Self {
        let ctx = Context::default();
        crate::theme::fonts::install_fonts(&ctx);
        let _ = crate::test_frames::draw(&ctx, egui::RawInput::default(), |_| {});
        Self(ctx)
    }

    fn is_shown_as_it_is(&self, sql: &str) -> bool {
        let shown = visible_sql(sql, EngineKind::Postgres, |c| {
            self.0.fonts_mut(|f| can_draw(f, c))
        });
        shown.counts.total() == 0
    }

    /// Where each glyph is in the picture of the fonts, how far it goes, and only if it is any.
    fn glyphs(&self, text: &str) -> Vec<(UvRect, f32)> {
        let text = text.to_string();
        let white = Color32::WHITE;
        let galley = self.0.fonts_mut(|f| f.layout_no_wrap(text, font(), white));
        let glyphs = galley.rows.iter().flat_map(|row| &row.glyphs);
        let glyphs = glyphs.filter(|g| !g.uv_rect.is_nothing());
        glyphs.map(|g| (g.uv_rect, g.advance_width)).collect()
    }

    /// Every character that a string can have without a mark.
    fn characters(&self) -> Vec<char> {
        let all = '!'..=char::MAX;
        all.filter(|c| self.is_shown_as_it_is(&format!("'{c}'")))
            .collect()
    }
}

#[test]
fn every_character_that_is_not_marked_leaves_ink() {
    let fonts = Fonts::new();
    let characters = fonts.characters();
    assert!(characters.len() > 2_000);
    let alone: Vec<_> = characters
        .iter()
        .map(|c| fonts.glyphs(&c.to_string()))
        .collect();
    let picture = fonts.0.fonts_mut(|f| f.image());
    let has_ink = |rect: &UvRect| {
        let mut rows = rect.min[1]..rect.max[1];
        rows.any(|y| {
            let mut row = rect.min[0]..rect.max[0];
            row.any(|x| picture[(x.into(), y.into())].a() > 0)
        })
    };
    let blank = characters.iter().zip(&alone);
    let blank = blank.filter(|(_, glyphs)| !glyphs.iter().any(|(rect, _)| has_ink(rect)));
    let blank: Vec<_> = blank.map(|(c, _)| c).collect();
    assert!(blank.is_empty(), "alone: {blank:?}");

    // The font of the first one draws both, or neither is lost.
    for before in ['a', 'ñ', 'я', '1', '='] {
        let own = fonts.glyphs(&before.to_string()).len();
        let after = characters.iter().zip(&alone).filter(|(c, glyphs)| {
            let both = format!("{before}{c}");
            fonts.is_shown_as_it_is(&format!("'{both}'"))
                && fonts.glyphs(&both).len() != own + glyphs.len()
        });
        let lost: Vec<_> = after.map(|(c, _)| c).collect();
        assert!(lost.is_empty(), "after {before}: {lost:?}");
    }
    for (c, glyphs) in characters.iter().zip(&alone) {
        let twice = fonts.glyphs(&format!("{c}{c}"));
        assert_eq!(twice.len(), glyphs.len() * 2, "{c:?} twice");
    }
}

#[test]
fn no_two_characters_look_the_same_without_a_mark() {
    let fonts = Fonts::new();
    let drawn: Vec<_> = fonts
        .characters()
        .into_iter()
        .map(|c| (c, fonts.glyphs(&c.to_string())))
        .collect();
    let picture = fonts.0.fonts_mut(|f| f.image());
    let mut looks: BTreeMap<String, Vec<char>> = BTreeMap::new();
    for (c, glyphs) in drawn {
        let mut look = String::new();
        for (rect, width) in glyphs {
            look += &format!("{:?} {:?} {width}", rect.offset, rect.size);
            for y in rect.min[1]..rect.max[1] {
                for x in rect.min[0]..rect.max[0] {
                    look += &format!(" {}", picture[(x.into(), y.into())].a());
                }
            }
        }
        looks.entry(look).or_default().push(c);
    }
    // Alone and inside of a name: the sign of an operator, and the letters.
    let in_code = |c: char| {
        fonts.is_shown_as_it_is(&c.to_string()) || fonts.is_shown_as_it_is(&format!("\"a{c}b\""))
    };
    let in_text = |c: char| fonts.is_shown_as_it_is(&format!("'a{c}b'"));
    let same = |is_shown: &dyn Fn(char) -> bool| {
        let groups = looks.values();
        let groups = groups.map(|all| all.iter().filter(|c| is_shown(**c)).collect::<String>());
        let mut groups: Vec<_> = groups.filter(|g| g.chars().count() > 1).collect();
        groups.sort();
        groups
    };
    assert_eq!(same(&in_code), SAME_IN_CODE);
    assert_eq!(same(&in_text), SAME_IN_TEXT);
}
