use egui::{CornerRadius, FontId, Key, RichText, Sense, Vec2};

use crate::app::DbCraftApp;
use crate::state::about::Link;
use crate::theme::{self, Palette};
use crate::views::question;

enum Press {
    Close,
    Updates,
    Follow(Link),
    Copy(Link),
}

/// What this program is, under which licenses, and where to find the project.
pub fn render_about_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    if !app.about.open {
        return;
    }
    app.about.attend();
    let p = app.palette();
    let id = egui::Id::unique("about_dialog");
    let is_new = question::is_new(ctx, id);
    let current = app.current_version();
    let about = &app.about;
    let mut press = None;
    let modal = egui::Modal::new(id)
        .frame(theme::modal_frame(&p, app.theme_mode))
        .show(ctx, |ui| {
            ui.set_width(440.0);
            if theme::dialog_title(ui, &p, "Acerca de DB Craft") {
                press = Some(Press::Close);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                theme::paint_brand_logo(ui, 40.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    let name = RichText::new("DB Craft").color(p.text_primary);
                    ui.label(name.size(16.0).strong());
                    let version = format!("Versión {current}");
                    ui.label(RichText::new(version).color(p.text_secondary));
                });
            });
            ui.add_space(10.0);
            for text in [
                "Licencia MIT o Apache-2.0, la que prefieras.",
                "Fuentes Inter y JetBrains Mono, con licencia SIL Open Font License 1.1. Los \
                 símbolos que les faltan salen de las fuentes incluidas en egui.",
            ] {
                ui.label(RichText::new(text).color(p.text_secondary));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (label, to) in [
                    ("Repositorio", Link::Repository),
                    ("Informar de un problema", Link::Report),
                ] {
                    if link(ui, &p, label, NORMAL, Some(to.address())).0 {
                        press = Some(Press::Follow(to));
                    }
                }
                if link(ui, &p, "Actualizaciones", NORMAL, None).0 {
                    press = Some(Press::Updates);
                }
            });
            if let Some(failed) = about.failed {
                ui.add_space(8.0);
                let text = format!(
                    "No se pudo abrir el navegador. Puedes abrir tú esta dirección:\n{}",
                    failed.address()
                );
                theme::status_banner(ui, &text, p.danger, p.danger_bg, p.danger_border);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(theme::secondary_button(&p, "Copiar dirección"))
                        .clicked()
                    {
                        press = Some(Press::Copy(failed));
                    }
                    if about.copied {
                        ui.label(RichText::new("Copiada").color(p.text_secondary).small());
                    }
                });
            }
            ui.add_space(12.0);
            theme::hairline(ui, p.border_subtle);
            ui.add_space(8.0);
            let text = "DB Craft es gratis y de código abierto. Si te sirve, puedes apoyar su \
                        desarrollo. Es opcional y no desbloquea nada.";
            ui.label(RichText::new(text).color(p.text_muted).small());
            ui.add_space(4.0);
            // The link is below its text, so that its address does not cover it.
            ui.horizontal(|ui| {
                let to = Link::Support;
                let (pressed, support) =
                    link(ui, &p, "Apoyar el proyecto", SMALL, Some(to.address()));
                if pressed {
                    press = Some(Press::Follow(to));
                }
                let close = theme::button_row(ui, |ui| {
                    let close = ui.add(theme::secondary_button(&p, "Cerrar"));
                    if theme::clicked_once(&close) {
                        press = Some(Press::Close);
                    }
                    close
                });
                let first = if about.at_support { &support } else { &close };
                question::start_at(first, is_new);
            });
        });
    if theme::dismissed(&modal) || ctx.input(|i| i.key_pressed(Key::Escape)) {
        press = Some(Press::Close);
    }
    match press {
        Some(Press::Close) => app.about.open = false,
        Some(Press::Updates) => {
            app.about.open = false;
            app.open_updates();
        }
        Some(Press::Follow(link)) => app.follow_link(link),
        Some(Press::Copy(link)) => app.copy_link(link),
        None => {}
    }
}

const NORMAL: f32 = 12.5;
const SMALL: f32 = 11.5;
/// At the sides of a link, for what shows that the pointer or the keyboard is on it. It takes no
/// room, so its text is in line with the rest.
const MARGIN: f32 = 6.0;

/// Text to press. The address it leads to shows on hover, and also when the keyboard is on it.
fn link(
    ui: &mut egui::Ui,
    p: &Palette,
    label: &str,
    size: f32,
    address: Option<&str>,
) -> (bool, egui::Response) {
    let mut response = theme::with_name(ui, label, |ui| {
        let font = FontId::proportional(size);
        let galley = ui
            .painter()
            .layout_no_wrap(label.to_owned(), font, p.accent_fg);
        let desired = Vec2::new(galley.size().x, 24.0);
        let (rect, response) = ui.allocate_exact_size(desired, Sense::click());
        if ui.is_rect_visible(rect) {
            if response.hovered() {
                let around = rect.expand2(Vec2::new(MARGIN, 0.0));
                ui.painter()
                    .rect_filled(around, CornerRadius::same(6), p.bg_hover);
            }
            let pos = rect.center() - galley.size() * 0.5;
            ui.painter().galley(pos, galley, p.accent_fg);
        }
        response
    });
    response.rect = response.rect.expand2(Vec2::new(MARGIN, 0.0));
    theme::as_button(ui, p, &response, true, label);
    let pressed = theme::clicked_once(&response);
    let Some(address) = address else {
        return (pressed, response);
    };
    if response.has_focus() && !response.hovered() {
        response.show_tooltip_text(address);
    }
    (pressed, response.on_hover_text(address))
}
