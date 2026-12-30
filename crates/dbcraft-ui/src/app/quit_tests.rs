//! The system wants the program to end, as a Mac does with Cmd+Q, from the Dock or when logging out.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dbcraft_core::TxState;
use egui::os::OperatingSystem;
use egui::{Modifiers, RawInput, ViewportCommand, ViewportEvent, ViewportId};

use super::held_input_tests::{click, place};
use super::quit::QuitGate;
use super::tests::Harness;
use crate::state::ConfirmedAction;
use crate::test_frames::run_hidden;

const NONE: Modifiers = Modifiers::NONE;

struct Mac {
    h: Harness,
    gate: Arc<QuitGate>,
}

impl Mac {
    fn new() -> Self {
        let mut h = Harness::in_memory();
        h.ctx.set_os(OperatingSystem::Mac);
        let gate = h.app.quit_gate();
        h.connect();
        // Without a place to keep the consoles, a text would be something to lose too.
        h.write("");
        Self { h, gate }
    }

    fn may_quit(&self) -> bool {
        self.gate.may_quit(Instant::now())
    }

    /// Goes on with the window until it has done all it wanted. Whether it closes.
    fn closes(&mut self) -> bool {
        let mut events = Vec::new();
        for _ in 0..5 {
            let mut input = RawInput::default();
            let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
            viewport.events = std::mem::take(&mut events);
            let was_asked = !viewport.events.is_empty();
            let output = self.h.frame_with(input);
            let commands: Vec<_> = output
                .viewport_output
                .into_values()
                .flat_map(|v| v.commands)
                .collect();
            // As eframe does.
            if was_asked && !commands.contains(&ViewportCommand::CancelClose) {
                return true;
            }
            if commands.contains(&ViewportCommand::Close) {
                events.push(ViewportEvent::Close);
            }
        }
        false
    }

    fn is_asking(&self) -> bool {
        let question = self.h.app.confirmation.as_ref();
        question.is_some_and(|q| matches!(q.action, ConfirmedAction::CloseApp))
    }

    fn open_transaction(&mut self) {
        self.h.app.tabs[0].tx_state = TxState::InTransaction;
        self.h.frame(Vec::new(), NONE);
    }
}

#[test]
fn it_ends_at_once_with_nothing_to_lose() {
    let mut mac = Mac::new();
    assert!(mac.may_quit());
    for _ in 0..3 {
        mac.h.frame(Vec::new(), NONE);
    }
    assert!(mac.may_quit() && !mac.is_asking());
}

#[test]
fn it_asks_the_same_as_closing_the_window() {
    let mut mac = Mac::new();
    mac.open_transaction();
    // However many times it is asked before a frame.
    assert!(!mac.may_quit() && !mac.may_quit());
    assert!(!mac.closes() && mac.is_asking());
    let question = mac.h.app.confirmation.as_ref().unwrap();
    assert!(question.reasons[0].contains("transacción abierta"));

    // Once refused, it goes on and asks again the next time.
    mac.h.app.cancel_confirmation();
    assert!(!mac.closes() && !mac.is_asking());
    assert!(!mac.may_quit());
    assert!(!mac.closes() && mac.is_asking());

    // Accepted, it closes, and nothing holds the system back any more.
    mac.h.pause(1.0);
    let accept = place(&mut mac.h, "Cerrar de todos modos");
    click(&mut mac.h, accept);
    assert!(mac.h.app.close_confirmed);
    assert!(mac.may_quit());
}

#[test]
fn once_solved_it_does_not_ask() {
    let mut mac = Mac::new();
    mac.open_transaction();
    assert!(!mac.may_quit());
    // It ended in the meantime: the window closes by itself, without a question.
    mac.h.app.tabs[0].tx_state = TxState::Idle;
    assert!(mac.closes() && !mac.is_asking());
    assert!(mac.may_quit());
}

#[test]
fn it_also_asks_with_the_window_minimized() {
    let mut mac = Mac::new();
    mac.open_transaction();
    assert!(!mac.may_quit());
    let mut input = RawInput::default();
    let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
    viewport.minimized = Some(true);
    let output = run_hidden(&mac.h.ctx, &mut mac.h.app, &input);
    let commands: Vec<_> = output.viewport_commands.into_values().flatten().collect();
    let wanted = [
        ViewportCommand::Minimized(false),
        ViewportCommand::Focus,
        ViewportCommand::Close,
    ];
    assert_eq!(commands, wanted);
}

/// Should the window stop drawing, the system must be able to end the program.
#[test]
fn a_window_that_does_not_attend_is_not_an_obstacle_for_ever() {
    let mut mac = Mac::new();
    mac.open_transaction();
    let start = Instant::now();
    let after = |seconds| start + Duration::from_secs(seconds);
    assert!(!mac.gate.may_quit(start));
    assert!(!mac.gate.may_quit(after(9)));
    assert!(mac.gate.may_quit(after(10)));
    // One that attends is asked every time, whatever it takes to answer.
    mac.h.frame(Vec::new(), NONE);
    assert!(!mac.gate.may_quit(after(60)));
}

/// The dialogs to choose a file wait in the middle of a frame.
#[test]
fn it_never_ends_in_the_middle_of_a_frame() {
    let mut mac = Mac::new();
    mac.h.app.attend_quit();
    let start = Instant::now();
    assert!(!mac.gate.may_quit(start));
    assert!(!mac.gate.may_quit(start + Duration::from_secs(60)));
    mac.h.app.update_quit();
    assert!(mac.closes() && !mac.is_asking());
}

#[test]
fn it_wakes_up_the_window() {
    let ctx = crate::test_frames::context();
    let mut h = Harness::with_context(ctx, dbcraft_storage::AppStore::open_in_memory().unwrap());
    let gate = h.app.quit_gate();
    h.app.tabs[0].tx_state = TxState::InTransaction;
    // Without events, until it has nothing left to draw. Otherwise it is already awake.
    for _ in 0..60 {
        h.frame_with(RawInput::default());
    }
    let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = woken.clone();
    h.ctx.set_request_repaint_callback(move |_| {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    assert!(!gate.may_quit(Instant::now()));
    assert!(woken.load(std::sync::atomic::Ordering::Relaxed) > 0);
}
