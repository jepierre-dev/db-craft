use egui::{Align, Layout, Rect, RichText, TextEdit, Ui, UiBuilder};

use super::Request;
use crate::state::{DiagramState, DiagramView, MANY_TABLES};
use crate::theme::{self, exact_text, Icon, Palette};
use crate::views::count;

const WIDTH: f32 = 420.0;
const MAX_FOUND: usize = 8;

/// What is shown in place of the canvas while there is nothing to draw. Returns false if the
/// canvas goes there.
pub fn render(
    diagram: &mut DiagramState,
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    can_refresh: bool,
    request: &mut Option<Request>,
) -> bool {
    let empty = |d: &DiagramState| {
        let scene = d.scene.as_ref();
        scene.is_some_and(|s| s.graph().tables.is_empty())
    };
    if diagram.scene.is_some() && !empty(diagram) {
        return false;
    }
    ui.allocate_rect(rect, egui::Sense::hover());
    let width = WIDTH.min(rect.width() - 24.0);
    let top = rect.top() + (rect.height() * 0.22).min(140.0);
    let area = Rect::from_min_max(
        egui::pos2(rect.center().x - width * 0.5, top),
        egui::pos2(rect.center().x + width * 0.5, rect.bottom()),
    );
    let layout = Layout::top_down(Align::Center);
    ui.scope_builder(UiBuilder::new().max_rect(area).layout(layout), |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        let muted = |text: &str| RichText::new(text).color(p.text_muted).size(13.0);
        if diagram.reading.is_some() {
            ui.spinner();
            ui.label(muted("Leyendo la base de datos..."));
            if ui.add(theme::secondary_button(p, "Cancelar")).clicked() {
                *request = Some(Request::CancelRead);
            }
        } else if let Some(error) = diagram.layout_error.as_ref().or(diagram.error.as_ref()) {
            ui.label(RichText::new(error).color(p.danger).size(13.0));
            let retry = theme::secondary_button(p, "Reintentar");
            if can_refresh && ui.add(retry).clicked() {
                *request = Some(Request::Refresh);
            }
        } else if let Some(tables) = diagram.too_many {
            offer_a_part(diagram, ui, p, tables, request);
        } else if diagram.is_arranging() {
            ui.label(muted("Ordenando las tablas..."));
        } else {
            ui.label(muted("No hay tablas que mostrar."));
        }
    });
    true
}

/// Hundreds of tables can be drawn, but hardly read.
fn offer_a_part(
    diagram: &mut DiagramState,
    ui: &mut Ui,
    p: &Palette,
    tables: usize,
    request: &mut Option<Request>,
) {
    let title = format!("Este diagrama tendría {tables} tablas");
    ui.label(
        RichText::new(title)
            .color(p.text_primary)
            .size(16.0)
            .strong(),
    );
    let Some(source) = diagram.source.clone() else {
        return;
    };
    let by_schema = diagram.view == DiagramView::All && source.schemas.len() > 1;
    let schema = if by_schema { " elige un esquema," } else { "" };
    let text = format!(
        "Con más de {MANY_TABLES} cuesta orientarse. Busca una tabla para ver solo sus \
         vecinas,{schema} o dibújalo todo."
    );
    ui.label(RichText::new(text).color(p.text_secondary).size(13.0));
    ui.add_space(6.0);

    ui.add(
        TextEdit::singleline(&mut diagram.search)
            .layouter(&mut exact_text::line())
            .id(egui::Id::unique("diagram_large_search"))
            .hint_text(theme::placeholder("Buscar tabla", p))
            .margin(egui::Margin::symmetric(7, 4))
            .desired_width(f32::INFINITY),
    );
    let found = diagram.matches_in_database();
    let mut chosen = None;
    let bottom = 44.0;
    egui::ScrollArea::vertical()
        .id_salt("diagram_parts")
        .max_height((ui.available_height() - bottom).clamp(60.0, 340.0))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            if !diagram.search.trim().is_empty() {
                for &i in found.iter().take(MAX_FOUND) {
                    let key = &source.keys[i];
                    let icon = (Icon::Table, p.accent_fg);
                    if theme::list_row(ui, p, icon, &key.name, Some(&key.schema)).clicked() {
                        chosen = Some(DiagramView::Around {
                            table: key.clone(),
                            levels: 1,
                        });
                    }
                }
                let text = match found.len() {
                    0 => "Ninguna tabla coincide con la búsqueda.".to_string(),
                    n if n > MAX_FOUND => format!("y {} más", n - MAX_FOUND),
                    _ => String::new(),
                };
                if !text.is_empty() {
                    ui.label(RichText::new(text).color(p.text_muted).size(11.0));
                }
            } else if by_schema {
                for (schema, tables) in &source.schemas {
                    let icon = (Icon::Schema, p.text_secondary);
                    let detail = count(*tables, "tabla");
                    if theme::list_row(ui, p, icon, schema, Some(&detail)).clicked() {
                        chosen = Some(DiagramView::Schema(schema.clone()));
                    }
                }
            }
        });
    if let Some(view) = chosen {
        diagram.search.clear();
        *request = Some(Request::SetView(view));
    }
    ui.add_space(4.0);
    let all = format!("Dibujar las {tables}");
    if ui.add(theme::secondary_button(p, &all)).clicked() {
        diagram.search.clear();
        *request = Some(Request::DrawAll);
    }
}
