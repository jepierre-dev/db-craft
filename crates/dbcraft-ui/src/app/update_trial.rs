//! Takes the place of the user in the trial of an update: it presses what they would press, in the
//! real window. Only in the programs of that trial.

use std::time::{Duration, Instant};

use dbcraft_update::{trial, Way};
use eframe::App;
use egui::{Pos2, RawInput, Rect, Vec2, ViewportCommand, ViewportEvent, ViewportId};

use crate::app::DbCraftApp;
use crate::state::updates::UpdateStep;

/// As in a computer whose only OpenGL is the one that Windows itself brings, if the trial asks so.
pub(crate) fn with_or_without_graphics(options: eframe::NativeOptions) -> eframe::NativeOptions {
    let mut options = options;
    if trial::has_no_graphics() {
        options.glow_options.hardware_acceleration = eframe::egui_glow::HardwareAcceleration::Off;
    }
    options
}

/// The same program, frame by frame and until it closes, with nobody to paint them: some machines
/// where this runs have no graphics.
pub(crate) fn run_without_window(open: impl FnOnce(&eframe::CreationContext<'_>) -> DbCraftApp) {
    let ctx = egui::Context::default();
    let mut app = open(&eframe::CreationContext::_new_kittest(ctx.clone()));
    let mut frame = eframe::Frame::_new_kittest();
    let start = Instant::now();
    let mut is_closing = false;
    loop {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
            time: Some(start.elapsed().as_secs_f64()),
            focused: true,
            ..RawInput::default()
        };
        if is_closing {
            let window = input.viewports.entry(ViewportId::ROOT).or_default();
            window.events.push(ViewportEvent::Close);
        }
        app.raw_input_hook(&ctx, &mut input);
        let mut output = ctx.run_ui(input, |ui| {
            app.logic(ui.ctx(), &mut frame);
            app.ui(ui, &mut frame);
        });
        output.textures_delta.clear();
        let window = output.viewport_output.get(&ViewportId::ROOT);
        let asks = |command| window.is_some_and(|window| window.commands.contains(&command));
        if is_closing && !asks(ViewportCommand::CancelClose) {
            break;
        }
        is_closing = asks(ViewportCommand::Close);
        std::thread::sleep(Duration::from_millis(16));
    }
    app.on_exit(None);
}

impl DbCraftApp {
    pub(super) fn attend_trial(&mut self, ctx: &egui::Context) {
        // Nobody else presses buttons for the user.
        if !trial::is_on() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        if trial::must_close() {
            self.close_confirmed = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if self.trial.is_none() {
            // `main` has already said it if there is no window.
            self.tell_in_trial("open");
            self.open_updates();
            self.check_updates(true);
            return;
        }
        let found = self.updates.found.as_ref();
        match (&self.updates.step, found.map(|found| found.way)) {
            (UpdateStep::Offer, Some(Way::Install)) => {
                self.tell_in_trial("update");
                self.update_now();
            }
            (UpdateStep::Offer, Some(Way::Page(obstacle))) => {
                self.tell_in_trial(&format!("only the page: {obstacle:?}"));
            }
            (UpdateStep::UpToDate, _) => {
                self.tell_in_trial("up to date");
            }
            (UpdateStep::Failed(text) | UpdateStep::CheckFailed(text), _) => {
                self.tell_in_trial(&format!("failed: {text}"));
            }
            (UpdateStep::Ready, _) => {
                let is_new = self.tell_in_trial("restart");
                if is_new {
                    self.restart_to_update();
                }
            }
            _ => {}
        }
    }

    /// Whether it had not been told yet.
    fn tell_in_trial(&mut self, what: &str) -> bool {
        let is_new = self.trial.as_deref() != Some(what);
        if is_new {
            trial::tell(what);
            self.trial = Some(what.to_string());
        }
        is_new
    }
}
