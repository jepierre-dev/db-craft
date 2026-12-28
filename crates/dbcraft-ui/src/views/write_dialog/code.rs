//! The warnings and the SQL, painted so that it is known which of their lines are whole on screen.

use std::ops::Range;

use dbcraft_core::is_combining;
use egui::text::TextWrapping;
use egui::{
    pos2, vec2, Align, Align2, CornerRadius, Label, Margin, Rect, Role, Sense, Stroke, Ui,
    WidgetInfo,
};

use super::text::{font, layout, part, warning_line};
use crate::state::write_reading::{CodeRow, CodeRows, Page, Reading};
use crate::state::write_shown::ShownText;
use crate::theme::Palette;

/// Room between the numbers and the text.
const GUTTER: f32 = 14.0;
/// Positions are rounded to pixels.
const ROUNDING: f32 = 0.5;
/// How far the letters of a row may go into the next ones: a Vietnamese capital needs all of it.
pub const OVERHANG: f32 = 4.0;

/// What the dialog remembers between frames.
pub struct Memory<'a> {
    pub reading: &'a mut Reading,
    pub page: &'a mut Option<Page>,
    pub rows: &'a mut CodeRows,
    pub goes_to_unseen: &'a mut bool,
}

/// Painted in this frame, from the first warning to the last line of the SQL.
struct Painted {
    /// What is really on screen.
    view: Rect,
    /// Whatever is painted over this dialog.
    covers: Vec<Rect>,
    /// Row by row: its line and where it is.
    warnings: Vec<(usize, Rect)>,
    visible: Vec<usize>,
}

impl Painted {
    fn new(ui: &Ui) -> Self {
        Self {
            view: ui.clip_rect().intersect(ui.ctx().content_rect()),
            covers: covers(ui),
            warnings: Vec::new(),
            visible: Vec::new(),
        }
    }

    fn is_whole(&self, row: Rect) -> bool {
        self.view.expand(ROUNDING).contains_rect(row)
            && !self.covers.iter().any(|cover| cover.intersects(row))
    }
}

/// Everything that is above this layer, wherever it comes from.
fn covers(ui: &Ui) -> Vec<Rect> {
    let own = ui.layer_id();
    ui.ctx().memory(|memory| {
        let above = memory.layer_ids().skip_while(|layer| *layer != own).skip(1);
        above
            .filter(|layer| memory.areas().is_visible(layer))
            .filter_map(|layer| memory.area_rect(layer.id))
            .collect()
    })
}

pub fn render(
    ui: &mut Ui,
    p: &Palette,
    warnings: &[ShownText],
    header: impl FnOnce(&mut Ui),
    sql: &ShownText,
    sql_lines: usize,
    memory: Memory,
) {
    let mut painted = Painted::new(ui);
    for (line, warning) in warnings.iter().enumerate() {
        // Every name in a warning comes from the database or the agent and was already marked, so
        // a direction mark or a line break hidden in a table name cannot pass for text.
        let galley = warning_line(ui, p, warning);
        let label = ui.add(Label::new(galley.clone()));
        for row in &galley.rows {
            let rect = row.rect().translate(label.rect.min.to_vec2());
            if painted.is_whole(rect) {
                painted.visible.push(painted.warnings.len());
            }
            painted.warnings.push((line, rect));
        }
    }
    header(ui);
    let code = numbered(ui, p, sql, sql_lines, &mut painted, &memory);
    if ui.is_sizing_pass() {
        return;
    }
    let Memory {
        reading,
        page,
        rows,
        goes_to_unseen,
    } = memory;
    if let Some((new_page, new_rows)) = code.changed {
        *page = Some(new_page);
        *rows = new_rows;
        let of_warnings = painted.warnings.iter().map(|(line, _)| *line);
        let of_code = rows.rows.iter().map(|row| warnings.len() + row.line);
        reading.start(of_warnings.chain(of_code));
    }

    let (is_in_front, now) = ui.input(|i| {
        // Not every system tells whether the window is covered.
        let is_visible = i.viewport().visible() != Some(false);
        (i.focused && is_visible, i.time)
    });
    if is_in_front {
        if let Some(left) = reading.look(painted.visible.iter().copied(), now) {
            let left = std::time::Duration::from_secs_f64(left + 0.01);
            ui.ctx().request_repaint_after(left);
        }
    } else {
        reading.look_away();
    }
    if std::mem::take(goes_to_unseen) {
        if let Some(row) = reading.first_unseen() {
            let rect = match painted.warnings.get(row) {
                Some((_, rect)) => Some(*rect),
                None => {
                    let row = rows.rows.get(row - painted.warnings.len());
                    row.map(|row| row_rect(code.origin, row, 0.0))
                }
            };
            if let Some(rect) = rect {
                // Not stuck to the edge.
                ui.scroll_to_rect(rect.expand2(vec2(0.0, 4.0)), Some(Align::Min));
            }
        }
    }
}

struct Code {
    origin: egui::Pos2,
    /// If it is not the page of the last frame.
    changed: Option<(Page, CodeRows)>,
}

fn row_rect(origin: egui::Pos2, row: &CodeRow, width: f32) -> Rect {
    let min = pos2(origin.x, origin.y + row.top);
    Rect::from_min_size(min, vec2(width, row.bottom - row.top))
}

/// The SQL with the number of each line. A long one goes on below, without a number, so nothing
/// is left at the side. Only the rows on screen are laid out and painted.
fn numbered(
    ui: &mut Ui,
    p: &Palette,
    sql: &ShownText,
    lines: usize,
    painted: &mut Painted,
    memory: &Memory,
) -> Code {
    let frame = egui::Frame::new()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8));
    let show = |ui: &mut Ui| {
        let digits = lines.to_string().len();
        let gutter = digits as f32 * ui.fonts_mut(|f| f.glyph_width(&font(), '0')) + GUTTER;
        let full = ui.available_width();
        let page = Page {
            screen: ui.ctx().content_rect().size().into(),
            pixels_per_point: ui.ctx().pixels_per_point(),
            width: full - gutter,
            is_dark: ui.visuals().dark_mode,
        };
        let changed = (*memory.page != Some(page)).then(|| (page, rows_of(ui, p, sql, page.width)));
        let rows = changed.as_ref().map_or(&*memory.rows, |(_, rows)| rows);
        let (area, response) = ui.allocate_exact_size(vec2(full, rows.height), Sense::hover());
        // For whoever listens to it, the text is whole.
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &sql.text));
        let origin = pos2(area.left() + gutter, area.top());
        let view = painted.view;
        let on_screen = rows.between(view.top() - origin.y, view.bottom() - origin.y);
        for i in on_screen {
            let row = &rows.rows[i];
            let galley = part(ui, p, sql, row.text.clone());
            let rect = row_rect(origin, row, galley.rect.width());
            // What is painted, and not only what was going to be.
            let is_all_of_it = galley.rows.len() == 1
                && galley.rect.height() <= rect.height() + ROUNDING
                && sql.text.get(row.text.clone()) == Some(galley.text());
            // An accent does not get to the other rows.
            let mut clip = ui.clip_rect();
            clip.min.y = clip.min.y.max(rect.top() - OVERHANG);
            clip.max.y = clip.max.y.min(rect.bottom() + OVERHANG);
            let painter = ui.painter().with_clip_rect(clip);
            painter.galley(rect.min, galley, p.text_primary);
            if row.starts_line {
                let at = pos2(origin.x - GUTTER, rect.top());
                let number = (row.line + 1).to_string();
                let painter = ui.painter();
                painter.text(at, Align2::RIGHT_TOP, number, font(), p.text_muted);
            }
            if is_all_of_it && painted.is_whole(rect) {
                painted.visible.push(painted.warnings.len() + i);
            }
        }
        Code { origin, changed }
    };
    frame.show(ui, show).inner
}

/// Laying out the whole text says where each row starts. It is only done when the page changes.
///
/// The cuts are always places of the text itself, so the rows are all of it whatever the font does.
/// egui gives glyphs and not characters: an accent is a glyph that says the letter it goes on, a
/// character can have several, and those of a text from right to left go backwards.
fn rows_of(ui: &Ui, p: &Palette, sql: &ShownText, width: f32) -> CodeRows {
    let galley = layout(ui, p, sql, TextWrapping::wrap_at_width(width));
    if galley.text() != sql.text || galley.rows.is_empty() {
        return CodeRows::broken();
    }
    let height = galley.rect.height() / galley.rows.len() as f32;
    let mut laid_out = galley.rows.iter();
    let (mut out, mut at) = (CodeRows::default(), 0);
    for (line, text) in sql.text.split('\n').enumerate() {
        // Where each row of the line ends, if its glyphs are its characters one by one.
        let (mut ends, mut end) = (Vec::new(), at);
        let mut chars = text.chars();
        let mut is_exact = true;
        for row in laid_out.by_ref() {
            for glyph in &row.glyphs {
                is_exact &= chars.next() == Some(glyph.chr);
                end += glyph.chr.len_utf8();
            }
            ends.push(end);
            if row.ends_with_newline {
                break;
            }
        }
        let whole = at..at + text.len();
        if !is_exact || chars.next().is_some() || ends.last() != Some(&whole.end) {
            ends = measured(ui, p, sql, whole.clone(), width);
        }
        for (i, end) in ends.into_iter().enumerate() {
            let top = out.rows.len() as f32 * height;
            out.rows.push(CodeRow {
                text: at..end,
                top,
                bottom: top + height,
                line,
                starts_line: i == 0,
            });
            at = end;
        }
        at = whole.end + 1;
    }
    out.height = out.rows.len() as f32 * height;
    match out.are_all_of(&sql.text) {
        true => out,
        false => CodeRows::broken(),
    }
}

/// The same for a line that egui does not lay out character by character. Each row is guessed from
/// the width of its characters, and shortened until it really fits.
fn measured(ui: &Ui, p: &Palette, sql: &ShownText, line: Range<usize>, width: f32) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut start = line.start;
    while start < line.end {
        let rest = &sql.text[start..line.end];
        let mut room = width;
        let fits = ui.fonts_mut(|f| {
            rest.char_indices().find(|(_, c)| {
                room -= f.glyph_width(&font(), *c);
                room < 0.0
            })
        });
        let mut len = fits.map_or(rest.len(), |(at, _)| at);
        if len < rest.len() {
            len = good_cut(rest, len);
        }
        loop {
            let galley = part(ui, p, sql, start..start + len);
            if galley.rect.width() <= width || rest[..len].chars().nth(1).is_none() {
                break;
            }
            len = good_cut(rest, len * 3 / 4);
        }
        start += len;
        ends.push(start);
    }
    if ends.is_empty() {
        ends.push(line.end);
    }
    ends
}

/// The best place to cut a text that is not after that byte: behind a space, or at least not
/// between a letter and its accent. Never at the start.
fn good_cut(text: &str, most: usize) -> usize {
    let mut most = most.min(text.len());
    while !text.is_char_boundary(most) {
        most -= 1;
    }
    let spaces = text[..most].rmatch_indices(' ').map(|(at, _)| at + 1);
    let letters = text[..most].char_indices().rev().map(|(at, _)| at);
    let is_apart = |at: &usize| *at > 0 && !text[*at..].starts_with(is_combining);
    spaces
        .chain([most])
        .chain(letters)
        .find(is_apart)
        .or_else(|| text.chars().next().map(char::len_utf8))
        .unwrap_or(text.len())
}
