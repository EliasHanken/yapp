#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for bot events (M3 slice 4, ADR-0016 section 4): one per event type,
//! in the envelope webhooks and the bot gateway share. Regenerate with
//! `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{
    AppId, ChannelId, DeliveryId, InstallationId, InteractionId, MessageId, Seq, UserId,
    WorkspaceId,
};
use yapp_protocol::bot::{BotAuthorDto, BotMemberDto, BotMessageDto};
use yapp_protocol::events::*;
use yapp_protocol::interactions::{
    ChannelRefDto, InteractionAction, InteractionData, OptionValue, OptionValueDto,
};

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

fn channel() -> ChannelId {
    ChannelId::from_uuid(uid(10))
}

fn message() -> BotMessageDto {
    BotMessageDto {
        components: Vec::new(),
        id: MessageId::from_uuid(uid(40)),
        channel_id: channel(),
        seq: Some(Seq::try_from(42).unwrap()),
        thread_root: None,
        reply_to: None,
        author: BotAuthorDto {
            id: UserId::from_uuid(uid(1)),
            bot: false,
        },
        body: "hi".into(),
        created_at: datetime!(2026-12-16 10:15:30.123 UTC),
        edited_at: None,
        deleted: false,
        forwarded: false,
        way: None,
        model: None,
        effort: None,
    }
}

fn dana() -> BotMemberDto {
    BotMemberDto {
        id: UserId::from_uuid(uid(3)),
        username: "dana".into(),
        display_name: "Dana".into(),
        avatar: None,
        bot: false,
    }
}

fn envelope(event: Event) -> EventEnvelope {
    EventEnvelope {
        delivery_id: DeliveryId::from_uuid(uid(60)),
        event,
        version: EVENT_VERSION,
        app_id: AppId::from_uuid(uid(22)),
        installation_id: InstallationId::from_uuid(uid(21)),
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        occurred_at: datetime!(2026-12-16 10:15:30.123 UTC),
    }
}

#[test]
fn golden_events() {
    let cases = [
        (
            "event_message_created",
            Event::MessageCreated(MessageEventData {
                channel_id: channel(),
                message: message(),
            }),
        ),
        (
            "event_message_updated",
            Event::MessageUpdated(MessageEventData {
                channel_id: channel(),
                message: BotMessageDto {
                    components: Vec::new(),
                    body: "hi all".into(),
                    edited_at: Some(datetime!(2026-12-16 10:16:00 UTC)),
                    ..message()
                },
            }),
        ),
        (
            "event_message_deleted",
            Event::MessageDeleted(MessageDeletedData {
                channel_id: channel(),
                message_id: MessageId::from_uuid(uid(40)),
            }),
        ),
        (
            "event_reaction_added",
            Event::ReactionAdded(ReactionAddedData {
                channel_id: channel(),
                message_id: MessageId::from_uuid(uid(40)),
                user: BotAuthorDto {
                    id: UserId::from_uuid(uid(1)),
                    bot: false,
                },
                emoji: "👍".into(),
            }),
        ),
        (
            "event_workspace_member_joined",
            Event::WorkspaceMemberJoined(MemberJoinedData {
                member: BotMemberDto {
                    id: UserId::from_uuid(uid(3)),
                    username: "dana".into(),
                    display_name: "Dana".into(),
                    avatar: None,
                    bot: false,
                },
            }),
        ),
        (
            "event_app_installed",
            Event::AppInstalled(AppInstalledData {
                version: "1.0.0".into(),
                scopes: vec!["messages:read".into(), "messages:write".into()],
            }),
        ),
        (
            "event_app_uninstalled",
            Event::AppUninstalled(AppUninstalledData {}),
        ),
        ("event_app_ping", Event::AppPing(AppPingData {})),
        (
            "event_interaction_command",
            Event::Interaction(InteractionData {
                interaction_id: InteractionId::from_uuid(uid(70)),
                channel_id: channel(),
                user: dana(),
                expires_at: datetime!(2026-12-16 10:15:33.123 UTC),
                action: InteractionAction::Command {
                    name: "poll".into(),
                    text: "Lunch? | Pizza | Sushi".into(),
                    options: vec![],
                },
            }),
        ),
        (
            "event_interaction_command_with_options",
            Event::Interaction(InteractionData {
                interaction_id: InteractionId::from_uuid(uid(71)),
                channel_id: channel(),
                user: dana(),
                expires_at: datetime!(2026-12-16 10:15:33.123 UTC),
                action: InteractionAction::Command {
                    name: "remind".into(),
                    text: "@dana tomorrow 9:00 stretch".into(),
                    options: vec![
                        OptionValueDto {
                            name: "who".into(),
                            value: OptionValue::Person { user: dana() },
                        },
                        OptionValueDto {
                            name: "when".into(),
                            value: OptionValue::Time {
                                at: datetime!(2026-12-17 8:00 UTC),
                            },
                        },
                        OptionValueDto {
                            name: "count".into(),
                            value: OptionValue::Number {
                                number: serde_json::Number::from(2),
                            },
                        },
                        OptionValueDto {
                            name: "where".into(),
                            value: OptionValue::Channel {
                                channel: ChannelRefDto {
                                    id: channel(),
                                    name: "general".into(),
                                },
                            },
                        },
                    ],
                },
            }),
        ),
        (
            "event_interaction_button",
            Event::Interaction(InteractionData {
                interaction_id: InteractionId::from_uuid(uid(71)),
                channel_id: channel(),
                user: dana(),
                expires_at: datetime!(2026-12-16 10:15:33.123 UTC),
                action: InteractionAction::Button {
                    message_id: MessageId::from_uuid(uid(40)),
                    custom_id: "vote:pizza".into(),
                },
            }),
        ),
        (
            "event_interaction_select",
            Event::Interaction(InteractionData {
                interaction_id: InteractionId::from_uuid(uid(72)),
                channel_id: channel(),
                user: dana(),
                expires_at: datetime!(2026-12-16 10:15:33.123 UTC),
                action: InteractionAction::Select {
                    message_id: MessageId::from_uuid(uid(40)),
                    custom_id: "size".into(),
                    value: "large".into(),
                },
            }),
        ),
        (
            "event_interaction_widget_button",
            Event::Interaction(InteractionData {
                interaction_id: InteractionId::from_uuid(uid(73)),
                channel_id: channel(),
                user: dana(),
                expires_at: datetime!(2026-12-16 10:15:33.123 UTC),
                action: InteractionAction::WidgetButton {
                    widget_id: "poll".into(),
                    custom_id: "vote:pizza".into(),
                    row: None,
                    private_only: false,
                },
            }),
        ),
    ];
    for (name, event) in cases {
        let env = envelope(event);
        check(name, &env);
        let text = serde_json::to_string(&env).unwrap();
        let back: EventEnvelope = serde_json::from_str(&text).unwrap();
        assert_eq!(back, env, "{name} round-trips");
    }
}

#[test]
fn the_type_names_match_the_manifests() {
    let names: Vec<&str> = [
        Event::MessageCreated(MessageEventData {
            channel_id: channel(),
            message: message(),
        }),
        Event::AppUninstalled(AppUninstalledData {}),
    ]
    .iter()
    .map(Event::type_name)
    .collect();
    assert_eq!(names, ["message.created", "app.uninstalled"]);
}
