#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for the apps API (M3 slice 2, ADR-0016). Regenerate with
//! `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::json;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{AppId, GameId, GameLabel, InstallationId, UserId, WorkspaceId};
use yapp_protocol::apps::*;
use yapp_protocol::http::{AuditAction, ErrorCode, RateLimitKind, UserDto};
use yapp_protocol::keys::Proof;

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn check<T: Serialize>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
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
        id: UserId::from_uuid(uid(20)),
        username: "poll-bot".into(),
        display_name: "Poll".into(),
        avatar: None,
        bot: true,
    }
}

fn manifest() -> serde_json::Value {
    json!({"manifest": 1, "id": "com.example.poll", "name": "Poll", "version": "1.0.0",
           "host_api": "^1", "scopes": ["messages:read"]})
}

fn installation() -> InstallationDto {
    InstallationDto {
        id: InstallationId::from_uuid(uid(21)),
        app_id: AppId::from_uuid(uid(22)),
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        bot: bot(),
        manifest: manifest(),
        version: "1.0.0".into(),
        scopes: vec!["messages:read".into()],
        enabled: true,
        killed: false,
        paused: false,
        pending_upgrade: Some(PendingUpgradeDto {
            version: "2.0.0".into(),
            scopes: vec!["members:read".into(), "messages:read".into()],
            actions: Vec::new(),
            needs_newer_server: false,
        }),
        installed_at: datetime!(2026-12-16 10:00:00 UTC),
        last_delivery: Some(DeliveryDto {
            at: datetime!(2026-12-16 11:00:00 UTC),
            error: Some("HTTP 500".into()),
        }),
        needs_newer_server: false,
        official: false,
        made_by: None,
        needs_token: false,
        sends_to: None,
        games: Vec::new(),
    }
}

/// What the app asks people a yes for goes with the version that waits. Without any it isn't
/// there, as from a server that doesn't know of it.
#[test]
fn a_waiting_version_says_what_it_asks_a_yes_for() {
    let mut waiting = installation().pending_upgrade.unwrap();
    assert!(!json!(waiting).as_object().unwrap().contains_key("actions"));
    waiting.actions = vec![AppActionDto {
        id: "order".into(),
        title: "Send an order".into(),
    }];
    let wire = json!({
        "version": "2.0.0", "scopes": ["members:read", "messages:read"],
        "actions": [{ "id": "order", "title": "Send an order" }],
    });
    assert_eq!(json!(waiting), wire);
    assert_eq!(
        serde_json::from_value::<PendingUpgradeDto>(wire).unwrap(),
        waiting
    );
    waiting.needs_newer_server = true;
    assert_eq!(json!(waiting)["needs_newer_server"], true);
}

/// An approval names what the admin saw the app ask a yes for. Without any it's as it always was,
/// which a server from before them takes too.
#[test]
fn an_approval_names_the_actions() {
    let wire = json!({
        "app_id": uid(22), "version": "1.0.0", "scopes": ["asks", "messages:write"],
        "actions": [{ "id": "order", "title": "Send an order" }],
    });
    let mut request: InstallAppRequest = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(request.approval.actions[0].title, "Send an order");
    assert_eq!(json!(request), wire);
    request.approval.actions.clear();
    let old = json!(request);
    assert!(!old.as_object().unwrap().contains_key("actions"));
    assert_eq!(
        serde_json::from_value::<InstallAppRequest>(old).unwrap(),
        request
    );
}

#[test]
fn an_app_without_a_token_says_so_and_no_other_says_anything() {
    let mut app = installation();
    assert_eq!(serde_json::to_value(&app).unwrap().get("needs_token"), None);
    app.needs_token = true;
    app.sends_to = Some("bots.example.com".into());
    app.games = vec![AppGameDto {
        id: GameId::from_uuid(Uuid::from_u128(0x01900000_0000_7000_8000_000000000031)),
        name: GameLabel::parse("Lantern").unwrap(),
    }];
    check("app_installation_needs_token", &app);
}

#[test]
fn golden_apps() {
    check(
        "app_manifest_upload",
        &ManifestUpload {
            manifest: "manifest = 1\nid = \"com.example.poll\"\n".into(),
        },
    );
    let app = AppDto {
        id: AppId::from_uuid(uid(22)),
        manifest: manifest(),
        killed: false,
        paused: false,
        shared: false,
        developer: None,
    };
    check(
        "app_register_response",
        &RegisterAppResponse {
            app: app.clone(),
            webhook_secret: "yapp_whsec_example".into(),
        },
    );
    check("app_list_response", &ListAppsResponse { apps: vec![app] });
    check("app_set_killed_request", &SetKilledRequest { killed: true });
    check(
        "app_install_request",
        &InstallAppRequest {
            app_id: AppId::from_uuid(uid(22)),
            approval: Approval {
                version: "1.0.0".into(),
                scopes: vec!["messages:read".into()],
                actions: Vec::new(),
            },
            proof: None,
        },
    );
    check(
        "app_install_response",
        &InstallAppResponse {
            installation: installation(),
            token: "yapp_b_example".into(),
        },
    );
    check(
        "app_installations_response",
        &ListInstallationsResponse {
            installations: vec![installation()],
        },
    );
    check(
        "app_bot_token_response",
        &BotTokenResponse {
            token: "yapp_b_example".into(),
        },
    );
    check(
        "app_bot_self",
        &BotSelfDto {
            user: bot(),
            installation_id: InstallationId::from_uuid(uid(21)),
            app_id: AppId::from_uuid(uid(22)),
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            version: "1.0.0".into(),
            scopes: vec!["messages:read".into()],
            features: Vec::new(),
            owner: None,
        },
    );
    check(
        "app_bot_self_agent",
        &BotSelfDto {
            user: bot(),
            installation_id: InstallationId::from_uuid(uid(21)),
            app_id: AppId::from_uuid(uid(22)),
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            version: "1.0.0".into(),
            scopes: vec!["docs:read".into()],
            features: Vec::new(),
            owner: Some(UserDto {
                id: UserId::from_uuid(uid(1)),
                username: "ada".into(),
                display_name: "Ada".into(),
                avatar: None,
                bot: false,
            }),
        },
    );
}

#[test]
fn a_bot_hears_what_its_server_can_do_and_an_older_server_says_nothing() {
    let golden = include_str!("golden/app_bot_self.json");
    let old: BotSelfDto = serde_json::from_str(golden).unwrap();
    assert!(old.features.is_empty());
    let mut newer = serde_json::to_value(&old).unwrap();
    newer["features"] = serde_json::json!(["message_cards.v1", "later.v9"]);
    let newer: BotSelfDto = serde_json::from_value(newer).unwrap();
    assert_eq!(newer.features, ["message_cards.v1", "later.v9"]);
}

#[test]
fn what_members_see_of_a_workspace_s_apps() {
    check(
        "workspace_apps_response",
        &WorkspaceAppsResponse {
            apps: vec![WorkspaceAppDto {
                app_id: Some(AppId::from_uuid(uid(0x16))),
                bot: bot(),
                name: "Poll".into(),
                description: Some("Quick polls".into()),
                added_by: Some(UserDto {
                    id: UserId::from_uuid(uid(1)),
                    username: "alice".into(),
                    display_name: "Alice".into(),
                    avatar: None,
                    bot: false,
                }),
                added_at: datetime!(2026-12-16 10:00 UTC),
                commands: vec![AppCommandDto {
                    name: "poll".into(),
                    description: "Start a poll".into(),
                    options: vec![],
                }],
                scopes: vec!["commands".into(), "messages:write".into()],
                official: false,
                made_by_you: false,
            }],
            official_bots: vec![UserId::from_uuid(uid(0x15))],
        },
    );
    // Nothing optional is sent when it's empty.
    let bare = serde_json::to_value(WorkspaceAppDto {
        app_id: None,
        bot: bot(),
        name: "Poll".into(),
        description: None,
        added_by: None,
        added_at: datetime!(2026-12-16 10:00 UTC),
        commands: vec![],
        scopes: vec![],
        official: false,
        made_by_you: false,
    })
    .unwrap();
    for absent in ["app_id", "description", "added_by", "commands", "official"] {
        assert!(bare.get(absent).is_none(), "{absent}");
    }
}

#[test]
fn a_webhook_address_is_a_string_or_null() {
    check(
        "app_webhook",
        &WebhookDto {
            url: Some("https://bot.example.com/yapp".into()),
        },
    );
    let cleared: SetWebhookRequest = serde_json::from_value(json!({ "url": null })).unwrap();
    assert_eq!((cleared.url, cleared.proof), (None, None));
    check(
        "set_app_webhook_request",
        &SetWebhookRequest {
            url: Some("https://bot.example.com/yapp".into()),
            proof: Some(Proof {
                password: "correct horse battery".into(),
                code: None,
            }),
        },
    );
}

#[test]
fn the_new_error_codes_have_their_names() {
    for (code, name) in [
        (ErrorCode::InvalidManifest, "invalid_manifest"),
        (ErrorCode::AppIdTaken, "app_id_taken"),
        (ErrorCode::ManifestChanged, "manifest_changed"),
        (ErrorCode::AppKilled, "app_killed"),
        (ErrorCode::AppPaused, "app_paused"),
        (ErrorCode::AppDisabled, "app_disabled"),
        (ErrorCode::UninstallApp, "uninstall_app"),
        (ErrorCode::AppInstalled, "app_installed"),
    ] {
        assert_eq!(serde_json::to_value(code).unwrap(), json!(name));
    }
}

#[test]
fn an_install_request_refuses_unknown_fields() {
    let id = AppId::from_uuid(uid(22));
    let ok = json!({"app_id": id, "version": "1.0.0", "scopes": []});
    assert!(serde_json::from_value::<InstallAppRequest>(ok).is_ok());
    let extra = json!({"app_id": id, "version": "1.0.0", "scopes": [], "admin": true});
    assert!(serde_json::from_value::<InstallAppRequest>(extra).is_err());
}

#[test]
fn tokens_and_secrets_never_appear_in_debug_output() {
    let registered = RegisterAppResponse {
        app: AppDto {
            id: AppId::from_uuid(uid(22)),
            manifest: manifest(),
            killed: false,
            paused: false,
            shared: false,
            developer: None,
        },
        webhook_secret: "yapp_whsec_hidden".into(),
    };
    let installed = InstallAppResponse {
        installation: installation(),
        token: "yapp_b_hidden1".into(),
    };
    let rotated = BotTokenResponse {
        token: "yapp_b_hidden2".into(),
    };
    let all = format!("{registered:?} {installed:?} {rotated:?}");
    for secret in ["yapp_whsec_hidden", "yapp_b_hidden1", "yapp_b_hidden2"] {
        assert!(!all.contains(secret), "{secret} leaked: {all}");
    }
    assert!(all.contains("poll-bot"));
}

/// Connect slice 1: a shared, paused app as an admin reviewing it sees it (with who made
/// it), the developer's change, and the new audit actions and limit kind.
#[test]
fn open_registration_types_are_frozen() {
    check(
        "app_review",
        &AppDto {
            id: AppId::from_uuid(uid(22)),
            manifest: manifest(),
            killed: false,
            paused: true,
            shared: true,
            developer: Some(UserDto {
                id: UserId::from_uuid(uid(3)),
                username: "bob".into(),
                display_name: "Bob".into(),
                avatar: None,
                bot: false,
            }),
        },
    );
    check(
        "app_update_request",
        &UpdateAppRequest {
            paused: Some(true),
            shared: Some(false),
        },
    );
    let only_shared: UpdateAppRequest = serde_json::from_value(json!({"shared": true})).unwrap();
    assert_eq!(only_shared.paused, None);
    assert!(
        serde_json::from_value::<UpdateAppRequest>(json!({"killed": false})).is_err(),
        "the kill isn't the developer's"
    );
    // An older server's app: neither paused nor shared, nobody named.
    let older: AppDto =
        serde_json::from_value(json!({"id": AppId::from_uuid(uid(22)), "manifest": manifest()}))
            .unwrap();
    assert!(!older.paused && !older.shared && older.developer.is_none());
    for (action, name) in [
        (AuditAction::AppPaused, "app_paused"),
        (AuditAction::AppResumed, "app_resumed"),
    ] {
        assert_eq!(serde_json::to_value(action).unwrap(), json!(name));
    }
    assert_eq!(
        serde_json::to_value(RateLimitKind::Apps).unwrap(),
        json!("apps")
    );
}

#[test]
fn developer_page_types_are_frozen() {
    let secret = WebhookSecretResponse {
        webhook_secret: "yapp_whsec_example".into(),
        previous_until: datetime!(2026-12-21 10:00 UTC),
    };
    check("app_webhook_secret_response", &secret);
    assert!(
        !format!("{secret:?}").contains("yapp_whsec_example"),
        "a secret never shows in Debug"
    );
    check(
        "app_developer_installations",
        &DeveloperInstallationsResponse {
            installations: vec![
                DeveloperInstallationDto {
                    id: InstallationId::from_uuid(uid(21)),
                    workspace_id: WorkspaceId::from_uuid(uid(2)),
                    workspace_name: Some("Dice test".into()),
                    version: "1.0.0".into(),
                    enabled: true,
                    killed: false,
                    paused: false,
                    pending_version: Some("1.1.0".into()),
                    installed_at: datetime!(2026-12-20 9:00 UTC),
                    last_delivery: Some(DeliveryDto {
                        at: datetime!(2026-12-20 9:05 UTC),
                        error: None,
                    }),
                },
                DeveloperInstallationDto {
                    id: InstallationId::from_uuid(uid(23)),
                    workspace_id: WorkspaceId::from_uuid(uid(4)),
                    workspace_name: None,
                    version: "1.0.0".into(),
                    enabled: false,
                    killed: false,
                    paused: true,
                    pending_version: None,
                    installed_at: datetime!(2026-12-20 9:30 UTC),
                    last_delivery: None,
                },
            ],
        },
    );
    check(
        "app_log_response",
        &AppLogResponse {
            entries: vec![
                AppLogEntryDto {
                    id: 42,
                    at: datetime!(2026-12-20 9:05 UTC),
                    kind: AppLogKind::Api,
                    installation_id: InstallationId::from_uuid(uid(21)),
                    workspace_id: WorkspaceId::from_uuid(uid(2)),
                    workspace_name: Some("Dice test".into()),
                    what: "POST /v1/bot/channels/{id}/messages".into(),
                    outcome: AppLogOutcome::Refused,
                    status: Some(403),
                    error: Some("missing_scope".into()),
                    detail: Some("messages:write".into()),
                    latency_ms: None,
                    attempt: None,
                },
                AppLogEntryDto {
                    id: 41,
                    at: datetime!(2026-12-20 9:04 UTC),
                    kind: AppLogKind::Delivery,
                    installation_id: InstallationId::from_uuid(uid(23)),
                    workspace_id: WorkspaceId::from_uuid(uid(4)),
                    workspace_name: None,
                    what: "message.created".into(),
                    outcome: AppLogOutcome::Failed,
                    status: Some(500),
                    error: Some("http_5xx".into()),
                    detail: None,
                    latency_ms: Some(120),
                    attempt: Some(3),
                },
            ],
            next_before: Some(41),
        },
    );
    // A newer server's kinds and outcomes read as unknown, not as an error.
    let newer: AppLogEntryDto = serde_json::from_value(json!({
        "id": 1, "at": "2026-12-20T09:00:00Z", "kind": "cron",
        "installation_id": InstallationId::from_uuid(uid(21)),
        "workspace_id": WorkspaceId::from_uuid(uid(2)),
        "what": "tick", "outcome": "skipped"
    }))
    .unwrap();
    assert_eq!(
        (newer.kind, newer.outcome),
        (AppLogKind::Unknown, AppLogOutcome::Unknown)
    );
}
