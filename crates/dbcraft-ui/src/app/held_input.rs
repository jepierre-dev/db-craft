use std::collections::HashMap;

use egui::text_edit::TextEditState;
use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, RawInput};

use crate::app::editing::editor_id;
use crate::app::DbCraftApp;
use crate::theme;
use crate::views::{cell_inspector, find_bar, question};

/// Time and distance between two clicks that Windows takes for a double one by default.
const DOUBLE_CLICK: (f64, f32) = (0.5, 8.0);

/// The longest that the system takes to repeat a key that is held.
const LONGEST_REPEAT: f64 = 1.1;

/// What would receive the keyboard.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Nothing,
    Widget,
    Line,
    /// Enter goes to the next match.
    Search,
    /// Enter starts a new line.
    Lines,
}

/// Input that arrives again without the user having asked again: egui neither tells a held key
/// from a new one when asked for shortcuts, nor a double click from two orders.
///
/// It is removed before egui sees it, so no shortcut, dialog or button has to know about it.
#[derive(Default)]
pub(super) struct HeldInput {
    down: HashMap<Key, Held>,
    last_press: Option<(f64, Pos2)>,
}

struct Held {
    /// Whether what it was pressed for may go on.
    may_repeat: bool,
    first: f64,
    last: f64,
    /// The window has gained or lost the keyboard since: it may have been let go of elsewhere.
    doubtful: bool,
    /// It only says no.
    is_escape: bool,
}

impl HeldInput {
    fn filter(&mut self, events: &mut Vec<Event>, target: Target, now: f64) {
        let mut dropped = false;
        events.retain(|event| {
            // The character comes right after its key and shares its fate.
            let follows_dropped = std::mem::take(&mut dropped);
            match event {
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    // The physical one: letting go of Shift first changes the other.
                    let id = physical_key.unwrap_or(*key);
                    if *pressed {
                        let keep = self.press(id, may_repeat(*key, *modifiers, target), now);
                        dropped = !keep;
                        return keep;
                    }
                    self.down.remove(&id);
                    self.down.remove(&Key::Copy);
                    true
                }
                Event::Text(_) => !follows_dropped,
                // It comes instead of its key, and a big selection takes a while to prepare.
                Event::Copy => self.press(Key::Copy, false, now),
                // What is let go of in another window is never announced here. Forgetting the keys
                // would be worse: Windows also sends this twice a second while a window flashes.
                Event::WindowFocused(_) => {
                    self.down.values_mut().for_each(|held| held.doubtful = true);
                    true
                }
                _ => true,
            }
        });
    }

    /// Whether the press counts. A key pressed for an action does not start writing when the
    /// action moves the keyboard to a text, nor when Ctrl is let go of first.
    fn press(&mut self, id: Key, may_repeat: bool, now: f64) -> bool {
        let held = self.down.get_mut(&id);
        if let Some(held) = held.filter(|h| !h.doubtful || now - h.last < LONGEST_REPEAT) {
            held.may_repeat &= may_repeat;
            held.last = now;
            held.doubtful = false;
            return held.may_repeat;
        }
        let held = Held {
            may_repeat,
            first: now,
            last: now,
            doubtful: false,
            is_escape: id == Key::Escape,
        };
        self.down.insert(id, held);
        true
    }

    /// Whether a key that went down before that moment, and is not Escape, is still down. One that says nothing for
    /// longer than any repetition was let go of elsewhere.
    fn is_held_from_before(&self, moment: f64, now: f64) -> bool {
        let mut held = self.down.values();
        held.any(|h| !h.is_escape && h.first < moment && now - h.last < LONGEST_REPEAT)
    }

    /// Whether the last press is the second one of a double click. `None` if nothing changed.
    fn second_click(&mut self, events: &[Event], now: f64) -> Option<bool> {
        let mut second = None;
        for event in events {
            match event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: true,
                    ..
                } => {
                    let repeated = self.last_press.is_some_and(|(time, place)| {
                        now - time < DOUBLE_CLICK.0 && place.distance(*pos) < DOUBLE_CLICK.1
                    });
                    self.last_press = Some((now, *pos));
                    // Both in one slow frame are a single click for the button.
                    second = Some(second.unwrap_or(true) && repeated);
                }
                Event::Key { pressed: true, .. } => second = Some(false),
                _ => {}
            }
        }
        second
    }
}

/// Holding a key goes on moving and editing, but never gives an order again.
fn may_repeat(key: Key, modifiers: Modifiers, target: Target) -> bool {
    match key {
        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => true,
        Key::PageUp | Key::PageDown | Key::Home | Key::End | Key::Backspace => true,
        // Zoom.
        Key::Plus | Key::Equals | Key::Minus => true,
        // Over a table of results it marks the row, and again it takes the mark away.
        Key::Delete => matches!(target, Target::Line | Target::Search | Target::Lines),
        Key::Enter => {
            !modifiers.command && !modifiers.alt && matches!(target, Target::Search | Target::Lines)
        }
        Key::Space => matches!(target, Target::Line | Target::Search | Target::Lines),
        // Undo, redo, duplicate the line and erase as Backspace does.
        Key::Z | Key::Y | Key::D | Key::H if modifiers.command => true,
        // With Ctrl it changes console, and on a Mac Ctrl is not `command`.
        Key::Tab => !modifiers.ctrl && !modifiers.command,
        Key::Escape => false,
        key if is_function(key) => false,
        // Letters and signs that are being written.
        _ => !modifiers.command,
    }
}

fn is_function(key: Key) -> bool {
    key >= Key::F1 && key <= Key::F35
}

impl DbCraftApp {
    pub(super) fn filter_held_input(&mut self, ctx: &Context, input: &mut RawInput) {
        let target = self.keyboard_target(ctx);
        let now = input.time.unwrap_or_else(|| ctx.input(|i| i.time));
        self.held_input.filter(&mut input.events, target, now);
        if let Some(second) = self.held_input.second_click(&input.events, now) {
            theme::set_second_click(ctx, second);
        }
        // The one that was just closed takes no more keys.
        if !self.question_open() {
            return;
        }
        let held = |moment| self.held_input.is_held_from_before(moment, now);
        question::filter_keys(ctx, &mut input.events, now, held);
    }

    fn keyboard_target(&self, ctx: &Context) -> Target {
        let Some(focused) = ctx.memory(|m| m.focused()) else {
            return Target::Nothing;
        };
        let editor = self.active_tab().map(|tab| editor_id(tab.id));
        if editor == Some(focused) || focused == cell_inspector::editor_id() {
            Target::Lines
        } else if focused == find_bar::query_id() {
            Target::Search
        } else if TextEditState::load(ctx, focused).is_some() {
            Target::Line
        } else {
            Target::Widget
        }
    }
}
