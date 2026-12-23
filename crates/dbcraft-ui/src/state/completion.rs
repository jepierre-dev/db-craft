mod keys;
mod words;

use std::ops::Range;
use std::time::{Duration, Instant};

use dbcraft_complete::{Completions, Proposal};
use egui::Rect;
use uuid::Uuid;

use words::{is_before_a_name, opens_a_string, word_start};

/// Pause that tells typing a word from having something to look at.
const PAUSE: Duration = Duration::from_millis(50);
pub const VISIBLE_ROWS: usize = 10;

/// Text box that completes what is written in it, by the tab it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletedField {
    Editor(Uuid),
    /// The condition over the result of a table.
    Filter(Uuid),
}

impl CompletedField {
    pub fn tab(self) -> Uuid {
        match self {
            Self::Editor(tab) | Self::Filter(tab) => tab,
        }
    }
}

/// A cursor in a version of a text. Proposals are only valid for the one they were made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub field: CompletedField,
    pub version: u64,
    pub cursor: usize,
}

/// What the user did in the frame, as far as proposing is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed {
    Char(char),
    Erased,
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKey {
    /// Rows down, or up if negative.
    Move(isize),
    Escape,
    Tab,
    Enter,
}

/// What to do with a key while the list is open.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Accept(Accepted),
    /// It has done its job.
    Taken,
    /// It is for the text box.
    Pass,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub replace: Range<usize>,
    pub proposal: Proposal,
}

pub struct List {
    place: Place,
    /// What the proposals replace.
    written: String,
    pub found: Completions,
    pub selected: Option<usize>,
    /// Chosen with the arrows, not by default.
    chosen: bool,
    /// The selected row has to be brought into view.
    pub reveal: bool,
}

struct Wanted {
    due: Instant,
    manual: bool,
}

struct Sent {
    id: u64,
    place: Place,
    manual: bool,
}

/// `Tab` or `Enter` pressed over a list that was already old.
struct Held {
    key: ListKey,
    /// What was selected in it.
    seen: Option<String>,
}

/// When proposals are asked for, shown and accepted. It knows nothing about how they are drawn.
pub struct CompletionState {
    /// The list opens by itself while typing.
    pub automatic: bool,
    pub list: Option<List>,
    /// Where the word being completed is on screen, and what the list took when it was last
    /// drawn. Without that the user has not seen it, and its keys are for the text box.
    pub anchor: Option<Rect>,
    pub area: Option<Rect>,
    /// A character is halfway: a dead key or an input method.
    pub composing: bool,
    /// Key that has already accepted or waits to. While it is held it does nothing else.
    pub spent: Option<egui::Key>,
    /// Where the list was when it was clicked, and when. The second click of a double one must
    /// not reach what was behind.
    pub clicked: Option<(Instant, Rect)>,
    current: Option<Place>,
    /// The field with the keyboard was drawn in this frame.
    seen: bool,
    wanted: Option<Wanted>,
    sent: Option<Sent>,
    held: Option<Held>,
    /// Start of the word where the user closed the list.
    muted: Option<(CompletedField, usize)>,
    /// Start of the word at the cursor.
    word: usize,
    /// A proposal was just accepted, and whether something goes right after it.
    accepted: Option<bool>,
    last_id: u64,
}

impl CompletionState {
    pub fn new(automatic: bool) -> Self {
        Self {
            automatic,
            list: None,
            anchor: None,
            area: None,
            composing: false,
            spent: None,
            clicked: None,
            current: None,
            seen: false,
            wanted: None,
            sent: None,
            held: None,
            muted: None,
            word: 0,
            accepted: None,
            last_id: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        self.list.is_some()
    }

    /// The list on screen is that of the text as it is now.
    #[cfg(test)]
    pub fn is_up_to_date(&self) -> bool {
        let list = self.list.as_ref();
        list.is_some_and(|l| self.current == Some(l.place))
    }

    pub fn place(&self) -> Option<Place> {
        self.current
    }

    pub fn close(&mut self) {
        self.list = None;
        self.area = None;
        self.wanted = None;
        self.sent = None;
        self.held = None;
    }

    /// Asks no matter what is written.
    pub fn ask(&mut self, now: Instant) {
        self.muted = None;
        self.want(now, true);
    }

    /// The schema has changed under an open list.
    pub fn ask_again(&mut self, now: Instant) {
        if self.is_open() && self.wanted.is_none() && self.sent.is_none() {
            self.want(now, true);
        }
    }

    fn want(&mut self, due: Instant, manual: bool) {
        self.wanted = Some(Wanted { due, manual });
    }

    /// To be called in every frame where the field has the keyboard, with its final text.
    pub fn follow(&mut self, now: Instant, place: Place, typed: Typed, text: &str) {
        self.seen = true;
        let previous = self.current.replace(place);
        if let Some(goes_on) = self.accepted.take() {
            self.close();
            if goes_on {
                self.want(now, false);
            }
            return;
        }
        if previous.is_some_and(|p| p.field != place.field) {
            self.close();
        }
        let moved = previous != Some(place);
        self.word = word_start(&text[..place.cursor]);
        let asked = self.wanted.as_ref().is_some_and(|w| w.manual);
        match typed {
            _ if asked => {}
            Typed::Char(c) if moved => self.typed(now, place, c, text),
            Typed::Erased if moved && self.is_open() => self.want(now + PAUSE, false),
            _ if moved => self.close(),
            _ => {}
        }
        if self.held.is_some() {
            match &mut self.wanted {
                Some(wanted) => wanted.due = now,
                // Nobody is going to answer: the key goes back to the text box.
                None if self.sent.is_none() => self.list = None,
                None => {}
            }
        }
    }

    fn typed(&mut self, now: Instant, place: Place, c: char, text: &str) {
        let before = &text[..place.cursor];
        let word = (place.field, self.word);
        if self.muted.is_some_and(|m| m != word) {
            self.muted = None;
        }
        let due = match c {
            '.' => now,
            '\'' if opens_a_string(before, &text[place.cursor..]) => now,
            ' ' if self.is_open() || is_before_a_name(before) => now,
            '"' | '_' => now + PAUSE,
            c if c.is_alphanumeric() => now + PAUSE,
            _ => return self.close(),
        };
        if self.is_open() || (self.automatic && self.muted.is_none()) {
            self.want(due, false);
        } else {
            self.close();
        }
    }

    /// At the end of a frame. Without a field on screen there is nothing to complete.
    pub fn end_frame(&mut self) {
        if !std::mem::take(&mut self.seen) {
            self.close();
            self.current = None;
            self.composing = false;
            self.accepted = None;
        }
    }

    pub fn asked_by_the_user(&self) -> bool {
        self.wanted.as_ref().is_some_and(|w| w.manual)
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.wanted.as_ref().map(|w| w.due)
    }

    /// Number and place of the request to send, if it is time.
    pub fn take_due(&mut self, now: Instant) -> Option<(u64, Place)> {
        let place = self.current?;
        let wanted = self.wanted.take_if(|w| w.due <= now)?;
        self.last_id += 1;
        self.sent = Some(Sent {
            id: self.last_id,
            place,
            manual: wanted.manual,
        });
        Some((self.last_id, place))
    }

    /// `text` is that of the field now. True if a list has just opened.
    pub fn receive(&mut self, id: u64, found: Completions, text: &str) -> bool {
        let Some(sent) = self.sent.take_if(|s| s.id == id) else {
            return false;
        };
        if self.current != Some(sent.place) {
            return false;
        }
        let was_open = self.is_open();
        let Some(written) = text.get(found.replace.clone()) else {
            return false;
        };
        let useless = match found.items.as_slice() {
            [] => true,
            [only] => !sent.manual && only.insert.eq_ignore_ascii_case(written),
            _ => false,
        };
        if useless {
            self.list = None;
            return false;
        }
        // Same place, newer schema: what the user had chosen stays.
        let kept = self
            .list
            .as_ref()
            .filter(|l| l.chosen && l.place == sent.place)
            .and_then(List::selected_insert)
            .and_then(|insert| found.items.iter().position(|i| i.insert == insert));
        self.list = Some(List {
            place: sent.place,
            selected: kept.or((!found.may_be_new_name).then_some(0)),
            chosen: kept.is_some(),
            written: written.to_string(),
            found,
            reveal: true,
        });
        !was_open
    }
}

impl List {
    fn selected_insert(&self) -> Option<&str> {
        let item = self.found.items.get(self.selected?)?;
        Some(&item.insert)
    }
}

#[cfg(test)]
mod tests;
