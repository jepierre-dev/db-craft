use std::time::Instant;

use super::{Accepted, CompletionState, Held, List, ListKey, Outcome};

/// Keys and clicks over the list.
impl CompletionState {
    /// `after_text` if something else was typed before it in the same frame.
    pub fn press(&mut self, key: ListKey, after_text: bool) -> Outcome {
        let Some(list) = &mut self.list else {
            return Outcome::Pass;
        };
        match key {
            ListKey::Move(by) => {
                let last = list.found.items.len() - 1;
                list.selected = Some(match list.selected {
                    Some(at) => at.saturating_add_signed(by).min(last),
                    None if by > 0 => 0,
                    None => last,
                });
                list.chosen = true;
                list.reveal = true;
                Outcome::Taken
            }
            ListKey::Escape => {
                self.close();
                self.muted = self.current.map(|p| (p.field, self.word));
                Outcome::Taken
            }
            ListKey::Enter if list.selected.is_none() => Outcome::Pass,
            ListKey::Tab | ListKey::Enter => {
                if !after_text && self.current == Some(list.place) {
                    return self.accept(key);
                }
                let seen = list.selected_insert().map(str::to_string);
                self.held = Some(Held { key, seen });
                Outcome::Taken
            }
        }
    }

    fn accept(&mut self, key: ListKey) -> Outcome {
        let Some(list) = self.list.take() else {
            return Outcome::Pass;
        };
        self.close();
        let at = list.selected.unwrap_or(0);
        // The word was already complete, so `Enter` means a new line.
        let is_written = list.found.items[at].insert == list.written;
        if key == ListKey::Enter && is_written {
            return Outcome::Pass;
        }
        self.accepted_at(&list, at)
            .map_or(Outcome::Taken, Outcome::Accept)
    }

    fn accepted_at(&mut self, list: &List, at: usize) -> Option<Accepted> {
        let proposal = list.found.items.get(at)?.clone();
        self.accepted = Some(proposal.insert.ends_with('.'));
        Some(Accepted {
            replace: list.found.replace.clone(),
            proposal,
        })
    }

    /// The user has clicked on a row. Nothing if the list is of another text.
    pub fn click(&mut self, row: usize) -> Option<Accepted> {
        let list = self.list.take_if(|l| self.current == Some(l.place))?;
        self.clicked = self.area.map(|area| (Instant::now(), area));
        self.close();
        self.accepted_at(&list, row)
    }

    /// Whether a key is waiting and there is no answer on its way any more.
    pub fn release(&mut self) -> Option<(ListKey, Outcome)> {
        if self.wanted.is_some() || self.sent.is_some() {
            return None;
        }
        let held = self.held.take()?;
        let list = self.list.as_ref();
        // `Enter` only accepts what the user was looking at when pressing it.
        let is_the_same = list.is_some_and(|l| l.selected_insert() == held.seen.as_deref());
        if list.is_none() || (held.key == ListKey::Enter && !is_the_same) {
            self.close();
            return Some((held.key, Outcome::Pass));
        }
        Some((held.key, self.accept(held.key)))
    }

    /// Something else was typed while a key was waiting, so its turn has passed.
    pub fn give_up_waiting(&mut self) -> Option<ListKey> {
        let held = self.held.take()?;
        self.close();
        Some(held.key)
    }
}
