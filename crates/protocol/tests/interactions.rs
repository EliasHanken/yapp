#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for commands, buttons and a select (M3 slice 5, ADR-0016 section 7).
//! Regenerate with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, ClientMessageId, InstallationId, InteractionId, MessageId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{MessageDto, UserDto};
use yapp_protocol::interactions::*;
use yapp_protocol::widgets::{KeyValueRow, WidgetNode};

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

/// Compare with the golden file, and check it reads back as the same value.
fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
    let back: T = serde_json::from_value(actual.clone()).unwrap();
    assert_eq!(&back, value, "{name} round-trips");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let mut text = serde_json::to_string_pretty(&actual).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        return;
    }
    let expected: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {name}")),
    )
    .unwrap();
    assert_eq!(actual, expected, "golden mismatch for {name}");
}

fn bot() -> UserDto {
    UserDto {
        id: UserId::from_uuid(uid(30)),
        username: "poll-bot".into(),
        display_name: "Poll".into(),
        avatar: None,
        bot: true,
    }
}

fn components() -> Vec<ComponentDto> {
    vec![
        ComponentDto::Button(ButtonDto {
            custom_id: "vote:pizza".into(),
            label: "Pizza".into(),
            style: ButtonStyle::Primary,
        }),
        ComponentDto::Button(ButtonDto {
            custom_id: "vote:sushi".into(),
            label: "Sushi".into(),
            style: ButtonStyle::Secondary,
        }),
        ComponentDto::Select(SelectDto {
            custom_id: "size".into(),
            placeholder: Some("How hungry?".into()),
            options: vec![
                SelectOptionDto {
                    value: "small".into(),
                    label: "A bit".into(),
                },
                SelectOptionDto {
                    value: "large".into(),
                    label: "Very".into(),
                },
            ],
        }),
    ]
}

fn bot_message() -> MessageDto {
    MessageDto {
        forum_post: None,
        forwarded: None,
        id: MessageId::from_uuid(uid(40)),
        channel_id: ChannelId::from_uuid(uid(10)),
        seq: None,
        author: bot(),
        client_message_id: ClientMessageId::from_uuid(uid(70)),
        body: "Only you can see this".into(),
        created_at: datetime!(2026-12-16 10:15:31 UTC),
        edited_at: None,
        deleted: false,
        rev: 0,
        attachments: Vec::new(),
        reply_to: None,
        reactions: None,
        gif: None,
        call: None,
        thread_root: None,
        thread_seq: None,
        thread: None,
        components: Vec::new(),
        poll: None,
        event: None,
        play: None,
        ask: None,
        silent: false,
        link_cards: None,
    }
}

#[test]
fn golden_interactions() {
    check("message_components", &components());
    // A quiet line rides along with the buttons (M3 slice 11).
    check(
        "message_components_with_note",
        &vec![
            ComponentDto::Note(NoteDto {
                text: "Rolled 3 times · earlier 12, 2".into(),
            }),
            ComponentDto::Button(ButtonDto {
                custom_id: "roll-again:2d6/3/7,12,2".into(),
                label: "Roll again".into(),
                style: ButtonStyle::Primary,
            }),
        ],
    );
    check(
        "commands_response",
        &CommandsResponse {
            commands: vec![CommandDto {
                installation_id: InstallationId::from_uuid(uid(21)),
                name: "poll".into(),
                description: "Start a poll".into(),
                usage: Some("<question> | <option> | <option>".into()),
                options: vec![],
                bot: bot(),
            }],
        },
    );
    check(
        "commands_response_with_options",
        &CommandsResponse {
            commands: vec![CommandDto {
                installation_id: InstallationId::from_uuid(uid(21)),
                name: "remind".into(),
                description: "Remind someone".into(),
                usage: Some("<who> <when> [what]".into()),
                options: vec![
                    CommandOptionDto {
                        name: "who".into(),
                        kind: OptionKindDto::Person,
                        required: true,
                        hint: None,
                        choices: vec![],
                    },
                    CommandOptionDto {
                        name: "size".into(),
                        kind: OptionKindDto::Choice,
                        required: false,
                        hint: Some("how big".into()),
                        choices: vec!["Small".into(), "Large".into()],
                    },
                ],
                bot: bot(),
            }],
        },
    );
    check(
        "interact_command_request",
        &InteractRequest::Command {
            installation_id: InstallationId::from_uuid(uid(21)),
            name: "poll".into(),
            text: "Lunch? | Pizza | Sushi".into(),
            options: vec![],
            utc_offset_minutes: 0,
        },
    );
    check(
        "interact_command_with_options_request",
        &InteractRequest::Command {
            installation_id: InstallationId::from_uuid(uid(21)),
            name: "remind".into(),
            text: String::new(),
            options: vec![
                OptionInputDto {
                    name: "who".into(),
                    value: "@bob".into(),
                },
                OptionInputDto {
                    name: "when".into(),
                    value: "tomorrow 9:00".into(),
                },
            ],
            utc_offset_minutes: 60,
        },
    );
    check(
        "interact_button_request",
        &InteractRequest::Button {
            message_id: MessageId::from_uuid(uid(40)),
            custom_id: "vote:pizza".into(),
        },
    );
    check(
        "interact_select_request",
        &InteractRequest::Select {
            message_id: MessageId::from_uuid(uid(40)),
            custom_id: "size".into(),
            value: "large".into(),
        },
    );
    check(
        "interact_response",
        &InteractResponse {
            interaction_id: InteractionId::from_uuid(uid(70)),
            expires_at: datetime!(2026-12-16 10:15:33 UTC),
        },
    );
    check(
        "bot_answer_request",
        &BotAnswerRequest {
            body: Some("Pizza wins".into()),
            components: components(),
            ephemeral: false,
            take_there: false,
            later: false,
        },
    );
    check(
        "bot_answer_ephemeral_request",
        &BotAnswerRequest {
            body: Some("You voted for pizza".into()),
            components: Vec::new(),
            ephemeral: true,
            take_there: false,
            later: false,
        },
    );
    check(
        "bot_answer_later_request",
        &BotAnswerRequest {
            later: true,
            ..BotAnswerRequest::default()
        },
    );
    check(
        "bot_answer_later_response",
        &BotAnswerResponse {
            message: None,
            expires_at: Some(datetime!(2026-12-16 10:17:30 UTC)),
        },
    );
    check("bot_answer_response", &BotAnswerResponse::default());
    check(
        "interaction_answered_frame",
        &ServerFrame::InteractionAnswered {
            interaction_id: InteractionId::from_uuid(uid(70)),
            take_there: None,
        },
    );
    check(
        "interaction_waiting_frame",
        &ServerFrame::InteractionWaiting {
            interaction_id: InteractionId::from_uuid(uid(70)),
            seconds: 120,
        },
    );
    check(
        "ephemeral_message_frame",
        &ServerFrame::EphemeralMessage(EphemeralMessage {
            interaction_id: InteractionId::from_uuid(uid(70)),
            message: bot_message(),
        }),
    );
}

#[test]
fn golden_outcomes() {
    let waiting = |at_work| InteractionOutcome::Waiting {
        seconds: 118,
        at_work,
    };
    check("interaction_outcome_waiting", &waiting(false));
    check("interaction_outcome_at_work", &waiting(true));
    check(
        "interaction_outcome_answered",
        &InteractionOutcome::Answered { message: None },
    );
    check(
        "interaction_outcome_answered_only_you",
        &InteractionOutcome::Answered {
            message: Some(Box::new(bot_message())),
        },
    );
    check(
        "interaction_outcome_not_answered",
        &InteractionOutcome::NotAnswered,
    );
    check("interaction_outcome_unknown", &InteractionOutcome::Unknown);
}

#[test]
fn the_new_frames_are_known() {
    for frame in [
        ServerFrame::InteractionAnswered {
            interaction_id: InteractionId::from_uuid(uid(70)),
            take_there: None,
        },
        ServerFrame::InteractionWaiting {
            interaction_id: InteractionId::from_uuid(uid(70)),
            seconds: 120,
        },
        ServerFrame::EphemeralMessage(EphemeralMessage {
            interaction_id: InteractionId::from_uuid(uid(70)),
            message: bot_message(),
        }),
    ] {
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
    }
}

#[test]
fn a_client_skips_component_kinds_and_styles_it_doesnt_know() {
    let read: Vec<ComponentDto> = serde_json::from_str(
        r#"[{"type":"slider","custom_id":"x","min":1},
            {"type":"button","custom_id":"a","label":"A","style":"glowing","glow":3}]"#,
    )
    .unwrap();
    assert_eq!(
        read,
        vec![
            ComponentDto::Unknown(json!({ "type": "slider", "custom_id": "x", "min": 1 })),
            ComponentDto::Button(ButtonDto {
                custom_id: "a".into(),
                label: "A".into(),
                style: ButtonStyle::Unknown,
            }),
        ]
    );
}

#[test]
fn a_person_can_only_send_the_interactions_there_are() {
    for bad in [
        r#"{"type":"button","message_id":"0190a000-0000-7000-8000-000000000001","custom_id":"a","extra":1}"#,
        r#"{"type":"widget","custom_id":"a"}"#,
        r#"{"type":"command","name":"poll"}"#,
    ] {
        assert!(
            serde_json::from_str::<InteractRequest>(bad).is_err(),
            "{bad} refused"
        );
    }
    assert!(
        serde_json::from_str::<BotAnswerRequest>(r#"{"body":"hi","public":true}"#).is_err(),
        "an answer has no fields but its own"
    );
}

/// Every node a card can hold but the plain ones a widget's golden already has.
fn card() -> ComponentDto {
    ComponentDto::Card(CardDto {
        content: vec![
            WidgetNode::Time {
                label: Some("Starts".into()),
                at: datetime!(2026-12-22 20:00 UTC),
            },
            WidgetNode::Progress {
                label: Some("Players".into()),
                value: 3,
                max: 5,
            },
            WidgetNode::KeyValue {
                rows: vec![KeyValueRow {
                    key: "Asked by".into(),
                    value: "Ada".into(),
                }],
            },
            WidgetNode::People {
                label: Some("In".into()),
                ids: vec![UserId::from_uuid(uid(1)), UserId::from_uuid(uid(2))],
            },
            WidgetNode::Channel {
                id: ChannelId::from_uuid(uid(11)),
            },
        ],
    })
}

#[test]
fn golden_card() {
    let mut with_buttons = vec![card()];
    with_buttons.extend(components());
    check("message_components_with_card", &with_buttons);
}

/// What an app from before `message_cards.v1` makes of a card: its own enum had no such
/// kind, as this one has no `hologram`. It keeps the buttons beside it.
#[test]
fn an_app_that_doesnt_know_a_component_keeps_the_buttons_beside_it() {
    let read: Vec<ComponentDto> = serde_json::from_str(
        r#"[{"type":"hologram","content":[{"type":"people","ids":["x"]}]},
            {"type":"button","custom_id":"in","label":"In"}]"#,
    )
    .unwrap();
    assert!(matches!(
        &read[..],
        [ComponentDto::Unknown(_), ComponentDto::Button(b)] if b.custom_id == "in"
    ));
}

#[test]
fn a_card_from_a_newer_server_shows_what_this_app_knows() {
    let read: ComponentDto = serde_json::from_str(
        r#"{"type":"card","colour":"red","content":[{"type":"hologram","points":[1]},
            {"type":"time","at":"2026-12-22T20:00:00Z","style":"short"}]}"#,
    )
    .unwrap();
    let ComponentDto::Card(card) = read else {
        panic!("a card")
    };
    assert_eq!(
        card.content,
        [
            WidgetNode::Unknown(json!({ "type": "hologram", "points": [1] })),
            WidgetNode::Time {
                label: None,
                at: datetime!(2026-12-22 20:00 UTC),
            }
        ]
    );
}

/// An app keeps what it was sent in its cache: once it's updated and knows the kind, it
/// shows it.
#[test]
fn a_kind_this_app_doesnt_know_is_written_back_as_it_came() {
    let sent = json!([
        { "type": "hologram", "size": 3, "content": [{ "type": "text" }] },
        { "type": "card", "content": [{ "type": "hologram", "points": [1, 2] }] },
    ]);
    let read: Vec<ComponentDto> = serde_json::from_value(sent.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), sent);
}

#[test]
fn a_kind_this_app_knows_is_still_read_strictly() {
    for broken in [
        r#"{"type":"button","label":"A"}"#,
        r#"{"type":"card","content":[{"type":"progress","value":1}]}"#,
        r#"{"label":"A"}"#,
    ] {
        assert!(
            serde_json::from_str::<ComponentDto>(broken).is_err(),
            "{broken}"
        );
    }
}
