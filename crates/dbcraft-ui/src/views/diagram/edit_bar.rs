use egui::{Margin, RichText, Ui};

use super::Request;
use crate::state::DiagramState;
use crate::theme::{self, Icon, Palette};
use crate::views::count;

/// Bar that is only there while editing, so that nobody wonders whether they are.
pub fn render(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette) -> Option<Request> {
    diagram.editing.as_ref()?;
    let mut request = None;
    egui::Frame::new()
        .fill(p.bg_elevated)
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    request = actions(diagram, ui, p);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        tools(diagram, ui, p);
                    });
                });
            });
        });
    request
}

fn tools(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette) {
    theme::pill_badge(ui, "Editando", p.accent_fg, p.accent_bg, None);
    ui.add_space(4.0);
    let plus = Some((Icon::Plus, p.success));
    let can_create = diagram.editing.as_ref().is_some_and(|e| !e.shows_page());
    let new = theme::ghost_button(ui, p, "Nueva tabla", plus, can_create)
        .on_hover_text("También con el botón derecho en el punto del diagrama donde la quieras");
    if new.clicked() {
        super::keyboard::create_table(diagram);
    }
    let labels = diagram.editing.as_ref().map(|e| {
        let design = &e.design;
        (design.undo_label(), design.redo_label())
    });
    // While the plan runs, and once it is done, there is nothing to go back over.
    let labels = labels.filter(|_| !diagram.is_applying());
    let (undo, redo) = labels.unwrap_or_default();
    let tip = |verb: &str, what: Option<&str>, keys: &str| match what {
        Some(what) => format!("{verb} {what} ({keys})"),
        None => format!("Nada que {} ({keys})", verb.to_lowercase()),
    };
    let keys = theme::keys(ui.ctx(), "Ctrl+Z");
    let button = theme::ghost_button(ui, p, "Deshacer", None, undo.is_some())
        .on_hover_text(tip("Deshacer", undo, &keys));
    if button.clicked() {
        diagram.finish_draft();
        diagram.undo();
    }
    let keys = theme::keys(ui.ctx(), "Ctrl+Y");
    let button = theme::ghost_button(ui, p, "Rehacer", None, redo.is_some())
        .on_hover_text(tip("Rehacer", redo, &keys));
    if button.clicked() {
        diagram.redo();
    }
}

fn actions(diagram: &mut DiagramState, ui: &mut Ui, p: &Palette) -> Option<Request> {
    let editing = diagram.editing.as_ref()?;
    let has_changes = editing.design.has_changes();
    let (errors, problems) = (editing.errors(), editing.problems.len());
    let is_reviewing = editing.shows_page();
    let is_free = editing.applying.is_none();
    let mut request = None;
    if is_reviewing {
        let back = theme::secondary_button(p, "Volver al diagrama");
        if theme::clicked_once(&ui.add_enabled(is_free, back)) {
            request = Some(Request::CloseReview);
        }
    } else {
        let tip = "Muestra el SQL y sus riesgos. No aplica nada todavía. (Ctrl+Enter)";
        let review = ui
            .add_enabled(has_changes, theme::primary_button(p, "Revisar cambios"))
            .on_hover_text(theme::keys(ui.ctx(), tip));
        if theme::clicked_once(&review) {
            diagram.start_review();
        }
    }
    let (label, tip) = if has_changes {
        (
            "Descartar y salir",
            "Deja de editar y olvida los cambios sin aplicar",
        )
    } else {
        ("Dejar de editar", "Vuelve al diagrama de solo lectura")
    };
    let leave = theme::ghost_button(ui, p, label, None, is_free).on_hover_text(tip);
    if theme::clicked_once(&leave) {
        request = Some(Request::StopEditing);
    }
    if problems > 0 {
        let (text, color) = match errors {
            0 => (count(problems, "aviso"), p.warning),
            1 => ("1 error".to_string(), p.danger),
            n => (format!("{n} errores"), p.danger),
        };
        ui.add_space(6.0);
        ui.label(RichText::new(format!("⚠ {text}")).color(color).size(12.0))
            .on_hover_text("Se ven en el panel si no hay ninguna tabla seleccionada");
    } else if has_changes {
        ui.add_space(6.0);
        let text = "Cambios sin aplicar";
        ui.label(RichText::new(text).color(p.text_secondary).size(12.0));
    }
    request
}
