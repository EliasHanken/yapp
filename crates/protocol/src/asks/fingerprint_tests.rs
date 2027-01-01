#![allow(clippy::unwrap_used)]

use std::collections::HashMap;

use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{AskId, ChannelId, UserId};

use super::*;
use crate::asks::AskCard;

const EXAMPLES: [&str; 4] = ["everything", "the_least", "after_a_press", "other_scripts"];

/// One line of the examples, such as `everything.bytes`.
fn example(name: &str, part: &str) -> &'static str {
    include_str!("../../tests/ask_cards.txt")
        .lines()
        .find_map(|line| line.strip_prefix(&format!("{name}.{part} = ")))
        .unwrap()
}

fn card(name: &str) -> AskCardDto {
    let card: AskCard = serde_json::from_str(example(name, "card")).unwrap();
    card.known().unwrap().clone()
}

fn everything() -> AskCardDto {
    card("everything")
}

fn text(text: &str) -> Exactly {
    Exactly::Text { text: text.into() }
}

fn command(user: u128, name: &str) -> Option<AskAfter> {
    Some(AskAfter::Command {
        user: UserId::from_uuid(Uuid::from_u128(user)),
        name: name.into(),
    })
}

/// The whole card with one change, or several.
fn with(change: impl FnOnce(&mut AskCardDto)) -> AskCardDto {
    let mut card = everything();
    change(&mut card);
    card
}

/// Puts `words` into one field.
type Put = fn(&mut AskCardDto, String);

/// Every field that holds words, by its name in an error, with the most characters it takes.
fn worded() -> [(&'static str, usize, Put); 9] {
    [
        ("bot_name", 64, |c, w| c.bot_name = w),
        ("title", 100, |c, w| c.title = w),
        ("to", 100, |c, w| c.to = Some(w)),
        ("exactly", 4000, |c, w| c.exactly = text(&w)),
        ("yes", 24, |c, w| c.yes = Some(w)),
        ("undo.how", 200, |c, w| c.undo.how = Some(w)),
        ("why", 300, |c, w| c.why = Some(w)),
        ("after.name", 32, |c, w| c.after = command(4, &w)),
        ("action_title", 60, |c, w| c.action_title = w),
    ]
}

#[test]
fn the_fingerprint_is_the_golden_one() {
    for name in EXAMPLES {
        let card = card(name);
        let bytes: String = (card.bytes().unwrap().iter())
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(bytes, example(name, "bytes"), "{name}");
        let fingerprint = card.fingerprint().unwrap().to_string();
        assert_eq!(fingerprint, example(name, "fingerprint"), "{name}");
    }
}

/// Reads the bytes back as ADR-0016 describes them: no two cards can share what one of them is
/// read from.
#[test]
fn the_bytes_say_all_of_the_card_and_can_be_read_in_one_way_only() {
    for name in EXAMPLES {
        let card = card(name);
        let bytes = card.bytes().unwrap();
        let mut rest = bytes.strip_prefix(b"yapp-ask\0").unwrap();
        let mut fields = HashMap::new();
        let mut last = 0;
        while let Some((number, after)) = rest.split_first() {
            assert!(*number > last, "{name}: by rising number, each once");
            last = *number;
            let (length, after) = after.split_first_chunk::<4>().unwrap();
            let (value, after) = after.split_at(u32::from_be_bytes(*length) as usize);
            assert!(!value.is_empty(), "{name}: none is there and empty");
            fields.insert(*number, value);
            rest = after;
        }
        let id = |n: u8| Uuid::from_slice(fields[&n]).unwrap();
        let said = |n: u8| {
            fields
                .get(&n)
                .map(|v| String::from_utf8(v.to_vec()).unwrap())
        };
        let number = |n: u8| u32::from_be_bytes(fields[&n].try_into().unwrap());
        assert_eq!(
            (said(6), said(9)),
            (Some("bot".into()), Some("text".into()))
        );
        assert_eq!(said(16).unwrap(), "admins");
        let read = AskCardDto {
            format: number(1),
            ask_id: AskId::from_uuid(id(2)),
            channel_id: ChannelId::from_uuid(id(3)),
            bot: UserId::from_uuid(id(4)),
            bot_name: said(5).unwrap(),
            does: AskDoer::Bot,
            action: said(21).unwrap(),
            action_title: said(22).unwrap(),
            title: said(7).unwrap(),
            to: said(8),
            exactly: text(&said(10).unwrap()),
            yes: said(11),
            undo: Undo {
                can: match said(12).unwrap().as_str() {
                    "no" => CanUndo::No,
                    "yes" => CanUndo::Yes,
                    "unknown" => CanUndo::BotDoesntKnow,
                    other => panic!("{other}"),
                },
                how: said(13),
            },
            why: said(14),
            until: OffsetDateTime::from_unix_timestamp(u64::from_be_bytes(
                fields[&15].try_into().unwrap(),
            ) as i64)
            .unwrap(),
            answered_by: AskAnswerers::Admins,
            yeses: number(17),
            after: said(19).map(|how| match how.as_str() {
                "command" => AskAfter::Command {
                    user: UserId::from_uuid(id(18)),
                    name: said(20).unwrap(),
                },
                "press" => AskAfter::Press {
                    user: UserId::from_uuid(id(18)),
                },
                other => panic!("{other}"),
            }),
        };
        assert!(read == card, "{name}");
    }
}

#[test]
fn changing_any_one_field_changes_the_fingerprint() {
    let other = Uuid::from_u128(9);
    let changed = [
        ("nothing", everything()),
        ("the ask", with(|c| c.ask_id = AskId::from_uuid(other))),
        (
            "the channel",
            with(|c| c.channel_id = ChannelId::from_uuid(other)),
        ),
        ("the bot", with(|c| c.bot = UserId::from_uuid(other))),
        ("its name", with(|c| c.bot_name = "Shopkeeper2".into())),
        ("the action", with(|c| c.action = "orders".into())),
        (
            "what the action is called",
            with(|c| c.action_title = "Send orders".into()),
        ),
        ("the title", with(|c| c.title = "Send this order".into())),
        ("where to", with(|c| c.to = Some("The pottery".into()))),
        ("not where to", with(|c| c.to = None)),
        (
            "the text",
            with(|c| c.exactly = text("Hello! 41 blue mugs again")),
        ),
        ("the button", with(|c| c.yes = Some("send".into()))),
        ("a plain button", with(|c| c.yes = None)),
        ("can be undone", with(|c| c.undo.can = CanUndo::Yes)),
        (
            "may be undone",
            with(|c| c.undo.can = CanUndo::BotDoesntKnow),
        ),
        ("how", with(|c| c.undo.how = Some("ask them".into()))),
        ("not how", with(|c| c.undo.how = None)),
        ("why", with(|c| c.why = Some("5 mugs left".into()))),
        ("not why", with(|c| c.why = None)),
        ("until", with(|c| c.until += time::Duration::SECOND)),
        ("who used it", with(|c| c.after = command(5, "order"))),
        ("with what", with(|c| c.after = command(4, "orders"))),
        (
            "by a press",
            with(|c| {
                let user = c.after.as_ref().unwrap().user();
                c.after = Some(AskAfter::Press { user });
            }),
        ),
        ("by nobody", with(|c| c.after = None)),
    ];
    let mut seen = HashMap::new();
    for (what, card) in changed {
        let same = seen.insert(card.fingerprint().unwrap(), what);
        assert_eq!(same, None, "{what} has the fingerprint of another card");
    }
    // The three that have one value for now: any other has no fingerprint at all.
    for newer in [
        with(|c| c.format = 2),
        with(|c| c.yeses = 2),
        with(|c| c.yeses = 0),
    ] {
        assert_eq!(newer.fingerprint(), Err(AskCardError::Newer));
    }
}

/// The same letters in the same order, with the border between two fields somewhere else.
#[test]
fn moving_a_letter_between_two_fields_changes_the_fingerprint() {
    let words = |[name, title, to, exact, yes, how, why, action, action_title]: [&str; 9]| {
        with(|c| {
            c.bot_name = name.into();
            c.title = title.into();
            c.to = Some(to.into());
            c.exactly = text(exact);
            c.yes = Some(yes.into());
            c.undo.how = Some(how.into());
            c.why = Some(why.into());
            c.action = action.into();
            c.action_title = action_title.into();
        })
    };
    let start = ["ab"; 9];
    let mut cards = vec![words(start)];
    for at in 0..8 {
        let mut moved = start;
        (moved[at], moved[at + 1]) = ("a", "bab");
        cards.push(words(moved));
    }
    // The same words in the field beside it.
    let only = |to: Option<&str>, yes: Option<&str>, how: Option<&str>, why: Option<&str>| {
        with(|c| {
            c.to = to.map(Into::into);
            c.yes = yes.map(Into::into);
            c.undo.how = how.map(Into::into);
            c.why = why.map(Into::into);
        })
    };
    cards.push(only(Some("x"), None, None, None));
    cards.push(only(None, Some("x"), None, None));
    cards.push(only(None, None, Some("x"), None));
    cards.push(only(None, None, None, Some("x")));
    cards.push(only(None, None, None, None));
    let mut seen = Vec::new();
    for card in cards {
        let fingerprint = card.fingerprint().unwrap();
        assert!(!seen.contains(&fingerprint), "{:?}", card.bytes());
        seen.push(fingerprint);
    }
}

#[test]
fn what_isnt_there_is_left_out_and_never_empty() {
    for (name, _, put) in worded() {
        for blank in ["", " ", "\u{A0}\u{3000}", "\u{2800}", "\u{2800} \u{2800}"] {
            let fingerprint = with(|c| put(c, blank.into())).fingerprint();
            assert_eq!(fingerprint, Err(AskCardError::Empty(name)));
        }
    }
    let unsaid = with(|c| {
        c.undo = Undo {
            can: CanUndo::Yes,
            how: None,
        }
    });
    assert_eq!(unsaid.fingerprint(), Err(AskCardError::UndoneHow));
}

#[test]
fn hidden_and_turning_characters_are_refused_in_every_field() {
    let hidden = [
        "\0",
        "\t",
        "\r",
        "\r\n",
        "\u{1B}",
        "\u{85}", // controls
        "\u{AD}",
        "\u{200B}",
        "\u{2060}",
        "\u{2065}",
        "\u{FEFF}", // no width
        "\u{200C}",
        "\u{200D}", // joiners out of place
        "\u{61C}",
        "\u{200E}",
        "\u{200F}",
        "\u{202A}",
        "\u{202E}",
        "\u{2066}",
        "\u{2069}", // turn
        "\u{2028}",
        "\u{2029}", // other line breaks
        "\u{E0041}",
        "\u{E007F}", // tags
        "\u{34F}",
        "\u{115F}",
        "\u{3164}",
        "\u{FFA0}",
        "\u{FE0F}",
        "\u{E0100}", // draw nothing
    ];
    for (name, _, put) in worded() {
        for hides in hidden {
            for words in [
                format!("a{hides}b"),
                format!("{hides}ab"),
                format!("ab{hides}"),
            ] {
                let fingerprint = with(|c| put(c, words.clone())).fingerprint();
                assert_eq!(fingerprint, Err(AskCardError::Hidden(name)), "{words:?}");
            }
        }
        // The same characters where they do visible work.
        let drawn = with(|c| put(c, "👩‍🚀 ❤️ می‌خواهم".into()));
        assert!(drawn.fingerprint().is_ok(), "{name}");
    }
}

#[test]
fn a_line_break_only_in_the_exact_text() {
    for (name, _, put) in worded() {
        let fingerprint = with(|c| put(c, "one\ntwo".into())).fingerprint();
        match name {
            "exactly" => assert!(fingerprint.is_ok()),
            _ => assert_eq!(fingerprint, Err(AskCardError::Hidden(name))),
        }
    }
}

#[test]
fn a_text_is_as_long_as_it_may_be_and_never_cut() {
    for (name, max, put) in worded() {
        // The widest there is: four bytes each.
        let most = "😀".repeat(max);
        let longest = with(|c| put(c, most.clone())).fingerprint();
        assert!(longest.is_ok(), "{name}");
        let last = with(|c| put(c, format!("{}😁", "😀".repeat(max - 1)))).fingerprint();
        assert_ne!(longest, last, "{name}: its last letter counts");
        let over = with(|c| put(c, most + "😀")).fingerprint();
        assert_eq!(over, Err(AskCardError::TooLong(name, max)));
    }
}

/// A person can't tell these apart, so nothing refuses them; but a yes to one isn't one to the
/// other.
#[test]
fn texts_that_look_alike_are_two_cards() {
    for (one, other) in [
        ("pay@shop.example", "p\u{430}y@shop.example"), // a Cyrillic letter
        ("caf\u{E9}", "cafe\u{301}"),                   // the same letter, spelled two ways
        ("40 mugs", "40\u{A0}mugs"),                    // another space
        ("40 mugs", "40  mugs"),
        ("40 mugs", "40 mugs "),
        ("40 mugs", "40 mugs\n"),
        ("\u{2126}", "\u{3A9}"), // ohm and omega, one letter once tidied
    ] {
        let one = with(|c| c.exactly = text(one)).fingerprint().unwrap();
        let other = with(|c| c.exactly = text(other)).fingerprint().unwrap();
        assert_ne!(one, other);
    }
}

/// Only the ids that a manifest takes: nothing in one looks like something else.
#[test]
fn an_action_is_an_id_of_the_manifest() {
    let asks = |id: &str| with(|c| c.action = id.into()).fingerprint();
    for id in ["o", "send_order-2", &"a".repeat(32)] {
        assert!(asks(id).is_ok(), "{id}");
    }
    for no in [
        "",
        " ",
        "Order",
        "send order",
        "\u{43E}rder",
        "order\n",
        &"a".repeat(33),
    ] {
        assert_eq!(asks(no), Err(AskCardError::Action), "{no:?}");
    }
}

#[test]
fn a_time_is_a_moment_in_whole_seconds() {
    let at = |until| with(|c| c.until = until).fingerprint();
    let noon = at(datetime!(2026-12-27 12:00 +1));
    assert!(noon.is_ok());
    assert_eq!(noon, at(datetime!(2026-12-27 11:00 UTC)), "one moment");
    for not in [
        datetime!(2026-12-27 11:00:00.000_000_001 UTC),
        datetime!(1969-12-31 23:59:59 UTC),
    ] {
        assert_eq!(at(not), Err(AskCardError::Until));
    }
}

#[test]
fn a_fingerprint_has_one_spelling() {
    let whole = example("everything", "fingerprint");
    assert_eq!(whole.parse(), Ok(everything().fingerprint().unwrap()));
    for other in [
        whole.to_uppercase(),
        format!(" {whole}"),
        whole[1..].to_owned(),
        format!("{whole}00"),
        format!("+{}", &whole[1..]),
        "é".repeat(32),
        String::new(),
    ] {
        assert_eq!(other.parse::<AskFingerprint>(), Err(NotAFingerprint));
    }
}
