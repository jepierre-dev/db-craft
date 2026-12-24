use std::time::Duration;

use egui::{vec2, Align, Key, Label, Layout, RichText, ScrollArea, Sense, Ui};

use super::text::{countdown, font, lines, numbered, wrapped};
use super::{paragraph, pressed, safe_button, title, Choice, Moment};
use crate::state::write_review::{Stage, WriteDialog, WriteProposal};
use crate::state::write_shown::{row_notes, ShownProposal, ShownText};
use crate::theme::{self, Palette};
use crate::views::count;
use crate::views::question::{deliberate, show_focus};

const LABEL_WIDTH: f32 = 78.0;
/// Around the dialog, its frame included.
const MARGIN: f32 = 70.0;

/// The question, or the same without anything to approve when it is too late.
pub fn render(
    dialog: &mut WriteDialog,
    ui: &mut Ui,
    p: &Palette,
    moment: Moment,
) -> Option<Choice> {
    let (proposal, stale) = match &dialog.stage {
        Stage::Asking(proposal) => (proposal, None),
        Stage::Stale(proposal, why) => (proposal, Some(why)),
        _ => return None,
    };
    let shown = dialog.shown.get_or_insert_with(|| {
        Box::new(ui.fonts(|f| ShownProposal::new(proposal, |c| f.has_glyph(&font(), c))))
    });

    title(ui, p.text_primary, "Un agente quiere cambiar datos");
    // What the user wrote stays in sight. What the agent did, which can be long, goes with the SQL.
    target(ui, p, proposal, shown);
    if stale.is_none() {
        fact(ui, p, "Caduca en", |ui| {
            ui.label(RichText::new(countdown(proposal.time_left())).color(p.text_primary));
        });
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
    ui.add_space(8.0);

    let footer = ui.id().with("footer");
    let footer_height: f32 = ui.data(|d| d.get_temp(footer)).unwrap_or(130.0);
    let room = ui.ctx().screen_rect().height() - MARGIN - ui.min_rect().height() - footer_height;
    let end_in_view = ui
        .scope(|ui| {
            // A bar that is always there: it tells that there is more to read.
            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
            ScrollArea::vertical()
                .id_salt("write_proposal")
                .max_height(room.max(60.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    scroll_with_keys(ui);
                    written_by_agent(ui, p, proposal, shown)
                })
                .inner
        })
        .inner;
    dialog.read_to_end |= end_in_view;

    let below = ui.scope(|ui| {
        ui.add_space(8.0);
        for note in row_notes(proposal) {
            paragraph(ui, p.text_secondary, &note);
        }
        if let Some(why) = stale {
            ui.add_space(6.0);
            let text = format!("Ya no se puede aprobar. {why}");
            theme::status_banner(ui, &text, p.warning, p.warning_bg, p.warning);
        }
        ui.add_space(12.0);
        if stale.is_some() {
            let close = theme::button_row(ui, |ui| safe_button(ui, p, "Cerrar", moment));
            close.then_some(Choice::Close)
        } else {
            buttons(ui, p, dialog.read_to_end, moment)
        }
    });
    ui.data_mut(|d| d.insert_temp(footer, below.response.rect.height() + 5.0));
    below.inner
}

fn target(ui: &mut Ui, p: &Palette, proposal: &WriteProposal, shown: &ShownProposal) {
    let target = proposal.target();
    fact(ui, p, "Conexión", |ui| {
        wrapped(ui, p, &shown.connection);
        let engine = format!("· {}", target.engine);
        ui.label(RichText::new(engine).color(p.text_secondary));
    });
    fact(ui, p, "Base", |ui| wrapped(ui, p, &shown.database));
    fact(ui, p, "Entorno", |ui| {
        if let Some(color) = Palette::env_tag_color(target.environment.as_deref()) {
            // As tall as the name, or it would be above its middle.
            let size = vec2(8.0, ui.fonts(|f| f.row_height(&font())));
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().circle_filled(rect.center(), 3.4, color);
        }
        wrapped(ui, p, &shown.environment);
    });
}

/// Returns whether the end of the SQL is on screen.
fn written_by_agent(
    ui: &mut Ui,
    p: &Palette,
    proposal: &WriteProposal,
    shown: &ShownProposal,
) -> bool {
    let quoted = |ui: &mut Ui, text: Option<&ShownText>, note: &str, missing: &str| match text {
        Some(text) => {
            wrapped(ui, p, text);
            ui.label(RichText::new(note).color(p.text_secondary));
        }
        None => {
            ui.label(RichText::new(missing).color(p.text_secondary));
        }
    };
    fact(ui, p, "Pide", |ui| {
        let missing = "un agente que no dice su nombre";
        quoted(ui, shown.client.as_ref(), "(nombre sin verificar)", missing);
    });
    fact(ui, p, "Motivo", |ui| {
        let missing = "el agente no ha dado ninguno";
        quoted(ui, shown.reason.as_ref(), "(lo dice el agente)", missing);
    });

    if !shown.warnings.is_empty() {
        ui.add_space(6.0);
    }
    for warning in &shown.warnings {
        let text = RichText::new(format!("⚠ {warning}")).color(p.warning);
        ui.add(Label::new(text).wrap());
    }

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let statements = count(proposal.statements().len(), "sentencia");
        let text = format!("{statements} · {}", count(lines(&shown.sql), "línea"));
        ui.label(RichText::new(text).color(p.text_secondary));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::ghost_button(ui, p, "Copiar SQL", None, true).clicked() {
                ui.ctx().copy_text(proposal.sql().to_string());
            }
        });
    });
    numbered(ui, p, &shown.sql)
}

fn fact(ui: &mut Ui, p: &Palette, name: &str, value: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().interact_size.y = 0.0;
        let size = vec2(LABEL_WIDTH, 0.0);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Min), |ui| {
            ui.set_min_width(LABEL_WIDTH);
            ui.label(RichText::new(name).color(p.text_secondary));
        });
        ui.vertical(|ui| ui.horizontal_wrapped(value));
    });
}

/// The mouse is not needed to get to the end either.
fn scroll_with_keys(ui: &mut Ui) {
    let page = ui.clip_rect().height() * 0.9;
    for (key, delta) in [
        (Key::PageDown, -page),
        (Key::PageUp, page),
        (Key::End, -1.0e6),
        (Key::Home, 1.0e6),
    ] {
        if ui.input(|i| i.key_pressed(key)) {
            ui.scroll_with_delta(vec2(0.0, delta));
        }
    }
}

fn buttons(ui: &mut Ui, p: &Palette, read_to_end: bool, moment: Moment) -> Option<Choice> {
    let mut choice = None;
    ui.horizontal(|ui| {
        if safe_button(ui, p, "Rechazar", moment) {
            choice = Some(Choice::Reject {
                withdraw_permission: false,
            });
        }
        let label = "Rechazar y quitar la escritura";
        let button = ui
            .add(theme::secondary_button(p, label))
            .on_hover_text("Los agentes dejarán de poder proponer cambios en esta conexión");
        if pressed(ui, p, &button, moment) {
            choice = Some(Choice::Reject {
                withdraw_permission: true,
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let button = theme::primary_button(p, "Aprobar y ejecutar");
            let button = ui.add_enabled(read_to_end, button);
            show_focus(ui, p, &button);
            if read_to_end && moment.settled && deliberate(&button) {
                choice = Some(Choice::Approve);
            }
            if !read_to_end {
                let text = "Baja hasta el final para poder aprobar";
                ui.label(RichText::new(text).color(p.text_secondary).small());
            }
        });
    });
    choice
}
