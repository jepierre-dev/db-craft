use dbcraft_core::{ConnectionMode, TlsMode};
use egui::{CornerRadius, RichText, Sense, Stroke, TextEdit, Vec2};

use super::ssh_fields::focus_if_wrong;
use super::{lost_writing, FIELD_WIDTH};
use crate::app::DbCraftApp;
use crate::state::{ConnectionForm, FormField, SshFix};
use crate::theme::{self, exact_text, Palette};

const GROUP_PRESETS: [&str; 4] = ["Local", "Desarrollo", "Staging", "Producción"];
const COLOR_SWATCHES: [(&str, Option<&str>); 5] = [
    ("Sin color", None),
    ("Local", Some("local")),
    ("Desarrollo", Some("dev")),
    ("Staging", Some("staging")),
    ("Producción", Some("prod")),
];

const TLS_CHOICES: [(Option<TlsMode>, &str, &str); 4] = [
    (
        None,
        "Automático",
        "Fuera de este equipo, cifra y verifica. En este equipo, cifra si el servidor lo ofrece.",
    ),
    (
        Some(TlsMode::Verify),
        "Cifrar y verificar",
        "Comprueba con su certificado que el servidor es quien dice ser.",
    ),
    (
        Some(TlsMode::Encrypt),
        "Cifrar sin verificar",
        "Para servidores con un certificado propio que este equipo no conoce.",
    ),
    (
        Some(TlsMode::Disable),
        "Sin cifrar",
        "Para redes de confianza: una VPN o un túnel SSH.",
    ),
];

pub(super) fn form_fields(app: &mut DbCraftApp, ui: &mut egui::Ui, p: &Palette) {
    label(ui, p, "Motor");
    engine_selector(app, ui);
    ui.end_row();

    let capabilities = app.registry.capabilities(app.conn_form.engine);
    let supports_tls = capabilities.as_ref().is_some_and(|c| c.supports_tls);
    let mode = capabilities.map(|c| c.connection_mode);
    let form = &mut app.conn_form;

    label(ui, p, "Nombre");
    let name = text_field(ui, p, &mut form.name, "Ej. Facturación producción");
    if std::mem::take(&mut form.focus_first_field) {
        name.request_focus();
    }
    ui.end_row();

    match mode {
        Some(ConnectionMode::LocalFile { extensions }) => file_field(form, ui, p, &extensions),
        _ => {
            network_fields(form, ui, p);
            if supports_tls {
                label(ui, p, "Cifrado");
                tls_selector(form, ui, p);
                ui.end_row();
            }
        }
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

pub(super) fn label(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).color(p.text_secondary));
}

pub(super) fn text_field(
    ui: &mut egui::Ui,
    p: &Palette,
    value: &mut String,
    hint: &str,
) -> egui::Response {
    ui.vertical(|ui| {
        let edit = ui.add(
            TextEdit::singleline(value)
                .layouter(&mut exact_text::line())
                .desired_width(FIELD_WIDTH + 8.0)
                .margin(theme::FIELD_MARGIN)
                .hint_text(theme::placeholder(hint, p)),
        );
        lost_writing::below_text(ui, p, &edit);
        edit
    })
    .inner
}

pub(super) fn password_field(
    ui: &mut egui::Ui,
    p: &Palette,
    value: &mut String,
    show: &mut bool,
    hint: &str,
) -> egui::Response {
    ui.vertical(|ui| {
        let before = value.clone();
        let edit = ui.horizontal(|ui| {
            let edit = ui.add(
                TextEdit::singleline(value)
                    .layouter(&mut exact_text::password(!*show))
                    .password(!*show)
                    .hint_text(theme::placeholder(hint, p))
                    .desired_width(FIELD_WIDTH - 74.0)
                    .margin(theme::FIELD_MARGIN),
            );
            ui.toggle_value(show, "Mostrar");
            edit
        });
        lost_writing::below_password(ui, p, &edit.inner, &before, value);
        edit.inner
    })
    .inner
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
        let edit = text_field(ui, p, value, hint);
        if edit.changed() {
            form.error = None;
        }
        if matches!(field, FormField::Host | FormField::Url) {
            focus_if_wrong(&mut form.ssh, ui, &edit, SshFix::Database);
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
        .width(FIELD_WIDTH + 8.0)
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
        let edit = ui.horizontal(|ui| {
            let edit = ui.add(
                TextEdit::singleline(&mut form.database)
                    .layouter(&mut exact_text::line())
                    .desired_width(FIELD_WIDTH - 74.0)
                    .margin(theme::FIELD_MARGIN),
            );
            if ui.add(theme::secondary_button(p, "Explorar")).clicked() {
                let file = rfd::FileDialog::new()
                    .add_filter("SQLite", extensions)
                    .add_filter("Todos los archivos", &["*"])
                    .pick_file();
                if let Some(path) = file {
                    form.database = path.to_string_lossy().into_owned();
                }
            }
            edit
        });
        lost_writing::below_text(ui, p, &edit.inner);
        let hint = match form.full_path() {
            Some(path) => format!("Se guardará con su ruta completa: {path}"),
            None => ":memory: crea una base temporal que se borra al desconectar".to_string(),
        };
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
    let hint = match form.editing_id {
        Some(_) => "Vacío: conservar la actual",
        None => "",
    };
    password_field(ui, p, &mut form.password, &mut form.show_password, hint);
    ui.end_row();
}

fn tls_selector(form: &mut ConnectionForm, ui: &mut egui::Ui, p: &Palette) {
    let current = TLS_CHOICES.iter().find(|(mode, ..)| *mode == form.tls);
    let (_, name, hint) = current.unwrap_or(&TLS_CHOICES[0]);
    ui.vertical(|ui| {
        egui::ComboBox::from_id_salt("tls_select")
            .selected_text(*name)
            .width(FIELD_WIDTH + 8.0)
            .show_ui(ui, |ui| {
                for (mode, name, hint) in TLS_CHOICES {
                    ui.selectable_value(&mut form.tls, mode, name)
                        .on_hover_text(hint);
                }
            });
        ui.set_max_width(FIELD_WIDTH);
        ui.label(RichText::new(*hint).color(p.text_muted).small());
    });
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
