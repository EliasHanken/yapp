//! The wire of asking for a yes (`asks.v1`), frozen. What the fingerprint is made of is frozen in
//! `ask_cards.txt`.
#![allow(clippy::unwrap_used)]

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use yapp_protocol::asks::*;

const A: &str = "00000000-0000-7000-8000-00000000000a";
const B: &str = "00000000-0000-7000-8000-00000000000b";
/// What nobody may find in a log.
const WORDS: &str = "secret";

fn card() -> Value {
    json!({
        "format": 1, "ask_id": A, "channel_id": B, "bot": A, "bot_name": "Shopkeeper",
        "does": "bot", "action": "order", "action_title": "Send a secret", "title": "secret order", "to": "secret place",
        "exactly": { "type": "text", "text": "secret\nletter" }, "yes": "send secret",
        "undo": { "can": "no", "how": "secret reason" }, "why": "secret need",
        "until": "2026-12-27T11:00:00Z", "answered_by": "admins", "yeses": 1,
        "after": { "how": "command", "user": B, "name": "secret" },
    })
}

fn lena() -> Value {
    json!({ "id": B, "username": "lena", "display_name": "Lena" })
}

fn ask() -> Value {
    json!({
        "card": card(), "state": "done", "used_by": lena(),
        "answer": { "answer": "yes", "by": lena(), "at": "2026-12-27T10:00:00Z", "says": "secret" },
        "taken_at": "2026-12-27T10:00:01Z", "over_at": "2026-12-27T10:00:02Z",
        "bot_says": "secret result",
    })
}

fn new_ask() -> Value {
    json!({
        "client_ask_id": A, "action": "order", "title": "secret order", "to": "secret place",
        "exactly": { "type": "text", "text": "secret" }, "yes": "send secret",
        "undo": { "can": "unknown", "how": "secret" }, "why": "secret",
        "until": "2026-12-27T11:00:00Z", "interaction_id": B,
    })
}

fn answer() -> Value {
    json!({ "answer": "yes", "seen": "0f".repeat(32), "says": "secret" })
}

/// `value` with `new` at `pointer`, set or added.
fn with(mut value: Value, pointer: &str, new: Value) -> Value {
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    let parent = value.pointer_mut(parent).unwrap().as_object_mut().unwrap();
    parent.insert(key.into(), new);
    value
}

/// Reads `wire` and writes it as it was, and keeps its words out of a log.
fn frozen<T: Serialize + DeserializeOwned + std::fmt::Debug>(wire: Value) -> T {
    let read: T = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), wire);
    let logged = format!("{read:?}");
    assert!(!logged.contains(WORDS), "{logged}");
    read
}

fn refused<T: DeserializeOwned>(wire: Value) {
    assert!(serde_json::from_value::<T>(wire.clone()).is_err(), "{wire}");
}

#[test]
fn only_bots_are_told_of_it() {
    use yapp_protocol::version::{ASKS, FEATURES};
    assert_eq!(ASKS, "asks.v1");
    assert!(!FEATURES.contains(&ASKS));
}

#[test]
fn an_ask_as_it_goes_over_the_wire() {
    let whole: AskDto = frozen(ask());
    let card = whole.card.known().unwrap();
    assert!(card.fingerprint().is_ok());
    frozen::<AskCardDto>(card_of(card));
    // What isn't there is left out.
    frozen::<AskDto>(json!({
        "card": {
            "format": 1, "ask_id": A, "channel_id": B, "bot": A, "bot_name": "Shopkeeper",
            "does": "bot", "action": "order", "action_title": "Send a secret",
            "title": "Restart?", "exactly": { "type": "text", "text": "it" },
            "undo": { "can": "unknown" }, "until": "2026-12-27T11:00:00Z",
            "answered_by": "admins", "yeses": 1, "after": { "how": "press", "user": B },
        },
        "state": "open",
    }));
    frozen::<AskMade>(json!({ "message_id": B, "card": self::card() }));
    frozen::<TakenAsk>(json!({
        "card": self::card(), "fingerprint": "0f".repeat(32),
    }));
}

fn card_of(card: &AskCardDto) -> Value {
    serde_json::to_value(card).unwrap()
}

/// Neither says who answered, nor a word of the card.
#[test]
fn what_a_bot_hears_of_its_asks() {
    use yapp_protocol::events::{Event, EventEnvelope};
    let answered = include_str!("golden/event_ask_answered.json");
    let answered: EventEnvelope = frozen(serde_json::from_str(answered).unwrap());
    let Event::AskAnswered(answered) = answered.event else {
        panic!("ask.answered");
    };
    assert_eq!(answered.answer, YesOrNo::Yes);
    let over = include_str!("golden/event_ask_over.json");
    let over: EventEnvelope = frozen(serde_json::from_str(over).unwrap());
    let Event::AskOver(over) = over.event else {
        panic!("ask.over");
    };
    assert_eq!(over.state, AskState::RanOut);
}

#[test]
fn every_state_by_its_name() {
    for state in [
        "open",
        "yes",
        "begun",
        "done",
        "failed",
        "no",
        "ran_out",
        "taken_back",
        "stopped",
        "void",
    ] {
        let read: AskDto = frozen(with(ask(), "/state", state.into()));
        assert_ne!(read.state, AskState::Unknown);
    }
}

#[test]
fn what_is_sent_and_nothing_else() {
    frozen::<NewAsk>(new_ask());
    frozen::<AnswerAsk>(answer());
    frozen::<TakeAsk>(json!({ "run": A }));
    frozen::<AskResult>(json!({ "went": "done", "says": "secret" }));
    frozen::<AskResult>(json!({ "went": "failed" }));
    frozen::<TakeBackAsk>(json!({ "says": "secret" }));
    frozen::<TakeBackAsk>(json!({}));

    refused::<NewAsk>(with(new_ask(), "/answered_by", "everyone".into()));
    // The server says what the action is called.
    refused::<NewAsk>(with(new_ask(), "/action_title", "Send an order".into()));
    refused::<NewAsk>(with(new_ask(), "/undo/can", "maybe".into()));
    refused::<NewAsk>(with(new_ask(), "/exactly/type", "link".into()));
    refused::<NewAsk>(with(new_ask(), "/exactly/note", "hi".into()));
    refused::<AnswerAsk>(with(answer(), "/answer", "unknown".into()));
    refused::<AnswerAsk>(with(answer(), "/answer", "always".into()));
    refused::<AnswerAsk>(with(answer(), "/seen", "0F".repeat(32).into()));
    refused::<AnswerAsk>(with(answer(), "/seen", Value::Null));
    refused::<TakeAsk>(json!({}));
}

/// An app that can't read all of a card shows no buttons, and keeps the rest of the message.
#[test]
fn a_card_with_anything_newer_on_it_cant_be_answered() {
    for (pointer, newer) in [
        ("/card/format", json!(2)),
        ("/card/format", json!("1")),
        ("/card/does", json!("server")),
        ("/card/answered_by", json!("two_people")),
        ("/card/undo/can", json!("for_an_hour")),
        ("/card/undo/until", json!("2026-12-27T11:00:00Z")),
        ("/card/exactly/type", json!("time_out")),
        ("/card/exactly/more", json!("secret and one more thing")),
        ("/card/after/how", json!("schedule")),
        ("/card/after/times", json!(2)),
        ("/card/costs", json!("secret 40 euro")),
        ("/card/title", Value::Null),
        // Nothing newer, but no yes to it could count.
        ("/card/yeses", json!(2)),
        ("/card/title", json!("x".repeat(101))),
        ("/card/title", json!("\u{2800}")),
        ("/card/action", json!("Send an order")),
        ("/card/action", Value::Null),
        ("/card/action_title", Value::Null),
        ("/card", json!("a card of another kind, secret")),
    ] {
        let read: AskDto = frozen(with(ask(), pointer, newer));
        assert!(read.card.known().is_none(), "{pointer}");
        assert_eq!(read.state, AskState::Done);
    }
}

/// Beside the card, a newer value is one that this version doesn't know, and no yes.
#[test]
fn a_newer_state_or_answer_doesnt_lose_the_message() {
    let newer = with(ask(), "/state", "waits_for_one_more".into());
    let newer = with(newer, "/answer/answer", "yes_but".into());
    let newer = with(newer, "/asked_again", json!(true));
    let read: AskDto = serde_json::from_value(newer).unwrap();
    assert_eq!(read.state, AskState::Unknown);
    assert_eq!(read.answer.unwrap().answer, YesOrNo::Unknown);
    assert!(read.card.known().is_some());
}
