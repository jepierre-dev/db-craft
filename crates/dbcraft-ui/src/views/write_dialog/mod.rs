//! Asks about a change proposed by an agent, and says how it ended. The rules are in section 7 of
//! `docs/design/MCP_WRITE.md`.

mod asking;
mod code;
#[cfg(test)]
mod drawn_tests;
mod ended;
mod place;
mod text;

#[cfg(test)]
pub use code::OVERHANG;
pub use place::target;
#[cfg(test)]
pub use text::{can_draw, font as code_font};
pub use text::{can_draw_in, countdown, single_line};

use egui::{Color32, Event, Id, Key, Label, Response, RichText, Ui};

use crate::app::DbCraftApp;
use crate::state::write_review::Stage;
use crate::theme::{self, Palette};
use crate::views::question;

const WIDTH: f32 = 720.0;

enum Choice {
    Approve,
    Reject { withdraw_permission: bool },
    Stop,
    Close,
}

/// How each button of the dialog behaves in this frame.
#[derive(Clone, Copy)]
struct Moment {
    is_new: bool,
    /// Enough time has passed for the user to have seen what is asked.
    settled: bool,
    /// The last press of the mouse began when that was already so.
    pressed_in_time: bool,
}

pub fn render_write_dialog(app: &mut DbCraftApp, ctx: &egui::Context) {
    app.agent_writes.forget_expired();
    let p = app.palette();
    let mode = app.theme_mode;
    let Some(dialog) = &mut app.agent_writes.dialog else {
        return;
    };
    let (now, is_focused, is_pressed) =
        ctx.input(|i| (i.time, i.focused, i.pointer.primary_pressed()));
    // Another question, or this one after something hid it, starts over.
    let is_new = question::is_new(
        ctx,
        Id::unique("write_dialog").with((dialog.number, dialog.step)),
    );
    // So does the way back from another program: the click that brings the window to the front is
    // not an answer.
    // While the window is minimized or covered there are no frames: it may have been left and come
    // back to since the last one, and only the event tells.
    let left = ctx.input(|i| i.events.contains(&Event::WindowFocused(false)));
    let had_focus = std::mem::replace(&mut dialog.had_focus, is_focused) && !left;
    let is_back = is_focused && !had_focus;
    if is_new || is_back {
        dialog.shown_at = now;
        dialog.reading.look_away();
    }
    if is_pressed {
        dialog.pressed_at = now;
    }
    let settled_at = dialog.shown_at + question::SETTLE_SECONDS;
    let moment = Moment {
        is_new,
        settled: is_focused && now >= settled_at,
        pressed_in_time: dialog.pressed_at >= settled_at,
    };

    let mut choice = None;
    let modal = egui::Modal::new(Id::unique("write_dialog"))
        .frame(theme::modal_frame(&p, mode))
        .show(ctx, |ui| {
            ui.set_width(WIDTH.min(ctx.content_rect().width() - 60.0));
            ui.push_id(dialog.number, |ui| {
                choice = match &dialog.stage {
                    Stage::Asking(_) | Stage::Stale(..) => asking::render(dialog, ui, &p, moment),
                    Stage::Running {
                        change, stopping, ..
                    } => ended::running(change, *stopping, ui, &p, moment),
                    Stage::Ended(change, end) => ended::ended(change, end, ui, &p, moment),
                };
            });
        });
    // Clicking outside is ignored: a question must not vanish by accident. Neither must a result,
    // which appears by itself, under a key that was meant for something else.
    let is_answer = matches!(dialog.stage, Stage::Ended(..));
    if modal.is_top_modal
        && (moment.settled || !is_answer)
        && ctx.input(|i| i.key_pressed(Key::Escape))
    {
        choice = Some(Choice::Close);
    }

    let writes = &mut app.agent_writes;
    match choice {
        Some(Choice::Approve) => writes.approve(),
        Some(Choice::Reject {
            withdraw_permission,
        }) => writes.reject(withdraw_permission),
        Some(Choice::Stop) => writes.stop(),
        Some(Choice::Close) => writes.close(),
        None => {}
    }
}

fn title(ui: &mut Ui, color: Color32, text: &str) {
    ui.label(RichText::new(text).color(color).size(15.0).strong());
    ui.add_space(8.0);
}

fn paragraph(ui: &mut Ui, color: Color32, text: &str) {
    ui.add(Label::new(RichText::new(text).color(color)).wrap());
}

/// The one that changes nothing in the database. It has the keyboard from the start.
fn safe_button(ui: &mut Ui, p: &Palette, label: &str, moment: Moment) -> bool {
    let button = ui.add(theme::secondary_button(p, label));
    question::start_at(&button, moment.is_new);
    pressed(ui, p, &button, moment)
}

fn pressed(ui: &Ui, p: &Palette, button: &Response, moment: Moment) -> bool {
    question::show_focus(ui, p, button);
    moment.settled && theme::clicked_once(button)
}
