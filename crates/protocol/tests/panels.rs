#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for panels (docs/plans/2026-12-23-app-panels.md, section 3): server and
//! app are built against these.
//! Regenerate with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, DeliveryId, InstallationId, InteractionId, MessageId, UserId};
use yapp_protocol::bot::BotMemberDto;
use yapp_protocol::events::{EVENT_VERSION, Event, EventEnvelope};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ErrorBody, ErrorCode, ErrorDetail, UserDto};
use yapp_protocol::interactions::{
    BotAnswerRequest, ButtonStyle, InteractRequest, InteractionAction, InteractionData,
};
use yapp_protocol::panels::*;
use yapp_protocol::widgets::WidgetNode;

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn channel() -> ChannelId {
    ChannelId::from_uuid(uid(10))
}

fn installation() -> InstallationId {
    InstallationId::from_uuid(uid(20))
}

fn person(n: u128) -> UserId {
    UserId::from_uuid(uid(n))
}

fn bot() -> UserDto {
    UserDto {
        id: person(30),
        username: "thursday".into(),
        display_name: "Team sheet".into(),
        avatar: None,
        bot: true,
    }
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
    let expected: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {name}")),
    )
    .unwrap();
    assert_eq!(actual, expected, "golden mismatch for {name}");
}

/// One row with everything, one with only a person, one that says it doesn't know.
fn content() -> Vec<WidgetNode> {
    vec![
        WidgetNode::Heading {
            text: "Thursday".into(),
        },
        WidgetNode::Rows {
            rows: vec![
                PanelRow {
                    lead: Some("1".into()),
                    icon: Some(RowIcon::Car),
                    person: Some(person(1)),
                    title: Some("Ada drives".into()),
                    note: Some("From the station".into()),
                    value: Some("3 of 4".into()),
                    value_note: Some("leaves".into()),
                    at: Some(datetime!(2026-12-24 17:30 UTC)),
                    tone: Some(RowTone::Good),
                    bar: Some(75),
                    button: Some(RowButton {
                        custom_id: "in".into(),
                        label: "Ride along".into(),
                        style: ButtonStyle::Primary,
                        on: vec![person(2), person(3)],
                    }),
                    ..PanelRow::new("lift-1")
                },
                PanelRow {
                    person: Some(person(2)),
                    ..PanelRow::new("bo")
                },
                PanelRow {
                    title: Some("Pitch".into()),
                    tone: Some(RowTone::Unsure),
                    button: Some(RowButton {
                        custom_id: "ask".into(),
                        label: "Ask".into(),
                        style: ButtonStyle::Secondary,
                        on: Vec::new(),
                    }),
                    ..PanelRow::new("pitch")
                },
            ],
        },
    ]
}

#[test]
fn golden_what_a_bot_sends_and_gets() {
    check(
        "bot_panels_response",
        &BotPanelsResponse {
            panels: vec![BotPanelDto {
                channel_id: channel(),
                panel_id: "thursday".into(),
                state: PanelState::Trying,
                rev: 41,
            }],
        },
    );
    check(
        "panel_set_request",
        &SetPanelRequest {
            content: content(),
            fresh_for: Some(180),
        },
    );
    check(
        "panel_set_response",
        &SetPanelResponse {
            rev: 42,
            changed: true,
            mended: vec![PageProblem {
                at: "content[1].rows[0].title".into(),
                what: "This held characters nobody can see.".into(),
                fix: "We took them out.".into(),
            }],
        },
    );
    check(
        "panel_set_response_nothing_new",
        &SetPanelResponse {
            rev: 42,
            changed: false,
            mended: Vec::new(),
        },
    );
    check("panel_clear_response", &ClearPanelResponse { rev: 43 });
    check(
        "error_invalid_page",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::InvalidPage,
                message: "1 thing on this page needs a change".into(),
                limit: None,
                user_id: None,
                problems: vec![PageProblem {
                    at: "content[2].rows[0].colour".into(),
                    what: "There is no field `colour` here.".into(),
                    fix: "Did you mean `tone`?".into(),
                }],
            },
        },
    );
}

#[test]
fn golden_what_people_see() {
    check(
        "panels_response",
        &PanelsResponse {
            panels: vec![
                PanelDto {
                    installation_id: installation(),
                    panel_id: "thursday".into(),
                    title: "Thursday".into(),
                    bot: bot(),
                    state: PanelState::Shown,
                    why: None,
                    rev: 42,
                    added_by: Some(person(1)),
                    quiet_since: None,
                },
                PanelDto {
                    installation_id: installation(),
                    panel_id: "lifts".into(),
                    title: "Lifts".into(),
                    bot: bot(),
                    state: PanelState::Trying,
                    why: Some(PanelGone::Stopped),
                    rev: 7,
                    added_by: None,
                    quiet_since: Some(datetime!(2026-12-24 20:41 UTC)),
                },
            ],
        },
    );
    check(
        "available_panels_response",
        &AvailablePanelsResponse {
            panels: vec![AvailablePanelDto {
                installation_id: installation(),
                panel_id: "lifts".into(),
                title: "Lifts".into(),
                bot: bot(),
                bot_reads: true,
            }],
            left: 3,
        },
    );
    check(
        "panel_page",
        &PanelAnswer::Page {
            rev: 42,
            content: content(),
            changed_at: datetime!(2026-12-24 20:40 UTC),
            sent_at: datetime!(2026-12-24 20:41 UTC),
            quiet_since: Some(datetime!(2026-12-24 20:44 UTC)),
        },
    );
    check(
        "panel_unchanged",
        &PanelAnswer::Unchanged {
            rev: 42,
            sent_at: datetime!(2026-12-24 20:42 UTC),
            quiet_since: None,
        },
    );
    check("panel_nothing", &PanelAnswer::Nothing { rev: 43 });
    check(
        "add_panel_request",
        &AddPanelRequest {
            installation_id: installation(),
            panel_id: "thursday".into(),
            state: PanelState::Trying,
        },
    );
    check(
        "change_panel_request",
        &ChangePanelRequest {
            state: PanelState::Shown,
        },
    );
}

#[test]
fn golden_presses_answers_and_events() {
    check(
        "interact_panel_button",
        &InteractRequest::WidgetButton {
            installation_id: installation(),
            widget_id: "thursday".into(),
            custom_id: "in".into(),
            row: Some("lift-1".into()),
        },
    );
    check(
        "bot_answer_take_there_request",
        &BotAnswerRequest {
            body: Some("Who wants a lift?".into()),
            take_there: true,
            ..Default::default()
        },
    );
    let event = |event| EventEnvelope {
        delivery_id: DeliveryId::from_uuid(uid(40)),
        event,
        version: EVENT_VERSION,
        app_id: yapp_domain::AppId::from_uuid(uid(41)),
        installation_id: installation(),
        workspace_id: yapp_domain::WorkspaceId::from_uuid(uid(42)),
        occurred_at: datetime!(2026-12-24 20:41 UTC),
    };
    let panel = PanelEventData {
        channel_id: channel(),
        panel_id: "thursday".into(),
    };
    let press = InteractionData {
        interaction_id: InteractionId::from_uuid(uid(50)),
        channel_id: channel(),
        user: BotMemberDto {
            id: person(1),
            username: "ada".into(),
            display_name: "Ada".into(),
            avatar: None,
            bot: false,
        },
        expires_at: datetime!(2026-12-24 20:41:03 UTC),
        action: InteractionAction::WidgetButton {
            widget_id: "thursday".into(),
            custom_id: "in".into(),
            row: Some("lift-1".into()),
        },
    };
    check(
        "event_panel_added",
        &event(Event::PanelAdded(panel.clone())),
    );
    check("event_panel_removed", &event(Event::PanelRemoved(panel)));
    check("event_panel_button", &event(Event::Interaction(press)));
}

#[test]
fn golden_panel_frames() {
    let frames = [
        (
            "frame_panels_changed",
            ServerFrame::PanelsChanged {
                channel_id: channel(),
                went: vec![PanelWent {
                    installation_id: installation(),
                    panel_id: "thursday".into(),
                    why: PanelGone::BotLeft,
                }],
            },
        ),
        (
            "frame_panels_changed_none_went",
            ServerFrame::PanelsChanged {
                channel_id: channel(),
                went: Vec::new(),
            },
        ),
        (
            "frame_panel_changed",
            ServerFrame::PanelChanged {
                channel_id: channel(),
                installation_id: installation(),
                panel_id: "thursday".into(),
                rev: 42,
            },
        ),
        (
            "frame_interaction_answered_take_there",
            ServerFrame::InteractionAnswered {
                interaction_id: InteractionId::from_uuid(uid(50)),
                take_there: Some(MessageId::from_uuid(uid(60))),
            },
        ),
    ];
    for (name, frame) in frames {
        check(name, &frame);
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame), "{name}");
    }
}

/// Lists that will grow: a word this app doesn't know never costs it the page.
#[test]
fn a_newer_servers_words_dont_close_the_page() {
    let mut page = serde_json::to_value(PanelAnswer::Page {
        rev: 1,
        content: content(),
        changed_at: datetime!(2026-12-24 20:40 UTC),
        sent_at: datetime!(2026-12-24 20:41 UTC),
        quiet_since: None,
    })
    .unwrap();
    let row = page.pointer_mut("/content/1/rows/0").unwrap();
    row["icon"] = json!("rocket");
    row["tone"] = json!("on_fire");
    row["button"]["style"] = json!("glowing");
    row["sparkline"] = json!([1, 2, 3]);
    let block = json!({ "type": "chart", "points": [1, 2] });
    page["content"][0] = block.clone();
    let PanelAnswer::Page { content, .. } = serde_json::from_value(page).unwrap() else {
        panic!("still a page")
    };
    assert_eq!(content[0], WidgetNode::Unknown(block));
    let WidgetNode::Rows { rows } = &content[1] else {
        panic!("still rows")
    };
    assert_eq!(rows[0].icon, Some(RowIcon::Unknown));
    assert_eq!(rows[0].tone, Some(RowTone::Unknown));
    assert_eq!(rows[0].button.as_ref().unwrap().style, ButtonStyle::Unknown);
    assert_eq!(rows[0].title.as_deref(), Some("Ada drives"));

    let read = |v: Value| serde_json::from_value::<PanelAnswer>(v).unwrap();
    assert_eq!(
        read(json!({ "type": "moved", "to": 3 })),
        PanelAnswer::Unknown
    );
    let state: PanelState = serde_json::from_value(json!("asleep")).unwrap();
    assert_eq!(state, PanelState::Unknown);
    let why: PanelGone = serde_json::from_value(json!("eaten")).unwrap();
    assert_eq!(why, PanelGone::Unknown);
}

#[test]
fn a_page_with_a_block_from_the_future_is_kept_as_it_came() {
    let page = json!([{ "type": "chart", "points": [1, 2] }, { "type": "divider" }]);
    let read: Vec<WidgetNode> = serde_json::from_value(page.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), page);
}

#[test]
fn requests_stay_strict() {
    let add = |state: &str| {
        serde_json::from_value::<AddPanelRequest>(json!({
            "installation_id": installation(), "panel_id": "thursday", "state": state
        }))
    };
    assert!(add("shown").is_ok());
    assert!(add("asleep").is_err());
    let change = |v| serde_json::from_value::<ChangePanelRequest>(v);
    assert!(change(json!({ "state": "asleep" })).is_err());
    assert!(change(json!({ "state": "shown", "for": "everyone" })).is_err());
}

/// Today's widget buttons, answers and frames read and write as before.
#[test]
fn what_was_there_is_as_it_was() {
    let press = json!({
        "type": "widget_button", "installation_id": installation(),
        "widget_id": "poll", "custom_id": "vote"
    });
    let read: InteractRequest = serde_json::from_value(press.clone()).unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), press);
    let answered = json!({ "t": "interaction.answered", "d": {
        "interaction_id": InteractionId::from_uuid(uid(50))
    } });
    let read = ServerFrame::decode(&answered.to_string()).unwrap().unwrap();
    assert_eq!(serde_json::to_value(read).unwrap(), answered);
    assert!(BotAnswerRequest::default().is_bare());
}

/// 1a gives the feature its name. The server lists it when it has the routes.
#[test]
fn nobody_says_they_speak_panels_yet() {
    use yapp_protocol::version::{FEATURES, PANELS};
    assert_eq!(PANELS, "panels.v1");
    assert!(!FEATURES.contains(&PANELS));
}
