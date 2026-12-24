use std::time::Duration;

use egui::{FontId, Margin, RichText, Ui};

use super::Request;
use crate::state::{DiagramState, DiagramView, LeftOut, MinimapUse, MAX_LEVELS};
use crate::theme::{self, Icon, Palette};
use crate::views::count;

const MINUTE: Duration = Duration::from_secs(60);
const MENU_NAME: usize = 24;
const MENU_HEIGHT: f32 = 320.0;

/// Second bar: which part of the database is in view, what is left out of it, and how fresh it is.
pub fn render(
    diagram: &DiagramState,
    ui: &mut Ui,
    p: &Palette,
    can_refresh: bool,
) -> Option<Request> {
    let mut request = None;
    egui::Frame::new()
        .fill(p.bg_panel)
        .inner_margin(Margin {
            left: 8,
            right: 8,
            top: 0,
            bottom: 4,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_height(26.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    request = actions(diagram, ui, p, can_refresh);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if diagram.source.is_some() {
                            request = view_menu(diagram, ui, p).or(request.take());
                            request = levels(diagram, ui, p).or(request.take());
                            left_out(diagram, ui, p);
                        }
                    });
                });
            });
        });
    request
}

fn actions(diagram: &DiagramState, ui: &mut Ui, p: &Palette, can_refresh: bool) -> Option<Request> {
    let mut request = None;
    if diagram.reading.is_some() && diagram.source.is_some() {
        if theme::ghost_button(ui, p, "Cancelar", None, true).clicked() {
            request = Some(Request::CancelRead);
        }
    } else if diagram.connection.is_some() {
        let ready = can_refresh && diagram.reading.is_none();
        let icon = Some((Icon::Refresh, p.text_secondary));
        let tip = if can_refresh {
            "Vuelve a leer la base de datos. Las tablas que ya están no se mueven."
        } else {
            "Conéctate de nuevo a esta base de datos para actualizar el diagrama."
        };
        let refresh = theme::ghost_button(ui, p, "Actualizar", icon, ready).on_hover_text(tip);
        if refresh.clicked() {
            request = Some(Request::Refresh);
        }
    }
    if diagram.editing.is_none() && diagram.connection.is_some() {
        let ready = diagram.can_edit() && !diagram.is_arranging();
        let edit = theme::ghost_button(ui, p, "Editar", None, ready).on_hover_text(
            "Prepara cambios en la base de datos. No se aplican hasta que lo digas.",
        );
        if edit.clicked() {
            request = Some(Request::StartEditing);
        }
    }
    // The plan of changes takes the place of the drawing.
    let shows_plan = diagram.editing.as_ref().is_some_and(|e| e.shows_page());
    if diagram.scene.is_some() && !shows_plan {
        let (label, tip) = match (diagram.minimap_use, diagram.minimap) {
            (MinimapUse::AllInView, _) => (
                "Mostrar minimapa",
                "No hace falta ahora: el diagrama ya se ve entero. Acércalo para usarlo.",
            ),
            (MinimapUse::NoRoom, _) => (
                "Mostrar minimapa",
                "No cabe en un espacio tan pequeño. Agranda la ventana para usarlo.",
            ),
            (MinimapUse::Useful, true) => ("Ocultar minimapa", "Quita el plano de la esquina"),
            (MinimapUse::Useful, false) => (
                "Mostrar minimapa",
                "Pone en la esquina un plano del diagrama entero",
            ),
        };
        let ready = diagram.minimap_use == MinimapUse::Useful;
        let minimap = theme::ghost_switch(ui, p, "minimapa", label, ready).on_hover_text(tip);
        if minimap.clicked() {
            request = Some(Request::ToggleMinimap);
        }
    }
    age(diagram, ui, p);
    request
}

/// How fresh the drawing is. It goes after the buttons, so that they stay where they are when
/// the text changes.
fn age(diagram: &DiagramState, ui: &mut Ui, p: &Palette) {
    if diagram.source.is_none() || diagram.connection.is_none() {
        return;
    }
    let read = diagram.read_at.map(|at| ago(at.elapsed()));
    let is_checking = diagram.reading.is_some();
    let (text, color) = match read {
        _ if diagram.has_late_read() => (
            "La base cambió: se actualizará cuando termines".to_string(),
            p.warning,
        ),
        _ if diagram.layout_error.is_some() => {
            ("No se pudo ordenar el diagrama".to_string(), p.danger)
        }
        // It stays until another read ends well: what is drawn may no longer be true.
        read if diagram.error.is_some() && !is_checking => {
            let age = read.map(|age| format!(": esto se leyó {age}"));
            let text = format!("No se pudo actualizar{}", age.unwrap_or_default());
            (text, p.danger)
        }
        Some(age) if is_checking => (format!("Leído {age}, comprobando..."), p.text_muted),
        Some(age) => (format!("Leído {age}"), p.text_muted),
        None if is_checking => ("Leyendo...".to_string(), p.text_muted),
        None => return,
    };
    ui.add_space(4.0);
    let label = ui.label(RichText::new(text).color(color).size(12.0));
    if let Some(error) = diagram.layout_error.as_ref().or(diagram.error.as_ref()) {
        label.on_hover_text(error);
    }
    if is_checking {
        ui.add(egui::Spinner::new().size(14.0));
    }
    ui.ctx().request_repaint_after(MINUTE);
}

fn view_menu(diagram: &DiagramState, ui: &mut Ui, p: &Palette) -> Option<Request> {
    let source = diagram.source.as_ref()?;
    let mut chosen = None;
    let label = match &diagram.view {
        DiagramView::All => "Todas las tablas".to_string(),
        DiagramView::Schema(schema) => format!("Esquema {}", shortened(schema)),
        DiagramView::Around { table, .. } => format!("Cerca de {}", shortened(&table.name)),
    };
    theme::chevron_menu(ui, p, &label, |ui| {
        let mut item = |ui: &mut Ui, text: String, view: DiagramView| {
            let current = same_place(&diagram.view, &view);
            if ui.selectable_label(current, text).clicked() {
                chosen = Some(view);
                ui.close_menu();
            }
        };
        let all = format!("Todas las tablas ({})", source.keys.len());
        item(ui, all, DiagramView::All);
        if let Some(table) = diagram.selected.and_then(|i| diagram.key(i)) {
            let text = format!("Cerca de {}", table.name);
            let view = DiagramView::Around {
                table: table.clone(),
                levels: 1,
            };
            item(ui, text, view);
        } else {
            let hint = "Selecciona una tabla para ver solo sus vecinas.";
            ui.label(RichText::new(hint).color(p.text_muted).size(11.0));
        }
        if source.schemas.len() > 1 {
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(MENU_HEIGHT)
                .show(ui, |ui| {
                    for (schema, tables) in &source.schemas {
                        let view = DiagramView::Schema(schema.clone());
                        item(ui, format!("{schema} ({tables})"), view);
                    }
                });
        }
    });
    chosen
        .filter(|view| !same_place(&diagram.view, view))
        .map(Request::SetView)
}

fn same_place(a: &DiagramView, b: &DiagramView) -> bool {
    match (a, b) {
        (DiagramView::Around { table: a, .. }, DiagramView::Around { table: b, .. }) => a == b,
        _ => a == b,
    }
}

fn shortened(name: &str) -> String {
    if name.chars().count() <= MENU_NAME {
        return name.to_string();
    }
    name.chars().take(MENU_NAME - 1).chain(['…']).collect()
}

/// How far to go from the table of the view.
fn levels(diagram: &DiagramState, ui: &mut Ui, p: &Palette) -> Option<Request> {
    let DiagramView::Around { table, levels } = &diagram.view else {
        return None;
    };
    let mut request = None;
    ui.add_space(4.0);
    ui.label(RichText::new("Niveles").color(p.text_secondary).size(12.0));
    for level in 1..=MAX_LEVELS {
        let tip = match level {
            1 => "Las tablas relacionadas con ella",
            2 => "También las relacionadas con sus vecinas",
            _ => "Hasta tres relaciones de distancia",
        };
        let button = ui
            .selectable_label(level == *levels, level.to_string())
            .on_hover_text(tip);
        if button.clicked() && level != *levels {
            request = Some(Request::SetView(DiagramView::Around {
                table: table.clone(),
                levels: level,
            }));
        }
    }
    request
}

fn ago(age: Duration) -> String {
    let minutes = age.as_secs() / 60;
    match (minutes, minutes / 60) {
        (0, _) => "ahora mismo".to_string(),
        (n, 0) => format!("hace {n} min"),
        (_, hours) => format!("hace {hours} h"),
    }
}

/// Nothing is left out without saying so.
fn left_out(diagram: &DiagramState, ui: &mut Ui, p: &Palette) {
    let left_out = &diagram.left_out;
    if diagram.scene.is_none() || *left_out == LeftOut::default() {
        return;
    }
    let mut parts = Vec::new();
    if left_out.total > 0 {
        parts.push(format!("{} sin dibujar", count(left_out.total, "objeto")));
    }
    if left_out.total == 0 && !left_out.properties.is_empty() {
        parts.push("Hay propiedades sin dibujar".to_string());
    }
    if left_out.outside > 0 {
        parts.push(match left_out.outside {
            1 => "1 relación sale de esta vista".to_string(),
            n => format!("{n} relaciones salen de esta vista"),
        });
    }
    let text = parts.join(" · ");
    ui.add_space(8.0);
    let room = ui.available_width() - 8.0;
    let label = theme::elided(ui, &text, FontId::proportional(12.0), p.warning, room);
    let (rect, response) = ui.allocate_exact_size(label.size(), egui::Sense::hover());
    ui.painter().galley(rect.min, label, p.warning);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text.as_str()));
    response.on_hover_ui(|ui| {
        ui.set_max_width(420.0);
        if left_out.total > 0 {
            ui.label(RichText::new("Por ahora el diagrama solo dibuja tablas. Faltan:").strong());
            for line in &left_out.lines {
                ui.label(line);
            }
            let note = "Los índices y las restricciones CHECK de las tablas tampoco se dibujan.";
            ui.label(RichText::new(note).color(p.text_muted));
        }
        if !left_out.properties.is_empty() {
            ui.label(RichText::new("Tampoco se ven estas propiedades:").strong());
            for line in &left_out.properties {
                ui.label(line);
            }
        }
        if left_out.outside > 0 {
            let note = "Las relaciones que salen van a tablas que esta vista no incluye.";
            ui.label(RichText::new(note).color(p.text_muted));
        }
    });
}
