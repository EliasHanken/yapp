use std::borrow::Cow;
use std::time::{Duration, Instant};

use super::*;

/// What changed, a line for each block that did: its words with `[-gone-]` and `{+came+}`, and
/// the note after `#`.
fn changes(old: &str, new: &str) -> Vec<String> {
    let all = compare(("House rules", old), ("House rules", new));
    assert!(!all.is_rough);
    marked(&all.blocks)
}

fn marked(blocks: &[Said]) -> Vec<String> {
    let changed = blocks.iter().filter(|b| b.change.is_some());
    let lines = changed.map(|block| {
        let texts: Vec<String> = block.texts.iter().map(in_signs).collect();
        let note = block.change.as_ref().and_then(|c| c.note.clone());
        let note = note.map(|note| format!(" # {note}")).unwrap_or_default();
        format!("{}{note}", texts.join(" | "))
    });
    lines.collect()
}

fn in_signs(words: &Words) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, edit) in &words.edits {
        out.push_str(&words.text[at..range.start]);
        let part = &words.text[range.clone()];
        out.push_str(&match edit {
            Edit::Added => format!("{{+{part}+}}"),
            Edit::Removed => format!("[-{part}-]"),
        });
        at = range.end;
    }
    out.push_str(&words.text[at..]);
    out
}

/// The text of one side: without what came, or without what went.
fn side(blocks: &[Said], without: Edit) -> String {
    let mut out = String::new();
    for words in blocks.iter().flat_map(|block| &block.texts) {
        let mut at = 0;
        for (range, edit) in &words.edits {
            assert!(range.start >= at, "in order");
            out.push_str(&words.text[at..range.start]);
            if *edit != without {
                out.push_str(&words.text[range.clone()]);
            }
            at = range.end;
        }
        out.push_str(&words.text[at..]);
    }
    out.retain(|c| !c.is_whitespace());
    out
}

fn letters(title: &str, markdown: &str) -> String {
    let blocks = std::iter::once(said::title(title)).chain(said::read(markdown));
    side(&blocks.collect::<Vec<_>>(), Edit::Added)
}

/// Both versions are in what's shown, whole: nothing is left out, and nothing made up.
fn holds_both(old: &str, new: &str) -> Compared {
    let all = compare(("A", old), ("B", new));
    assert_eq!(
        side(&all.blocks, Edit::Added),
        letters("A", old),
        "the older of {new:?}"
    );
    assert_eq!(
        side(&all.blocks, Edit::Removed),
        letters("B", new),
        "the newer of {old:?}"
    );
    for words in all.blocks.iter().flat_map(|b| &b.texts) {
        let mut at = 0;
        for segment in &words.segments {
            assert_eq!(segment.range.start, at, "how it looks is told all through");
            at = segment.range.end;
        }
        assert_eq!(at, words.text.len());
    }
    // What's copied of it is the newer version to the letter.
    let whole_gone = |b: &&Said| b.change.as_ref().and_then(|c| c.all) != Some(Edit::Removed);
    let is_text = |b: &&Said| b.kind != Kind::Table;
    let shown = all.blocks.iter().filter(whole_gone).filter(is_text);
    let newer = said::read(new);
    let newer = newer.iter().filter(is_text).map(|b| &b.texts[0].text);
    for (shown, right) in shown.skip(1).zip(newer) {
        if !right.trim().is_empty() {
            assert_eq!(now(&shown.texts[0]), right.as_ref(), "{old:?} > {new:?}");
        }
    }
    all
}

/// What's copied of all of it.
fn now(words: &Words) -> Cow<'_, str> {
    words.as_it_is(0..words.text.len())
}

#[test]
fn the_same_page_has_no_changes() {
    let page = "# Rules\n\nBe kind to @ada.\n\n- [ ] Clean\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
    assert_eq!(changes(page, page), [""; 0]);
    assert_eq!(changes("", ""), [""; 0]);
}

#[test]
fn a_word_that_became_another_is_shown_as_both() {
    assert_eq!(
        changes("It needs 2 GB of memory.", "It needs 4 GB of memory."),
        ["It needs [-2-] {+4+} GB of memory."]
    );
}

#[test]
fn marks_stand_where_whoever_wrote_it_would_put_them() {
    assert_eq!(
        changes(
            "It makes the database and asks for a password.",
            "It makes the database. It then shows a link."
        ),
        ["It makes the database [-and asks for a password-]. {+It then shows a link.+}"]
    );
    assert_eq!(
        changes("Nobody may skip it.", "Nobody skips it."),
        ["Nobody [-may skip-] {+skips+} it."]
    );
}

#[test]
fn a_changed_name_of_the_page_is_a_change() {
    let all = compare(("House rules", "Same."), ("Our rules", "Same."));
    assert_eq!(marked(&all.blocks), ["[-House-] {+Our+} rules"]);
    assert_eq!(starts(&all.blocks), [0]);
}

#[test]
fn whats_new_or_gone_as_a_whole_is_marked_as_that() {
    assert_eq!(
        changes(
            "One is here.\n\nTwo went away.",
            "One is here.\n\nThree came instead now."
        ),
        ["[-Two went away.-]", "{+Three came instead now.+}"]
    );
    assert_eq!(changes("", "All of it is new."), ["{+All of it is new.+}"]);
    assert_eq!(
        changes("All of it is gone.", ""),
        ["[-All of it is gone.-]"]
    );
}

#[test]
fn blocks_that_came_beside_each_other_are_one_change() {
    let all = compare(
        ("A", "First.\n\nLast."),
        ("A", "First.\n\n# New\n\nSome words.\n\n- one\n\nLast."),
    );
    assert_eq!(starts(&all.blocks).len(), 1);
}

#[test]
fn a_heading_says_what_it_was() {
    assert_eq!(
        changes("## Start the server", "# Start the server"),
        ["Start the server # Was a smaller heading"]
    );
    assert_eq!(
        changes("Start the server", "## Start the server"),
        ["Start the server # Was plain text"]
    );
}

#[test]
fn a_task_says_if_it_was_done() {
    assert_eq!(
        changes("- [ ] Clean up\n- [ ] Cook", "- [x] Clean up\n- [ ] Cook"),
        ["Clean up # Was not done"]
    );
    assert_eq!(
        changes("- [x] Clean up", "- [ ] Clean the kitchen up"),
        ["Clean {+the kitchen+} up # Was done"]
    );
}

#[test]
fn a_point_in_the_middle_of_a_list_leaves_the_others_alone() {
    assert_eq!(
        changes(
            "1. Install\n2. Start",
            "1. Install\n2. Open the port\n3. Start"
        ),
        ["{+Open the port+}"],
        "the number after it isn't a change"
    );
    assert_eq!(
        changes("- one\n- two", "- one\n  - two"),
        ["two # Was further out"]
    );
}

#[test]
fn code_changes_line_by_line() {
    assert_eq!(
        changes(
            "```sh\ncd app\nrun --port 80\n```",
            "```sh\ncd app\nrun --port 443\n```"
        ),
        ["cd app\n[-run --port 80-]\n{+run --port 443+}"]
    );
}

#[test]
fn code_is_copied_as_it_is_now() {
    let code = |lines: &str| format!("```sh\n{lines}\n```");
    let all = compare(
        ("A", &code("cd app\nrun\nstop")),
        ("A", &code("cd app\ngo\nstop")),
    );
    assert_eq!(now(&all.blocks[1].texts[0]), "cd app\ngo\nstop");
}

#[test]
fn a_link_that_goes_elsewhere_is_a_change() {
    let got = changes(
        "Read [the guide](https://a.example/one) first.",
        "Read [the guide](https://a.example/two) first.",
    );
    assert_eq!(got.len(), 1);
    assert!(
        got[0].ends_with("# A link goes somewhere else now"),
        "{got:?}"
    );
}

#[test]
fn words_that_only_look_different_are_a_change() {
    assert_eq!(
        changes("Never do this.", "**Never** do this."),
        ["[-Never-] {+Never+} do this."]
    );
}

#[test]
fn a_name_is_one_word_with_its_sign() {
    assert_eq!(
        changes("Ask @ada.lovelace about it.", "Ask @ada.byron about it."),
        ["Ask [-@ada.lovelace-] {+@ada.byron+} about it."]
    );
}

#[test]
fn a_table_shows_the_cell_that_changed_and_the_row_that_came() {
    let table = |rows: &str| format!("| Game | Day |\n|---|---|\n{rows}");
    assert_eq!(
        changes(
            &table("| Chess | Monday |\n"),
            &table("| Chess | Friday |\n| Go | Sunday |\n")
        ),
        ["Game | Day | Chess | [-Monday-] {+Friday+} | {+Go+} | {+Sunday+}"]
    );
}

#[test]
fn a_table_with_another_column_is_shown_as_it_was_and_then_as_it_is() {
    let got = changes(
        "| Game |\n|---|\n| Chess |\n",
        "| Game | Day |\n|---|---|\n| Chess | Monday |\n",
    );
    assert_eq!(got.len(), 2);
    assert!(got[0].ends_with("# This table was taken out"), "{got:?}");
    assert!(got[1].ends_with("# This table is new"), "{got:?}");
}

#[test]
fn letters_of_every_kind_stay_whole() {
    assert_eq!(
        changes("Vi møtes på kjøkkenet.", "Vi møtes på låven."),
        ["Vi møtes på [-kjøkkenet-] {+låven+}."]
    );
    assert_eq!(
        changes("Bring 👩‍👩‍👧 and 🇳🇴 along.", "Bring 👩‍👩‍👦 and 🇳🇴 along."),
        ["Bring [-👩‍👩‍👧-] {+👩‍👩‍👦+} and 🇳🇴 along."]
    );
    assert_eq!(
        changes("שלום לכל החברים", "שלום לכל השכנים"),
        ["שלום לכל [-החברים-] {+השכנים+}"]
    );
}

#[test]
fn both_versions_can_be_read_out_of_what_is_shown() {
    let pages = [
        "",
        "One line.",
        "# Rules\n\nBe kind to @ada, and **never** late.\n\n1. One\n2. Two\n\n> Quoted\n",
        "## Rules\n\nBe late, never kind to @tom.\n\n1. Two\n2. Zero\n3. One\n\n---\n\nEnd æøå 👩‍👩‍👧.",
        "```rust\nfn a() {}\n\nfn b() {}\n```\n\n- [ ] do\n- [x] done\n",
        "```rust\nfn b() {}\n\nfn c() {}\n```\n\n- [x] do\n\nمرحبا بالعالم",
        "| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n",
        "| a | c |\n|---|---|\n| 3 | 4 |\n| 1 | 5 |\n| 6 | 7 |\n",
    ];
    for old in pages {
        for new in pages {
            assert!(!holds_both(old, new).is_rough);
        }
    }
}

#[test]
fn a_page_as_long_as_one_may_be_is_soon_compared() {
    // Every paragraph is another, with words that are in many of them: the hardest there is.
    let page = |seed: usize| {
        let word =
            |n: usize| ["ut", "av", "og", "det", "som", "er", "til", "på"][(n * n + seed) % 8];
        let line = |n: usize| {
            (0..8)
                .map(|w| word(n * seed + w))
                .collect::<Vec<_>>()
                .join(" ")
        };
        (0..1000).map(line).collect::<Vec<_>>().join("\n\n")
    };
    let began = Instant::now();
    holds_both(&page(3), &page(5));
    // Many times what it takes, for a busy machine that runs it without optimizing.
    assert!(
        began.elapsed() < Duration::from_secs(20),
        "{:?}",
        began.elapsed()
    );
}

#[test]
fn past_the_limit_more_is_marked_and_nothing_is_lost() {
    let old = "One two three.\n\nFour five six.\n\nSeven eight.";
    let new = "One two four.\n\nFour six five.\n\nSeven nine.";
    let all = compare_within(("A", old), ("A", new), Work::of(3));
    assert!(all.is_rough);
    assert_eq!(side(&all.blocks, Edit::Added), letters("A", old));
    assert_eq!(side(&all.blocks, Edit::Removed), letters("A", new));
}

#[test]
fn it_is_read_out_what_came_and_what_went() {
    let all = compare(("A", "It needs 2 GB.\n\nOld."), ("A", "It needs 4 GB."));
    let says: Vec<_> = all.blocks.iter().map(|b| b.texts[0].spoken()).collect();
    assert_eq!(
        says,
        ["A", "It needs (removed: 2) (added: 4) GB.", "Removed: Old."]
    );
}

#[test]
fn what_comes_after_a_name_stays() {
    assert_eq!(
        changes("Ask @ada's brother.", "Ask @tom's brother."),
        ["Ask [-@ada-] {+@tom+}'s brother."]
    );
    assert_eq!(
        changes("It is @ada's turn", "It is @ada turn"),
        ["It is @ada[-'s-] turn"]
    );
}

#[test]
fn a_sentence_that_stayed_is_shown_as_that() {
    // Next to it all is written anew, on both sides.
    let page = |before: &str, after: &str| {
        format!(
            "{before} The door is open. {after} Every new member gets the role Newcomer from a \
             moderator and keeps it for one whole week before anything else happens to them."
        )
    };
    let got = changes(
        &page(
            "Bring whatever snacks and drinks someone likes.",
            "Please remember headphones, chargers plus cables.",
        ),
        &page(
            "Nobody records voices without asking everybody beforehand.",
            "Moderators decide about disputes between players.",
        ),
    );
    assert_eq!(got.concat().matches("The door is open.").count(), 1);
    // Nor a short one, or three words of one.
    let got = changes(
        "Whatever everybody wants. Go on. Remember headphones. All of us meet here on Friday evening.",
        "Nobody records voices. Go on. Moderators decide disputes. All of us meet here on Friday evening.",
    );
    assert_eq!(got.concat().matches("Go on").count(), 1, "{got:?}");
    let got = changes(
        "Whatever everybody brings is good for us remembering headphones, and all of us meet here on Friday evening",
        "Nobody records voices is good for us moderators decide disputes, and all of us meet here on Friday evening",
    );
    assert_eq!(got.concat().matches("is good for us").count(), 1, "{got:?}");
}

#[test]
fn a_short_word_in_the_middle_of_whats_new_is_part_of_it() {
    assert_eq!(
        changes(
            "We meet whatever happens on wednesdays at nineteen.",
            "We meet every single week on thursday evenings at nineteen."
        ),
        [
            "We meet [-whatever happens on wednesdays-] {+every single week on thursday evenings+} at nineteen."
        ]
    );
}

#[test]
fn an_empty_line_that_went_from_code_is_marked_and_not_copied() {
    let code = |lines: &str| format!("```sh\n{lines}\n```");
    let got = |old: &str, new: &str| {
        let all = compare(("A", &code(old)), ("A", &code(new)));
        let words = &all.blocks[1].texts[0];
        (in_signs(words), now(words).into_owned())
    };
    assert_eq!(
        got("cd app\n\nrun\nstop", "cd app\nrun\nhalt"),
        (
            "cd app\n[--]\nrun\n[-stop-]\n{+halt+}".to_owned(),
            "cd app\nrun\nhalt".to_owned()
        )
    );
    assert_eq!(
        got("cd app\nrun", "cd app\n\nrun"),
        ("cd app\n{++}\nrun".to_owned(), "cd app\n\nrun".to_owned())
    );
    // The last line takes the end of the one before with it.
    assert_eq!(got("a\nb\nc", "a\nb").1, "a\nb");
    assert_eq!(got("a\nb\nc", "b\nc").1, "b\nc");
    let all = compare(("A", &code("a\n\nb")), ("A", &code("a\nb")));
    let words = &all.blocks[1].texts[0];
    assert_eq!(words.spoken(), "a\n (removed: an empty line) \nb");
}

#[test]
fn whats_copied_has_no_more_spaces_than_the_newer_one() {
    holds_both(
        "It makes the database and asks for a password.",
        "It makes the database. It then shows a link.",
    );
    let all = compare(("A", "It needs 2 GB."), ("A", "It needs 4 GB."));
    let words = &all.blocks[1].texts[0];
    assert_eq!(words.text, "It needs 2 4 GB.");
    assert_eq!(words.as_it_is(3..14), "needs 4 G");
    assert_eq!(words.as_it_is(9..10), "2", "only what went is selected");
}

#[test]
fn a_text_with_more_changes_than_anyone_can_read_is_shown_as_it_was_and_as_it_is() {
    let page = |w: &str, n: usize| -> String {
        let words = (0..n).map(|i| format!("{w}{i} staying{i} "));
        words.collect()
    };
    let marks = |n: usize| {
        let all = holds_both(&page("old", n), &page("new", n));
        (all.blocks[1].texts[0].edits.len(), all.is_rough)
    };
    assert_eq!(marks(MOST_CHANGES), (2 * MOST_CHANGES, false));
    assert_eq!(marks(MOST_CHANGES + 1), (2, true));
}

/// Pages put together by chance out of all that's special, and changed by chance.
#[test]
fn nothing_is_ever_lost_or_made_up() {
    let mut seed = 12345u64;
    let mut next = |most: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 33) as usize) % most
    };
    let bits = [
        "one",
        "two ",
        " ",
        "three",
        ", ",
        ". ",
        "@ada ",
        "@ada's ",
        "@tom.b",
        " (",
        ") ",
        "**bold**",
        "**",
        "`x y`",
        "[a b](https://a.example/1)",
        "[a b](https://a.example/2)",
        "\n",
        "\n\n",
        "- ",
        "  - ",
        "1. ",
        "- [ ] ",
        "- [x] ",
        "# ",
        "> ",
        "|",
        "|a|b|\n|-|-|\n|c|d|\n",
        "```\n",
        "👩‍👩‍👧",
        "✅",
        "🇳🇴",
        "é",
        "e\u{301}",
        "שלום ",
        "مرحبا ",
        "---\n",
        "~~s~~",
        "||sp||",
        "\u{200d}",
        "\r\n",
        "日本語",
        "ẞ",
        "İ",
    ];
    for _ in 0..20_000 {
        let old: Vec<&str> = (0..next(14)).map(|_| bits[next(bits.len())]).collect();
        let mut new = old.clone();
        for _ in 0..1 + next(4) {
            let at = next(new.len() + 1);
            match next(3) {
                0 if at < new.len() => {
                    new.remove(at);
                }
                1 if at < new.len() => new[at] = bits[next(bits.len())],
                _ => new.insert(at, bits[next(bits.len())]),
            }
        }
        holds_both(&old.concat(), &new.concat());
    }
}
