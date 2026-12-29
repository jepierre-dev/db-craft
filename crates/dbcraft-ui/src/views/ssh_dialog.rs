use dbcraft_core::{HostFingerprint, SshAuthMethod};
use egui::{Event, Key, Label, RichText, TextEdit};

use crate::app::DbCraftApp;
use crate::state::{SshPrompt, SshQuestion, SshRetry};
use crate::theme::{self, Palette};
use crate::views::question::{deliberate, show_focus, SETTLE_SECONDS};

enum Choice {
    Trust,
    UsePassphrase,
    Close,
}

/// Questions and warnings about an SSH server. The default answer never trusts anybody.
pub fn render_ssh_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    let p = app.palette();
    let mode = app.theme_mode;
    let Some(prompt) = &mut app.ssh_prompt else {
        return;
    };
    let now = ctx.input(|i| i.time);
    let appearing = prompt.shown_at.is_none();
    let shown_at = prompt.shown_at.get_or_insert(now);
    if now - *shown_at < SETTLE_SECONDS && ctx.input(|i| i.events.iter().any(is_letter)) {
        // Somebody is still writing where they were, without looking.
        *shown_at = now;
    }
    let settled = now - *shown_at >= SETTLE_SECONDS;
    if !settled {
        // What was meant for something else neither answers nor ends up in the passphrase.
        ctx.input_mut(|i| i.events.retain(|event| !is_from_keyboard(event)));
    }
    let mut choice = None;

    let modal = egui::Modal::new(egui::Id::unique("ssh_dialog"))
        .frame(theme::modal_frame(&p, mode))
        .show(ctx, |ui| {
            ui.set_width(480.0);
            choice = match prompt.question {
                SshQuestion::UnknownHost { .. } => unknown_host(prompt, ui, &p, appearing, settled),
                SshQuestion::Passphrase { .. } => passphrase(prompt, ui, &p, appearing),
                _ => refused_host(prompt, ui, &p, appearing),
            };
        });
    // Clicking outside is ignored: a warning must not vanish by accident.
    if modal.is_top_modal && ctx.input(|i| i.key_pressed(Key::Escape)) {
        choice = Some(Choice::Close);
    }

    match choice.filter(|_| settled) {
        Some(Choice::Trust) => app.trust_ssh_host(),
        Some(Choice::UsePassphrase) => app.accept_passphrase(),
        Some(Choice::Close) => app.close_ssh_prompt(),
        None => {}
    }
}

fn is_letter(event: &Event) -> bool {
    matches!(event, Event::Text(_) | Event::Ime(_))
}

fn is_from_keyboard(event: &Event) -> bool {
    let is_key = matches!(event, Event::Key { pressed: true, .. } | Event::Paste(_));
    is_key || is_letter(event)
}

fn unknown_host(
    prompt: &SshPrompt,
    ui: &mut egui::Ui,
    p: &Palette,
    appearing: bool,
    settled: bool,
) -> Option<Choice> {
    let SshQuestion::UnknownHost { fingerprint } = &prompt.question else {
        return None;
    };
    let mut choice = None;
    title(ui, p.text_primary, "¿Confiar en este servidor SSH?");
    let text = format!(
        "DB Craft no conoce {} y no puede comprobar que sea quien dice ser.",
        prompt.server()
    );
    paragraph(ui, p, &text);
    show_fingerprint(ui, p, "Huella del servidor", fingerprint);
    paragraph(
        ui,
        p,
        "Compárala con la que te dé quien administra el servidor. Si no coincide, cancela: \
         alguien podría estar suplantándolo para leer tu contraseña y tus datos.",
    );
    if let Some(error) = &prompt.error {
        ui.add_space(6.0);
        let text = format!("No se pudo guardar la huella: {error}");
        ui.label(RichText::new(text).color(p.danger));
    }

    ui.add_space(16.0);
    theme::button_row(ui, |ui| {
        let label = match prompt.retry {
            SshRetry::Connect => "Confiar y conectar",
            SshRetry::Test => "Confiar y probar",
        };
        let trust = ui.add_enabled(!prompt.saving, theme::secondary_button(p, label));
        show_focus(ui, p, &trust);
        if settled && deliberate(&trust) {
            choice = Some(Choice::Trust);
        }
        if safe_button(ui, p, "Cancelar", appearing) {
            choice = Some(Choice::Close);
        }
        if prompt.saving {
            ui.spinner();
        }
    });
    choice
}

/// Explains why the server was refused. There is no way to go on from here.
fn refused_host(
    prompt: &SshPrompt,
    ui: &mut egui::Ui,
    p: &Palette,
    appearing: bool,
) -> Option<Choice> {
    let server = prompt.server();
    match &prompt.question {
        SshQuestion::HostKeyChanged { received, known } => {
            title(ui, p.danger, "La clave del servidor SSH ha cambiado");
            let text = format!(
                "{server} no se identifica como la última vez. Alguien podría estar \
                 suplantándolo, así que se ha rechazado la conexión sin enviar ninguna contraseña."
            );
            paragraph(ui, p, &text);
            show_fingerprint(ui, p, "Huella recibida ahora", received);
            for key in known {
                show_fingerprint(ui, p, "Huella que se esperaba", key);
            }
            paragraph(
                ui,
                p,
                "Pregunta a quien administra el servidor. Si confirma el cambio, edita la \
                 conexión y elige «Olvidar la huella guardada» en «Túnel SSH». Si la antigua está \
                 en el archivo known_hosts de SSH, bórrala también ahí.",
            );
        }
        SshQuestion::HostKeyRevoked { received } => {
            title(ui, p.danger, "La clave del servidor SSH está revocada");
            let text = format!(
                "El archivo known_hosts marca como revocada la clave que usa {server}. Se ha \
                 rechazado la conexión sin enviar ninguna contraseña."
            );
            paragraph(ui, p, &text);
            show_fingerprint(ui, p, "Huella recibida", received);
            paragraph(ui, p, "Pregunta a quien administra el servidor.");
        }
        _ => {}
    }
    ui.add_space(16.0);
    theme::button_row(ui, |ui| safe_button(ui, p, "Cerrar", appearing)).then_some(Choice::Close)
}

fn passphrase(
    prompt: &mut SshPrompt,
    ui: &mut egui::Ui,
    p: &Palette,
    appearing: bool,
) -> Option<Choice> {
    let retry = prompt.retry;
    let key = match prompt.config.ssh.as_ref().map(|ssh| &ssh.auth) {
        Some(SshAuthMethod::PrivateKey { path }) => path.display().to_string(),
        _ => String::new(),
    };
    let SshQuestion::Passphrase {
        wrong,
        text,
        remember,
    } = &mut prompt.question
    else {
        return None;
    };
    title(ui, p.text_primary, "Frase de la clave SSH");
    paragraph(ui, p, "La clave privada está protegida con una frase:");
    ui.add(Label::new(RichText::new(key).color(p.text_primary).monospace()).truncate());
    ui.add_space(8.0);
    let field = ui.add(
        TextEdit::singleline(text)
            .password(true)
            .margin(theme::FIELD_MARGIN)
            .desired_width(f32::INFINITY),
    );
    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if appearing || (entered && text.is_empty()) {
        field.request_focus();
    }
    if *wrong && text.is_empty() {
        let error = "Esa frase no es correcta. Prueba otra vez.";
        ui.label(RichText::new(error).color(p.danger));
    }
    if retry == SshRetry::Connect {
        ui.add_space(6.0);
        theme::checkbox(ui, p, remember, "Guardarla en el llavero del sistema");
    }

    let mut choice = None;
    ui.add_space(14.0);
    theme::button_row(ui, |ui| {
        let label = match retry {
            SshRetry::Connect => "Conectar",
            SshRetry::Test => "Probar",
        };
        let use_it = ui.add_enabled(!text.is_empty(), theme::primary_button(p, label));
        if !text.is_empty() && (entered || theme::clicked_once(&use_it)) {
            choice = Some(Choice::UsePassphrase);
        }
        if theme::clicked_once(&ui.add(theme::secondary_button(p, "Cancelar"))) {
            choice = Some(Choice::Close);
        }
    });
    choice
}

fn title(ui: &mut egui::Ui, color: egui::Color32, text: &str) {
    ui.label(RichText::new(text).color(color).size(15.0).strong());
    ui.add_space(8.0);
}

fn paragraph(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).color(p.text_secondary));
}

/// The whole fingerprint in one line, to compare it, select it or copy it.
fn show_fingerprint(ui: &mut egui::Ui, p: &Palette, name: &str, key: &HostFingerprint) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let text = format!("{name} ({})", key.algorithm);
        ui.label(RichText::new(text).color(p.text_secondary).small());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::ghost_button(ui, p, "Copiar", None, true).clicked() {
                ui.ctx().copy_text(key.sha256.clone());
            }
        });
    });
    egui::Frame::new()
        .fill(p.bg_input)
        .stroke(egui::Stroke::new(1.0_f32, p.border))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let text = RichText::new(&key.sha256).color(p.text_primary).monospace();
            ui.add(Label::new(text).selectable(true));
        });
    ui.add_space(10.0);
}

/// Holds the focus from the start: a reflex Enter leaves everything as it was. Only then, or the
/// Tab key would never get to the other buttons.
fn safe_button(ui: &mut egui::Ui, p: &Palette, label: &str, appearing: bool) -> bool {
    let button = ui.add(theme::secondary_button(p, label));
    if appearing {
        button.request_focus();
    }
    show_focus(ui, p, &button);
    theme::clicked_once(&button)
}
