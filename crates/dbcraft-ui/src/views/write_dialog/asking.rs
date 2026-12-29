use std::time::Duration;

use egui::{
    vec2, Align, Color32, CornerRadius, Key, Layout, Margin, PointerButton, RichText, ScrollArea,
    Sense, TextStyle, Ui,
};

use super::code::{self, Memory};
use super::text::{can_draw, countdown, font, wrapped};
use super::{paragraph, pressed, safe_button, title, Choice, Moment};
use crate::state::write_reading::Reading;
use crate::state::write_review::{Stage, WriteDialog, WriteProposal};
use crate::state::write_shown::{row_notes, ShownProposal};
use crate::theme::{self, Palette};
use crate::views::count;
use crate::views::question::{deliberate, show_focus};

const LABEL_WIDTH: f32 = 78.0;
/// Around the dialog, its frame included.
const MARGIN: f32 = 70.0;
/// With less than this for the SQL, the dialog does not fit and its edges are out of the window.
const MIN_ROOM: f32 = 60.0;

/// The question, in a window where its top is always in sight: what does not fit is scrolled.
pub fn render(
    dialog: &mut WriteDialog,
    ui: &mut Ui,
    p: &Palette,
    moment: Moment,
) -> Option<Choice> {
    let height = ui.ctx().content_rect().height() - MARGIN + 20.0;
    ScrollArea::vertical()
        .id_salt("whole_question")
        .max_height(height)
        .min_scrolled_height(height)
        .show(ui, |ui| question(dialog, ui, p, moment))
        .inner
}

/// The question, or the same without anything to approve when it is too late.
fn question(dialog: &mut WriteDialog, ui: &mut Ui, p: &Palette, moment: Moment) -> Option<Choice> {
    let WriteDialog {
        stage,
        reading,
        page,
        rows,
        goes_to_unseen,
        repeats,
        shown,
        ..
    } = dialog;
    let (proposal, stale) = match stage {
        Stage::Asking(proposal) => (&*proposal, None),
        Stage::Stale(proposal, why) => (&*proposal, Some(&*why)),
        _ => return None,
    };
    let shown = shown.get_or_insert_with(|| {
        Box::new(ui.fonts_mut(|f| ShownProposal::new(proposal, |c| can_draw(f, c))))
    });

    let width = ui.available_width();
    // Measured in the last frame. Its own height does not count, or it would never go away.
    let warning = ui.scope_id().with("does_not_fit");
    let is_warned = ui.data(|d| d.get_temp(warning)).unwrap_or(false);
    let warning_height = is_warned.then(|| {
        let text = "No cabe todo: agranda la ventana o reduce el zoom para poder aprobar.";
        let banner = ui.scope(|ui| {
            theme::status_banner(ui, text, p.warning, p.warning_bg, p.warning);
            ui.add_space(8.0);
        });
        banner.response.rect.height() + ui.spacing().item_spacing.y
    });
    title(ui, p.text_primary, "Un agente quiere cambiar datos");
    // What the user wrote stays in sight. What the agent did, which can be long, goes with the SQL.
    target(ui, p, proposal, shown);
    if stale.is_none() {
        fact(ui, p, "Caduca en", |ui| {
            ui.label(RichText::new(countdown(proposal.time_left())).color(p.text_primary));
        });
        ui.ctx().request_repaint_after(Duration::from_millis(250));
        for note in repeats.notes() {
            ui.add_space(4.0);
            theme::status_banner(ui, &note, p.warning, p.warning_bg, p.warning);
        }
    }
    ui.add_space(8.0);

    let footer = ui.scope_id().with("footer");
    let footer_height: f32 = ui.data(|d| d.get_temp(footer)).unwrap_or(130.0);
    let above = ui.min_rect().height() - warning_height.unwrap_or_default();
    let room = ui.ctx().content_rect().height() - MARGIN - above - footer_height;
    // The connection could be what is out of sight.
    // So could one side of everything, when something does not get as narrow as the window.
    let too_wide = ui.scope_id().with("too_wide");
    let fits = room >= MIN_ROOM && !ui.data(|d| d.get_temp(too_wide)).unwrap_or(false);
    let warns = stale.is_none() && !fits;
    if warns != is_warned {
        ui.data_mut(|d| d.insert_temp(warning, warns));
        ui.ctx().request_repaint();
    }
    let memory = Memory {
        reading,
        page,
        rows,
        goes_to_unseen,
    };
    ui.scope(|ui| {
        // A bar that is always there: it tells that there is more to read.
        let fade = ui.spacing().scroll.fade;
        ui.spacing_mut().scroll = egui::style::ScrollStyle {
            fade,
            ..egui::style::ScrollStyle::solid()
        };
        ScrollArea::vertical()
            .id_salt("write_proposal")
            .max_height(room.max(MIN_ROOM))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                scroll_with_keys(ui);
                written_by_agent(ui, p, proposal, shown, memory);
            });
    });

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
        ui.add_space(8.0);
        if stale.is_some() {
            let close = theme::button_row(ui, |ui| safe_button(ui, p, "Cerrar", moment));
            close.then_some(Choice::Close)
        } else {
            *goes_to_unseen |= what_is_left(ui, p, reading, rows.is_broken);
            ui.add_space(8.0);
            buttons(
                ui,
                p,
                fits && !rows.is_broken && reading.is_complete(),
                moment,
            )
        }
    });
    let is_too_wide = ui.min_rect().width() > width + 0.5;
    ui.data_mut(|d| {
        d.insert_temp(footer, below.response.rect.height() + 5.0);
        d.insert_temp(too_wide, is_too_wide);
    });
    below.inner
}

fn target(ui: &mut Ui, p: &Palette, proposal: &WriteProposal, shown: &ShownProposal) {
    let target = proposal.target();
    fact(ui, p, "Conexión", |ui| {
        wrapped(ui, p, &shown.connection);
        let engine = format!("· {}", target.engine);
        ui.label(RichText::new(engine).color(p.text_secondary));
    });
    for (name, value) in &shown.place {
        fact(ui, p, name, |ui| wrapped(ui, p, value));
    }
    fact(ui, p, "Entorno", |ui| {
        if let Some(color) = Palette::env_tag_color(target.environment.as_deref()) {
            // As tall as the name, or it would be above its middle.
            let size = vec2(8.0, ui.fonts_mut(|f| f.row_height(&font())));
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().circle_filled(rect.center(), 3.4, color);
        }
        wrapped(ui, p, &shown.environment);
    });
}

fn written_by_agent(
    ui: &mut Ui,
    p: &Palette,
    proposal: &WriteProposal,
    shown: &ShownProposal,
    memory: Memory,
) {
    said_by_agent(ui, p, shown);
    if !shown.warnings.is_empty() {
        ui.add_space(6.0);
    }
    let header = |ui: &mut Ui| {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let statements = count(proposal.statements().len(), "sentencia");
            let text = format!("{statements} · {}", count(shown.sql_lines, "línea"));
            ui.label(RichText::new(text).color(p.text_secondary));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::ghost_button(ui, p, "Copiar SQL", None, true).clicked() {
                    ui.ctx().copy_text(proposal.sql().to_string());
                }
            });
        });
    };
    let (sql, lines) = (&shown.sql, shown.sql_lines);
    code::render(ui, p, &shown.warnings, header, sql, lines, memory);
}

/// In a block of its own, with a bar at its side as tall as itself: whatever the agent writes, and
/// wherever its lines break, it does not look like the facts of the dialog.
fn said_by_agent(ui: &mut Ui, p: &Palette, shown: &ShownProposal) {
    let block = egui::Frame::new()
        .fill(p.bg_input)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin {
            left: 16,
            right: 10,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let title = "Lo que dice el agente, sin comprobar";
            ui.label(RichText::new(title).color(p.text_secondary).small());
            let texts = [
                (&shown.client, "El agente no dice su nombre."),
                (&shown.reason, "El agente no da ningún motivo."),
            ];
            for (text, missing) in texts {
                match text {
                    Some(text) => wrapped(ui, p, text),
                    None => {
                        ui.label(RichText::new(missing).color(p.text_secondary));
                    }
                }
            }
        });
    let mut bar = block.response.rect;
    bar.max.x = bar.min.x + 3.0;
    ui.painter()
        .rect_filled(bar, CornerRadius::same(2), p.text_muted);
}

/// What is missing to be able to approve. Always as tall, so that nothing moves under the pointer.
/// Returns whether the user wants to see it.
fn what_is_left(ui: &mut Ui, p: &Palette, reading: &Reading, is_broken: bool) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.set_min_height(26.0);
        if is_broken {
            let text = "DB Craft no puede mostrar entero este SQL, así que no se puede aprobar.";
            ui.label(RichText::new(text).color(p.danger));
            return false;
        }
        if reading.is_complete() {
            let text = "Todas las líneas han estado en pantalla.";
            ui.label(RichText::new(text).color(p.text_secondary));
            return false;
        }
        let text = match reading.lines_left() {
            1 => "Falta 1 línea por ver.".to_string(),
            n => format!("Faltan {n} líneas por ver."),
        };
        ui.label(RichText::new(text).color(p.warning));
        let button = theme::ghost_button(ui, p, "Ir a la primera", None, true);
        show_focus(ui, p, &button);
        button.clicked()
    })
    .inner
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
    // Two rows are repeated: the last one could be cut, and so would be the first one of the next
    // page.
    let row = ui.fonts_mut(|f| f.row_height(&font()));
    let page = (ui.clip_rect().height() - 2.0 * row).max(row);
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

const REJECT: &str = "Rechazar";
const REJECT_AND_WITHDRAW: &str = "Rechazar y quitar la escritura";
const APPROVE: &str = "Aprobar y ejecutar";
/// Between rejecting and approving, at least.
const APART: f32 = 24.0;

/// In one row if they fit. If not, approving goes below, on the other side, and in a dialog that is
/// narrower still each one has a row. There the text of a button can have several lines.
fn buttons(ui: &mut Ui, p: &Palette, is_read: bool, moment: Moment) -> Option<Choice> {
    let gap = ui.spacing().item_spacing.x;
    let both = button_width(ui, REJECT) + gap + button_width(ui, REJECT_AND_WITHDRAW);
    let width = ui.available_width();
    if both + APART + button_width(ui, APPROVE) <= width {
        let row = ui.horizontal(|ui| {
            let rejected = reject(ui, p, moment);
            let right = Layout::right_to_left(Align::Center);
            let approved = ui.with_layout(right, |ui| approve(ui, p, is_read, moment));
            approved.inner.or(rejected)
        });
        return row.inner;
    }
    let rejected = match both <= width {
        true => ui.horizontal(|ui| reject(ui, p, moment)).inner,
        false => reject(ui, p, moment),
    };
    ui.add_space(10.0);
    let right = Layout::top_down(Align::Max);
    let approved = ui.with_layout(right, |ui| approve(ui, p, is_read, moment));
    approved.inner.or(rejected)
}

fn button_width(ui: &Ui, label: &str) -> f32 {
    let font = TextStyle::Button.resolve(ui.style());
    let text = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER);
    text.rect.width() + 2.0 * ui.spacing().button_padding.x
}

fn reject(ui: &mut Ui, p: &Palette, moment: Moment) -> Option<Choice> {
    let mut choice = None;
    if safe_button(ui, p, REJECT, moment) {
        choice = Some(Choice::Reject {
            withdraw_permission: false,
        });
    }
    let button = ui
        .add(theme::secondary_button(p, REJECT_AND_WITHDRAW))
        .on_hover_text("Los agentes dejarán de poder proponer cambios en esta conexión");
    if pressed(ui, p, &button, moment) {
        choice = Some(Choice::Reject {
            withdraw_permission: true,
        });
    }
    choice
}

fn approve(ui: &mut Ui, p: &Palette, is_read: bool, moment: Moment) -> Option<Choice> {
    let button = ui.add_enabled(is_read, theme::primary_button(p, APPROVE));
    show_focus(ui, p, &button);
    // A press that began before the question was settled does not count, however long it is.
    let in_time = moment.pressed_in_time || !button.clicked_by(PointerButton::Primary);
    let is_meant = is_read && moment.settled && in_time && deliberate(&button);
    is_meant.then_some(Choice::Approve)
}
