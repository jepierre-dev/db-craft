//! Ctrl+Tab changes console in every system. On a Mac Ctrl is not the key of the other shortcuts, and
//! Cmd+Tab never arrives: macOS changes application with it.

use egui::os::OperatingSystem;
use egui::{Id, Key, Modifiers};

use super::tests::Harness;
use crate::app::editing::editor_id;
use crate::state::DiagramView;

const NONE: Modifiers = Modifiers::NONE;

/// Ctrl as egui tells it in each system.
fn systems() -> [(OperatingSystem, Modifiers); 3] {
    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    [
        (OperatingSystem::Windows, ctrl),
        (OperatingSystem::Nix, ctrl),
        (OperatingSystem::Mac, Modifiers::CTRL),
    ]
}

/// Three consoles with some text, and the first one in front.
fn consoles(os: OperatingSystem) -> Harness {
    let mut h = Harness::in_memory();
    h.ctx.set_os(os);
    h.write("SELECT 0");
    for text in ["SELECT 1", "SELECT 2"] {
        h.app.open_new_tab();
        h.write(text);
    }
    h.app.activate_tab(0);
    h.app.focus_active_editor();
    h.frame(Vec::new(), NONE);
    h.frame(Vec::new(), NONE);
    h
}

fn focused(h: &Harness) -> Option<Id> {
    h.ctx.memory(|m| m.focused())
}

fn assert_in(h: &mut Harness, console: usize, case: &str) {
    for _ in 0..2 {
        h.frame(Vec::new(), NONE);
    }
    assert_eq!(h.app.active_tab_idx, console, "{case}");
    let editor = editor_id(h.app.tabs[console].id);
    assert_eq!(focused(h), Some(editor), "{case}: ready to write");
    let texts: Vec<&str> = h.app.tabs.iter().map(|t| t.sql.as_str()).collect();
    assert_eq!(texts, ["SELECT 0", "SELECT 1", "SELECT 2"], "{case}");
}

#[test]
fn ctrl_tab_changes_console_in_every_system() {
    for (os, ctrl) in systems() {
        let case = format!("{os:?}");
        let mut h = consoles(os);
        assert_in(&mut h, 0, &case);
        for next in [1, 2, 0] {
            h.key(ctrl, Key::Tab);
            assert_in(&mut h, next, &case);
        }
        for previous in [2, 1, 0] {
            h.key(ctrl | Modifiers::SHIFT, Key::Tab);
            assert_in(&mut h, previous, &case);
        }
        // Also with the text selected, which Tab alone would indent.
        h.app.select_in_active_tab(0..8);
        h.frame(Vec::new(), NONE);
        h.key(ctrl, Key::Tab);
        assert_in(&mut h, 1, &case);
        // Held, it goes to one and stays.
        for _ in 0..5 {
            h.press(ctrl, Key::Tab);
        }
        h.release(Key::Tab);
        assert_in(&mut h, 2, &case);
        // Nothing changes behind a dialog.
        h.app.open_command_palette();
        h.frame(Vec::new(), NONE);
        h.key(ctrl, Key::Tab);
        assert_eq!(h.app.active_tab_idx, 2, "{case}");
        h.key(NONE, Key::Escape);
        assert!(!h.app.command_palette_open);
    }
}

#[test]
fn ctrl_tab_goes_back_from_the_diagram_in_every_system() {
    for (os, ctrl) in systems() {
        let mut h = consoles(os);
        h.connect();
        h.app.activate_tab(1);
        let ctx = h.ctx.clone();
        h.app.show_diagram(&ctx, DiagramView::All);
        h.frame(Vec::new(), NONE);
        assert!(h.app.diagram.as_ref().unwrap().visible);
        h.key(ctrl, Key::Tab);
        assert!(!h.app.diagram.as_ref().unwrap().visible, "{os:?}");
        assert_in(&mut h, 1, &format!("{os:?}"));
    }
}
