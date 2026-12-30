//! When the system wants the program to end, instead of closing its window. The answer has to be
//! immediate and there may be no frame in progress, so what would be lost is known beforehand.
//! Then it goes on as if the window had been closed, with the same question.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use egui::{Context, ViewportCommand};

use super::DbCraftApp;

/// A request that no frame has attended in this time never will be: the next one is not refused, or
/// there would be no way out.
const UNATTENDED: Duration = Duration::from_secs(10);

pub struct QuitGate {
    ctx: Context,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// A frame is being drawn. It can last: the dialogs to choose a file wait inside it.
    in_frame: bool,
    would_lose: bool,
    asked: Option<Instant>,
}

impl QuitGate {
    fn new(ctx: Context) -> Self {
        Self {
            ctx,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the program can end right now. If not, it asks the user in the next frame.
    pub fn may_quit(&self, now: Instant) -> bool {
        let mut state = self.state();
        if !state.in_frame {
            let is_unattended = |at| now.saturating_duration_since(at) >= UNATTENDED;
            if !state.would_lose || state.asked.is_some_and(is_unattended) {
                return true;
            }
        }
        state.asked.get_or_insert(now);
        drop(state);
        self.ctx.request_repaint();
        false
    }
}

impl DbCraftApp {
    /// For whoever hears the system.
    pub fn quit_gate(&mut self) -> Arc<QuitGate> {
        let gate = Arc::new(QuitGate::new(self.ctx.clone()));
        self.quit_gate = Some(gate.clone());
        gate
    }

    /// At the beginning of a frame. The system wanted to end: it is the same as closing.
    pub(super) fn attend_quit(&self) {
        let Some(gate) = &self.quit_gate else {
            return;
        };
        let mut state = gate.state();
        state.in_frame = true;
        if state.asked.take().is_some() {
            drop(state);
            // From the Dock it may be minimized, and the question has to be seen.
            for command in [
                ViewportCommand::Minimized(false),
                ViewportCommand::Focus,
                ViewportCommand::Close,
            ] {
                self.ctx.send_viewport_cmd(command);
            }
        }
    }

    /// At the end of a frame, the only place where things change.
    pub(super) fn update_quit(&self) {
        if let Some(gate) = &self.quit_gate {
            let would_lose = !self.close_confirmed && self.may_lose_on_exit();
            let mut state = gate.state();
            state.in_frame = false;
            state.would_lose = would_lose;
        }
    }

    /// Whether closing would ask, or has to wait to know it.
    fn may_lose_on_exit(&self) -> bool {
        let editing = self.diagram.as_ref().and_then(|d| d.editing.as_ref());
        editing.is_some_and(|e| e.draft.is_some())
            || self.is_saving_consoles()
            || !self.lost_on_exit().is_empty()
    }
}
