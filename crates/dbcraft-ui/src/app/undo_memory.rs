use egui::text::CCursorRange;
use egui::text_edit::TextEditState;
use egui::util::undoer::{Settings, Undoer};
use uuid::Uuid;

use crate::app::editing::editor_id;

/// Memory for the undo steps of one console. The text box keeps a full copy of the text per step.
const UNDO_BYTES: usize = 64 * 1024 * 1024;
const MAX_STEPS: usize = 100;
/// The text as it is and the one before: always possible to go back once.
const MIN_STEPS: usize = 2;

type Step = (CCursorRange, String);
type TextEditUndoer = Undoer<Step>;

/// Steps that a text of this size can have. It changes in jumps, so that typing does not rebuild
/// the history every time. Half of the memory is for what the previous jump left.
fn steps_for(bytes: usize) -> usize {
    let fit = UNDO_BYTES / 2 / bytes.max(1);
    if fit >= MAX_STEPS {
        MAX_STEPS
    } else {
        // Power of two at or below.
        (1 << fit.max(1).ilog2()).max(MIN_STEPS)
    }
}

/// Keeps the history of a console within its memory. Costs nothing while its size is similar.
pub fn limit_undo(ctx: &egui::Context, tab: Uuid, sql: &str) {
    let steps = steps_for(sql.len());
    let current = ctx.data(|d| d.get_temp(steps_id(tab))).unwrap_or(MAX_STEPS);
    if steps == current {
        return;
    }
    let id = editor_id(tab);
    let Some(mut state) = TextEditState::load(ctx, id) else {
        return;
    };
    let history = state.undoer();
    // Released before building the new one: they are big.
    state.clear_undoer();
    let cursor = state.cursor.char_range().unwrap_or_default();
    state.set_undoer(rebuild(history, (cursor, sql.to_string()), steps));
    state.store(ctx, id);
    ctx.data_mut(|d| d.insert_temp(steps_id(tab), steps));
}

pub fn forget_limit(ctx: &egui::Context, tab: Uuid) {
    ctx.data_mut(|d| d.remove_temp::<usize>(steps_id(tab)));
}

fn steps_id(tab: Uuid) -> egui::Id {
    editor_id(tab).with("undo_steps")
}

/// Same history with another limit, dropping what is furthest from the current text.
fn rebuild(mut history: TextEditUndoer, current: Step, steps: usize) -> TextEditUndoer {
    let mut undone = 0;
    let mut at = current;
    while let Some(next) = history.redo(&at) {
        at = next.clone();
        undone += 1;
    }
    // From the newest to the oldest. The first answer is the newest whatever it is asked with, as
    // long as it is not the same.
    let mut all: Vec<Step> = Vec::new();
    let mut at = (CCursorRange::default(), "\0".to_string());
    while let Some(previous) = history.undo(&at) {
        at = previous.clone();
        all.push(at.clone());
    }
    drop(history);

    let older = undone..all.len();
    let newer = (0..undone).rev();
    let (mut first, mut last, mut bytes) = (undone, undone, 0);
    for (count, i) in older.chain(newer).enumerate() {
        bytes += all[i].1.len();
        if count >= steps || (count >= MIN_STEPS && bytes > UNDO_BYTES / 2) {
            break;
        }
        first = first.min(i);
        last = last.max(i + 1);
    }

    let mut limited = TextEditUndoer::with_settings(Settings {
        max_undos: steps,
        ..Settings::default()
    });
    let kept = &all[first..last];
    for step in kept.iter().rev() {
        limited.add_undo(step);
    }
    for step in &kept[..undone - first] {
        limited.undo(step);
    }
    limited
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(text: &str) -> Step {
        (CCursorRange::default(), text.to_string())
    }

    /// Every step from the current one backwards.
    fn walk(mut history: TextEditUndoer, current: &str) -> Vec<String> {
        let mut at = step(current);
        let mut texts = Vec::new();
        while let Some(previous) = history.undo(&at) {
            at = previous.clone();
            texts.push(at.1.clone());
        }
        texts
    }

    #[test]
    fn the_steps_depend_on_the_size_of_the_text() {
        assert_eq!(steps_for(0), MAX_STEPS);
        assert_eq!(steps_for(100 * 1024), MAX_STEPS);
        assert_eq!(steps_for(1024 * 1024), 32);
        assert_eq!(steps_for(8 * 1024 * 1024), 4);
        assert_eq!(steps_for(usize::MAX), MIN_STEPS);
        for bytes in [1 << 19, 1 << 20, 3_000_000, 1 << 23] {
            assert!(steps_for(bytes) * bytes <= UNDO_BYTES / 2, "{bytes}");
        }
    }

    #[test]
    fn a_new_limit_keeps_the_closest_steps_and_what_was_undone() {
        let mut history = TextEditUndoer::default();
        for text in ["a", "b", "c", "d", "e"] {
            history.add_undo(&step(text));
        }
        let whole = rebuild(history.clone(), step("e"), 100);
        assert_eq!(walk(whole, "e"), ["d", "c", "b", "a"]);
        let short = rebuild(history.clone(), step("e"), 3);
        assert_eq!(walk(short, "e"), ["d", "c"]);
        // Text not in the history yet, because it was written just now.
        let typing = rebuild(history.clone(), step("ex"), 3);
        assert_eq!(walk(typing, "ex"), ["e", "d", "c"]);

        history.undo(&step("e"));
        history.undo(&step("d"));
        let mut undone = rebuild(history, step("c"), 100);
        assert_eq!(walk(undone.clone(), "c"), ["b", "a"]);
        assert_eq!(undone.redo(&step("c")), Some(&step("d")));
        assert_eq!(undone.redo(&step("d")), Some(&step("e")));
        assert_eq!(undone.redo(&step("e")), None);
    }

    #[test]
    fn the_bytes_also_count_when_the_text_gets_smaller() {
        let big = "x".repeat(UNDO_BYTES / 8);
        let mut history = TextEditUndoer::default();
        for i in 0..8 {
            history.add_undo(&step(&format!("{i}{big}")));
        }
        history.add_undo(&step("corto"));
        let limited = rebuild(history, step("corto"), MAX_STEPS);
        let kept: usize = walk(limited, "corto").iter().map(String::len).sum();
        assert!(kept > 0 && kept <= UNDO_BYTES / 2);
    }

    #[test]
    fn an_empty_history_stays_empty() {
        let empty = rebuild(TextEditUndoer::default(), step("a"), 4);
        assert!(walk(empty, "a").is_empty());
    }
}
