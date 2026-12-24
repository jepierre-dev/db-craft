//! Enter in the dialog that asks for values: it runs from a field, never from "Cancelar".

use egui::{Key, Modifiers};

use super::tests::Harness;

fn asking() -> Harness {
    let mut h = Harness::in_memory();
    h.connect();
    h.write("SELECT :valor");
    h.key(Modifiers::COMMAND, Key::Enter);
    assert!(h.app.parameter_prompt.is_some());
    h.frame(Vec::new(), Modifiers::NONE);
    h.type_text("7");
    h
}

#[test]
fn enter_in_the_field_runs() {
    let mut h = asking();
    h.key(Modifiers::NONE, Key::Enter);
    assert!(h.app.parameter_prompt.is_none());
    h.wait_for("resultado", |app| {
        app.active_tab().unwrap().last_result.is_some()
    });
}

#[test]
fn enter_on_cancel_cancels() {
    let mut h = asking();
    h.ctx.enable_accesskit();
    let on_cancel = (0..12).any(|_| {
        h.key(Modifiers::NONE, Key::Tab);
        let output = h.frame(Vec::new(), Modifiers::NONE);
        let tree = output.platform_output.accesskit_update.unwrap();
        let focused = tree.nodes.iter().find(|(id, _)| *id == tree.focus);
        focused.is_some_and(|(_, node)| node.label() == Some("Cancelar"))
    });
    assert!(on_cancel);
    h.key(Modifiers::NONE, Key::Enter);
    assert!(h.app.parameter_prompt.is_none());
    let tab = h.app.active_tab().unwrap();
    assert!(tab.run.is_none() && tab.last_result.is_none(), "it ran");
}
