//! A card that asks for a yes (`asks.v1`) as it goes over the wire, frozen. What its fingerprint
//! is made of is frozen in `ask_cards.txt`.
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

#[test]
fn a_card_as_it_goes_over_the_wire() {
    let read: AskCard = frozen(card());
    assert!(read.known().unwrap().fingerprint().is_ok());
    frozen::<AskCardDto>(card());
    // What isn't there is left out.
    let least: AskCard = frozen(json!({
        "format": 1, "ask_id": A, "channel_id": B, "bot": A, "bot_name": "Shopkeeper",
        "does": "bot", "action": "order", "action_title": "Send a secret", "title": "Restart?", "exactly": { "type": "text", "text": "it" },
        "undo": { "can": "unknown" }, "until": "2026-12-27T11:00:00Z",
        "answered_by": "admins", "yeses": 1, "after": { "how": "press", "user": B },
    }));
    assert!(least.known().unwrap().fingerprint().is_ok());
}

/// An app that can't read all of a card shows no buttons, and keeps the rest of the message.
#[test]
fn a_card_with_anything_newer_on_it_cant_be_answered() {
    for (pointer, newer) in [
        ("/format", json!(2)),
        ("/format", json!("1")),
        ("/does", json!("server")),
        ("/answered_by", json!("two_people")),
        ("/undo/can", json!("for_an_hour")),
        ("/undo/until", json!("2026-12-27T11:00:00Z")),
        ("/exactly/type", json!("time_out")),
        ("/exactly/more", json!("secret and one more thing")),
        ("/after/how", json!("schedule")),
        ("/after/times", json!(2)),
        ("/costs", json!("secret 40 euro")),
        ("/title", Value::Null),
        // Nothing newer, but no yes to it could count.
        ("/yeses", json!(2)),
        ("/title", json!("x".repeat(101))),
        ("/title", json!("\u{2800}")),
        ("/action", json!("Send an order")),
        ("/action", Value::Null),
        ("/action_title", Value::Null),
    ] {
        let read: AskCard = frozen(with(card(), pointer, newer));
        assert!(read.known().is_none(), "{pointer}");
    }
    let another_kind: AskCard = frozen(json!("a card of another kind, secret"));
    assert!(another_kind.known().is_none());
}
