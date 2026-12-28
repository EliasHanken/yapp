use super::*;

/// A text with its history, changed as a field changes it.
#[derive(Default)]
struct Text {
    content: String,
    history: History,
}

fn caret(at: usize) -> Selected {
    Selected {
        range: at..at,
        reversed: false,
    }
}

impl Text {
    /// Places are in characters, as in a history.
    fn change(&mut self, range: Range<usize>, added: &str, how: How) {
        let removed: String = self
            .content
            .chars()
            .skip(range.start)
            .take(range.len())
            .collect();
        let edit = DocEdit::replacing(range.start, range.len(), added);
        self.content = edit.apply(&self.content).unwrap();
        let after = caret(range.start + added.chars().count());
        let change = Change {
            at: range.start,
            removed,
            added: added.to_owned(),
        };
        self.history.record(&change, caret(range.end), after, how);
    }

    /// Letter by letter, at the end.
    fn types(&mut self, words: &str) {
        for letter in words.graphemes(true) {
            let end = self.content.chars().count();
            self.change(end..end, letter, How::Keys);
        }
    }

    /// Someone else does.
    fn theirs(&mut self, at: usize, removed: usize, text: &str) {
        let edit = DocEdit::replacing(at, removed, text);
        self.content = edit.apply(&self.content).unwrap();
        self.history.others_wrote(&edit);
    }

    fn undo(&mut self) -> &str {
        self.undo_and_selected();
        &self.content
    }

    fn undo_and_selected(&mut self) -> Option<Range<usize>> {
        let selected = self.history.undo(&mut |edit| {
            let back = edit.undoing(&self.content).ok()?;
            self.content = edit.apply(&self.content).ok()?;
            Some(back)
        });
        selected.map(|s| s.range)
    }

    fn redo(&mut self) -> &str {
        self.history.redo(&mut |edit| {
            let back = edit.undoing(&self.content).ok()?;
            self.content = edit.apply(&self.content).ok()?;
            Some(back)
        });
        &self.content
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
    text.change(2..3, "かn", How::Composing);
    text.change(2..4, "漢字", How::Keys);
    assert_eq!(text.content, "a 漢字");
    assert_eq!(text.undo(), "a ");
    assert_eq!(text.redo(), "a 漢字");
}

#[test]
fn a_letter_with_a_dead_key_belongs_to_its_word() {
    let mut text = Text::default();
    text.types("caf");
    text.change(3..3, "´", How::Composing);
    text.change(3..4, "é", How::Keys);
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
    text.history.compose_ends("");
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
    text.change(0..MOST_TEXT + 1, "", How::AtOnce);
    assert_eq!(text.history.done.len(), 1);
    assert_eq!(text.undo().len(), MOST_TEXT + 1 + MOST_STEPS + 20);
    assert_eq!(text.history.text, 0);
}

#[test]
fn undo_takes_back_ones_own_and_leaves_what_others_wrote() {
    let mut text = Text::default();
    text.types("one two");
    text.theirs(0, 0, "They: ");
    text.theirs(10, 0, "and ");
    assert_eq!(text.content, "They: one and two");
    assert_eq!(text.undo(), "They: one and ");
    text.theirs(0, 6, "");
    assert_eq!(text.undo(), "and ");
    assert_eq!(text.redo(), "one and ");
    assert_eq!(text.redo(), "one and two");
}

#[test]
fn whats_gone_already_isnt_undone_twice() {
    let mut text = Text::default();
    text.types("a b");
    text.theirs(0, 3, "new");
    assert!(!text.history.can_undo());
    assert_eq!(text.undo(), "new");
}

#[test]
fn a_word_goes_on_while_someone_else_writes() {
    let mut text = Text::default();
    text.types("wo");
    text.theirs(0, 0, "x ");
    text.types("rd");
    assert_eq!(text.content, "x word");
    assert_eq!(text.undo(), "x ");
}

#[test]
fn undo_selects_the_words_wherever_they_are_by_now() {
    let mut text = Text::default();
    text.types("abc");
    text.theirs(0, 0, "12");
    assert_eq!(text.undo_and_selected(), Some(2..2));
}

/// Two people write, each undoes all of theirs at some time: only the other's is left.
#[test]
fn undoing_everything_leaves_what_the_others_wrote_whatever_the_order() {
    let mut seed = 7_u64;
    let mut any = |below: usize| {
        // xorshift64
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below.max(1) as u64) as usize
    };
    for _ in 0..500 {
        let mut text = Text::default();
        for _ in 0..any(30) {
            let len = text.content.chars().count();
            let at = any(len + 1);
            // They write in capitals, and only ever remove their own.
            match any(4) {
                0 => text.theirs(at, 0, ["A", "BÉ", "👍🏽"][any(3)]),
                1 => {
                    let theirs = |c: char| !c.is_lowercase() && c != ' ';
                    if text.content.chars().nth(at).is_some_and(theirs) {
                        text.theirs(at, 1, "");
                    }
                }
                _ => {
                    let how = [How::Keys, How::AtOnce][any(2)];
                    text.change(at..at, ["a", " ", "bé"][any(3)], how);
                }
            }
        }
        let written = text.content.clone();
        let theirs: String = written
            .chars()
            .filter(|c| !c.is_lowercase() && *c != ' ')
            .collect();
        while text.history.can_undo() {
            text.undo();
        }
        assert_eq!(text.content, theirs);
        while text.history.can_redo() {
            text.redo();
        }
        assert_eq!(text.content, written);
    }
}
