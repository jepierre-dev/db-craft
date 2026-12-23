//! Everything about the selected table that can be changed, or about the whole design if there is
//! none. The canvas has shortcuts for some of it, but here it can all be done with the keyboard.

mod columns;
mod field;
mod keys;
mod overview;
mod table;

pub use table::problem_text;

use egui::{Margin, Rect, RichText, Ui, UiBuilder};

use crate::state::DiagramState;
use crate::theme::{self, Palette};
use field::Changes;

pub const WIDTH: f32 = 350.0;
const MARGIN: i8 = 12;

pub fn render(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette, rect: Rect) {
    let mut changes = Changes::default();
    ui.painter().rect_filled(rect, 0.0, p.bg_panel);
    let line = egui::Stroke::new(1.0_f32, p.border_subtle);
    ui.painter().vline(rect.left(), rect.y_range(), line);

    let mut ui = ui.new_child(UiBuilder::new().max_rect(rect).id_salt("design_panel"));
    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    // The selected table changes while a new drawing is being made. Nobody should notice.
    let table = diagram
        .selected
        .and_then(|i| diagram.drawn_table(i))
        .cloned();
    let is_removed = diagram.selected.is_some_and(|i| diagram.is_removed(i));
    let left_out = diagram.left_out.clone();
    let mut go_to = None;
    let mut add_column = false;
    let Some(editing) = diagram.editing.as_deref_mut() else {
        return;
    };
    egui::ScrollArea::vertical()
        .id_salt(("design_panel", table.as_ref().map(|t| &t.id)))
        .auto_shrink([false, false])
        .show(&mut ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin::same(MARGIN))
                .show(ui, |ui| {
                    ui.set_width(WIDTH - 2.0 * f32::from(MARGIN));
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
                    notice(editing, ui, p);
                    match &table {
                        Some(table) if is_removed => table::removed(ui, p, table),
                        Some(table) => {
                            // As it is in the design now, not as it was drawn.
                            let table = editing.design.table(&table.id).cloned();
                            let Some(table) = table else {
                                return;
                            };
                            table::header(editing, ui, p, &table, &mut changes);
                            add_column = columns::render(editing, ui, p, &table, &mut changes);
                            keys::render(editing, ui, p, &table, &mut changes);
                        }
                        None => {
                            overview::render(editing, ui, p, &left_out, &mut changes, &mut go_to)
                        }
                    }
                });
        });

    // The field went away with its text, because something else was selected.
    if !changes.draft_seen {
        diagram.finish_draft();
    }
    for edit in &changes.edits {
        diagram.edit(edit);
    }
    if let (true, Some(table)) = (add_column, table) {
        diagram.add_column(&table.id);
    }
    if let Some(id) = go_to {
        let found = diagram.table_of(&id);
        if let Some(found) = found {
            let now = ui.input(|i| i.time);
            diagram.go_to(found, diagram.canvas, now);
            ui.ctx().request_repaint();
        }
    }
}

fn notice(editing: &mut crate::state::Editing, ui: &mut Ui, p: &Palette) {
    let Some(notice) = &editing.notice else {
        return;
    };
    let (fg, bg, border) = match notice.is_error {
        true => (p.danger, p.danger_bg, p.danger_border),
        false => (p.warning, p.warning_bg, p.warning),
    };
    theme::status_banner(ui, &notice.text, fg, bg, border);
    ui.add_space(4.0);
}

fn section(ui: &mut Ui, p: &Palette, title: &str) {
    ui.add_space(12.0);
    ui.label(
        RichText::new(title)
            .color(p.text_primary)
            .size(13.0)
            .strong(),
    );
}

fn muted(p: &Palette, text: impl Into<String>) -> RichText {
    RichText::new(text).color(p.text_muted).size(11.5)
}

/// A mark with the room of a letter.
fn mark(ui: &mut Ui, p: &Palette, status: Option<dbcraft_design::Status>) {
    use dbcraft_design::Status;
    use dbcraft_diagram::Mark;
    let (mark, tip) = match status {
        None => (Mark::Same, ""),
        Some(Status::New) => (Mark::New, "Nuevo"),
        Some(Status::Changed) => (Mark::Changed, "Cambiado"),
        Some(Status::Removed) => (Mark::Removed, "Se elimina"),
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(10.0, 22.0), egui::Sense::hover());
    super::marks::paint(ui.painter(), p, rect.center(), 9.0, mark);
    if !tip.is_empty() {
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, tip));
        response.on_hover_text(tip);
    }
}

/// Button that shows or hides the details of a row.
fn disclosure(ui: &mut Ui, p: &Palette, open: bool, name: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 22.0), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, p.bg_hover);
    }
    let c = rect.center();
    let (a, b) = (3.5, 2.0);
    let points = match open {
        true => [(-a, -b), (0.0, b), (a, -b)],
        false => [(-b, -a), (b, 0.0), (-b, a)],
    };
    let points = points.map(|(x, y)| c + egui::vec2(x, y)).to_vec();
    let stroke = egui::Stroke::new(1.4_f32, p.text_secondary);
    ui.painter().add(egui::Shape::line(points, stroke));
    let label = format!(
        "{} de {name}",
        if open {
            "Ocultar detalles"
        } else {
            "Ver detalles"
        }
    );
    theme::as_button(ui, p, &response, true, &label);
    response.on_hover_text(label).clicked()
}
