#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for widgets (M3 slice 6, ADR-0016 section 8).
//! Regenerate with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, InstallationId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::UserDto;
use yapp_protocol::interactions::{ButtonStyle, InteractRequest};
use yapp_protocol::widgets::*;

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

fn content() -> Vec<WidgetNode> {
    vec![
        WidgetNode::Heading {
            text: "Lunch?".into(),
        },
        WidgetNode::Text {
            text: "Vote by noon.\nResults at one.".into(),
        },
        WidgetNode::List {
            items: vec![
                WidgetNode::Text {
                    text: "Pizza".into(),
                },
                WidgetNode::List {
                    items: vec![WidgetNode::Text {
                        text: "Margherita".into(),
                    }],
                },
            ],
        },
        WidgetNode::KeyValue {
            rows: vec![KeyValueRow {
                key: "Votes".into(),
                value: "12".into(),
            }],
        },
        WidgetNode::Progress {
            label: Some("Turnout".into()),
            value: 12,
            max: 20,
        },
        WidgetNode::Divider,
        WidgetNode::Button {
            custom_id: "vote:pizza".into(),
            label: "Pizza".into(),
            style: ButtonStyle::Primary,
        },
        WidgetNode::Button {
            custom_id: "close".into(),
            label: "Close poll".into(),
            style: ButtonStyle::Secondary,
        },
    ]
}

#[test]
fn golden_widgets() {
    check(
        "widget_set_request",
        &SetWidgetRequest { content: content() },
    );
    check(
        "widgets_response",
        &WidgetsResponse {
            widgets: vec![WidgetDto {
                installation_id: InstallationId::from_uuid(uid(20)),
                widget_id: "poll".into(),
                title: "Current poll".into(),
                bot: UserDto {
                    id: UserId::from_uuid(uid(30)),
                    username: "poll-bot".into(),
                    display_name: "Poll".into(),
                    avatar: None,
                    bot: true,
                },
                content: content(),
                rev: 3,
                updated_at: datetime!(2026-12-16 10:15:30 UTC),
            }],
        },
    );
    check(
        "interact_widget_button",
        &InteractRequest::WidgetButton {
            installation_id: InstallationId::from_uuid(uid(20)),
            widget_id: "poll".into(),
            custom_id: "vote:pizza".into(),
            row: None,
        },
    );
}

#[test]
fn the_widgets_frame_is_known() {
    let frame = ServerFrame::WidgetsChanged {
        channel_id: ChannelId::from_uuid(uid(10)),
    };
    let text = serde_json::to_string(&frame).unwrap();
    assert!(text.contains("widgets.changed"));
    assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
}

#[test]
fn a_client_skips_node_kinds_it_doesnt_know() {
    let read: Vec<WidgetNode> = serde_json::from_str(
        r#"[{"type":"hologram","points":[1,2]},{"type":"divider","thick":true},
            {"type":"text","text":"hi","color":"red"}]"#,
    )
    .unwrap();
    assert_eq!(
        read,
        vec![
            WidgetNode::Unknown(serde_json::json!({ "type": "hologram", "points": [1, 2] })),
            WidgetNode::Divider,
            WidgetNode::Text { text: "hi".into() }
        ]
    );
}

#[test]
fn a_bot_sets_content_and_nothing_else() {
    let refused = serde_json::from_str::<SetWidgetRequest>(
        r#"{"content":[],"html":"<script>alert(1)</script>"}"#,
    );
    assert!(refused.is_err());
}
