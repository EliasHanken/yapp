#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Lines that come live (docs/plans/2026-12-25-lines-and-charts.md, section 3): how they're
//! asked for, sent and told of. Regenerate the golden files with
//! `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use uuid::Uuid;
use yapp_domain::{ChannelId, InstallationId, UserId};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::lines::{Line, LineMark};
use yapp_protocol::live_lines::{LinesAnswer, LinesPart, OpenLinesRequest, SendLinesRequest};

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_none() {
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("no golden {name}"));
        let expected: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(actual, expected, "golden mismatch for {name}");
    } else {
        let mut text = serde_json::to_string_pretty(&actual).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
    }
    let back: T = serde_json::from_value(actual).unwrap();
    assert_eq!(&back, value, "{name} round-trips");
}

fn part() -> LinesPart {
    LinesPart {
        first: 1_241,
        skipped: 40,
        lines: vec![
            Line::plain("20:41:07 Mira joined"),
            Line {
                mark: Some(LineMark::Bad),
                ..Line::plain("20:41:09 Can't keep up")
            },
        ],
    }
}

#[test]
fn golden_what_apps_ask_and_hear() {
    let watching = vec![UserId::from_uuid(uid(1)), UserId::from_uuid(uid(2))];
    let answer = LinesAnswer::Live {
        run: 1_766_700_000_123,
        parts: vec![part()],
        watching: watching.clone(),
        watching_rev: 1_766_700_000_042,
    };
    check("live_lines_answer", &answer);
    check("live_lines_not_for_you", &LinesAnswer::NotForYou);
    check("live_lines_full", &LinesAnswer::Full);
    check(
        "live_lines_open_request",
        &OpenLinesRequest { everyone: true },
    );
    let (channel_id, installation_id) = (
        ChannelId::from_uuid(uid(5)),
        InstallationId::from_uuid(uid(21)),
    );
    let lines = ServerFrame::PanelLines {
        channel_id,
        installation_id,
        panel_id: "minecraft".into(),
        sheet: "log".into(),
        run: 1_766_700_000_123,
        part: part(),
        watching_rev: 1_766_700_000_042,
    };
    let watching = ServerFrame::PanelWatching {
        channel_id,
        installation_id,
        panel_id: "minecraft".into(),
        sheet: "log".into(),
        watching,
        watching_rev: 1_766_700_000_042,
    };
    for (name, frame) in [
        ("frame_panel_lines", lines),
        ("frame_panel_watching", watching),
    ] {
        check(name, &frame);
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
    }
}

#[test]
fn golden_what_a_bot_hears_and_sends() {
    check(
        "bot_gateway_watching",
        &BotServerFrame::Watching {
            channel_id: ChannelId::from_uuid(uid(5)),
            panel_id: "minecraft".into(),
            sheet: "log".into(),
            on: true,
        },
    );
    check(
        "live_lines_send_request",
        &SendLinesRequest {
            start: true,
            skipped: 1_200,
            lines: part().lines,
        },
    );
    let plain: SendLinesRequest = serde_json::from_value(json!({ "lines": ["ready"] })).unwrap();
    assert_eq!((plain.start, plain.skipped), (false, 0));
    assert_eq!(
        serde_json::to_value(plain).unwrap(),
        json!({ "lines": ["ready"] })
    );
}

#[test]
fn an_answer_of_a_newer_server_is_one_we_dont_know() {
    let read = |v| serde_json::from_value::<LinesAnswer>(v).unwrap();
    assert_eq!(read(json!({ "state": "later" })), LinesAnswer::Unknown);
}
