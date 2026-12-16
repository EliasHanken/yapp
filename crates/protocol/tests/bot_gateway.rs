#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for the bot gateway's frames (M3 slice 4b, ADR-0016 section 6).
//! Regenerate with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{AppId, DeliveryId, InstallationId, WorkspaceId};
use yapp_protocol::bot_gateway::{BotClientFrame, BotServerFrame};
use yapp_protocol::events::{AppInstalledData, EVENT_VERSION, Event, EventEnvelope};

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_none() {
        let expected: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {name}")),
        )
        .unwrap();
        assert_eq!(actual, expected, "golden mismatch for {name}");
    } else {
        let mut text = serde_json::to_string_pretty(&actual).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
    }
    let back: T = serde_json::from_value(actual).unwrap();
    assert_eq!(&back, value, "{name} round-trips");
}

#[test]
fn golden_frames() {
    check(
        "bot_gateway_hello",
        &BotClientFrame::Hello {
            token: "yapp_bot_not-a-real-token".into(),
        },
    );
    check(
        "bot_gateway_ack",
        &BotClientFrame::Ack {
            delivery_id: DeliveryId::from_uuid(uid(60)),
        },
    );
    check(
        "bot_gateway_ready",
        &BotServerFrame::Ready {
            installation_id: InstallationId::from_uuid(uid(21)),
            app_id: AppId::from_uuid(uid(22)),
            workspace_id: WorkspaceId::from_uuid(uid(2)),
        },
    );
    check(
        "bot_gateway_event",
        &BotServerFrame::Event {
            event: Box::new(EventEnvelope {
                delivery_id: DeliveryId::from_uuid(uid(60)),
                event: Event::AppInstalled(AppInstalledData {
                    version: "1.0.0".into(),
                    scopes: vec!["messages:read".into()],
                }),
                version: EVENT_VERSION,
                app_id: AppId::from_uuid(uid(22)),
                installation_id: InstallationId::from_uuid(uid(21)),
                workspace_id: WorkspaceId::from_uuid(uid(2)),
                occurred_at: datetime!(2026-12-16 10:15:30.123 UTC),
            }),
        },
    );
}

#[test]
fn a_hello_never_shows_its_token_in_debug_output() {
    let hello = BotClientFrame::Hello {
        token: "yapp_bot_secret".into(),
    };
    assert!(!format!("{hello:?}").contains("secret"));
}

#[test]
fn anything_else_from_a_bot_is_refused() {
    for text in [
        r#"{"type":"subscribe"}"#,
        r#"{"type":"ack"}"#,
        r#"{"type":"ack","delivery_id":"nope"}"#,
        "not json",
    ] {
        assert!(BotClientFrame::decode(text).is_err(), "{text}");
    }
}
