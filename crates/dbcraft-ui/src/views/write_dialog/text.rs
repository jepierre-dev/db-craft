use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use egui::epaint::text::FontsView;
use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, FontId, Galley, Label, TextFormat, Ui};

use crate::state::write_shown::{ShownText, Style};
use crate::theme::Palette;

/// The only font with a drawing for the brackets of the marks, so everything written by others
/// uses it. It is also the one to ask what it can draw.
pub fn font() -> FontId {
    FontId::monospace(12.5)
}

/// Whether a character leaves something on the screen. That the font says that it has it is not
/// enough: some are empty.
pub fn can_draw(fonts: &mut FontsView<'_>, c: char) -> bool {
    if c.is_ascii() || !fonts.has_glyph(&font(), c) {
        return c.is_ascii_graphic() || c == ' ';
    }
    let galley = fonts.layout_no_wrap(c.to_string(), font(), Color32::WHITE);
    galley.mesh_bounds.is_positive()
}

/// What `shown` makes of a text of others, asking the font that paints it.
pub fn can_draw_in<R>(ui: &Ui, shown: impl FnOnce(&mut dyn FnMut(char) -> bool) -> R) -> R {
    ui.fonts_mut(|f| shown(&mut |c| can_draw(f, c)))
}

/// At the end of a row that goes on in the next one without a blank between them.
pub const CUT_SIGN: &str = "¬";

/// What that sign means, for whoever finds one.
pub fn cut_note(ui: &Ui, p: &Palette) -> Arc<Galley> {
    let mut job = LayoutJob {
        wrap: TextWrapping::wrap_at_width(ui.available_width()),
        ..LayoutJob::default()
    };
    let mut sign = TextFormat::simple(font(), p.bg_input);
    sign.background = p.warning;
    job.append(CUT_SIGN, 0.0, sign);
    let text = " La línea sigue abajo y donde se corta no hay ningún espacio.";
    let words = egui::TextStyle::Body.resolve(ui.style());
    job.append(text, 0.0, TextFormat::simple(words, p.text_secondary));
    ui.fonts_mut(|f| f.layout_job(job))
}

fn color(style: Style, p: &Palette) -> Color32 {
    match style {
        Style::Plain => p.text_primary,
        Style::Keyword => p.sql_keyword,
        Style::Number => p.sql_number,
        Style::Literal => p.sql_string,
        Style::Name => p.sql_identifier,
        Style::Sign => p.sql_operator,
        Style::Comment => p.sql_comment,
        Style::Mark => p.danger,
    }
}

pub fn layout(ui: &Ui, p: &Palette, shown: &ShownText, wrap: TextWrapping) -> Arc<Galley> {
    lay_out(ui, p, shown, 0..shown.text.len(), wrap)
}

/// A row of a text, which already fits.
pub fn part(ui: &Ui, p: &Palette, shown: &ShownText, part: Range<usize>) -> Arc<Galley> {
    lay_out(ui, p, shown, part, TextWrapping::no_max_width())
}

fn lay_out(
    ui: &Ui,
    p: &Palette,
    shown: &ShownText,
    part: Range<usize>,
    wrap: TextWrapping,
) -> Arc<Galley> {
    let mut job = LayoutJob {
        wrap,
        ..LayoutJob::default()
    };
    for (text, style) in shown.part(part) {
        let mut format = TextFormat::simple(font(), color(style, p));
        // Not only the color tells code from what does not run.
        format.italics = style == Style::Comment;
        if style == Style::Mark {
            format.background = p.danger_bg;
        }
        job.append(text, 0.0, format);
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A warning: amber, wrapped, with the sign in front and any misleading character marked in red,
/// so a table name an agent chose cannot hide one inside a notice.
pub fn warning_line(ui: &Ui, p: &Palette, shown: &ShownText) -> Arc<Galley> {
    let wrap = TextWrapping::wrap_at_width(ui.available_width());
    let mut job = LayoutJob {
        wrap,
        ..LayoutJob::default()
    };
    job.append("⚠ ", 0.0, TextFormat::simple(font(), p.warning));
    for (text, style) in shown.part(0..shown.text.len()) {
        let mut format = TextFormat::simple(font(), color_or_warning(style, p));
        if style == Style::Mark {
            format.background = p.danger_bg;
        }
        job.append(text, 0.0, format);
    }
    ui.fonts_mut(|f| f.layout_job(job))
}

/// A marked character is always red; the rest of a warning stays amber.
fn color_or_warning(style: Style, p: &Palette) -> Color32 {
    match style {
        Style::Mark => p.danger,
        _ => p.warning,
    }
}

/// Whole, in as many lines as it needs.
pub fn wrapped(ui: &mut Ui, p: &Palette, shown: &ShownText) {
    let wrap = TextWrapping::wrap_at_width(ui.available_width());
    let galley = layout(ui, p, shown, wrap);
    ui.add(Label::new(galley).selectable(false));
}

/// A name cut to fit, for where nothing is decided.
pub fn single_line(
    ui: &mut Ui,
    p: &Palette,
    width: f32,
    shown: impl FnOnce(&mut dyn FnMut(char) -> bool) -> ShownText,
) {
    let shown = can_draw_in(ui, shown);
    let galley = layout(ui, p, &shown, TextWrapping::truncate_at_width(width));
    ui.add(Label::new(galley).selectable(false));
}

/// Minutes and seconds, rounded up: it reaches zero when there is no time left.
pub fn countdown(left: Duration) -> String {
    let seconds = left.as_millis().div_ceil(1000);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_countdown_only_reaches_zero_at_the_end() {
        let at = |ms| countdown(Duration::from_millis(ms));
        assert_eq!(at(600_000), "10:00");
        assert_eq!(at(491_200), "8:12");
        assert_eq!(at(1), "0:01");
        assert_eq!(at(0), "0:00");
    }

    #[test]
    fn the_font_draws_the_marks_and_the_ordinary_signs() {
        let ctx = crate::test_frames::context();
        crate::theme::fonts::install_fonts(&ctx);
        crate::test_frames::draw(&ctx, egui::RawInput::default(), |_| {
            ctx.fonts_mut(|f| {
                let mut drawable: Vec<char> = (' '..='~').collect();
                drawable.extend("⟦⟧ñÑáéíóúü¿¡«»€¬".chars());
                for c in drawable {
                    assert!(f.has_glyph(&font(), c), "{c}");
                }
                assert!(!f.has_glyph(&font(), '\u{12000}'));
            });
        });
    }
}
