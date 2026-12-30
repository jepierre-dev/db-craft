//! Takes the place of the user in the trial of an update: it presses what they would press, in the
//! real window. Only in the programs of that trial.

use std::time::Duration;

use dbcraft_update::{trial, Way};
use egui::ViewportCommand;

use crate::app::DbCraftApp;
use crate::state::updates::UpdateStep;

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
            // There is a window, with its graphics: without them nobody gets here.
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
