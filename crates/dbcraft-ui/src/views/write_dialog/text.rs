use std::sync::Arc;
use std::time::Duration;

use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, CornerRadius, FontId, Galley, Label, Margin, Stroke, TextFormat, Ui};

use crate::state::write_shown::{ShownText, Style};
use crate::theme::Palette;

/// The only font with a drawing for the brackets of the marks, so everything written by others
/// uses it. It is also the one to ask what it can draw.
pub fn font() -> FontId {
    FontId::monospace(12.5)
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

fn layout(ui: &Ui, p: &Palette, shown: &ShownText, wrap: TextWrapping) -> Arc<Galley> {
    let mut job = LayoutJob {
        wrap,
        ..LayoutJob::default()
    };
    for (range, style) in &shown.spans {
        let mut format = TextFormat::simple(font(), color(*style, p));
        // Not only the color tells code from what does not run.
        format.italics = *style == Style::Comment;
        if *style == Style::Mark {
            format.background = p.danger_bg;
        }
        job.append(&shown.text[range.clone()], 0.0, format);
    }
    ui.fonts(|f| f.layout_job(job))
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
    let shown = ui.fonts(|f| shown(&mut |c| f.has_glyph(&font(), c)));
    let galley = layout(ui, p, &shown, TextWrapping::truncate_at_width(width));
    ui.add(Label::new(galley).selectable(false));
}

/// The SQL with the number of each line. A long one goes on below, without a number, so nothing
/// is left at the side. Returns whether its end is on screen.
pub fn numbered(ui: &mut Ui, p: &Palette, shown: &ShownText) -> bool {
    let frame = egui::Frame::new()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8));
    let code = frame.show(ui, |ui| {
        let digits = lines(shown).to_string().len();
        let gutter = digits as f32 * ui.fonts(|f| f.glyph_width(&font(), '0')) + 14.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(gutter);
            let wrap = TextWrapping::wrap_at_width(ui.available_width());
            let galley = layout(ui, p, shown, wrap);
            let label = ui.add(Label::new(galley.clone()).selectable(false));
            let origin = label.rect.min;
            let mut number = Some(1);
            let mut last = 1;
            for row in &galley.rows {
                let rect = row.rect.translate(origin.to_vec2());
                if let Some(number) = number.filter(|_| ui.is_rect_visible(rect)) {
                    let at = egui::pos2(origin.x - 14.0, rect.top());
                    let text = number.to_string();
                    let painter = ui.painter();
                    painter.text(at, Align2::RIGHT_TOP, text, font(), p.text_muted);
                }
                last += usize::from(row.ends_with_newline);
                number = row.ends_with_newline.then_some(last);
            }
            ui.set_min_width(ui.available_width());
            label.rect
        })
        .inner
    });
    let seen = ui.clip_rect().intersect(ui.ctx().screen_rect());
    let end = code.inner.bottom();
    !ui.is_sizing_pass() && seen.top() < end && end <= seen.bottom()
}

pub fn lines(shown: &ShownText) -> usize {
    shown.text.matches('\n').count() + 1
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
        let ctx = egui::Context::default();
        crate::theme::fonts::install_fonts(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|f| {
                let mut drawable: Vec<char> = (' '..='~').collect();
                drawable.extend("⟦⟧ñÑáéíóúü¿¡«»€".chars());
                for c in drawable {
                    assert!(f.has_glyph(&font(), c), "{c}");
                }
                assert!(!f.has_glyph(&font(), '\u{12000}'));
            });
        });
    }
}
