//! The warnings and the SQL, painted so that it is known which of their lines are whole on screen.

use std::sync::Arc;

use egui::text::TextWrapping;
use egui::{
    pos2, vec2, Align, Align2, CornerRadius, Galley, Label, Margin, Rect, RichText, Sense, Stroke,
    Ui, WidgetInfo, WidgetText, WidgetType,
};

use super::text::{font, layout, part};
use crate::state::write_reading::{CodeRow, CodeRows, Page, Reading};
use crate::state::write_shown::ShownText;
use crate::theme::Palette;

/// Room between the numbers and the text.
const GUTTER: f32 = 14.0;
/// Positions are rounded to pixels.
const ROUNDING: f32 = 0.5;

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
            view: ui.clip_rect().intersect(ui.ctx().screen_rect()),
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
    warnings: &[String],
    header: impl FnOnce(&mut Ui),
    sql: &ShownText,
    sql_lines: usize,
    memory: Memory,
) {
    let mut painted = Painted::new(ui);
    for (line, warning) in warnings.iter().enumerate() {
        let text = RichText::new(format!("⚠ {warning}")).color(p.warning);
        let galley = whole(ui, text);
        let label = ui.add(Label::new(galley.clone()));
        for row in &galley.rows {
            let rect = row.rect.translate(label.rect.min.to_vec2());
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

    let (is_focused, now) = ui.input(|i| (i.focused, i.time));
    if is_focused {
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
                    row.map(|row| row_rect(code.origin, row))
                }
            };
            if let Some(rect) = rect {
                // Not stuck to the edge.
                ui.scroll_to_rect(rect.expand2(vec2(0.0, 4.0)), Some(Align::Min));
            }
        }
    }
}

fn whole(ui: &Ui, text: RichText) -> Arc<Galley> {
    let wrap = Some(egui::TextWrapMode::Wrap);
    WidgetText::from(text).into_galley(ui, wrap, ui.available_width(), egui::TextStyle::Body)
}

struct Code {
    origin: egui::Pos2,
    /// If it is not the page of the last frame.
    changed: Option<(Page, CodeRows)>,
}

fn row_rect(origin: egui::Pos2, row: &CodeRow) -> Rect {
    let min = pos2(origin.x, origin.y + row.top);
    Rect::from_min_size(min, vec2(row.width, row.bottom - row.top))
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
        let gutter = digits as f32 * ui.fonts(|f| f.glyph_width(&font(), '0')) + GUTTER;
        let full = ui.available_width();
        let page = Page {
            screen: ui.ctx().screen_rect().size().into(),
            pixels_per_point: ui.ctx().pixels_per_point(),
            width: full - gutter,
            is_dark: ui.visuals().dark_mode,
        };
        let changed = (*memory.page != Some(page)).then(|| (page, rows_of(ui, p, sql, page.width)));
        let rows = changed.as_ref().map_or(&*memory.rows, |(_, rows)| rows);
        let (area, response) = ui.allocate_exact_size(vec2(full, rows.height), Sense::hover());
        // For whoever listens to it, the text is whole.
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &sql.text));
        let origin = pos2(area.left() + gutter, area.top());
        let view = painted.view;
        let on_screen = rows.between(view.top() - origin.y, view.bottom() - origin.y);
        for i in on_screen {
            let row = &rows.rows[i];
            let rect = row_rect(origin, row);
            let galley = part(ui, p, sql, row.text.clone());
            ui.painter().galley(rect.min, galley, p.text_primary);
            if row.starts_line {
                let at = pos2(origin.x - GUTTER, rect.top());
                let number = (row.line + 1).to_string();
                let painter = ui.painter();
                painter.text(at, Align2::RIGHT_TOP, number, font(), p.text_muted);
            }
            if painted.is_whole(rect) {
                painted.visible.push(painted.warnings.len() + i);
            }
        }
        Code { origin, changed }
    };
    frame.show(ui, show).inner
}

/// Laying out the whole text says where each row starts. It is only done when the page changes.
fn rows_of(ui: &Ui, p: &Palette, sql: &ShownText, width: f32) -> CodeRows {
    let galley = layout(ui, p, sql, TextWrapping::wrap_at_width(width));
    let (mut at, mut line, mut starts_line) = (0, 0, true);
    let rows = galley.rows.iter().map(|row| {
        let bytes: usize = row.glyphs.iter().map(|glyph| glyph.chr.len_utf8()).sum();
        let placed = CodeRow {
            text: at..at + bytes,
            top: row.rect.top(),
            bottom: row.rect.bottom(),
            width: row.rect.right(),
            line,
            starts_line,
        };
        at += bytes + usize::from(row.ends_with_newline);
        line += usize::from(row.ends_with_newline);
        starts_line = row.ends_with_newline;
        placed
    });
    let rows = CodeRows {
        rows: rows.collect(),
        height: galley.rect.height(),
    };
    debug_assert_eq!(at, sql.text.len());
    rows
}
