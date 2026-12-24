use dbcraft_mcp::clients::ClientStatus;
use egui::{FontId, RichText};

use super::wrapped;
use crate::app::DbCraftApp;
use crate::state::agents::{app_hint, AppChange, AppNote, AppView};
use crate::theme::{self, Palette};

enum Action {
    Change(AppChange),
    Undo,
    CopyPath,
}

pub fn render(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let Some(view) = &app.agents.apps else {
        // Without the local storage there is no thread to read them.
        match &app.agents.access {
            Some(Err(err)) => {
                theme::status_banner(ui, err, p.danger, p.danger_bg, p.danger_border);
            }
            _ => {
                ui.spinner();
            }
        }
        return;
    };
    wrapped(
        ui,
        "Conecta DB Craft con tus aplicaciones. Conectarlas no da ningún permiso: eso se elige \
         en «Acceso».",
        p.text_secondary,
    );
    if let Some(problem) = view.problem {
        ui.add_space(6.0);
        theme::status_banner(ui, problem, p.danger, p.danger_bg, p.danger_border);
    }
    ui.add_space(8.0);

    let can_connect = view.problem.is_none();
    let mut asked = None;
    for item in &view.apps {
        theme::hairline(ui, p.border_subtle);
        ui.add_space(6.0);
        let is_idle = app.agents.busy.is_none();
        let note = app.agents.notes.get(&item.kind);
        if let Some(action) = app_row(item, note, can_connect, is_idle, ui, p) {
            asked = Some((item.kind, item.path.clone(), action));
        }
        ui.add_space(8.0);
    }
    match asked {
        Some((kind, _, Action::Change(change))) => app.request_app_change(kind, change),
        Some((kind, _, Action::Undo)) => app.undo_app_change(kind),
        Some((_, path, Action::CopyPath)) => ui.ctx().copy_text(path.display().to_string()),
        None => {}
    }
}

fn app_row(
    app: &AppView,
    note: Option<&AppNote>,
    can_connect: bool,
    is_idle: bool,
    ui: &mut egui::Ui,
    p: &Palette,
) -> Option<Action> {
    let mut asked = None;
    let is_installed = app.status != ClientStatus::NotInstalled;
    ui.horizontal(|ui| {
        ui.set_min_height(theme::ICON_BUTTON_SIZE);
        let (dot, filled) = match &app.status {
            ClientStatus::Registered => (p.success, true),
            ClientStatus::Outdated => (p.warning, true),
            ClientStatus::Unreadable(_) => (p.danger, true),
            ClientStatus::NotRegistered | ClientStatus::NotInstalled => (p.text_muted, false),
        };
        theme::status_dot(ui, dot, filled);
        let name = RichText::new(app.kind.label()).size(13.0);
        ui.label(name.color(if is_installed {
            p.text_primary
        } else {
            p.text_muted
        }));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let mut offer = |label, enabled, action| {
                let button = theme::secondary_button(p, label);
                if theme::clicked_once(&ui.add_enabled(enabled && is_idle, button)) {
                    asked = Some(action);
                }
            };
            match &app.status {
                ClientStatus::NotInstalled => {}
                ClientStatus::NotRegistered => {
                    offer("Conectar", can_connect, Action::Change(AppChange::Connect));
                }
                ClientStatus::Registered => {
                    offer("Desconectar", true, Action::Change(AppChange::Disconnect));
                }
                ClientStatus::Outdated => {
                    offer("Desconectar", true, Action::Change(AppChange::Disconnect));
                    offer("Actualizar", can_connect, Action::Change(AppChange::Update));
                }
                ClientStatus::Unreadable(_) => offer("Copiar la ruta", true, Action::CopyPath),
            }
        });
    });

    let color = match app.status {
        ClientStatus::Unreadable(_) => p.danger,
        ClientStatus::Outdated => p.warning,
        _ => p.text_secondary,
    };
    wrapped(ui, app.status_text(), color);
    if is_installed {
        let font = FontId::monospace(11.0);
        let path = app.path.display().to_string();
        let width = ui.available_width();
        theme::elided_label(ui, &path, font, p.text_muted, width);
        if let Some(hint) = app_hint(app.kind) {
            wrapped(ui, hint, p.text_muted);
        }
    }
    if let Some(note) = note {
        let color = if note.is_error { p.danger } else { p.success };
        wrapped(ui, &note.text, color);
    }
    if app.can_undo {
        let button = theme::secondary_button(p, "Deshacer el último cambio");
        if theme::clicked_once(&ui.add_enabled(is_idle, button)) {
            asked = Some(Action::Undo);
        }
    }
    asked
}
