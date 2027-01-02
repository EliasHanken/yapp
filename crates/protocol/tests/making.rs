//! Golden fixtures for making your own (docs/plans/2026-12-23-app-panels.md, section 7): server,
//! app and the helper on someone's computer agree on this JSON.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, InstallationId, UserId};
use yapp_protocol::http::AuditAction;
use yapp_protocol::making::*;

fn maker() -> UserId {
    UserId::from_uuid(Uuid::from_u128(1))
}

fn installation() -> InstallationId {
    InstallationId::from_uuid(Uuid::from_u128(21))
}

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

#[test]
fn golden_making() {
    let link = LinkCodeDto {
        code: "K7QM-4M2B".into(),
        runs_out_at: datetime!(2026-12-25 20:52:00 UTC),
    };
    check(
        "make_panel_request",
        &MakePanelRequest {
            name: "Thursday".into(),
            bot: None,
            writes: true,
            proof: None,
        },
    );
    check(
        "make_panel_request_bot",
        &MakePanelRequest {
            name: "Printers".into(),
            bot: Some("Print room".into()),
            writes: false,
            proof: None,
        },
    );
    check(
        "made_panel_response",
        &MadePanelResponse {
            installation_id: installation(),
            panel_id: "panel".into(),
            link: link.clone(),
        },
    );
    let asked = |command: Option<&str>, writes| MakeBotRequest {
        name: "Plants".into(),
        command: command.map(Into::into),
        writes,
        proof: None,
    };
    check("make_bot_request", &asked(None, false));
    check("make_bot_request_all", &asked(Some("water"), true));
    let made = MadeBotResponse {
        installation_id: installation(),
        command: "plants".into(),
        link: link.clone(),
    };
    check("made_bot_response", &made);
    let bot = MadeBotDto {
        command: "plants".into(),
        trying: true,
        heard_at: Some(datetime!(2026-12-31 20:44:00 UTC)),
    };
    check("made_bot", &bot);
    let open = MadeBotDto {
        trying: false,
        heard_at: None,
        ..bot
    };
    check("made_bot_open", &open);
    check("link_code", &link);
    check(
        "app_link",
        &AppLinkDto {
            code_runs_out_at: Some(link.runs_out_at),
            computer: Some(LinkedComputerDto {
                name: "ADA-LAPTOP".into(),
                linked_at: datetime!(2026-12-25 20:44:00 UTC),
                sent_a_page: true,
            }),
            panel: Some(MadeWhereDto {
                channel_id: ChannelId::from_uuid(Uuid::from_u128(3)),
                panel_id: "panel".into(),
            }),
        },
    );
    check("app_link_none", &AppLinkDto::default());
    check("audit_actions_making", &[AuditAction::AppLinked]);
}

#[test]
fn golden_trade() {
    check(
        "trade_code_request",
        &TradeCodeRequest {
            code: "K7QM-4M2B".into(),
            computer: "ADA-LAPTOP".into(),
        },
    );
    check(
        "trade_code_response",
        &TradeCodeResponse {
            token: "yapp_b_example".into(),
            installation_id: installation(),
            name: "Thursday".into(),
            maker: maker(),
        },
    );
}

#[test]
fn a_plain_ask_is_short_and_secrets_dont_print() {
    let asked: MakePanelRequest = serde_json::from_value(json!({ "name": "Thursday" })).unwrap();
    assert!(!asked.writes);
    assert_eq!(
        serde_json::to_value(asked).unwrap(),
        json!({ "name": "Thursday" })
    );
    let trade = TradeCodeRequest {
        code: "K7QM-4M2B".into(),
        computer: "ADA-LAPTOP".into(),
    };
    assert!(!format!("{trade:?}").contains("K7QM"));
    let traded = TradeCodeResponse {
        token: "yapp_b_example".into(),
        installation_id: installation(),
        name: "Thursday".into(),
        maker: maker(),
    };
    assert!(!format!("{traded:?}").contains("yapp_b_"));
}
