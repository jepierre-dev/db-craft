use dbcraft_diagram::Point;
use egui::{FontId, Id, Key, Margin, Modifiers, RichText, TextEdit, Ui};

use super::{input, Request, BARS_HEIGHT};
use crate::state::DiagramState;
use crate::theme::{self, icons, Icon, Palette};
use crate::views::count;

const MAX_RESULTS: usize = 8;
const SEARCH_WIDTH: f32 = 190.0;
/// Room for the buttons, which must never be covered.
const ACTIONS_WIDTH: f32 = 370.0;
const BUTTON_ZOOM: f32 = 1.25;

pub fn render(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette) -> Option<Request> {
    let mut request = None;
    // What is left under the bar is the canvas, which is what the buttons act on.
    let full = ui.available_rect_before_wrap();
    egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let canvas = Point::new(full.width(), full.height() - BARS_HEIGHT);
                search(diagram, ui, p, canvas);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    request = actions(diagram, ui, p, canvas);
                    let room = ui.available_width() - 12.0;
                    if let (Some(scene), true) = (&diagram.scene, room > 90.0) {
                        let graph = scene.graph();
                        let text = format!(
                            "{} · {}",
                            count(graph.tables.len(), "tabla"),
                            match graph.relations.len() {
                                1 => "1 relación".to_string(),
                                n => format!("{n} relaciones"),
                            }
                        );
                        let font = FontId::proportional(12.0);
                        ui.add_space(8.0);
                        theme::elided_label(ui, &text, font, p.text_secondary, room);
                    }
                });
            });
        });
    request
}

/// Buttons from right to left.
fn actions(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette, canvas: Point) -> Option<Request> {
    let mut request = None;
    let now = ui.input(|i| i.time);
    let center = Point::new(canvas.x * 0.5, canvas.y * 0.5);
    let ready = diagram.scene.is_some();

    ui.add_enabled_ui(ready, |ui| {
        theme::chevron_menu(ui, p, "Exportar", |ui| {
            for (label, action) in [
                ("Guardar como SVG", Request::SaveSvg),
                ("Guardar como Mermaid", Request::SaveMermaid),
                ("Copiar como Mermaid", Request::CopyMermaid),
            ] {
                if ui.button(label).clicked() {
                    request = Some(action);
                    ui.close_menu();
                }
            }
        });
    });
    let arrange = theme::ghost_button(ui, p, "Reordenar", None, ready && !diagram.is_arranging())
        .on_hover_text("Vuelve al orden automático y descarta las tablas movidas a mano");
    if arrange.clicked() {
        request = Some(Request::Rearrange);
    }
    let fit = theme::ghost_button(ui, p, "Ajustar", None, ready)
        .on_hover_text("Muestra el diagrama completo (0)");
    if fit.clicked() {
        input::fit(diagram, canvas, now);
    }

    if zoom_button(ui, p, ready, "+", "Acercar (+)") {
        diagram.stop_flight();
        diagram.camera.zoom_at(center, BUTTON_ZOOM);
    }
    let percent = format!("{:.0} %", diagram.camera.zoom * 100.0);
    ui.add_sized(
        [42.0, 20.0],
        egui::Label::new(RichText::new(percent).color(p.text_secondary).size(12.0)),
    );
    if zoom_button(ui, p, ready, "−", "Alejar (-)") {
        diagram.stop_flight();
        diagram.camera.zoom_at(center, 1.0 / BUTTON_ZOOM);
    }
    request
}

fn zoom_button(ui: &mut Ui, p: &Palette, enabled: bool, label: &str, tooltip: &str) -> bool {
    theme::ghost_button(ui, p, label, None, enabled)
        .on_hover_text(tooltip)
        .clicked()
}

fn search(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette, canvas: Point) {
    let id = Id::new("diagram_search");
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
        ui.memory_mut(|m| m.request_focus(id));
        diagram.search_open = true;
    }
    // Taken before the field, which would use them to move its own cursor.
    let focused = ui.memory(|m| m.has_focus(id));
    let take = |key| focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let (up, down) = (take(Key::ArrowUp), take(Key::ArrowDown));
    let (enter, escape) = (take(Key::Enter), take(Key::Escape));

    let width = (ui.available_width() - ACTIONS_WIDTH).clamp(100.0, SEARCH_WIDTH);
    icons::draw_inline_icon(ui, 15.0, Icon::Search, p.text_muted);
    // Without a drawing there is nowhere to go to.
    let field = ui.add_enabled(
        diagram.scene.is_some(),
        TextEdit::singleline(&mut diagram.search)
            .id(id)
            .hint_text(theme::placeholder("Buscar tabla (Ctrl+F)", p))
            .margin(Margin::symmetric(7, 4))
            .desired_width(width),
    );
    if field.changed() {
        diagram.search_index = 0;
        diagram.search_open = true;
    }
    if field.gained_focus() {
        diagram.search_open = true;
    }
    if escape {
        diagram.search_open = false;
        ui.memory_mut(|m| m.surrender_focus(id));
    }
    if diagram.scene.is_none() || !diagram.search_open || diagram.search.trim().is_empty() {
        return;
    }

    let mut found = diagram.matches();
    let hidden = found.len().saturating_sub(MAX_RESULTS);
    found.truncate(MAX_RESULTS);
    if !found.is_empty() {
        let n = found.len();
        let step = usize::from(down) + (n - 1) * usize::from(up);
        diagram.search_index = (diagram.search_index.min(n - 1) + step) % n;
    }
    let mut chosen = found.get(diagram.search_index).copied().filter(|_| enter);

    egui::Area::new(id.with("results"))
        .order(egui::Order::Foreground)
        .fixed_pos(field.rect.left_bottom() + egui::vec2(0.0, 6.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style())
                .fill(p.bg_panel)
                .show(ui, |ui| {
                    ui.set_width(270.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if found.is_empty() {
                        let text = "Ninguna tabla coincide con la búsqueda.";
                        ui.label(RichText::new(text).color(p.text_muted));
                    }
                    for (i, &index) in found.iter().enumerate() {
                        let Some(scene) = &diagram.scene else {
                            break;
                        };
                        let table = &scene.graph().tables[index];
                        let back = ui.painter().add(egui::Shape::Noop);
                        let icon = (Icon::Table, p.accent_fg);
                        let row = theme::list_row(ui, p, icon, &table.name, Some(&table.schema));
                        if i == diagram.search_index && !row.hovered() {
                            let shape = egui::Shape::rect_filled(row.rect, 4.0, p.bg_selected);
                            ui.painter().set(back, shape);
                        }
                        if row.clicked() {
                            chosen = Some(index);
                        }
                    }
                    if hidden > 0 {
                        let text = format!("y {hidden} más: escribe algo más del nombre");
                        ui.label(RichText::new(text).color(p.text_muted).size(11.0));
                    }
                });
        });

    if let Some(table) = chosen {
        diagram.search_open = false;
        ui.memory_mut(|m| m.surrender_focus(id));
        diagram.go_to(table, canvas, ui.input(|i| i.time));
        ui.ctx().request_repaint();
    }
}
