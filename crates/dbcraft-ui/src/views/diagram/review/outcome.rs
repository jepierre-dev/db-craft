use egui::{RichText, Ui};

use super::super::Request;
use super::Target;
use crate::state::{Failure, Outcome};
use crate::theme::{self, Palette};
use crate::views::count;

/// What the plan left done, until the user goes back to the diagram.
pub fn render(ui: &mut Ui, p: &Palette, done: &Outcome, target: &Target) -> Option<Request> {
    let mut back = false;
    egui::ScrollArea::vertical()
        .id_salt("outcome_text")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - 14.0);
            ui.add_space(20.0);
            let title = format!("Cambios aplicados en «{}»", target.name);
            ui.label(RichText::new(title).color(p.success).size(16.0).strong());
            let text = match done.steps {
                1 => "Se hizo 1 paso.".to_string(),
                n => format!("Se hicieron {}.", count(n, "paso")),
            };
            ui.label(RichText::new(text).color(p.text_secondary));
            backups(ui, p, &done.backups);
            let differences = "La base no ha quedado exactamente como el diseño";
            list(ui, p, differences, &done.structural, p.danger);
            let rewritten = "La base escribe esto de otra forma. Comprueba que significa lo mismo";
            list(ui, p, rewritten, &done.rewritten, p.warning);
            list(ui, p, "Notas", &done.notes, p.text_primary);
            ui.add_space(16.0);
            let button = theme::primary_button(p, "Volver al diagrama");
            back = theme::clicked_once(&ui.add(button));
        });
    back.then_some(Request::CloseReview)
}

/// Why it did not end, what remains done and who may be in the way.
pub fn failure(ui: &mut Ui, p: &Palette, failure: &Failure) -> Option<Request> {
    let mut text = format!("{}:", failure.title);
    for reason in &failure.reasons {
        text.push_str(&format!("\n· {reason}"));
    }
    text.push_str(&format!("\n{}", failure.state));
    if let Some(hint) = &failure.hint {
        text.push_str(&format!("\n{hint}"));
    }
    theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
    backups(ui, p, &failure.backups);
    let mut request = None;
    if failure.is_stale {
        ui.add_space(6.0);
        let button = theme::primary_button(p, "Volver a leer la base con mis cambios");
        let tip = "Pone tus cambios sobre la base como está ahora. Tendrás que revisar el plan \
                   de nuevo.";
        if theme::clicked_once(&ui.add(button).on_hover_text(tip)) {
            request = Some(Request::RefreshKeeping);
        }
    }
    ui.add_space(14.0);
    request
}

fn backups(ui: &mut Ui, p: &Palette, paths: &[String]) {
    for path in paths {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Copia de la base anterior:").color(p.text_secondary));
            let copy = ui.add(theme::secondary_button(p, "Copiar ruta"));
            if copy.clicked() {
                ui.ctx().copy_text(path.clone());
            }
        });
        let text = RichText::new(path).monospace().color(p.text_primary);
        ui.add(egui::Label::new(text).wrap().selectable(true));
    }
}

fn list(ui: &mut Ui, p: &Palette, title: &str, lines: &[String], color: egui::Color32) {
    if lines.is_empty() {
        return;
    }
    ui.add_space(12.0);
    ui.label(RichText::new(format!("{title}:")).color(color).strong());
    for line in lines {
        ui.label(RichText::new(format!("· {line}")).color(p.text_primary));
    }
}
