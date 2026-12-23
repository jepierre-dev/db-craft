use dbcraft_core::ConnectionMode;
use egui::{Color32, CornerRadius, RichText, Sense, Stroke, TextEdit, Vec2};

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::theme::{self, Palette};

const GROUP_PRESETS: &[&str] = &["Local", "Desarrollo", "Staging", "Producción"];

const COLOR_SWATCHES: &[(&str, Option<&str>)] = &[
    ("Ninguno", None),
    ("Local", Some("local")),
    ("Dev", Some("dev")),
    ("Staging", Some("staging")),
    ("Prod", Some("prod")),
];

pub fn render_connection_modal(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.conn_form.open {
        return;
    }

    let p = app.palette();
    let is_editing = app.conn_form.editing_id.is_some();
    let title = if is_editing {
        "Editar conexión"
    } else {
        "Nueva conexión"
    };

    let mut open = app.conn_form.open;
    let mut should_test = false;
    let mut should_save_only = false;
    let mut should_save_and_connect = false;

    egui::Window::new(RichText::new(title).color(p.text_primary).strong())
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(470.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new(
                    "Configura los datos de acceso. Las contraseñas se guardan en el llavero del sistema.",
                )
                .color(p.text_secondary)
                .small(),
            );
            ui.add_space(12.0);

            let field_width = 285.0;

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

                    // Group / Folder + Quick Preset Chips
                    ui.label(RichText::new("Grupo / Carpeta").color(p.text_secondary));
                    ui.vertical(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut app.conn_form.group)
                                .desired_width(field_width)
                                .hint_text("Sin grupo"),
                        );
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for preset in GROUP_PRESETS {
                                let selected = app.conn_form.group.eq_ignore_ascii_case(preset);
                                let chip = egui::Button::new(
                                    RichText::new(*preset)
                                        .color(if selected {
                                            Color32::WHITE
                                        } else {
                                            p.text_secondary
                                        })
                                        .size(10.5),
                                )
                                .fill(if selected { p.accent } else { p.bg_elevated })
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .corner_radius(CornerRadius::same(10));
                                if ui.add(chip).clicked() {
                                    app.conn_form.group = (*preset).to_string();
                                }
                            }
                        });
                    });
                    ui.end_row();

                    // Environment Color Swatches
                    ui.label(RichText::new("Color entorno").color(p.text_secondary));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for (label, tag) in COLOR_SWATCHES {
                            let is_sel = app.conn_form.color_tag.as_deref() == *tag;
                            let swatch_color =
                                Palette::env_tag_color(*tag).unwrap_or(p.bg_elevated);
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                            if ui.is_rect_visible(rect) {
                                ui.painter().circle_filled(rect.center(), 7.0, swatch_color);
                                if tag.is_none() {
                                    ui.painter().circle_stroke(
                                        rect.center(),
                                        7.0,
                                        Stroke::new(1.0_f32, p.text_muted),
                                    );
                                }
                                if is_sel {
                                    ui.painter().circle_stroke(
                                        rect.center(),
                                        9.5,
                                        Stroke::new(1.8_f32, p.text_primary),
                                    );
                                }
                            }
                            if resp.on_hover_text(*label).clicked() {
                                app.conn_form.color_tag = tag.map(String::from);
                            }
                        }
                    });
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
                                TextEdit::singleline(&mut app.conn_form.port).desired_width(100.0),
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
                                    .desired_width(field_width)
                                    .hint_text(if is_editing {
                                        "(dejar vacío para mantener actual)"
                                    } else {
                                        ""
                                    }),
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
                if is_editing && ui.add(theme::secondary_button(&p, "Guardar")).clicked() {
                    should_save_only = true;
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

    if should_save_only || should_save_and_connect {
        let cfg = app.conn_form.to_config();
        app.save_connection_entry(&cfg);
        app.conn_form.open = false;
        if should_save_and_connect {
            app.connect_to_saved(cfg);
        }
    }
}
