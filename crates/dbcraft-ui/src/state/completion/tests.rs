use dbcraft_complete::ProposalKind;

use super::*;

/// A field where somebody writes, with the engine played by the test.
struct Desk {
    state: CompletionState,
    text: String,
    version: u64,
    now: Instant,
}

impl Desk {
    fn new(text: &str) -> Self {
        let mut desk = Self {
            state: CompletionState::new(true),
            text: text.to_string(),
            version: 1,
            now: Instant::now(),
        };
        desk.frame(Typed::Nothing);
        desk
    }

    fn frame(&mut self, typed: Typed) {
        let place = Place {
            field: CompletedField::Editor(Uuid::nil()),
            version: self.version,
            cursor: self.text.len(),
        };
        self.state.follow(self.now, place, typed, &self.text);
        self.state.end_frame();
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.text.push(c);
            self.version += 1;
            self.frame(Typed::Char(c));
        }
    }

    fn erase(&mut self) {
        self.text.pop();
        self.version += 1;
        self.frame(Typed::Erased);
    }

    fn send(&mut self) -> Option<u64> {
        self.now += PAUSE;
        self.state.take_due(self.now).map(|(id, _)| id)
    }

    /// Answers with these texts to insert in place of the last `len` bytes.
    fn answer(&mut self, len: usize, items: &[&str]) {
        let id = self.send().expect("something was asked");
        let found = found(self.text.len() - len..self.text.len(), items);
        self.state.receive(id, found, &self.text);
    }

    fn accepted(outcome: Outcome) -> Option<String> {
        match outcome {
            Outcome::Accept(accepted) => Some(accepted.proposal.insert),
            _ => None,
        }
    }
}

fn found(replace: Range<usize>, items: &[&str]) -> Completions {
    let proposal = |insert: &&str| Proposal {
        label: insert.to_string(),
        insert: insert.to_string(),
        caret: insert.len(),
        kind: ProposalKind::Table,
        detail: String::new(),
    };
    Completions {
        replace,
        items: items.iter().map(proposal).collect(),
        ..Completions::default()
    }
}

#[test]
fn it_asks_after_a_pause_and_at_once_after_a_dot() {
    let mut d = Desk::new("select ");
    d.type_text("o");
    assert_eq!(d.state.take_due(d.now), None);
    assert!(d.send().is_some());
    d.type_text(".");
    assert!(d.state.take_due(d.now).is_some());
}

#[test]
fn a_space_only_asks_after_what_goes_before_a_name() {
    for (text, asks) in [
        ("select * from", true),
        ("select id", false),
        ("x On", true),
    ] {
        let mut d = Desk::new(text);
        d.type_text(" ");
        assert_eq!(d.send().is_some(), asks, "{text}");
    }
}

#[test]
fn a_quote_asks_when_it_opens_a_string_and_not_when_it_ends_it() {
    let mut d = Desk::new("where state = ");
    d.type_text("'");
    assert!(d.send().is_some());
    d.type_text("paid'");
    assert!(d.send().is_none());
}

#[test]
fn arrows_move_without_going_around_and_enter_accepts() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    d.answer(1, &["orders", "offers"]);
    for (by, at) in [(-1, 0), (1, 1), (1, 1), (-10, 0), (10, 1)] {
        assert_eq!(d.state.press(ListKey::Move(by), false), Outcome::Taken);
        assert_eq!(d.state.list.as_ref().unwrap().selected, Some(at));
    }
    let outcome = d.state.press(ListKey::Enter, false);
    assert_eq!(Desk::accepted(outcome).as_deref(), Some("offers"));
    assert!(!d.state.is_open());
}

#[test]
fn without_a_list_every_key_is_for_the_text_box() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    for key in [
        ListKey::Tab,
        ListKey::Enter,
        ListKey::Escape,
        ListKey::Move(1),
    ] {
        assert_eq!(d.state.press(key, false), Outcome::Pass);
    }
}

#[test]
fn after_escape_it_stays_closed_until_another_word() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    d.answer(1, &["orders", "offers"]);
    assert_eq!(d.state.press(ListKey::Escape, false), Outcome::Taken);
    d.type_text("rd");
    assert!(d.send().is_none());
    d.type_text(" j");
    assert!(d.send().is_some());
    // Unless it is asked for.
    d.answer_and_mute();
    d.state.ask(d.now);
    d.frame(Typed::Nothing);
    assert!(d.send().is_some());
}

impl Desk {
    fn answer_and_mute(&mut self) {
        self.type_text("o");
        self.answer(2, &["join", "json"]);
        self.state.press(ListKey::Escape, false);
    }
}

#[test]
fn what_may_be_a_new_name_is_not_accepted_by_enter() {
    let mut d = Desk::new("from orders ");
    d.type_text("o");
    let id = d.send().unwrap();
    let mut answer = found(12..13, &["on", "order by"]);
    answer.may_be_new_name = true;
    d.state.receive(id, answer, &d.text);
    assert_eq!(d.state.press(ListKey::Enter, false), Outcome::Pass);
    assert!(
        d.state.is_open(),
        "the text box moves the cursor, and then it closes"
    );
    let outcome = d.state.press(ListKey::Tab, false);
    assert_eq!(Desk::accepted(outcome).as_deref(), Some("on"));
}

#[test]
fn enter_over_a_complete_word_is_a_new_line() {
    let mut d = Desk::new("from ");
    d.type_text("orders");
    d.answer(6, &["orders"]);
    assert!(!d.state.is_open(), "nothing to add");
    d.erase();
    d.type_text("s");
    d.answer(6, &["orders", "orders_old"]);
    assert_eq!(d.state.press(ListKey::Enter, false), Outcome::Pass);
    assert!(!d.state.is_open());
}

#[test]
fn an_answer_for_another_text_is_thrown_away() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    let old = d.send().unwrap();
    d.type_text("r");
    d.state.receive(old, found(5..6, &["orders"]), "from or");
    assert!(!d.state.is_open());
    d.answer(2, &["orders", "origins"]);
    assert!(d.state.is_open());
    // Moving the cursor closes it.
    d.version += 1;
    d.frame(Typed::Nothing);
    assert!(!d.state.is_open());
}

#[test]
fn keys_over_an_old_list_wait_for_the_new_one() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    d.answer(1, &["orders", "offers"]);
    d.type_text("rd");
    assert_eq!(d.state.press(ListKey::Enter, false), Outcome::Taken);
    d.frame(Typed::Nothing);
    assert_eq!(d.state.release(), None);
    d.answer(3, &["orders", "ordinal"]);
    let (_, outcome) = d.state.release().unwrap();
    assert_eq!(Desk::accepted(outcome).as_deref(), Some("orders"));
}

#[test]
fn a_waiting_enter_is_returned_if_it_would_accept_something_unseen() {
    for items in [&["ordinal", "orders"][..], &[]] {
        let mut d = Desk::new("from ");
        d.type_text("o");
        d.answer(1, &["orders", "offers"]);
        d.type_text("rd");
        d.state.press(ListKey::Enter, false);
        d.answer(3, items);
        assert_eq!(d.state.release(), Some((ListKey::Enter, Outcome::Pass)));
        assert!(!d.state.is_open());
    }
}

#[test]
fn a_waiting_tab_takes_the_first_of_the_new_list() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    d.answer(1, &["orders", "offers"]);
    d.text.push('f');
    d.version += 1;
    // Typed in the same frame as the key, which comes after.
    assert_eq!(d.state.press(ListKey::Tab, true), Outcome::Taken);
    d.frame(Typed::Char('f'));
    assert!(d.state.take_due(d.now).is_some(), "without the pause");
    let id = d.state.last_id;
    d.state.receive(id, found(5..7, &["offers"]), &d.text);
    let (_, outcome) = d.state.release().unwrap();
    assert_eq!(Desk::accepted(outcome).as_deref(), Some("offers"));
}

#[test]
fn accepting_a_qualifier_asks_for_what_follows() {
    let mut d = Desk::new("select ");
    d.type_text("o");
    d.answer(1, &["o.", "offers"]);
    assert!(Desk::accepted(d.state.press(ListKey::Tab, false)).is_some());
    d.text.push('.');
    d.version += 1;
    d.frame(Typed::Nothing);
    assert!(d.state.take_due(d.now).is_some());
}

#[test]
fn turned_off_it_only_opens_when_asked_and_then_it_follows() {
    let mut d = Desk::new("from ");
    d.state.automatic = false;
    d.type_text("o.x");
    assert!(d.send().is_none());
    d.state.ask(d.now);
    d.frame(Typed::Nothing);
    d.answer(1, &["xa", "xb"]);
    d.type_text("a");
    d.answer(2, &["xa", "xab"]);
    assert!(d.state.is_open());
    d.erase();
    assert!(d.send().is_some());
}

#[test]
fn losing_the_keyboard_closes_it() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    d.answer(1, &["orders", "offers"]);
    d.state.end_frame();
    assert!(!d.state.is_open() && d.state.place().is_none());
}

#[test]
fn a_newer_schema_keeps_what_was_chosen() {
    let mut d = Desk::new("from ");
    d.type_text("o");
    d.answer(1, &["orders", "offers"]);
    d.state.press(ListKey::Move(1), false);
    d.state.ask_again(d.now);
    d.answer(1, &["oak", "orders", "offers"]);
    assert_eq!(d.state.list.as_ref().unwrap().selected, Some(2));
}
