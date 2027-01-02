//! Golden fixtures for what works without signing in: what's shown to make it, and the list of it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{InstallationId, WebhookId, WorkspaceId};
use yapp_protocol::keys::*;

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
fn keys_dtos_match_golden() {
    let workspace_id = WorkspaceId::from_uuid(Uuid::from_u128(2));
    let made_at = datetime!(2026-12-28 09:15:00 UTC);
    check(
        "account_keys",
        &KeysResponse {
            bots: vec![
                BotKeyDto {
                    installation_id: InstallationId::from_uuid(Uuid::from_u128(21)),
                    workspace_id,
                    workspace: Some("Friends".into()),
                    name: "Thursday".into(),
                    agent: false,
                    made_at,
                    heard_at: Some(datetime!(2026-12-29 18:00:00 UTC)),
                    computer: Some("ADA-LAPTOP".into()),
                },
                BotKeyDto {
                    installation_id: InstallationId::from_uuid(Uuid::from_u128(22)),
                    workspace_id,
                    workspace: Some("Friends".into()),
                    name: "claude".into(),
                    agent: true,
                    made_at,
                    heard_at: None,
                    computer: Some("ATTIC".into()),
                },
            ],
            webhooks: vec![WebhookKeyDto {
                webhook_id: WebhookId::from_uuid(Uuid::from_u128(31)),
                workspace_id,
                workspace: None,
                name: "Deploys".into(),
                channel: None,
                made_at,
                last_used_at: None,
            }],
        },
    );
    let proof = Some(Proof {
        password: "an example".into(),
        code: Some("123456".into()),
    });
    check("proof_request", &ProofRequest { proof });
}

/// An app that doesn't ask sends nothing, and a newer one may say more.
#[test]
fn a_proof_may_be_missing() {
    for body in [json!({}), json!({ "later": 1 })] {
        let asked: ProofRequest = serde_json::from_value(body).unwrap();
        assert_eq!(asked.proof, None);
    }
}

#[test]
fn a_proof_never_appears_in_debug_output() {
    let proof = Proof {
        password: "hunter-two".into(),
        code: Some("123456".into()),
    };
    let shown = format!("{:?}", ProofRequest { proof: Some(proof) });
    assert!(
        !shown.contains("hunter") && !shown.contains("123456"),
        "{shown}"
    );
}
