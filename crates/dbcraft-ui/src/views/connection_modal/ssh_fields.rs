use egui::{RichText, TextEdit};

use super::fields::{label, text_field};
use super::{FIELD_WIDTH, LABEL_WIDTH};
use crate::state::{SshField, SshForm, SshMethod};
use crate::theme::{self, Palette};

const METHODS: [(SshMethod, &str); 3] = [
    (SshMethod::Password, "Contraseña"),
    (SshMethod::PrivateKey, "Clave privada"),
    (SshMethod::Agent, "Agente SSH"),
];

/// Folded until somebody needs it. Returns whether to forget the fingerprint of the server.
pub(super) fn ssh_section(form: &mut SshForm, ui: &mut egui::Ui, p: &Palette) -> bool {
    let mut forget = false;
    let before = (form.enabled, form.method);
    ui.add_space(10.0);
    let title = match form.enabled && !form.host.trim().is_empty() {
        true => format!("Túnel SSH · {}", form.host.trim()),
        false => "Túnel SSH".to_string(),
    };
    form.unfolding |= form.unfold == Some(true);
    let section = egui::CollapsingHeader::new(RichText::new(title).color(p.text_primary))
        .id_salt("ssh_section")
        .open(form.unfold.take())
        .show_unindented(ui, |ui| {
            ui.add_space(6.0);
            let text = "Llegar a la base a través de un servidor SSH";
            theme::checkbox(ui, p, &mut form.enabled, text);
            if !form.enabled {
                return;
            }
            ui.add_space(8.0);
            egui::Grid::new("ssh_form_grid")
                .num_columns(2)
                .min_col_width(LABEL_WIDTH)
                .spacing([16.0, 10.0])
                .show(ui, |ui| forget = fields(form, ui, p));
        });
    // It is at the end of a form that scrolls: what appears would stay out of sight.
    form.unfolding |= section.header_response.clicked() && section.openness < 0.5;
    if form.unfolding {
        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
        form.unfolding = section.openness < 1.0;
    }
    form.unfolding |= before != (form.enabled, form.method);
    forget
}

fn fields(form: &mut SshForm, ui: &mut egui::Ui, p: &Palette) -> bool {
    label(ui, p, "Servidor");
    checked_field(form, ui, p, SshField::Host, "bastion.ejemplo.com");
    label(ui, p, "Puerto");
    checked_field(form, ui, p, SshField::Port, "22");
    label(ui, p, "Usuario");
    checked_field(form, ui, p, SshField::Username, "");

    label(ui, p, "Entrar con");
    ui.horizontal(|ui| {
        for (method, name) in METHODS {
            if ui.selectable_label(form.method == method, name).clicked() {
                form.set_method(method);
            }
        }
    });
    ui.end_row();

    match form.method {
        SshMethod::Password => {
            let hint = match form.may_have_saved_secret() {
                true => "Vacío: conservar la actual",
                false => "",
            };
            secret_field(form, ui, p, "Contraseña", hint);
        }
        SshMethod::PrivateKey => {
            key_field(form, ui, p);
            let hint = match form.may_have_saved_secret() {
                true => "Vacío: conservar la actual",
                false => "Vacío si la clave no tiene",
            };
            secret_field(form, ui, p, "Frase", hint);
        }
        SshMethod::Agent => {
            label(ui, p, "");
            let text = "Se usarán las claves que tenga abiertas el agente SSH de este equipo.";
            ui.set_max_width(FIELD_WIDTH);
            ui.label(RichText::new(text).color(p.text_muted).small());
            ui.end_row();
        }
    }

    label(ui, p, "");
    let ready = !form.host.trim().is_empty() && form.server_port().is_some();
    let button = theme::secondary_button(p, "Olvidar la huella guardada...");
    let forget = ui
        .add_enabled(ready, button)
        .on_hover_text("Para cuando la clave del servidor ha cambiado y es legítimo");
    let forget = theme::clicked_once(&forget);
    ui.end_row();
    forget
}

/// Field that shows its validation problem right below it.
fn checked_field(form: &mut SshForm, ui: &mut egui::Ui, p: &Palette, field: SshField, hint: &str) {
    ui.vertical(|ui| {
        let value = match field {
            SshField::Host => &mut form.host,
            SshField::Port => &mut form.port,
            SshField::Username => &mut form.username,
            SshField::KeyPath => &mut form.key_path,
        };
        if text_field(ui, p, value, hint).changed() {
            form.error = None;
        }
        show_error(form, ui, p, field);
    });
    ui.end_row();
}

fn show_error(form: &SshForm, ui: &mut egui::Ui, p: &Palette, field: SshField) {
    if let Some((_, error)) = form.error.filter(|(f, _)| *f == field) {
        ui.label(RichText::new(error).color(p.danger).small());
    }
}

fn key_field(form: &mut SshForm, ui: &mut egui::Ui, p: &Palette) {
    label(ui, p, "Archivo");
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut form.key_path).desired_width(FIELD_WIDTH - 82.0);
            let mut changed = ui.add(edit).changed();
            if ui.add(theme::secondary_button(p, "Explorar")).clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    form.key_path = path.to_string_lossy().into_owned();
                    changed = true;
                }
            }
            if changed {
                form.error = None;
            }
        });
        show_error(form, ui, p, SshField::KeyPath);
    });
    ui.end_row();
}

fn secret_field(form: &mut SshForm, ui: &mut egui::Ui, p: &Palette, name: &str, hint: &str) {
    label(ui, p, name);
    ui.horizontal(|ui| {
        ui.add(
            TextEdit::singleline(&mut form.secret)
                .password(!form.show_secret)
                .hint_text(theme::placeholder(hint, p))
                .desired_width(FIELD_WIDTH - 82.0),
        );
        ui.toggle_value(&mut form.show_secret, "Mostrar");
    });
    ui.end_row();
}
