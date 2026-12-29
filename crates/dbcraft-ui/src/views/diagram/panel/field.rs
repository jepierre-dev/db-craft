use dbcraft_design::Edit;
use egui::text::{CCursor, CCursorRange};
use egui::{FontId, Id, Key, Margin, Modifiers, TextEdit, Ui};

use crate::state::{Draft, Editing, Field};
use crate::theme::{self, exact_text, Palette};

/// What the panel leaves for the diagram to do once it is drawn.
#[derive(Default)]
pub struct Changes {
    pub edits: Vec<Edit>,
    /// Whether the field being written is still on the screen.
    pub draft_seen: bool,
}

pub struct TextField<'a> {
    pub field: Field,
    /// Text in the design.
    pub current: &'a str,
    pub hint: &'a str,
    pub width: f32,
    pub monospace: bool,
    pub enabled: bool,
}

impl TextField<'_> {
    /// `Enter` and leaving the field write the text down; `Esc` forgets it.
    pub fn show(
        self,
        ui: &mut Ui,
        p: &Palette,
        editing: &mut Editing,
        changes: &mut Changes,
    ) -> egui::Response {
        let id = Id::unique(("design_field", &self.field));
        let own = |d: &&mut Draft| d.field == self.field;
        let draft = editing.draft.as_mut().filter(own);
        let had_draft = draft.is_some();
        let mut text = draft.map_or_else(|| self.current.to_string(), |d| d.text.clone());
        let font = match self.monospace {
            true => FontId::monospace(12.0),
            false => FontId::proportional(12.5),
        };
        let response = ui.add_enabled(
            self.enabled,
            TextEdit::singleline(&mut text)
                .layouter(&mut exact_text::line_in(font.clone()))
                .id(id)
                .font(font.clone())
                .hint_text(theme::placeholder(self.hint, p))
                .margin(Margin::symmetric(5, 3))
                .desired_width(self.width),
        );
        show_whole(ui, &response, &text, font, self.width - 10.0);
        if editing.focus.as_ref() == Some(&self.field) {
            editing.focus = None;
            response.request_focus();
            response.scroll_to_me(None);
            select_all(ui, id, &text);
        }
        if response.lost_focus() {
            changes.draft_seen |= had_draft;
            let cancelled = take_ending_key(ui);
            if had_draft || response.changed() {
                editing.draft = None;
                if !cancelled && text != self.current {
                    let draft = Draft {
                        field: self.field,
                        text,
                    };
                    changes.edits.push(draft.into_edit());
                }
            }
        } else if response.changed() {
            changes.draft_seen = true;
            editing.draft = Some(Draft {
                field: self.field,
                text,
            });
        } else {
            changes.draft_seen |= had_draft;
        }
        response
    }
}

/// Takes the key that ended a field, or the drawing would also have something to do with it.
/// Returns whether the user has changed their mind.
pub fn take_ending_key(ui: &Ui) -> bool {
    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    pressed(Key::Enter);
    pressed(Key::Escape)
}

/// The whole text when it does not fit, with the mouse over it and with the keyboard on it.
fn show_whole(ui: &Ui, response: &egui::Response, text: &str, font: FontId, width: f32) {
    let color = egui::Color32::PLACEHOLDER;
    let galley = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, color));
    if galley.size().x <= width {
        return;
    }
    if response.has_focus() {
        response.show_tooltip_text(text);
    } else {
        let response = response.clone().on_hover_text(text);
        response.on_disabled_hover_text(text);
    }
}

fn select_all(ui: &Ui, id: Id, text: &str) {
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let end = CCursor::new(text.chars().count());
    let all = CCursorRange::two(CCursor::new(0), end);
    state.cursor.set_char_range(Some(all));
    TextEdit::store_state(ui.ctx(), id, state);
}
