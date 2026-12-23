use std::time::{Duration, Instant};

use dbcraft_complete::Proposal;
use egui::{
    Context, CornerRadius, FontId, Margin, Order, Pos2, Rect, RichText, ScrollArea, Sense, Stroke,
    Vec2,
};

use crate::state::completion::{List, VISIBLE_ROWS};
use crate::state::{CompletionState, SchemaNotice};
use crate::theme::{self, Palette};
use crate::views::completion_icons::paint_kind;

const ROW: f32 = 22.0;
const FOOT: f32 = 23.0;
/// From the edge to the text of a row, so that it lines up with the word being written.
const INDENT: f32 = 27.0;
const WIDTHS: std::ops::RangeInclusive<f32> = 230.0..=520.0;
const LABEL: FontId = FontId::monospace(13.0);
const DETAIL: FontId = FontId::proportional(11.5);
/// What Windows takes for a double click by default.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
pub const POPUP: &str = "completion_list";

pub enum PopupAction {
    Accept(usize),
    Refresh,
}

/// Draws the list next to the word it completes, never over its line.
pub fn render(
    ctx: &Context,
    p: &Palette,
    state: &mut CompletionState,
    notice: Option<SchemaNotice>,
    connected: bool,
) -> Option<PopupAction> {
    state.area = None;
    absorb_second_click(ctx, state);
    let (Some(list), Some(anchor)) = (&mut state.list, state.anchor) else {
        return None;
    };
    let rows = list.found.items.len();
    let height = rows.min(VISIBLE_ROWS) as f32 * ROW;
    let feet = usize::from(list.found.truncated) + usize::from(notice.is_some());
    let size = Vec2::new(
        width(ctx, &list.found.items),
        height + feet as f32 * FOOT + 8.0,
    );
    let screen = ctx.screen_rect().shrink(4.0);
    let fits_below = anchor.bottom() + 3.0 + size.y <= screen.bottom();
    let top = if fits_below || anchor.top() - screen.top() < screen.bottom() - anchor.bottom() {
        anchor.bottom() + 3.0
    } else {
        anchor.top() - 3.0 - size.y
    };
    let left = (anchor.left() - INDENT).min(screen.right() - size.x);
    let at = Pos2::new(left.max(screen.left()), top);

    let mut action = None;
    let area = egui::Area::new(egui::Id::new(POPUP))
        .order(Order::Foreground)
        .fixed_pos(at)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.bg_panel)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(3))
                .shadow(ui.visuals().popup_shadow)
                .show(ui, |ui| {
                    ui.set_width(size.x - 8.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if let Some(row) = render_rows(ui, p, list, height) {
                        action = Some(PopupAction::Accept(row));
                    }
                    if list.found.truncated {
                        foot(ui, p, |ui| {
                            ui.label(foot_text("Hay más: sigue escribiendo", p));
                        });
                    }
                    if let Some(notice) = notice {
                        foot(ui, p, |ui| {
                            if render_notice(ui, p, &notice, connected) {
                                action = Some(PopupAction::Refresh);
                            }
                        });
                    }
                });
        });
    state.area = Some(area.response.rect);
    action
}

/// Once a row is clicked the list is gone, and a second click would move the cursor behind it.
fn absorb_second_click(ctx: &Context, state: &mut CompletionState) {
    let recent = |at: &Instant| at.elapsed() < DOUBLE_CLICK;
    state.clicked.take_if(|(at, _)| !recent(at));
    if let Some((_, area)) = state.clicked {
        egui::Area::new(egui::Id::new("completion_clicked"))
            .order(Order::Foreground)
            .fixed_pos(area.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| ui.allocate_response(area.size(), Sense::click()));
        ctx.request_repaint_after(DOUBLE_CLICK);
    }
}

/// Enough for the longest of all the rows, so that it does not change while scrolling.
fn width(ctx: &Context, items: &[Proposal]) -> f32 {
    let (label, detail) = ctx.fonts(|f| (f.glyph_width(&LABEL, 'n'), f.glyph_width(&DETAIL, 'n')));
    let row = |item: &Proposal| {
        item.label.chars().count() as f32 * label + item.detail.chars().count() as f32 * detail
    };
    let longest = items.iter().map(row).fold(0.0, f32::max);
    (longest + INDENT + 44.0).clamp(*WIDTHS.start(), *WIDTHS.end())
}

fn render_rows(ui: &mut egui::Ui, p: &Palette, list: &mut List, height: f32) -> Option<usize> {
    let mut clicked = None;
    let reveal = std::mem::take(&mut list.reveal);
    let rows = list.found.items.len();
    ScrollArea::vertical()
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, true])
        .animated(false)
        .show_viewport(ui, |ui, viewport| {
            let width = ui.available_width();
            ui.set_height(rows as f32 * ROW);
            let top = ui.min_rect().left_top();
            let row_rect = |row: usize| {
                Rect::from_min_size(
                    top + Vec2::new(0.0, row as f32 * ROW),
                    Vec2::new(width, ROW),
                )
            };
            if reveal {
                ui.scroll_to_rect(row_rect(list.selected.unwrap_or(0)), None);
                ui.ctx().request_repaint();
            }
            let first = (viewport.top() / ROW).max(0.0) as usize;
            let last = ((viewport.bottom() / ROW).ceil().max(0.0) as usize).min(rows);
            for row in first..last {
                let selected = list.selected == Some(row);
                if render_row(ui, p, row_rect(row), row, &list.found.items[row], selected) {
                    clicked = Some(row);
                }
            }
        });
    clicked
}

fn render_row(
    ui: &egui::Ui,
    p: &Palette,
    rect: Rect,
    row: usize,
    item: &Proposal,
    selected: bool,
) -> bool {
    let response = ui.interact(rect, ui.id().with(row), Sense::click());
    let fill = match (selected, response.hovered()) {
        (true, _) => Some(p.bg_selected),
        (false, true) => Some(p.bg_hover),
        _ => None,
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
    }
    let center = rect.center().y;
    let icon = Rect::from_center_size(Pos2::new(rect.left() + 12.0, center), Vec2::splat(13.0));
    paint_kind(ui.painter(), icon, item.kind, p);

    // The name goes first: the detail takes what it leaves, and at least a third.
    let left = rect.left() + INDENT - 4.0;
    let right = rect.right() - 8.0;
    let total = right - left - 12.0;
    let room = if item.detail.is_empty() {
        total
    } else {
        total * 2.0 / 3.0
    };
    let label = theme::elided(ui, &item.label, LABEL, p.text_primary, room);
    let room = total - label.size().x;
    let at = Pos2::new(left, center - label.size().y * 0.5);
    ui.painter().galley(at, label, p.text_primary);
    if !item.detail.is_empty() {
        let detail = theme::elided(ui, &item.detail, DETAIL, p.text_secondary, room);
        let at = Pos2::new(right - detail.size().x, center - detail.size().y * 0.5);
        ui.painter().galley(at, detail, p.text_secondary);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            true,
            selected,
            &item.label,
        )
    });
    theme::clicked_once(&response)
}

fn foot(ui: &mut egui::Ui, p: &Palette, content: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), FOOT), Sense::hover());
    let edge = rect.top() + 1.0;
    ui.painter()
        .hline(rect.x_range(), edge, Stroke::new(1.0_f32, p.border_subtle));
    let inner = rect.shrink2(Vec2::new(8.0, 2.0));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(inner).layout(layout),
        content,
    );
}

fn foot_text(text: impl Into<String>, p: &Palette) -> RichText {
    RichText::new(text).size(11.5).color(p.text_secondary)
}

/// True if the user wants the schema to be read again.
fn render_notice(ui: &mut egui::Ui, p: &Palette, notice: &SchemaNotice, connected: bool) -> bool {
    let (text, retry) = match notice {
        SchemaNotice::Reading => ("Leyendo el esquema…".to_string(), None),
        SchemaNotice::Old(minutes) => {
            (format!("Esquema de hace {minutes} min"), Some("Actualizar"))
        }
        SchemaNotice::Failed(_) => ("No se pudo leer el esquema".to_string(), Some("Reintentar")),
        SchemaNotice::TooLarge => (
            "Esquema demasiado grande para sugerir".to_string(),
            Some("Reintentar"),
        ),
    };
    let label = ui.label(foot_text(text, p));
    if let SchemaNotice::Failed(reason) = notice {
        label.on_hover_text(*reason);
    }
    let Some(retry) = retry.filter(|_| connected) else {
        return false;
    };
    // As tall as the text next to it, or it hangs lower.
    ui.spacing_mut().interact_size.y = 0.0;
    ui.spacing_mut().button_padding = Vec2::ZERO;
    let link = egui::Button::new(RichText::new(retry).size(11.5).color(p.accent_fg)).frame(false);
    theme::clicked_once(&ui.add(link))
}
