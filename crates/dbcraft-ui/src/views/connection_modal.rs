use dbcraft_core::ConnectionMode;
use egui::{RichText, TextEdit};

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme;

pub fn render_connection_modal(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.conn_form.open {
        return;
    }

    let p = app.palette();
    let mut open = app.conn_form.open;
    let mut should_test = false;
    let mut should_save_and_connect = false;

    egui::Window::new(
        RichText::new("Nueva conexión")
            .color(p.text_primary)
            .strong(),
    )
    .open(&mut open)
    .collapsible(false)
    .resizable(false)
    .default_width(440.0)
    .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
    .show(ctx, |ui| {
        ui.add_space(4.0);
        ui.label(
            RichText::new("Configura los datos de acceso. Las contraseñas se guardan en el llavero del sistema.")
                .color(p.text_secondary)
                .small(),
        );
        ui.add_space(12.0);

        let field_width = 270.0;

        egui::Grid::new("conn_form_grid")
            .num_columns(2)
            .spacing([16.0, 10.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Motor").color(p.text_secondary));
                egui::ComboBox::from_id_salt("engine_select")
                    .selected_text(app.conn_form.engine.display_name())
                    .width(field_width)
                    .show_ui(ui, |ui| {
                        for engine in app.registry.registered_engines() {
                            if ui
                                .selectable_value(
                                    &mut app.conn_form.engine,
                                    engine,
                                    engine.display_name(),
                                )
                                .clicked()
                            {
                                app.conn_form.test_status = None;
                                if let Some(cap) = app.registry.capabilities(engine) {
                                    match cap.connection_mode {
                                        ConnectionMode::Network { default_port } => {
                                            app.conn_form.port = default_port.to_string();
                                            if app.conn_form.database == ":memory:" {
                                                app.conn_form.database = "postgres".to_string();
                                            }
                                        }
                                        ConnectionMode::LocalFile { .. } => {
                                            app.conn_form.database = ":memory:".to_string();
                                        }
                                    }
                                }
                            }
                        }
                    });
                ui.end_row();

                ui.label(RichText::new("Nombre").color(p.text_secondary));
                ui.add(
                    TextEdit::singleline(&mut app.conn_form.name)
                        .desired_width(field_width)
                        .hint_text("Ej. Producción (Read-Only)"),
                );
                ui.end_row();

                let mode = app
                    .registry
                    .capabilities(app.conn_form.engine)
                    .map(|c| c.connection_mode);

                match mode {
                    Some(ConnectionMode::LocalFile { extensions }) => {
                        ui.label(RichText::new("Archivo / :memory:").color(p.text_secondary));
                        ui.horizontal(|ui| {
                            ui.add(
                                TextEdit::singleline(&mut app.conn_form.database)
                                    .desired_width(field_width - 90.0),
                            );
                            if ui.add(theme::secondary_button(&p, "Explorar")).clicked() {
                                let ext_refs: Vec<&str> =
                                    extensions.iter().map(String::as_str).collect();
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("SQLite", &ext_refs)
                                    .pick_file()
                                {
                                    app.conn_form.database =
                                        path.to_string_lossy().into_owned();
                                }
                            }
                        });
                        ui.end_row();
                    }
                    _ => {
                        ui.label(RichText::new("Host").color(p.text_secondary));
                        ui.add(
                            TextEdit::singleline(&mut app.conn_form.host)
                                .desired_width(field_width),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Puerto").color(p.text_secondary));
                        ui.add(
                            TextEdit::singleline(&mut app.conn_form.port)
                                .desired_width(100.0),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Base de datos").color(p.text_secondary));
                        ui.add(
                            TextEdit::singleline(&mut app.conn_form.database)
                                .desired_width(field_width),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Usuario").color(p.text_secondary));
                        ui.add(
                            TextEdit::singleline(&mut app.conn_form.username)
                                .desired_width(field_width),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Contraseña").color(p.text_secondary));
                        ui.add(
                            TextEdit::singleline(&mut app.conn_form.password)
                                .password(true)
                                .desired_width(field_width),
                        );
                        ui.end_row();

                        ui.label(RichText::new("URL opcional").color(p.text_secondary));
                        ui.add(
                            TextEdit::singleline(&mut app.conn_form.url)
                                .desired_width(field_width)
                                .hint_text("postgres://user:pass@host:5432/db"),
                        );
                        ui.end_row();
                    }
                }

                ui.label(RichText::new("Solo lectura").color(p.text_secondary));
                ui.checkbox(&mut app.conn_form.read_only, "Activar modo Read-Only");
                ui.end_row();
            });

        ui.add_space(12.0);
        if app.conn_form.testing {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Probando conexión...").color(p.text_secondary));
            });
        } else if let Some(status) = &app.conn_form.test_status {
            match status {
                Ok(msg) => theme::status_banner(ui, msg, p.success, p.success_bg, p.success),
                Err(err) => {
                    theme::status_banner(ui, err, p.danger, p.danger_bg, p.danger_border)
                }
            }
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(theme::primary_button(&p, "Guardar y conectar"))
                .clicked()
            {
                should_save_and_connect = true;
            }
            if ui
                .add_enabled(
                    !app.conn_form.testing,
                    theme::secondary_button(&p, "Probar conexión"),
                )
                .clicked()
            {
                should_test = true;
            }
        });
    });

    app.conn_form.open = open;

    if should_test {
        app.conn_form.testing = true;
        app.conn_form.test_status = None;
        let cfg = app.conn_form.to_config();
        app.worker.send(UiCommand::TestConnection { config: cfg });
    }

    if should_save_and_connect {
        let cfg = app.conn_form.to_config();
        if let Some(store) = &app.store {
            if let Err(err) = store.save_connection(&cfg) {
                app.messages
                    .push(format!("Error guardando conexión en disco/llavero: {err}"));
            }
        }
        let mut stripped = cfg.clone();
        stripped.password = None;
        app.saved_connections.push(stripped);
        app.conn_form.open = false;
        app.connecting = true;
        app.worker.send(UiCommand::Connect { config: cfg });
    }
}
