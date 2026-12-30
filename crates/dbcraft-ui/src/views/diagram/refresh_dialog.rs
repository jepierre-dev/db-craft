use egui::{Key, RichText};

use crate::app::DbCraftApp;
use crate::theme;
use crate::views::question;

enum Choice {
    Keep,
    Discard,
    SaveScript,
    Cancel,
}

/// Before reading again a database whose diagram has changes that are not in it.
pub fn render_refresh_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    let prompt = app.diagram.as_ref().and_then(|d| d.refresh_prompt.as_ref());
    let Some(conflicts) = prompt.map(|p| p.conflicts.clone()) else {
        return;
    };
    let p = app.palette();
    let mut choice = None;
    let has_conflicts = !conflicts.is_empty();
    let id = egui::Id::unique("refresh_dialog").with(&conflicts);
    let modal = egui::Id::unique("refresh_dialog");
    let moment = question::watch(ctx, modal, id);
    let modal = egui::Modal::new(modal)
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.push_id(id, |ui| {
                ui.set_width(500.0);
                let title = match has_conflicts {
                    true => "La base cambió en lo mismo que tu diseño",
                    false => "¿Actualizar con cambios sin aplicar?",
                };
                ui.label(
                    RichText::new(title)
                        .color(p.text_primary)
                        .size(15.0)
                        .strong(),
                );
                ui.add_space(8.0);
                let text = match has_conflicts {
                true => "Estos cambios ya están en la base y chocan con los tuyos:",
                false => {
                    "Tus cambios se pueden poner sobre la base como esté ahora. Deshacer empezará \
                     de cero."
                }
            };
                ui.label(RichText::new(text).color(p.text_secondary));
                egui::ScrollArea::vertical()
                    .id_salt("refresh_conflicts")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        for conflict in &conflicts {
                            ui.label(RichText::new(format!("· {conflict}")).color(p.text_primary));
                        }
                    });
                if has_conflicts {
                    let text =
                        "Tu diseño sigue como estaba. Guarda el script o cambia esas partes \
                            antes de volver a actualizar.";
                    ui.label(RichText::new(text).color(p.text_secondary));
                }
                ui.add_space(16.0);
                theme::button_row(ui, |ui| {
                    if has_conflicts {
                        let save = theme::secondary_button(&p, "Guardar script");
                        if moment.accepts_with_enter(&ui.add(save)) {
                            choice = Some(Choice::SaveScript);
                        }
                    } else {
                        let keep = ui.add(theme::primary_button(&p, "Conservar mis cambios"));
                        if moment.accepts_with_enter(&keep) {
                            choice = Some(Choice::Keep);
                        }
                    }
                    let discard = theme::danger_button(&p, "Descartar y actualizar", true);
                    if moment.accepts_with_enter(&ui.add(discard)) {
                        choice = Some(Choice::Discard);
                    }
                    let label = match has_conflicts {
                        true => "Seguir con mi diseño",
                        false => "Cancelar",
                    };
                    let cancel = ui.add(theme::secondary_button(&p, label));
                    moment.start_at(&cancel);
                    if theme::clicked_once(&cancel) {
                        choice = Some(Choice::Cancel);
                    }
                });
            });
        });
    if theme::dismissed(&modal) || ctx.input(|i| i.key_pressed(Key::Escape)) {
        choice = Some(Choice::Cancel);
    }
    match choice {
        Some(Choice::Keep) => app.refresh_keeping_changes(),
        Some(Choice::Discard) => app.refresh_without_changes(),
        Some(Choice::SaveScript) => super::export::save_design_script(app),
        Some(Choice::Cancel) => {
            if let Some(diagram) = &mut app.diagram {
                diagram.refresh_prompt = None;
            }
        }
        None => {}
    }
}
