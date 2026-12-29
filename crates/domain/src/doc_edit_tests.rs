use super::*;

/// Numbers that look random and are the same at every run (splitmix64).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) % below as u64).unwrap()
    }

    /// Letters of one to four bytes, line breaks, and emoji of several characters.
    fn text(&mut self, most: usize) -> String {
        const SOME: [&str; 12] = [
            "a",
            "b",
            "c",
            " ",
            "\n",
            "é",
            "ß",
            "漢",
            "🙂",
            "👍🏽",
            "👨‍👩‍👧",
            "🇳🇴",
        ];
        (0..self.roll(most + 1))
            .map(|_| SOME[self.roll(SOME.len())])
            .collect()
    }

    /// Up to five parts, which may touch, do nothing, or stand at the very end.
    fn parts(&mut self, len: usize) -> Vec<DocEditPart> {
        let mut at = 0;
        let mut parts = Vec::new();
        for _ in 0..self.roll(6) {
            at += self.roll((len - at) / 2 + 1);
            let removed = match self.roll(2) {
                0 => 0,
                _ => self.roll((len - at).min(6) + 1),
            };
            let text = self.text(3);
            parts.push(DocEditPart { at, removed, text });
            at += removed;
        }
        parts
    }

    fn edit(&mut self, len: usize) -> DocEdit {
        DocEdit::try_from(self.parts(len)).unwrap()
    }
}

fn len(text: &str) -> usize {
    text.chars().count()
}

/// The parts one after the other from the back, as plainly as it can be written.
fn applied_plainly(parts: &[DocEditPart], text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    for part in parts.iter().rev() {
        chars.splice(part.at..part.end(), part.text.chars());
    }
    chars.into_iter().collect()
}

fn assert_one_form(edit: &DocEdit) {
    for part in edit.parts() {
        assert!(part.removed > 0 || !part.text.is_empty(), "{edit:?}");
    }
    for two in edit.parts().windows(2) {
        assert!(two[0].end() < two[1].at, "{edit:?}");
    }
}

#[test]
fn an_edit_replaces_characters_at_several_places() {
    let edit = DocEdit::try_from(vec![
        DocEditPart {
            at: 0,
            removed: 1,
            text: "T".into(),
        },
        DocEditPart {
            at: 6,
            removed: 0,
            text: "🙂 ".into(),
        },
    ])
    .unwrap();
    assert_eq!(edit.apply("the 👍🏽 end").unwrap(), "The 👍🏽🙂  end");
    assert_eq!(edit.apply("the"), Err(DocEditError::OutsideText));
}

#[test]
fn parts_do_what_they_say_whatever_form_they_came_in() {
    let mut dice = Dice(1);
    for _ in 0..20_000 {
        let text = dice.text(12);
        let parts = dice.parts(len(&text));
        let edit = DocEdit::try_from(parts.clone()).unwrap();
        assert_one_form(&edit);
        assert_eq!(edit.apply(&text).unwrap(), applied_plainly(&parts, &text));
    }
}

#[test]
fn an_edit_from_the_wire_is_moved_as_the_one_that_was_sent() {
    let mut dice = Dice(2);
    for _ in 0..20_000 {
        let text = dice.text(12);
        let parts = dice.parts(len(&text));
        let sent = serde_json::to_string(&parts).unwrap();
        let read: DocEdit = serde_json::from_str(&sent).unwrap();
        let mine = DocEdit::try_from(parts).unwrap();
        assert_eq!(read, mine);
        let again: DocEdit = serde_json::from_str(&serde_json::to_string(&mine).unwrap()).unwrap();
        assert_eq!(again, mine);
        let other = dice.edit(len(&text));
        assert_eq!(
            DocEdit::past_each_other(&read, &other),
            DocEdit::past_each_other(&mine, &other)
        );
    }
}

#[test]
fn two_edits_come_to_the_same_text_whichever_goes_in_first() {
    let mut dice = Dice(3);
    for _ in 0..50_000 {
        let text = dice.text(12);
        let (a, b) = (dice.edit(len(&text)), dice.edit(len(&text)));
        let (a_after, b_after) = DocEdit::past_each_other(&a, &b);
        assert_one_form(&a_after);
        assert_one_form(&b_after);
        let one = b_after.apply(&a.apply(&text).unwrap()).unwrap();
        let other = a_after.apply(&b.apply(&text).unwrap()).unwrap();
        assert_eq!(one, other, "{text:?} {a:?} {b:?}");
    }
}

#[test]
fn nothing_another_put_is_lost_and_nothing_comes_back() {
    let edit = DocEdit::replacing(2, 5, "");
    let theirs = DocEdit::replacing(4, 0, "new");
    let (edit_after, theirs_after) = DocEdit::past_each_other(&edit, &theirs);
    assert_eq!(edit_after.apply("abcdnewefghi").unwrap(), "abnewhi");
    assert_eq!(theirs_after.apply("abhi").unwrap(), "abnewhi");
    // Both take out some of the same.
    let theirs = DocEdit::replacing(5, 3, "");
    assert_eq!(edit.moved_past(&theirs), DocEdit::replacing(2, 3, ""));
}

#[test]
fn two_who_type_at_one_place_get_two_words_and_not_a_mixture() {
    // Every order in which the server can get their letters.
    for order in 0..64_u32 {
        let whose = |i: u32| (order >> i) & 1;
        if (0..6).filter(|i| whose(*i) == 0).count() != 3 {
            continue;
        }
        let words = ["abc", "xyz"];
        // Each sends a letter at a time, on a text with only their own letters in it.
        let mut waiting: [Vec<DocEdit>; 2] = words.map(|word| {
            let letters = word.chars().enumerate();
            letters.map(|(i, c)| DocEdit::replacing(i, 0, c)).collect()
        });
        let mut text = String::new();
        for i in 0..6 {
            let who = usize::try_from(whose(i)).unwrap();
            let edit = waiting[who].remove(0);
            text = edit.apply(&text).unwrap();
            let mut passing = edit;
            for own in &mut waiting[1 - who] {
                let (after, moved) = DocEdit::past_each_other(&passing, own);
                *own = moved;
                passing = after;
            }
        }
        assert!(text == "abcxyz" || text == "xyzabc", "{order:06b}: {text}");
    }
}

#[test]
fn two_edits_in_a_row_are_one() {
    let mut dice = Dice(4);
    for _ in 0..50_000 {
        let text = dice.text(12);
        let first = dice.edit(len(&text));
        let between = first.apply(&text).unwrap();
        let second = dice.edit(len(&between));
        let both = first.then(&second);
        assert_one_form(&both);
        assert_eq!(
            both.apply(&text).unwrap(),
            second.apply(&between).unwrap(),
            "{text:?} {first:?} {second:?}"
        );
    }
}

#[test]
fn an_edit_can_be_taken_back() {
    let mut dice = Dice(5);
    for _ in 0..20_000 {
        let text = dice.text(12);
        let edit = dice.edit(len(&text));
        let back = edit.undoing(&text).unwrap();
        assert_one_form(&back);
        assert_eq!(back.apply(&edit.apply(&text).unwrap()).unwrap(), text);
    }
}

#[test]
fn taking_back_your_own_leaves_what_others_wrote() {
    let mut text = "one two".to_owned();
    let mut undo = Vec::new();
    for edit in [DocEdit::replacing(3, 0, "!"), DocEdit::replacing(8, 0, "?")] {
        undo.push(edit.undoing(&text).unwrap());
        text = edit.apply(&text).unwrap();
    }
    assert_eq!(text, "one! two?");
    let theirs = DocEdit::replacing(0, 3, "a hundred and");
    text = theirs.apply(&text).unwrap();
    move_undo_past(&mut undo, &theirs);
    while let Some(back) = undo.pop() {
        text = back.apply(&text).unwrap();
    }
    assert_eq!(text, "a hundred and two");
}

#[test]
fn what_can_be_taken_back_always_fits_the_text() {
    let mut dice = Dice(6);
    for _ in 0..5_000 {
        let mut text = dice.text(12);
        let mut undo = Vec::new();
        for _ in 0..8 {
            let edit = dice.edit(len(&text));
            if dice.roll(2) == 0 {
                undo.push(edit.undoing(&text).unwrap());
            } else {
                move_undo_past(&mut undo, &edit);
            }
            text = edit.apply(&text).unwrap();
        }
        while let Some(back) = undo.pop() {
            text = back.apply(&text).unwrap();
        }
    }
}

/// Someone typing: what they see, and their edits that the server hasn't got.
struct Writer {
    text: String,
    waiting: Vec<DocEdit>,
    /// How many of the server's edits they've had.
    had: usize,
}

#[test]
fn everyone_ends_with_the_same_text_however_late_things_come() {
    let mut dice = Dice(7);
    for round in 0..3_000 {
        let start = dice.text(10);
        let mut server = start.clone();
        let mut in_order: Vec<(usize, DocEdit)> = Vec::new();
        let mut writers: Vec<Writer> = (0..2 + round % 4)
            .map(|_| Writer {
                text: start.clone(),
                waiting: Vec::new(),
                had: 0,
            })
            .collect();
        let count = writers.len();
        for step in 0..60 + count * 100 {
            let me = dice.roll(count);
            let writer = &mut writers[me];
            // First they all write; then what's on the way arrives.
            let what = if step < 60 {
                dice.roll(3)
            } else {
                1 + step % 2
            };
            if what == 0 {
                let edit = dice.edit(len(&writer.text));
                writer.text = edit.apply(&writer.text).unwrap();
                match writer.waiting.last_mut() {
                    Some(last) if dice.roll(2) == 0 => *last = last.then(&edit),
                    _ => writer.waiting.push(edit),
                }
            } else if what == 1 && !writer.waiting.is_empty() {
                // The server moves it past what they hadn't seen yet, and so do they.
                let mut edit = writer.waiting.remove(0);
                for (_, earlier) in &in_order[writer.had..] {
                    let (shown, moved) = DocEdit::past_each_other(earlier, &edit);
                    edit = moved;
                    let mut shown = shown;
                    for own in &mut writer.waiting {
                        let (after, moved) = DocEdit::past_each_other(&shown, own);
                        *own = moved;
                        shown = after;
                    }
                    writer.text = shown.apply(&writer.text).unwrap();
                }
                server = edit.apply(&server).unwrap();
                in_order.push((me, edit));
                writer.had = in_order.len();
            } else if let Some((_, theirs)) = in_order.get(writer.had) {
                let mut shown = theirs.clone();
                for own in &mut writer.waiting {
                    let (after, moved) = DocEdit::past_each_other(&shown, own);
                    *own = moved;
                    shown = after;
                }
                writer.text = shown.apply(&writer.text).unwrap();
                writer.had += 1;
            }
        }
        for writer in &mut writers {
            for (_, theirs) in &in_order[writer.had..] {
                assert!(writer.waiting.is_empty());
                writer.text = theirs.apply(&writer.text).unwrap();
            }
            assert!(writer.waiting.is_empty());
            assert_eq!(writer.text, server);
        }
    }
}

#[test]
fn a_cursor_stays_with_the_words_around_it() {
    let edit = DocEdit::replacing(2, 0, "xx");
    assert_eq!(edit.place(1, Stays::Before), 1);
    assert_eq!(
        edit.place(2, Stays::Before),
        2,
        "another types where you are"
    );
    assert_eq!(edit.place(2, Stays::After), 4, "you type");
    assert_eq!(edit.place(3, Stays::Before), 5);
    let gone = DocEdit::replacing(2, 4, "y");
    assert_eq!(
        gone.place(4, Stays::Before),
        3,
        "behind what's there instead"
    );
    assert_eq!(gone.place(6, Stays::Before), 3);
    assert_eq!(gone.place(9, Stays::Before), 6);
}

#[test]
fn a_stretch_keeps_its_words_and_takes_in_no_others() {
    let words = 3..8;
    let inserted = |at| DocEdit::replacing(at, 0, "xx").stretch(words.clone());
    assert_eq!(inserted(1), 5..10);
    assert_eq!(inserted(3), 5..10, "put in front of it");
    assert_eq!(inserted(5), 3..10, "put within it");
    assert_eq!(inserted(8), 3..8, "put behind it");
    let replaced = |at, removed| DocEdit::replacing(at, removed, "xx").stretch(words.clone());
    assert_eq!(replaced(3, 1), 3..9, "its first letter was corrected");
    assert_eq!(replaced(3, 5), 3..5, "all of it was corrected");
    assert_eq!(replaced(1, 4), 3..6, "its start went");
    assert_eq!(replaced(1, 9), 3..3, "it went with more");
    let deleted = DocEdit::replacing(3, 5, "");
    assert_eq!(deleted.stretch(words), 3..3);
}

#[test]
fn places_and_stretches_stay_in_the_text_and_in_order() {
    let mut dice = Dice(8);
    for _ in 0..30_000 {
        let text = dice.text(12);
        let edit = dice.edit(len(&text));
        let after = len(&edit.apply(&text).unwrap());
        let mut last = 0;
        for at in 0..=len(&text) {
            let before = edit.place(at, Stays::Before);
            let behind = edit.place(at, Stays::After);
            assert!(last <= before && before <= behind && behind <= after);
            last = before;
        }
        let start = dice.roll(len(&text) + 1);
        let end = start + dice.roll(len(&text) - start + 1);
        let stretch = edit.stretch(start..end);
        assert!(stretch.start <= stretch.end && stretch.end <= after);
    }
}

#[test]
fn what_differs_between_two_texts_is_an_edit() {
    let mut dice = Dice(9);
    for _ in 0..20_000 {
        let (old, new) = (dice.text(8), dice.text(8));
        assert_eq!(DocEdit::between(&old, &new).apply(&old).unwrap(), new);
    }
    assert!(DocEdit::between("same", "same").is_empty());
    let (old, new) = ("one\ntwo\nthree\nfour\n", "One\ntwo\nthree\nfour!\n");
    let far_apart = DocEdit::between(old, new);
    assert_eq!(far_apart.parts().len(), 2, "what's between them stays");
    let theirs = DocEdit::replacing(4, 3, "");
    let both = far_apart.moved_past(&theirs);
    let text = theirs.apply(old).unwrap();
    assert_eq!(both.apply(&text).unwrap(), "One\n\nthree\nfour!\n");
    assert_eq!(
        DocEdit::between("aa", "aaa"),
        DocEdit::replacing(2, 0, "a"),
        "a repeated letter isn't counted twice"
    );
}

#[test]
fn an_edit_that_makes_no_sense_is_refused_when_its_read() {
    let read = |json: &str| serde_json::from_str::<DocEdit>(json).map_err(|e| e.to_string());
    assert!(read(r#"[{"at":3,"removed":2},{"at":4,"text":"x"}]"#).is_err());
    assert!(read(r#"[{"at":3},{"at":1,"text":"x"}]"#).is_err());
    assert!(read(r#"[{"at":-1,"text":"x"}]"#).is_err());
    assert!(read(r#"[{"at":18446744073709551615,"removed":2}]"#).is_err());
    assert!(read(r#"[{"at":2,"removed":18446744073709551615}]"#).is_err());
    let one = |at| DocEditPart {
        at,
        removed: 0,
        text: "x".into(),
    };
    let many: Vec<_> = (0..=MAX_DOC_EDIT_PARTS).map(one).collect();
    assert_eq!(DocEdit::try_from(many), Err(DocEditError::TooManyParts));
    let long = vec![DocEditPart {
        at: 0,
        removed: 0,
        text: "é".repeat(MAX_DOC_CHARS + 1),
    }];
    assert_eq!(DocEdit::try_from(long), Err(DocEditError::TooLong));
    assert!(read(&format!(r#"[{{"at":{MAX_DOC_CHARS},"text":"x"}}]"#)).is_ok());
}

#[test]
fn a_docs_text_stays_within_its_limits_and_hides_nothing() {
    let put = |at, text: &str| DocEdit::replacing(at, 0, text);
    let full = "é".repeat(MAX_DOC_CHARS);
    assert_eq!(
        put(0, "x").apply_to_doc(&full),
        Err(DocEditError::DocTooLong)
    );
    assert!(DocEdit::replacing(5, 1, "x").apply_to_doc(&full).is_ok());
    let lines = "\n".repeat(MAX_DOC_LINES - 1);
    assert_eq!(
        put(3, "\n").apply_to_doc(&lines),
        Err(DocEditError::TooManyLines)
    );
    assert!(put(3, "x").apply_to_doc(&lines).is_ok());
    for hidden in ["\u{202e}", "\t", "\r\n", "\u{200d}"] {
        assert_eq!(
            put(2, hidden).apply_to_doc("one\ntwo"),
            Err(DocEditError::Hidden),
            "{hidden:?}"
        );
    }
    assert_eq!(put(3, " ").apply_to_doc("one\ntwo").unwrap(), "one \ntwo");
    assert!(put(1, "👨‍👩‍👧").apply_to_doc("one\ntwo").is_ok());
    // Half of it taken out leaves what joined it.
    let half = DocEdit::replacing(3, 1, "");
    assert_eq!(half.apply_to_doc("a👨‍👩"), Err(DocEditError::Hidden));
}

/// [`DocEdit::apply_to_doc`] as plainly as it can be written: each part's lines by themselves.
fn applied_to_doc_plainly(edit: &DocEdit, text: &str) -> Result<String, DocEditError> {
    let new = edit.apply(text)?;
    let chars: Vec<char> = new.chars().collect();
    let (mut old, mut start) = (0, 0);
    for part in edit.parts() {
        start += part.at - old;
        old = part.end();
        let end = start + part.added();
        let before = chars[..start].iter().rposition(|c| *c == '\n');
        let after = chars[end..].iter().position(|c| *c == '\n');
        let lines = before.map_or(0, |i| i + 1)..after.map_or(chars.len(), |i| end + i);
        let lines: String = chars[lines].iter().collect();
        if lines.split('\n').any(has_hidden_characters) {
            return Err(DocEditError::Hidden);
        }
        start = end;
    }
    Ok(new)
}

#[test]
fn the_lines_an_edit_is_on_are_looked_at_and_no_others() {
    // Joiners are hidden or not by what's around them, and some text had hidden ones before.
    const PLAIN: [&str; 7] = ["a", "b", "é", "漢", "\n", "\n", "\n"];
    const OTHER: [&str; 5] = ["👨", "👩", "\u{200d}", "\t", "👨‍👩‍👧"];
    fn words(dice: &mut Dice, most: usize, often: usize) -> String {
        let many = dice.roll(most + 1);
        let one = |_| match dice.roll(often) {
            0 => OTHER[dice.roll(OTHER.len())],
            _ => PLAIN[dice.roll(PLAIN.len())],
        };
        (0..many).map(one).collect()
    }
    let mut dice = Dice(11);
    let (mut taken, mut hidden) = (0, 0);
    for _ in 0..50_000 {
        let text = words(&mut dice, 40, 12);
        let mut parts = dice.parts(len(&text));
        for part in &mut parts {
            part.text = words(&mut dice, 4, 12);
        }
        let edit = DocEdit::try_from(parts).unwrap();
        let now = edit.apply_to_doc(&text);
        let plainly = applied_to_doc_plainly(&edit, &text);
        assert_eq!(now, plainly, "{text:?} {edit:?}");
        match now {
            Ok(_) => taken += 1,
            Err(_) => hidden += 1,
        }
    }
    assert!(taken > 5_000 && hidden > 5_000, "{taken} and {hidden}");
}

#[test]
fn an_edit_with_many_parts_on_one_long_line_is_quick() {
    let text = "a".repeat(MAX_DOC_CHARS);
    let part = |i| DocEditPart {
        at: i * (MAX_DOC_CHARS / MAX_DOC_EDIT_PARTS),
        removed: 1,
        text: "b".into(),
    };
    let parts: Vec<_> = (0..MAX_DOC_EDIT_PARTS).map(part).collect();
    let edit = DocEdit::try_from(parts).unwrap();
    let began = std::time::Instant::now();
    assert!(edit.apply_to_doc(&text).is_ok());
    // It's some milliseconds. Looking at the line again for each part took seconds.
    let took = began.elapsed();
    assert!(took < std::time::Duration::from_secs(1), "{took:?}");
}

#[test]
fn edits_of_other_texts_are_refused_or_moved_without_a_panic() {
    let mut dice = Dice(10);
    for _ in 0..20_000 {
        let (text, other) = (dice.text(6), dice.text(14));
        let (a, b) = (dice.edit(len(&other)), dice.edit(len(&text)));
        let _ = a.apply(&text);
        let _ = a.undoing(&text);
        assert_one_form(&a.then(&b));
        assert_one_form(&b.then(&a));
        let (x, y) = DocEdit::past_each_other(&a, &b);
        assert_one_form(&x);
        assert_one_form(&y);
        let _ = a.place(dice.roll(40), Stays::After);
        let _ = a.stretch(dice.roll(40)..dice.roll(40));
    }
}

#[test]
fn an_edit_with_too_many_parts_is_sent_in_pieces() {
    let text = "ab".repeat(MAX_DOC_EDIT_PARTS + 5);
    let each = |i: usize| DocEditPart {
        at: i * 2,
        removed: 1,
        text: "🙂".into(),
    };
    let edit = DocEdit((0..MAX_DOC_EDIT_PARTS + 5).map(each).collect());
    assert!(!edit.fits());
    let mut in_pieces = text.clone();
    let whole = edit.apply(&text).unwrap();
    let pieces = edit.in_sendable_pieces();
    assert_eq!(pieces.len(), 2);
    for piece in pieces {
        assert!(piece.fits());
        in_pieces = piece.apply(&in_pieces).unwrap();
    }
    assert_eq!(in_pieces, whole);
}

#[test]
fn a_letter_is_found_where_it_was_unless_the_edit_put_it_there() {
    let edit = DocEdit::replacing(1, 1, "XY").then(&DocEdit::replacing(5, 0, "Z"));
    assert_eq!(edit.apply("abcde").unwrap(), "aXYcdZe");
    let before: Vec<Option<usize>> = (0..7).map(|at| edit.before(at)).collect();
    let expected = [Some(0), None, None, Some(2), Some(3), None, Some(4)];
    assert_eq!(before, expected);
}
