use egui::{FontData, FontDefinitions, FontFamily};

static INTER_TTF: &[u8] =
    &without_substitutions(*include_bytes!("../../assets/fonts/Inter-Variable.ttf"));
static JETBRAINS_MONO_TTF: &[u8] = &without_substitutions(*include_bytes!(
    "../../assets/fonts/JetBrainsMono-Regular.ttf"
));

/// Both fonts join signs into one: `!=` is drawn as `≠`, and `->` as an arrow. Here each character
/// has to look like what it is, above all in the SQL that somebody approves. Under another name,
/// nobody finds the table that says so (`GSUB`). It is done while compiling: it costs nothing.
const fn without_substitutions<const N: usize>(mut font: [u8; N]) -> [u8; N] {
    let tables = u16::from_be_bytes([font[4], font[5]]) as usize;
    let mut entry = 12;
    while entry < 12 + tables * 16 {
        let is_gsub = font[entry] == b'G'
            && font[entry + 1] == b'S'
            && font[entry + 2] == b'U'
            && font[entry + 3] == b'B';
        if is_gsub {
            // The names go in order, and this one keeps its place.
            font[entry + 3] = b'X';
        }
        entry += 16;
    }
    font
}

/// Installs embedded Inter (Proportional UI) and JetBrains Mono (SQL / Grid Monospace)
/// while keeping egui's built-in fonts as glyph fallbacks.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    fonts
        .font_data
        .insert("inter".to_owned(), FontData::from_static(INTER_TTF).into());
    fonts.font_data.insert(
        "jetbrains_mono".to_owned(),
        FontData::from_static(JETBRAINS_MONO_TTF).into(),
    );

    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.insert(0, "inter".to_owned());
    }
    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
        family.insert(0, "jetbrains_mono".to_owned());
    }

    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use egui::{Color32, FontId};

    use crate::test_frames::draw;

    #[test]
    fn signs_together_look_as_they_do_apart() {
        let ctx = crate::test_frames::context();
        super::install_fonts(&ctx);
        let _ = draw(&ctx, egui::RawInput::default(), |_| {});
        let glyphs = |text: &str, font: &FontId| {
            let text = text.to_owned();
            let galley = ctx.fonts_mut(|f| f.layout_no_wrap(text, font.clone(), Color32::WHITE));
            let glyphs = galley.rows[0].glyphs.iter();
            glyphs.map(|g| (g.chr, g.uv_rect)).collect::<Vec<_>>()
        };
        for font in [FontId::monospace(13.0), FontId::proportional(13.0)] {
            // A space keeps them apart, and is not compared.
            for pair in [
                "!=", "->", "<=", ">=", "<>", "=>", "--", "||", "::", "/*", "fi",
            ] {
                let apart: String = pair.chars().flat_map(|c| [c, ' ']).collect();
                let mut apart = glyphs(&apart, &font);
                apart.retain(|(c, _)| *c != ' ');
                let together = glyphs(pair, &font);
                assert_eq!(together.len(), apart.len());
                for ((chr, one), (_, other)) in together.iter().zip(&apart) {
                    let same = one.is_nothing() == other.is_nothing()
                        // It depends on where in the pixel it starts.
                        && (one.size - other.size).abs().max_elem() <= 1.0;
                    assert!(same, "{chr} in {pair}: {one:?} {other:?}");
                }
            }
        }
    }
}
