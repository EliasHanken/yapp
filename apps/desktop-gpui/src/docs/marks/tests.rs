//! `[` and `]` stand around what's selected, `|` is the caret, in the texts here. A real `[` is
//! written `⟦`, a real `]` `⟧` and a real `|` `¦`.

use super::*;

fn read(marked: &str) -> (String, Range<usize>) {
    let mut text = String::new();
    let (mut from, mut to) = (None, None);
    for c in marked.chars() {
        match c {
            '|' => (from, to) = (Some(text.len()), Some(text.len())),
            '[' => from = Some(text.len()),
            ']' => to = Some(text.len()),
            '⟦' => text.push('['),
            '⟧' => text.push(']'),
            '¦' => text.push('|'),
            c => text.push(c),
        }
    }
    (text, from.unwrap()..to.unwrap())
}

fn shown(text: &str, selected: Range<usize>) -> String {
    let mut out = String::new();
    for (at, c) in text.char_indices().chain([(text.len(), '\0')]) {
        match selected.is_empty() {
            true if at == selected.start => out.push('|'),
            true => {}
            false => {
                // The end first: nothing is selected from one place to the same.
                if at == selected.end {
                    out.push(']');
                }
                if at == selected.start {
                    out.push('[');
                }
            }
        }
        match c {
            '\0' => {}
            '[' => out.push('⟦'),
            ']' => out.push('⟧'),
            '|' => out.push('¦'),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn made(text: &str, rewrite: &Rewrite) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, new) in &rewrite.parts {
        assert!(at <= range.start, "in order: {rewrite:?}");
        out.push_str(&text[at..range.start]);
        out.push_str(new);
        at = range.end;
    }
    out + &text[at..]
}

fn after(before: &str, what: Markup) -> String {
    let (text, selected) = read(before);
    match switch(&text, selected, what) {
        Some(done) => shown(&made(&text, &done), done.selected),
        None => "nothing".to_owned(),
    }
}

/// `what` makes `before` into `then`, and once more back again.
fn is_a_switch(before: &str, what: Markup, then: &str) {
    assert_eq!(after(before, what), then, "{what:?} on");
    let (text, selected) = read(then);
    assert!(is_on(&text, selected, what), "{what:?} in {then}");
    assert_eq!(after(then, what), before, "{what:?} off");
}

#[test]
fn each_format_goes_on_and_off_again() {
    is_a_switch("a [big] deal", Markup::Bold, "a **[big]** deal");
    is_a_switch("a [big] deal", Markup::Italic, "a *[big]* deal");
    is_a_switch("a [big] deal", Markup::Strike, "a ~~[big]~~ deal");
    is_a_switch("a [big] deal", Markup::Code, "a `[big]` deal");
    is_a_switch("Räume [für] alle", Markup::Bold, "Räume **[für]** alle");
    assert_eq!(after("a [ big ]deal", Markup::Bold), "a [ **big** ]deal");
}

#[test]
fn formats_go_around_each_other() {
    is_a_switch("**[big]**", Markup::Italic, "***[big]***");
    assert_eq!(after("***[big]***", Markup::Bold), "*[big]*");
    // What starts in the middle of something goes around all of it.
    assert_eq!(after("a `b [c` d]", Markup::Bold), "a **`b [c` d]**");
    assert_eq!(after("[**a** b]", Markup::Bold), "[**a b]**");
    assert_eq!(after("[a **b** c]", Markup::Bold), "**[a b c]**");
    assert_eq!(after("a **b [c]** d", Markup::Bold), "a b [c] d");
    assert_eq!(after("`a` [b `c`]", Markup::Code), "`a` `[b c`]");
}

#[test]
fn several_lines_are_one_switch_and_their_marks_stay_outside() {
    is_a_switch(
        "- [one\n\n## two\nthree]",
        Markup::Bold,
        "- **[one**\n\n## **two**\n**three]**",
    );
    // Some have it: then all get it.
    assert_eq!(after("[**a**\nb\n]", Markup::Bold), "[**a**\n**b**\n]");
    assert_eq!(after("[  \n ]", Markup::Bold), "nothing");
}

#[test]
fn at_the_caret_its_the_word_or_what_comes_next() {
    is_a_switch("a bi|g deal", Markup::Bold, "a **bi|g** deal");
    assert_eq!(after("a | b", Markup::Italic), "a *|* b");
    assert_eq!(after("a |", Markup::Bold), "a **|**");
}

#[test]
fn a_link_waits_for_its_address() {
    assert_eq!(after("see [this]", Markup::Link), "see ⟦this⟧([https://])");
    assert_eq!(
        after("see ⟦th[i]s⟧(https://a.example)", Markup::Link),
        "see th[i]s"
    );
    assert_eq!(
        after("[https://a.example]", Markup::Link),
        "⟦[https://a.example]⟧(https://a.example)"
    );
    assert_eq!(after("[a\nb]", Markup::Link), "nothing");
}

#[test]
fn lines_become_one_thing_or_another() {
    is_a_switch("Ti|tle", Markup::Heading(1), "# Ti|tle");
    assert_eq!(after("# Ti|tle", Markup::Heading(2)), "## Ti|tle");
    is_a_switch("[a\n\n  b]", Markup::Bullets, "- [a\n\n  - b]");
    is_a_switch("[a\nb]\nc", Markup::Tasks, "- ⟦ ⟧ [a\n- ⟦ ⟧ b]\nc");
    is_a_switch("|", Markup::Quote, "> |");
    assert_eq!(after("- ⟦x⟧ do|ne", Markup::Bullets), "- do|ne");
    assert_eq!(after("- a|", Markup::Heading(3)), "### a|");
    // Where the selection only ends isn't in it.
    assert_eq!(after("[a\n]b", Markup::Quote), "> [a\n]b");
}

#[test]
fn numbers_count_on() {
    assert_eq!(
        after("1. a\n[b\n  in\n  in\nc]", Markup::Numbers),
        "1. a\n2. [b\n  1. in\n  2. in\n3. c]"
    );
    assert_eq!(
        after("[1. a\n1. b\nc]", Markup::Numbers),
        "[1. a\n2. b\n3. c]"
    );
}

#[test]
fn code_over_lines_is_a_block() {
    is_a_switch("a\n[b\nc]\nd", Markup::Code, "a\n```\n[b\nc]\n```\nd");
    is_a_switch("a\nb|", Markup::CodeBlock, "a\n```\nb|\n```");
    assert_eq!(after("a\n|", Markup::CodeBlock), "a\n```\n|\n```");
    assert_eq!(after("[a\n```\nb]\n```", Markup::CodeBlock), "nothing");
}

#[test]
fn in_a_code_block_nothing_else_is_markup() {
    for what in [Markup::Bold, Markup::Link, Markup::Bullets, Markup::Table] {
        assert_eq!(after("```\na [b] c\n```", what), "nothing", "{what:?}");
    }
    assert_eq!(after("```\na [b] c\n```", Markup::Code), "a [b] c");
}

#[test]
fn whats_put_in_stands_on_lines_of_its_own() {
    assert_eq!(
        after("a|b\nc", Markup::Table),
        "ab\n¦ [Name] ¦ Name ¦\n¦ --- ¦ --- ¦\n¦  ¦  ¦\n\nc"
    );
    assert_eq!(after("a\n|", Markup::Divider), "a\n---\n|");
    assert_eq!(after("a|\nb", Markup::Divider), "a\n---\n|\nb");
}

#[test]
fn a_task_is_ticked_and_unticked() {
    let (text, caret) = read("- ⟦ ⟧ a\n  - ⟦x⟧ b|");
    let tick = |at| made(&text, &tick(&text, at, caret.clone()).unwrap());
    assert_eq!(tick(0), "- [x] a\n  - [x] b");
    assert_eq!(tick(caret.start), "- [ ] a\n  - [ ] b");
    assert_eq!(super::tick("- a", 0, 0..0), None);
}

#[test]
fn only_the_marks_of_a_code_block_go_and_no_words() {
    let off = |text: &str| after(text, Markup::CodeBlock);
    assert_eq!(
        off("```see you at eight\nbring |food"),
        "see you at eight\nbring |food"
    );
    assert_eq!(
        off("```see you at eight\nbring |food\n```"),
        "see you at eight\nbring |food"
    );
    assert_eq!(off("a\n```see y|ou"), "a\nsee y|ou");
    assert_eq!(off("a\n```se|e"), "a\nse|e", "nothing is under it yet");
    assert_eq!(off("```` see you\nx|\n````"), " see you\nx|");
    assert_eq!(off("```see you|\n```"), "see you|\n");
    // A language says how the code is drawn, and nothing after that.
    assert_eq!(off("```rust\nlet x|\n```"), "let x|");
    assert_eq!(off("``` rust \nlet x|\n```"), "let x|");
    assert_eq!(off("```\n|x"), "|x");
}

/// What a format does shows, and pressing it again and again only goes there and back.
#[test]
fn whatever_is_selected_a_format_goes_on_shows_and_goes_off() {
    let texts = [
        "**a**",
        "a **b** c",
        "***a***",
        "*a*",
        "~~a~~ b",
        "**a** *b*",
        "`a` b",
        "**a `b`**",
        "_a_ b",
        "[a](https://b.example)",
        "**[a](https://b.example)**",
        "- **a** b",
    ];
    let kinds = [Markup::Bold, Markup::Italic, Markup::Strike, Markup::Code];
    let mut wrong = Vec::new();
    for text in texts {
        for from in 0..text.len() {
            for to in from + 1..=text.len() {
                for what in kinds {
                    let (mut now, mut selected) = (text.to_owned(), from..to);
                    let mut lengths = Vec::new();
                    for press in 0..6 {
                        let was_on = is_on(&now, selected.clone(), what);
                        let Some(done) = switch(&now, selected.clone(), what) else {
                            break;
                        };
                        (now, selected) = (made(&now, &done), done.selected);
                        lengths.push(now.len());
                        if is_on(&now, selected.clone(), what) == was_on {
                            wrong.push(format!(
                                "{text} {from}..{to} {what:?} {press}: {now} {selected:?}"
                            ));
                            break;
                        }
                    }
                    if lengths.len() == 6 && lengths[5] > lengths[1].max(lengths[0]) {
                        wrong.push(format!("{text} {from}..{to} {what:?} grows: {now}"));
                    }
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{}: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(60)]
    );
}
