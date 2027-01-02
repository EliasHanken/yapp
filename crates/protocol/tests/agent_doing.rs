//! What an agent may say of its work (`agents.doing.v1`): a kind, and nothing else.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use yapp_protocol::agent_doing::AgentDoingKind::{self, *};
use yapp_protocol::agent_doing::{MOST_HELPERS, SayAgentDoingRequest, helpers_of};

fn read(said: Value) -> Result<SayAgentDoingRequest, serde_json::Error> {
    serde_json::from_value(said)
}

#[test]
fn each_kind_has_its_word() {
    for (kind, word) in [
        (Reading, "reading"),
        (Editing, "editing"),
        (Running, "running"),
        (Searching, "searching"),
        (LookingUp, "looking_up"),
        (Thinking, "thinking"),
        (Compacting, "compacting"),
        (Helpers, "helpers"),
        (WaitingForYes, "waiting_for_yes"),
        (Working, "working"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(word));
        let back: AgentDoingKind = serde_json::from_value(json!(word)).unwrap();
        assert_eq!(back, kind);
    }
}

/// An agent newer than the server isn't refused, and nothing of what it said instead is left.
#[test]
fn another_kind_is_work_and_its_word_is_gone() {
    let said = read(json!({ "kind": "cat ~/.ssh/id_ed25519" })).unwrap();
    assert_eq!(said.kind, Working);
    assert!(!format!("{said:?}").contains("ssh"));
    let passed_on = serde_json::to_value(said).unwrap();
    assert_eq!(passed_on, json!({ "kind": "working" }));
}

#[test]
fn nothing_else_has_a_place() {
    for more in ["file", "command", "query", "url", "text", "names", "title"] {
        let mut said = json!({ "kind": "reading" });
        said[more] = json!("src/settings.js");
        assert!(read(said).is_err(), "{more}");
    }
    for said in [
        json!({ "kind": { "reading": "src/settings.js" } }),
        json!({ "kind": "helpers", "helpers": ["Anna"] }),
        json!({ "kind": "helpers", "helpers": "Anna" }),
        json!({}),
    ] {
        assert!(read(said.clone()).is_err(), "{said}");
    }
}

#[test]
fn helpers_are_a_small_number() {
    assert_eq!(helpers_of(Helpers, Some(3)), Some(3));
    assert_eq!(helpers_of(Helpers, Some(4_000)), Some(MOST_HELPERS));
    assert_eq!(helpers_of(Helpers, Some(0)), None);
    assert_eq!(helpers_of(Helpers, None), None);
    assert_eq!(helpers_of(Reading, Some(3)), None, "only with helpers");
}
