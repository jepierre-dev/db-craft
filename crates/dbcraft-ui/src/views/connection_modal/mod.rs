mod fields;
mod in_view;
mod ssh_fields;

use dbcraft_core::EngineKind;
use egui::{Key, RichText};

use crate::app::DbCraftApp;
use crate::state::ConnectionForm;
use crate::theme::{self, Palette};
use crate::views::transport_warning;

const FIELD_WIDTH: f32 = 300.0;
/// Room for the longest label, so that both parts of the form line up.
const LABEL_WIDTH: f32 = 92.0;

#[derive(Clone, Copy)]
enum Action {
    Test,
    CancelTest,
    Save,
    SaveAndConnect,
    ForgetSshHost,
    Close,
}

pub fn render_connection_modal(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.conn_form.open {
        return;
    }
    let p = app.palette();
    let mut action = None;

    let modal = egui::Modal::new(egui::Id::unique("connection_modal"))
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.set_width(FIELD_WIDTH + 140.0);
            let title = if app.conn_form.editing_id.is_some() {
                "Editar conexión"
            } else {
                "Nueva conexión"
            };
            if theme::dialog_title(ui, &p, title) {
                action = Some(Action::Close);
            }
            ui.add_space(8.0);

            // The test result comes and goes: the fields give it room so the buttons stay visible.
            let result_id = ui.scope_id().with("test_result_height");
            let result_height: f32 = ui.data(|d| d.get_temp(result_id)).unwrap_or_default();
            let screen = ctx.content_rect().height();
            let room = (screen - 170.0 - result_height).max(120.0);
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .max_height(room)
                .show(ui, |ui| {
                    egui::Grid::new("conn_form_grid")
                        .num_columns(2)
                        .min_col_width(LABEL_WIDTH)
                        .spacing([16.0, 10.0])
                        .show(ui, |ui| fields::form_fields(app, ui, &p));
                    if app.conn_form.engine == EngineKind::Postgres {
                        let form = &mut app.conn_form;
                        if ssh_fields::ssh_section(&mut form.ssh, ui, &p) {
                            action = Some(Action::ForgetSshHost);
                        }
                    }
                    security_notes(app, ui, &p);
                    in_view::keep_last_field(ui);
                });

            ui.add_space(10.0);
            // A very long error scrolls by itself, or the buttons would leave the window.
            let most = screen * 0.3;
            let result = egui::ScrollArea::vertical()
                .id_salt("test_result")
                .max_height(most)
                // Its height must depend only on the text: what the dialog has left changes with it,
                // and each one would keep moving the other.
                .min_scrolled_height(most)
                .show(ui, |ui| test_status(&app.conn_form, ui, &p));
            let height = result.content_size.y.min(most);
            if height != result_height {
                ui.data_mut(|d| d.insert_temp(result_id, height));
                ctx.request_repaint();
            }
            ui.separator();
            ui.add_space(6.0);
            if let Some(chosen) = buttons(&app.conn_form, ui, &p) {
                action = Some(chosen);
            }
        });

    // Clicking outside is ignored on purpose: it would throw away what was typed.
    let escape = ctx.input(|i| i.key_pressed(Key::Escape));
    if modal.is_top_modal && !modal.any_popup_open && escape {
        action = Some(Action::Close);
    }
    if let Some(action) = action {
        run(app, action);
    }
}

fn run(app: &mut DbCraftApp, action: Action) {
    match action {
        Action::Close => return app.conn_form.close(),
        Action::Test => return app.test_connection(),
        Action::CancelTest => return app.conn_form.cancel_test(),
        Action::ForgetSshHost => {
            let ssh = &app.conn_form.ssh;
            if let Some(port) = ssh.server_port() {
                app.request_forget_ssh_host(ssh.host.trim().to_string(), port);
            }
            return;
        }
        Action::Save | Action::SaveAndConnect => {}
    }
    app.conn_form.test_status = None;
    if !app.conn_form.validate() {
        return;
    }
    if !app.form_is_up_to_date() {
        return;
    }
    let config = app.conn_form.to_config();
    if app.save_form(&config) && matches!(action, Action::SaveAndConnect) {
        app.connect_to_saved(config);
    }
}

fn security_notes(app: &DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let form = &app.conn_form;
    if form.engine == EngineKind::Sqlite {
        return;
    }
    ui.add_space(8.0);
    let text = "Las contraseñas se guardan en el llavero del sistema, nunca en un archivo.";
    ui.label(RichText::new(text).color(p.text_muted).small());

    let supports_tls = app
        .registry
        .capabilities(form.engine)
        .is_some_and(|c| c.supports_tls);
    if let Some((_, text)) = transport_warning(&form.to_config(), supports_tls) {
        ui.add_space(6.0);
        theme::status_banner(ui, text, p.warning, p.warning_bg, p.warning);
    }
}

fn test_status(form: &ConnectionForm, ui: &mut egui::Ui, p: &Palette) {
    if form.test_id.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            let text = match form.test_read {
                Some(_) => "Esperando al llavero del sistema...",
                None => "Probando conexión...",
            };
            ui.label(RichText::new(text).color(p.text_secondary));
        });
    } else if let Some(status) = &form.test_status {
        match status {
            Ok(text) => theme::status_banner(ui, text, p.success, p.success_bg, p.success),
            Err(text) => theme::status_banner(ui, text, p.danger, p.danger_bg, p.danger_border),
        }
    } else {
        return;
    }
    ui.add_space(8.0);
}

fn buttons(form: &ConnectionForm, ui: &mut egui::Ui, p: &Palette) -> Option<Action> {
    let mut action = None;
    theme::button_row(ui, |ui| {
        if ui
            .add(theme::primary_button(p, "Guardar y conectar"))
            .clicked()
        {
            action = Some(Action::SaveAndConnect);
        }
        if ui.add(theme::secondary_button(p, "Guardar")).clicked() {
            action = Some(Action::Save);
        }
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let (label, chosen) = match form.test_id {
                Some(_) => ("Cancelar prueba", Action::CancelTest),
                None => ("Probar conexión", Action::Test),
            };
            if ui.add(theme::secondary_button(p, label)).clicked() {
                action = Some(chosen);
            }
        });
    });
    action
}
