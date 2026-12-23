use egui::{Key, RichText};

use crate::app::DbCraftApp;
use crate::state::{CopyState, DiscardPrompt};
use crate::theme::{self, Palette};
use crate::views::count;

enum Choice {
    Copy,
    Discard,
    Cancel,
}

/// Says what will be lost and offers a copy before giving up the unreadable consoles.
pub fn render_discard_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    let Some(prompt) = &app.discard_prompt else {
        return;
    };
    let p = app.palette();
    let mut choice = None;

    let modal = egui::Modal::new(egui::Id::new("discard_dialog"))
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            if theme::dialog_title(ui, &p, "Descartar consolas ilegibles") {
                choice = Some(Choice::Cancel);
            }
            ui.add_space(6.0);
            explanation(ui, &p, prompt.consoles);
            ui.add_space(12.0);
            copy_row(ui, &p, prompt, &mut choice);

            ui.add_space(16.0);
            theme::button_row(ui, |ui| {
                let label = format!("Descartar {}", count(prompt.consoles, "consola"));
                // While the copy is being written, the originals stay.
                let ready = prompt.copy != CopyState::Saving;
                let discard = theme::danger_button(&p, &label, ready);
                if theme::clicked_once(&ui.add_enabled(ready, discard)) {
                    choice = Some(Choice::Discard);
                }
                let cancel = ui.add(theme::secondary_button(&p, "Cancelar"));
                // The safe answer holds the focus: a reflex Enter destroys nothing.
                if ui.memory(|m| m.focused().is_none()) {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
    if theme::dismissed(&modal) || ctx.input(|i| i.key_pressed(Key::Escape)) {
        choice = Some(Choice::Cancel);
    }

    match choice {
        Some(Choice::Copy) => app.copy_unreadable_consoles(),
        Some(Choice::Discard) => app.discard_consoles(),
        Some(Choice::Cancel) => app.discard_prompt = None,
        None => {}
    }
}

fn explanation(ui: &mut egui::Ui, p: &Palette, consoles: usize) {
    let lost = if consoles == 1 {
        "Se perderá 1 consola guardada. No se puede recuperar.".to_string()
    } else {
        format!("Se perderán {consoles} consolas guardadas. No se pueden recuperar.")
    };
    ui.label(RichText::new(lost).color(p.text_primary).strong());
    ui.add_space(4.0);
    for text in [
        "El llavero del sistema responde, pero la clave que las cifró falta o ya no las abre.",
        "Las demás consolas se conservan y se cifrarán con una clave nueva.",
    ] {
        ui.label(RichText::new(text).color(p.text_secondary));
    }
}

fn copy_row(ui: &mut egui::Ui, p: &Palette, prompt: &DiscardPrompt, choice: &mut Option<Choice>) {
    let text = "Si la clave pudiera reaparecer, guarda antes una copia. Seguirá cifrada.";
    ui.label(RichText::new(text).color(p.text_secondary));
    ui.add_space(4.0);
    let saving = prompt.copy == CopyState::Saving;
    let button = theme::secondary_button(p, "Guardar una copia...");
    if ui.add_enabled(!saving, button).clicked() {
        *choice = Some(Choice::Copy);
    }
    let (text, color) = match &prompt.copy {
        CopyState::NotAsked => return,
        CopyState::Saving => ("Guardando la copia...".to_string(), p.text_secondary),
        CopyState::Saved(path) => (format!("Copia guardada en {path}"), p.success),
        CopyState::Failed(err) => (format!("No se pudo guardar la copia: {err}"), p.danger),
    };
    ui.label(RichText::new(text).color(color));
}
