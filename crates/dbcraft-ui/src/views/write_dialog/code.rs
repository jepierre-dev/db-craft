//! The warnings and the SQL, painted so that it is known which of their lines are whole on screen.

use std::ops::Range;
use std::sync::Arc;

use egui::text::TextWrapping;
use egui::{
    pos2, vec2, Align, Align2, CornerRadius, Galley, Label, Margin, Rect, Role, Sense, Stroke, Ui,
    WidgetInfo,
};

use super::text::{cut_note, font, layout, part, warning_line, CUT_SIGN};
use crate::state::write_reading::{CodeRow, CodeRows, Page, Reading};
use crate::state::write_shown::ShownText;
use crate::theme::Palette;

/// Room between the numbers and the text.
const GUTTER: f32 = 14.0;
/// Positions are rounded to pixels.
const ROUNDING: f32 = 0.5;
/// How far the letters of a row may go into the next ones: a Vietnamese capital needs all of it.
pub const OVERHANG: f32 = 4.0;
/// Around the SQL, inside its frame. The sign of a cut goes in the one on the right.
const MARGIN: Margin = Margin::symmetric(10, 8);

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
    /// Row by row, with the explanation of the sign: its line and where it is.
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

    /// A text above the SQL, which has to be seen too, row by row.
    fn notice(&mut self, ui: &mut Ui, line: usize, galley: Arc<Galley>) {
        let label = ui.add(Label::new(galley.clone()));
        for row in &galley.rows {
            let rect = row.rect().translate(label.rect.min.to_vec2());
            if self.is_whole(rect) {
                self.visible.push(self.warnings.len());
            }
            self.warnings.push((line, rect));
        }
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
        painted.notice(ui, line, warning_line(ui, p, warning));
    }
    header(ui);
    let Memory {
        reading,
        page,
        rows,
        goes_to_unseen,
    } = memory;
    let frame = egui::Frame::new()
        .fill(p.bg_input)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(MARGIN);
    let digits = sql_lines.to_string().len();
    let gutter = digits as f32 * ui.fonts_mut(|f| f.glyph_width(&font(), '0')) + GUTTER;
    let new_page = Page {
        screen: ui.ctx().content_rect().size().into(),
        pixels_per_point: ui.ctx().pixels_per_point(),
        width: ui.available_width() - frame.total_margin().sum().x - gutter,
        is_dark: ui.visuals().dark_mode,
    };
    // Before painting: whether the sign has to be explained depends on them.
    let is_changed = !ui.is_sizing_pass() && *page != Some(new_page);
    if is_changed {
        *page = Some(new_page);
        *rows = rows_of(ui, p, sql, new_page.width);
    }
    if rows.has_joins {
        // It has to be seen too, or the sign would mean nothing.
        painted.notice(ui, warnings.len(), cut_note(ui, p));
        ui.add_space(2.0);
    }
    let show = |ui: &mut Ui| numbered(ui, p, sql, rows, gutter, &mut painted);
    let origin = frame.show(ui, show).inner;
    if ui.is_sizing_pass() {
        return;
    }
    if is_changed {
        let first = warnings.len() + usize::from(rows.has_joins);
        let of_warnings = painted.warnings.iter().map(|(line, _)| *line);
        let of_code = rows.rows.iter().map(|row| first + row.line);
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
                    row.map(|row| row_rect(origin, row, 0.0))
                }
            };
            if let Some(rect) = rect {
                // Not stuck to the edge.
                ui.scroll_to_rect(rect.expand2(vec2(0.0, 4.0)), Some(Align::Min));
            }
        }
    }
}

fn row_rect(origin: egui::Pos2, row: &CodeRow, width: f32) -> Rect {
    let min = pos2(origin.x, origin.y + row.top);
    Rect::from_min_size(min, vec2(width, row.bottom - row.top))
}

/// The SQL with the number of each line. A long one goes on below, without a number, so nothing
/// is left at the side. Only the rows on screen are laid out and painted. Returns where the text
/// starts.
fn numbered(
    ui: &mut Ui,
    p: &Palette,
    sql: &ShownText,
    rows: &CodeRows,
    gutter: f32,
    painted: &mut Painted,
) -> egui::Pos2 {
    let size = vec2(ui.available_width(), rows.height);
    let (area, response) = ui.allocate_exact_size(size, Sense::hover());
    // For whoever listens to it, the text is whole.
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &sql.text));
    let origin = pos2(area.left() + gutter, area.top());
    let view = painted.view;
    let on_screen = rows.between(view.top() - origin.y, view.bottom() - origin.y);
    for i in on_screen {
        let row = &rows.rows[i];
        let galley = part(ui, p, sql, row.text.clone());
        let mut rect = row_rect(origin, row, galley.rect.width());
        // What is painted, and not only what was going to be.
        let is_all_of_it = galley.rows.len() == 1
            && galley.rect.height() <= rect.height() + ROUNDING
            && sql.text.get(row.text.clone()) == Some(galley.text());
        // Nothing gets to the other rows.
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
        if rows.joins_next(i, &sql.text) {
            rect = rect.union(cut_sign(ui, p, area.right(), rect));
        }
        if is_all_of_it && painted.is_whole(rect) {
            painted.visible.push(painted.warnings.len() + i);
        }
    }
    origin
}

/// In the margin, where the SQL never gets, and with a background that nothing in the SQL has.
/// Without it, nobody could tell a row that ends in a space from one that does not.
fn cut_sign(ui: &Ui, p: &Palette, right: f32, row: Rect) -> Rect {
    let margin = right..=right + f32::from(MARGIN.right);
    let rect = Rect::from_x_y_ranges(margin, row.y_range()).shrink2(vec2(1.0, 0.0));
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(2), p.warning);
    let at = rect.center_top();
    painter.text(at, Align2::CENTER_TOP, CUT_SIGN, font(), p.bg_input);
    rect
}

/// Laying out the whole text says where each row starts. It is only done when the page changes.
///
/// The cuts are always places of the text itself, so the rows are all of it whatever the font does.
/// egui gives glyphs and not characters: several characters can be one glyph, a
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
    out.has_joins = (0..out.rows.len()).any(|i| out.joins_next(i, &sql.text));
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

/// The best place to cut a text that is not after that byte: behind a space if there is any.
/// Never at the start.
fn good_cut(text: &str, most: usize) -> usize {
    let mut most = most.min(text.len());
    while !text.is_char_boundary(most) {
        most -= 1;
    }
    let spaces = text[..most].rmatch_indices(' ').map(|(at, _)| at + 1);
    spaces
        .chain([most])
        .find(|at| *at > 0)
        .or_else(|| text.chars().next().map(char::len_utf8))
        .unwrap_or(text.len())
}
