use dbcraft_core::{HostFingerprint, SshAuthMethod};
use egui::{Event, Key, Label, RichText, TextEdit};

use crate::app::DbCraftApp;
use crate::state::{SshPrompt, SshQuestion, SshRetry};
use crate::theme::{self, Palette};

/// Time to notice the question: a click or a key meant for what was there before is ignored.
const SETTLE_SECONDS: f64 = 0.6;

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
    let settled = now - *prompt.shown_at.get_or_insert(now) >= SETTLE_SECONDS;
    let mut choice = None;

    let modal = egui::Modal::new(egui::Id::new("ssh_dialog"))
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

    match choice {
        Some(Choice::Trust) => app.trust_ssh_host(),
        Some(Choice::UsePassphrase) => app.accept_passphrase(),
        // Once accepted, there is nothing left to cancel.
        Some(Choice::Close) => drop(app.ssh_prompt.take_if(|prompt| !prompt.saving)),
        None => {}
    }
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

/// Enter never trusts a server, not even with the focus on the button. Space does, so that the
/// mouse is not needed.
fn deliberate(button: &egui::Response) -> bool {
    let space = |event: &Event| {
        matches!(
            event,
            Event::Key {
                key: Key::Space,
                pressed: true,
                repeat: false,
                ..
            }
        )
    };
    button.clicked_by(egui::PointerButton::Primary)
        || button.has_focus() && button.ctx.input(|i| i.events.iter().any(space))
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
        if !text.is_empty() && (entered || use_it.clicked()) {
            choice = Some(Choice::UsePassphrase);
        }
        if ui.add(theme::secondary_button(p, "Cancelar")).clicked() {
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
    button.clicked()
}

/// Which button the keyboard would press matters here more than anywhere else.
fn show_focus(ui: &egui::Ui, p: &Palette, button: &egui::Response) {
    if button.has_focus() {
        let stroke = egui::Stroke::new(1.5_f32, p.accent_fg);
        let radius = egui::CornerRadius::same(6);
        ui.painter()
            .rect_stroke(button.rect, radius, stroke, egui::StrokeKind::Outside);
    }
}
