use dbcraft_design::Edit;
use egui::text::{CCursor, CCursorRange};
use egui::{FontId, Id, Key, Margin, TextEdit, Ui};

use crate::state::{Draft, Editing, Field};
use crate::theme::{self, Palette};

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
        let id = Id::new(("design_field", &self.field));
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
                .id(id)
                .font(font)
                .hint_text(theme::placeholder(self.hint, p))
                .margin(Margin::symmetric(5, 3))
                .desired_width(self.width - 10.0),
        );
        if editing.focus.as_ref() == Some(&self.field) {
            editing.focus = None;
            response.request_focus();
            response.scroll_to_me(None);
            select_all(ui, id, &text);
        }
        if response.lost_focus() {
            changes.draft_seen |= had_draft;
            if had_draft || response.changed() {
                editing.draft = None;
                let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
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

fn select_all(ui: &Ui, id: Id, text: &str) {
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let end = CCursor::new(text.chars().count());
    let all = CCursorRange::two(CCursor::new(0), end);
    state.cursor.set_char_range(Some(all));
    TextEdit::store_state(ui.ctx(), id, state);
}
