use super::*;

/// A text with its history, changed as a field changes it.
#[derive(Default)]
struct Text {
    content: String,
    history: History,
}

impl Text {
    fn change(&mut self, range: Range<usize>, added: &str, how: How) {
        let change = Change {
            at: range.start,
            removed: self.content[range.clone()].to_owned(),
            added: added.to_owned(),
        };
        self.content.replace_range(range.clone(), added);
        let after = Selected::caret(range.start + added.len());
        self.history
            .record(change, Selected::caret(range.end), after, how);
    }

    /// Letter by letter, at the end.
    fn types(&mut self, words: &str) {
        for letter in words.graphemes(true) {
            let end = self.content.len();
            self.change(end..end, letter, How::Keys);
        }
    }

    fn undo(&mut self) -> &str {
        if let Some(step) = self.history.undo() {
            for change in step.changes.iter().rev() {
                self.make(&change.back());
            }
        }
        &self.content
    }

    fn redo(&mut self) -> &str {
        if let Some(step) = self.history.redo() {
            for change in &step.changes {
                self.make(change);
            }
        }
        &self.content
    }

    fn make(&mut self, change: &Change) {
        assert_eq!(self.content[change.before()], change.removed);
        self.content.replace_range(change.before(), &change.added);
    }
}

#[test]
fn typing_is_undone_a_word_at_a_time_and_redone() {
    let mut text = Text::default();
    text.types("see you  soon");
    assert_eq!(text.undo(), "see you  ");
    assert_eq!(text.undo(), "see ");
    assert_eq!(text.undo(), "");
    assert_eq!(text.undo(), "", "nothing left");
    assert_eq!(text.redo(), "see ");
    assert_eq!(text.redo(), "see you  ");
    assert_eq!(text.redo(), "see you  soon");
    assert_eq!(text.redo(), "see you  soon", "nothing left");
}

#[test]
fn a_line_break_goes_with_the_word_after_it() {
    let mut text = Text::default();
    text.types("one\ntwo\n\nend");
    assert_eq!(text.undo(), "one\ntwo\n");
    assert_eq!(text.undo(), "one\ntwo");
    assert_eq!(text.undo(), "one");
}

#[test]
fn typing_something_new_leaves_nothing_to_redo() {
    let mut text = Text::default();
    text.types("a b");
    text.undo();
    text.types("c");
    assert!(!text.history.can_redo());
    assert_eq!(text.undo(), "a ");
}

#[test]
fn moving_the_caret_begins_another_step() {
    let mut text = Text::default();
    text.types("ab");
    text.history.close();
    text.types("cd");
    assert_eq!(text.undo(), "ab");
}

#[test]
fn letters_deleted_one_way_come_back_together() {
    let mut text = Text::default();
    text.change(0..0, "one two three", How::AtOnce);
    for end in (4..=13).rev() {
        text.change(end - 1..end, "", How::Keys);
    }
    assert_eq!(text.content, "one");
    assert_eq!(text.undo(), "one two three");
    // ⌦ too, from the front.
    for _ in 0..4 {
        text.change(0..1, "", How::Keys);
    }
    assert_eq!(text.content, "two three");
    assert_eq!(text.undo(), "one two three");
    assert_eq!(text.undo(), "");
}

#[test]
fn deleting_after_typing_is_a_step_of_its_own() {
    let mut text = Text::default();
    text.types("word");
    text.change(3..4, "", How::Keys);
    text.types("k");
    assert_eq!(text.undo(), "wor");
    assert_eq!(text.undo(), "word");
    assert_eq!(text.undo(), "");
}

#[test]
fn what_comes_at_once_is_a_step_of_its_own() {
    let mut text = Text::default();
    text.types("a");
    text.change(1..1, "pasted", How::AtOnce);
    text.types("b");
    assert_eq!(text.undo(), "apasted");
    assert_eq!(text.undo(), "a");
    assert_eq!(text.undo(), "");
}

#[test]
fn typing_over_a_selection_begins_a_step_that_goes_on() {
    let mut text = Text::default();
    text.change(0..0, "old", How::AtOnce);
    text.change(0..3, "n", How::Keys);
    text.types("ew");
    assert_eq!(text.content, "new");
    assert_eq!(text.undo(), "old");
}

#[test]
fn a_phrase_from_an_input_method_is_one_step_without_its_way_there() {
    let mut text = Text::default();
    text.types("a ");
    text.change(2..2, "k", How::Composing);
    text.change(2..3, "か", How::Composing);
    assert!(!text.history.can_undo(), "not in the middle of it");
    text.change(2..5, "かn", How::Composing);
    text.change(2..6, "漢字", How::Keys);
    assert_eq!(text.content, "a 漢字");
    assert_eq!(text.undo(), "a ");
    assert_eq!(text.redo(), "a 漢字");
}

#[test]
fn a_letter_with_a_dead_key_belongs_to_its_word() {
    let mut text = Text::default();
    text.types("caf");
    text.change(3..3, "´", How::Composing);
    text.change(3..5, "é", How::Keys);
    text.types("s");
    assert_eq!(text.content, "cafés");
    assert_eq!(text.undo(), "");
}

#[test]
fn an_input_method_that_gives_up_leaves_no_step() {
    let mut text = Text::default();
    text.types("a");
    text.change(1..1, "k", How::Composing);
    text.change(1..2, "", How::Composing);
    text.history.compose_ends();
    assert_eq!(text.undo(), "");
    assert!(!text.history.can_undo());
}

#[test]
fn the_oldest_steps_go_first_and_the_last_always_stays() {
    let mut text = Text::default();
    for _ in 0..MOST_STEPS + 20 {
        text.change(0..0, "x", How::AtOnce);
    }
    assert_eq!(text.history.done.len(), MOST_STEPS);
    text.change(0..0, &"y".repeat(MOST_TEXT + 1), How::AtOnce);
    assert_eq!(text.history.done.len(), 1);
    assert_eq!(text.undo().len(), MOST_STEPS + 20);
    assert_eq!(text.history.text, 0);
}

#[test]
fn two_replacements_that_touch_are_one() {
    let change = |at, removed: &str, added: &str| Change {
        at,
        removed: removed.to_owned(),
        added: added.to_owned(),
    };
    // The text before is "0123456789", and the first puts "abcd" in place of "45".
    let first = change(4, "45", "abcd");
    for (next, joined) in [
        (change(5, "bc", "X"), Some(change(4, "45", "aXd"))),
        (change(2, "23ab", "X"), Some(change(2, "2345", "Xcd"))),
        (change(7, "d67", "X"), Some(change(4, "4567", "abcX"))),
        (change(3, "3abcd6", ""), Some(change(3, "3456", ""))),
        (change(8, "", "X"), Some(change(4, "45", "abcdX"))),
        (change(4, "", "X"), Some(change(4, "45", "Xabcd"))),
        (change(9, "7", "X"), None),
        (change(0, "01", ""), None),
    ] {
        assert_eq!(first.then(&next), joined, "{next:?}");
    }
}
