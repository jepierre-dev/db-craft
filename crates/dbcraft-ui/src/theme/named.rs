//! Buttons whose identity is what they do, not their place.
//!
//! egui numbers the widgets in the order they are drawn. Two buttons that take turns in the same
//! place would be the same one, and the second would inherit the keyboard, or half a click, that
//! was meant for the first.

use egui::{Button, Id, Response, Ui, Widget};

/// What `add` draws gets an identity that depends on `name`. The widgets that come after keep
/// theirs, and nothing is laid out in another way.
pub fn with_name<R>(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let ahead = Id::unique(name).value() as usize;
    ui.skip_ahead_auto_ids(ahead);
    let added = add(ui);
    ui.skip_ahead_auto_ids(ahead.wrapping_neg());
    added
}

/// Button that says what it does. With another text it is another button.
pub struct NamedButton<'a> {
    name: &'a str,
    button: Button<'a>,
}

impl<'a> NamedButton<'a> {
    pub fn new(name: &'a str, button: Button<'a>) -> Self {
        Self { name, button }
    }
}

impl Widget for NamedButton<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        with_name(ui, self.name, |ui| ui.add(self.button))
    }
}
