//! With the window minimized nothing is drawn, but the program goes on.

use eframe::App as _;
use egui::{Event, Key, Modifiers, RawInput, ViewportCommand, ViewportEvent, ViewportId};

use super::tests::{key_event, Harness};
use crate::state::write_review::samples::{proposal, Sample};
use crate::state::ConfirmedAction;
use crate::test_frames::run_hidden;

/// What the program asks of its window.
fn hidden(h: &mut Harness, events: Vec<ViewportEvent>) -> Vec<ViewportCommand> {
    let mut input = RawInput {
        focused: false,
        ..RawInput::default()
    };
    let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
    viewport.events = events;
    viewport.minimized = Some(true);
    let output = run_hidden(&h.ctx, &mut h.app, &input);
    output.viewport_commands.into_values().flatten().collect()
}

#[test]
fn a_proposal_calls_from_the_taskbar_once() {
    let mut h = Harness::in_memory();
    h.frame(Vec::new(), Modifiers::NONE);
    let calls = |h: &mut Harness| {
        let commands = hidden(h, Vec::new());
        let calls = |c: &&ViewportCommand| matches!(c, ViewportCommand::RequestUserAttention(_));
        commands.iter().filter(calls).count()
    };
    assert_eq!(calls(&mut h), 0);
    h.app.agent_writes.receive(proposal(Sample::default()));
    assert_eq!([calls(&mut h), calls(&mut h)], [1, 0]);
}

#[test]
fn closing_from_the_taskbar_asks_about_what_would_be_lost() {
    let mut h = Harness::in_memory();
    h.write("SELECT 1");
    h.frame(Vec::new(), Modifiers::NONE);
    let commands = hidden(&mut h, vec![ViewportEvent::Close]);
    assert!(commands.contains(&ViewportCommand::CancelClose));
    let question = h.app.confirmation.as_ref().expect("asks");
    assert!(matches!(question.action, ConfirmedAction::CloseApp));
}

/// eframe hands over again, with the first frame, everything that came while there were none.
#[test]
fn a_key_that_came_while_hidden_counts_once_it_is_seen() {
    let mut h = Harness::in_memory();
    h.write("a");
    let mut input = RawInput {
        events: vec![
            key_event(Key::Enter, Modifiers::NONE, true),
            key_event(Key::Enter, Modifiers::NONE, false),
            key_event(Key::Enter, Modifiers::NONE, true),
        ],
        ..RawInput::default()
    };
    let viewport = input.viewports.entry(ViewportId::ROOT).or_default();
    viewport.minimized = Some(true);
    let ctx = h.ctx.clone();
    h.app.raw_input_hook(&ctx, &mut input);
    assert_eq!(input.events.len(), 3);
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .unwrap()
        .minimized = Some(false);
    let is_press = |e: &&Event| matches!(e, Event::Key { pressed: true, .. });
    assert_eq!(input.events.iter().filter(is_press).count(), 2);
    h.frame_with(input);
    assert_eq!(h.sql(), "a\n\n");
}
