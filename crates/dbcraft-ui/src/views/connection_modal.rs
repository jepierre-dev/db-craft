use dbcraft_core::{ConnectionMode, EngineKind};
use egui::{CornerRadius, Key, RichText, Sense, Stroke, TextEdit, Vec2};
use uuid::Uuid;

use crate::app::DbCraftApp;
use crate::runtime::UiCommand;
use crate::state::{ConnectionForm, FormField};
use crate::theme::{self, Palette};
use crate::views::is_exposed;

const FIELD_WIDTH: f32 = 300.0;
const GROUP_PRESETS: [&str; 4] = ["Local", "Desarrollo", "Staging", "Producción"];
const COLOR_SWATCHES: [(&str, Option<&str>); 5] = [
    ("Sin color", None),
    ("Local", Some("local")),
    ("Desarrollo", Some("dev")),
    ("Staging", Some("staging")),
    ("Producción", Some("prod")),
];

#[derive(Clone, Copy)]
enum Action {
    Test,
    Save,
    SaveAndConnect,
    Close,
}

pub fn render_connection_modal(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.conn_form.open {
        return;
    }
    let p = app.palette();
    let mut action = None;

    let modal = egui::Modal::new(egui::Id::new("connection_modal"))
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

            egui::ScrollArea::vertical()
                .max_height((ctx.screen_rect().height() - 170.0).max(200.0))
                .show(ui, |ui| {
                    egui::Grid::new("conn_form_grid")
                        .num_columns(2)
                        .spacing([16.0, 10.0])
                        .show(ui, |ui| form_fields(app, ui, &p));
                    security_notes(app, ui, &p);
                });

            ui.add_space(10.0);
            test_status(&app.conn_form, ui, &p);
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
    if matches!(action, Action::Close) {
        app.conn_form.close();
        return;
    }
    app.conn_form.test_status = None;
    if !app.conn_form.validate() {
        return;
    }
    let config = app.conn_form.to_config();
    match action {
        Action::Test => {
            let test_id = Uuid::new_v4();
            app.conn_form.test_id = Some(test_id);
            // While editing, an empty password field means "the one already stored".
            let config = app.with_stored_password(config);
            app.worker
                .send(UiCommand::TestConnection { test_id, config });
        }
        Action::Save | Action::SaveAndConnect => {
            app.save_connection_entry(&config);
            app.conn_form.close();
            if matches!(action, Action::SaveAndConnect) {
                app.connect_to_saved(config);
            }
        }
        Action::Close => {}
    }
}

fn form_fields(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    label(ui, p, "Motor");
    engine_selector(app, ui);
    ui.end_row();

    let mode = app
        .registry
        .capabilities(app.conn_form.engine)
        .map(|c| c.connection_mode);
    let form = &mut app.conn_form;

    label(ui, p, "Nombre");
    let name = text_field(ui, p, &mut form.name, "Ej. Facturación producción");
    if std::mem::take(&mut form.focus_first_field) {
        name.request_focus();
    }
    ui.end_row();

    match mode {
        Some(ConnectionMode::LocalFile { extensions }) => file_field(form, ui, p, &extensions),
        _ => network_fields(form, ui, p),
    }

    label(ui, p, "Grupo");
    ui.vertical(|ui| {
        text_field(ui, p, &mut form.group, "Sin grupo");
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for preset in GROUP_PRESETS {
                let selected = form.group.eq_ignore_ascii_case(preset);
                let (fg, bg) = if selected {
                    (p.accent_text, p.accent)
                } else {
                    (p.text_secondary, p.bg_elevated)
                };
                let chip = egui::Button::new(RichText::new(preset).color(fg).size(11.0))
                    .fill(bg)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(10));
                if ui.add(chip).clicked() {
                    form.group = preset.to_string();
                }
            }
        });
    });
    ui.end_row();

    label(ui, p, "Color");
    color_selector(form, ui, p);
    ui.end_row();

    label(ui, p, "Solo lectura");
    theme::checkbox(ui, p, &mut form.read_only, "Impedir cambios en los datos");
    ui.end_row();
}

fn label(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).color(p.text_secondary));
}

fn text_field(ui: &mut egui::Ui, p: &Palette, value: &mut String, hint: &str) -> egui::Response {
    ui.add(
        TextEdit::singleline(value)
            .desired_width(FIELD_WIDTH)
            .hint_text(theme::placeholder(hint, p)),
    )
}

/// Field that shows its validation problem right below it.
fn checked_field(
    form: &mut ConnectionForm,
    ui: &mut egui::Ui,
    p: &Palette,
    field: FormField,
    hint: &str,
) {
    let error = form.error.filter(|(f, _)| *f == field).map(|(_, e)| e);
    ui.vertical(|ui| {
        let value = match field {
            FormField::Host => &mut form.host,
            FormField::Port => &mut form.port,
            FormField::Database => &mut form.database,
            FormField::Url => &mut form.url,
        };
        if text_field(ui, p, value, hint).changed() {
            form.error = None;
        }
        if let Some(error) = error {
            ui.label(RichText::new(error).color(p.danger).small());
        }
    });
    ui.end_row();
}

fn engine_selector(app: &mut DbCraftApp, ui: &mut egui::Ui) {
    let previous = app.conn_form.engine;
    egui::ComboBox::from_id_salt("engine_select")
        .selected_text(previous.display_name())
        .width(FIELD_WIDTH)
        .show_ui(ui, |ui| {
            for engine in app.registry.registered_engines() {
                ui.selectable_value(&mut app.conn_form.engine, engine, engine.display_name());
            }
        });
    let engine = app.conn_form.engine;
    if engine == previous {
        return;
    }
    let form = &mut app.conn_form;
    form.test_status = None;
    form.error = None;
    match app.registry.capabilities(engine).map(|c| c.connection_mode) {
        Some(ConnectionMode::Network { default_port }) => {
            form.port = default_port.to_string();
            form.database = "postgres".to_string();
        }
        Some(ConnectionMode::LocalFile { .. }) => form.database = ":memory:".to_string(),
        None => {}
    }
}

fn file_field(form: &mut ConnectionForm, ui: &mut egui::Ui, p: &Palette, extensions: &[String]) {
    label(ui, p, "Archivo");
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut form.database).desired_width(FIELD_WIDTH - 82.0));
            if ui.add(theme::secondary_button(p, "Explorar")).clicked() {
                let file = rfd::FileDialog::new()
                    .add_filter("SQLite", extensions)
                    .add_filter("Todos los archivos", &["*"])
                    .pick_file();
                if let Some(path) = file {
                    form.database = path.to_string_lossy().into_owned();
                }
            }
        });
        let hint = ":memory: crea una base temporal que se borra al desconectar";
        ui.label(RichText::new(hint).color(p.text_muted).small());
    });
    ui.end_row();
}

fn network_fields(form: &mut ConnectionForm, ui: &mut egui::Ui, p: &Palette) {
    label(ui, p, "Conectar con");
    ui.horizontal(|ui| {
        let changed = ui
            .selectable_value(&mut form.use_url, false, "Servidor")
            .clicked()
            | ui.selectable_value(&mut form.use_url, true, "URL")
                .clicked();
        if changed {
            form.error = None;
        }
    });
    ui.end_row();

    if form.use_url {
        label(ui, p, "URL");
        checked_field(
            form,
            ui,
            p,
            FormField::Url,
            "postgres://usuario@host:5432/base",
        );
    } else {
        label(ui, p, "Servidor");
        checked_field(form, ui, p, FormField::Host, "localhost");
        label(ui, p, "Puerto");
        checked_field(form, ui, p, FormField::Port, "5432");
        label(ui, p, "Base de datos");
        checked_field(form, ui, p, FormField::Database, "postgres");
        label(ui, p, "Usuario");
        text_field(ui, p, &mut form.username, "postgres");
        ui.end_row();
    }

    label(ui, p, "Contraseña");
    ui.horizontal(|ui| {
        let hint = if form.editing_id.is_some() {
            "Vacío: conservar la actual"
        } else {
            ""
        };
        ui.add(
            TextEdit::singleline(&mut form.password)
                .password(!form.show_password)
                .hint_text(theme::placeholder(hint, p))
                .desired_width(FIELD_WIDTH - 82.0),
        );
        ui.toggle_value(&mut form.show_password, "Mostrar");
    });
    ui.end_row();
}

fn color_selector(form: &mut ConnectionForm, ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for (name, tag) in COLOR_SWATCHES {
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
            match Palette::env_tag_color(tag) {
                Some(color) => {
                    ui.painter().circle_filled(rect.center(), 7.0, color);
                }
                None => {
                    let stroke = Stroke::new(1.2_f32, p.text_muted);
                    ui.painter().circle_stroke(rect.center(), 6.5, stroke);
                }
            }
            if form.color_tag.as_deref() == tag {
                let stroke = Stroke::new(1.8_f32, p.text_primary);
                ui.painter().circle_stroke(rect.center(), 10.0, stroke);
            }
            theme::as_button(ui, p, &resp, true, name);
            if resp.on_hover_text(name).clicked() {
                form.color_tag = tag.map(String::from);
            }
        }
    });
}

fn security_notes(app: &DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    let form = &app.conn_form;
    if form.engine == EngineKind::Sqlite {
        return;
    }
    ui.add_space(8.0);
    let text = "La contraseña se guarda en el llavero del sistema, nunca en un archivo.";
    ui.label(RichText::new(text).color(p.text_muted).small());

    let supports_tls = app
        .registry
        .capabilities(form.engine)
        .is_some_and(|c| c.supports_tls);
    if is_exposed(&form.to_config(), supports_tls) {
        ui.add_space(6.0);
        let text = "Conexión sin cifrar: alguien en la red podría leer la contraseña y los \
                    datos. Úsala solo por VPN o túnel SSH.";
        theme::status_banner(ui, text, p.warning, p.warning_bg, p.warning);
    }
}

fn test_status(form: &ConnectionForm, ui: &mut egui::Ui, p: &Palette) {
    if form.test_id.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Probando conexión...").color(p.text_secondary));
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
            let test = theme::secondary_button(p, "Probar conexión");
            if ui.add_enabled(form.test_id.is_none(), test).clicked() {
                action = Some(Action::Test);
            }
        });
    });
    action
}
