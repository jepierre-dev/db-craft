use dbcraft_update::Way;
use egui::{Key, Label, ProgressBar, RichText, ScrollArea};

use crate::app::DbCraftApp;
use crate::state::updates::{Found, UpdateStep, UpdatesState};
use crate::theme::{self, Palette};
use crate::views::question;

#[derive(Clone, Copy)]
enum Press {
    Close,
    Check,
    Update,
    Page,
    Skip,
    Cancel,
    Restart,
}

/// New versions: whether there are, what they bring and how it is going to install one.
pub fn render_updates_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.updates.open {
        return;
    }
    let p = app.palette();
    let id = egui::Id::unique("updates_dialog");
    // Each step is another question: it changes by itself, with other buttons in the same places.
    let step = std::mem::discriminant(&app.updates.step);
    let moment = question::watch(ctx, id, id.with(step));
    let current = app.current_version();
    let updates = &app.updates;
    let mut automatic = updates.automatic;
    let mut press = None;
    let modal = egui::Modal::new(id)
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            if theme::dialog_title(ui, &p, "Actualizaciones") {
                press = Some(Press::Close);
            }
            let text = format!("Tienes DB Craft {current}.");
            ui.label(RichText::new(text).color(p.text_secondary));
            ui.add_space(10.0);
            show_step(ui, &p, updates);
            ui.add_space(12.0);
            theme::hairline(ui, p.border_subtle);
            ui.add_space(8.0);
            theme::checkbox(ui, &p, &mut automatic, "Buscar una vez al día");
            let text = "Solo se pregunta a GitHub por las versiones publicadas. GitHub ve tu \
                        dirección IP, como cualquier web, y nada más sobre ti, tu equipo o tus \
                        conexiones.";
            ui.label(RichText::new(text).color(p.text_muted).small());
            ui.add_space(12.0);
            theme::button_row(ui, |ui| {
                let buttons = buttons(&updates.step, updates.found.as_ref());
                for (index, (label, action)) in buttons.iter().enumerate() {
                    let button = if index == 0 && !matches!(action, Press::Close | Press::Cancel) {
                        theme::primary_button(&p, label)
                    } else {
                        theme::secondary_button(&p, label)
                    };
                    let response = ui.add(button);
                    if matches!(action, Press::Close) {
                        moment.start_at(&response);
                    }
                    // Neither installs nor restarts by what was pressed for something else.
                    let is_pressed = match action {
                        Press::Update | Press::Restart => moment.accepts_with_enter(&response),
                        _ => theme::clicked_once(&response),
                    };
                    if is_pressed {
                        press = Some(*action);
                    }
                }
            });
        });
    if automatic != app.updates.automatic {
        app.set_automatic_updates(automatic);
    }
    if theme::dismissed(&modal) || ctx.input(|i| i.key_pressed(Key::Escape)) {
        press = Some(Press::Close);
    }
    match press {
        Some(Press::Close) => app.updates.open = false,
        Some(Press::Check) => app.check_updates(true),
        Some(Press::Update) => app.update_now(),
        Some(Press::Page) => app.open_download_page(),
        Some(Press::Skip) => app.skip_update(),
        Some(Press::Cancel) => app.cancel_update(),
        Some(Press::Restart) => app.restart_to_update(),
        None => {}
    }
}

/// From right to left. Closing during a download does not stop it.
fn buttons(step: &UpdateStep, found: Option<&Found>) -> Vec<(&'static str, Press)> {
    const CLOSE: (&str, Press) = ("Cerrar", Press::Close);
    const PAGE: (&str, Press) = ("Abrir página de descarga", Press::Page);
    match (step, found) {
        (UpdateStep::Offer, Some(found)) => {
            let update = match found.way {
                Way::Install => ("Actualizar", Press::Update),
                Way::Page(_) => PAGE,
            };
            vec![
                update,
                ("Saltar esta versión", Press::Skip),
                ("Buscar ahora", Press::Check),
                CLOSE,
            ]
        }
        (UpdateStep::Downloading { .. } | UpdateStep::Trying, _) => {
            vec![
                ("Cancelar", Press::Cancel),
                ("Seguir trabajando", Press::Close),
            ]
        }
        (UpdateStep::Ready, _) => vec![
            ("Reiniciar ahora", Press::Restart),
            ("Más tarde", Press::Close),
        ],
        (UpdateStep::Failed(_), _) => vec![("Reintentar", Press::Update), PAGE, CLOSE],
        (UpdateStep::CheckFailed(_), _) => vec![("Reintentar", Press::Check), PAGE, CLOSE],
        (UpdateStep::Idle | UpdateStep::UpToDate, _) => {
            vec![("Buscar ahora", Press::Check), CLOSE]
        }
        _ => vec![CLOSE],
    }
}

fn show_step(ui: &mut egui::Ui, p: &Palette, updates: &UpdatesState) {
    let found = updates.found.as_ref();
    let line = |ui: &mut egui::Ui, text: &str| {
        ui.label(RichText::new(text).color(p.text_primary));
    };
    let version = found.map(|found| found.release.version.to_string());
    let version = version.unwrap_or_default();
    match &updates.step {
        UpdateStep::Idle => match &updates.remembered {
            Some(version) => line(
                ui,
                &format!(
                    "En la última búsqueda se encontró DB Craft {version}. Pulsa «Buscar ahora» \
                     para verla."
                ),
            ),
            None => line(
                ui,
                "Pulsa «Buscar ahora» para saber si hay una versión más nueva.",
            ),
        },
        UpdateStep::Checking => {
            ui.horizontal(|ui| {
                ui.spinner();
                line(ui, "Preguntando a GitHub...");
            });
        }
        UpdateStep::UpToDate => line(ui, "Es la última versión publicada."),
        UpdateStep::Offer => {
            if let Some(found) = found {
                show_release(ui, p, found);
            }
        }
        UpdateStep::Downloading { done, total } => {
            line(ui, &format!("Descargando DB Craft {version}..."));
            ui.add_space(6.0);
            let fraction = total.map_or(0.0, |total| *done as f32 / total.max(1) as f32);
            let text = match total {
                Some(total) => format!("{} de {}", megabytes(*done), megabytes(*total)),
                None => "Comprobando la firma...".to_string(),
            };
            let bar = ProgressBar::new(fraction).fill(p.accent);
            ui.add(bar.desired_height(6.0));
            ui.add_space(4.0);
            ui.label(RichText::new(text).color(p.text_secondary).small());
            let text = "Puedes seguir trabajando. No se cambia nada hasta comprobar la descarga.";
            ui.label(RichText::new(text).color(p.text_muted).small());
        }
        UpdateStep::Trying => {
            ui.horizontal(|ui| {
                ui.spinner();
                line(
                    ui,
                    &format!("Probando DB Craft {version} en este equipo..."),
                );
            });
            ui.add_space(4.0);
            let text = "Puede tardar si el antivirus la revisa. Todavía no ha cambiado nada.";
            ui.label(RichText::new(text).color(p.text_muted).small());
        }
        UpdateStep::Installing => {
            ui.horizontal(|ui| {
                ui.spinner();
                line(ui, &format!("Instalando DB Craft {version}..."));
            });
        }
        UpdateStep::Ready => {
            line(ui, &format!("DB Craft {version} está instalada."));
            let mut text = "Se usará cuando reinicies. Al reiniciar se pregunta antes si algo se \
                            perdería."
                .to_string();
            if updates.server_replaced {
                text += " Las aplicaciones de IA siguen con la versión anterior hasta que las \
                         reinicies tú.";
            }
            ui.label(RichText::new(text).color(p.text_secondary));
        }
        UpdateStep::Failed(text) | UpdateStep::CheckFailed(text) => {
            theme::status_banner(ui, text, p.danger, p.danger_bg, p.danger_border);
        }
    }
}

fn show_release(ui: &mut egui::Ui, p: &Palette, found: &Found) {
    let title = format!("DB Craft {} está disponible", found.release.version);
    ui.label(
        RichText::new(title)
            .color(p.text_primary)
            .size(14.0)
            .strong(),
    );
    if !found.notes.is_empty() {
        ui.add_space(6.0);
        // The rest of the dialog takes 300 points, and some of the window has to be seen around it.
        let room = ui.ctx().content_rect().height() - 340.0;
        ScrollArea::vertical()
            .id_salt("update_notes")
            .max_height(room.clamp(80.0, 240.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let notes = RichText::new(&found.notes).color(p.text_secondary);
                ui.add(Label::new(notes).wrap().selectable(true));
            });
    }
    if let Way::Page(obstacle) = found.way {
        ui.add_space(8.0);
        let text = format!("No se puede instalar desde aquí: {obstacle}.");
        ui.label(RichText::new(text).color(p.warning));
    }
}

fn megabytes(bytes: u64) -> String {
    let text = format!("{:.1} MB", bytes as f64 / 1_000_000.0);
    text.replace('.', ",")
}
