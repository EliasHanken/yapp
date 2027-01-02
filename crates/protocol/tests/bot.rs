#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures for the bot API (M3 slice 3, ADR-0016). Regenerate with
//! `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{AgentStopId, ChannelId, ClientMessageId, MessageId, Seq, UserId};
use yapp_protocol::agent_stop::{BotStopDto, SayAgentStopRequest};
use yapp_protocol::bot::*;
use yapp_protocol::http::ErrorCode;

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

fn message() -> BotMessageDto {
    BotMessageDto {
        components: Vec::new(),
        id: MessageId::from_uuid(uid(40)),
        channel_id: ChannelId::from_uuid(uid(10)),
        seq: Some(Seq::try_from(42).unwrap()),
        thread_root: None,
        reply_to: Some(MessageId::from_uuid(uid(39))),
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

#[test]
fn golden_bot_api() {
    check(
        "bot_history_response",
        &BotHistoryResponse {
            messages: vec![
                message(),
                BotMessageDto {
                    components: Vec::new(),
                    id: MessageId::from_uuid(uid(41)),
                    seq: None,
                    thread_root: Some(MessageId::from_uuid(uid(40))),
                    reply_to: None,
                    author: BotAuthorDto {
                        id: UserId::from_uuid(uid(20)),
                        bot: true,
                    },
                    body: String::new(),
                    edited_at: Some(datetime!(2026-12-16 10:16:00 UTC)),
                    deleted: true,
                    ..message()
                },
            ],
            has_more: false,
            stop: None,
        },
    );
    check(
        "bot_history_response_stop",
        &BotHistoryResponse {
            messages: Vec::new(),
            has_more: false,
            stop: Some(BotStopDto {
                id: AgentStopId::from_uuid(uid(60)),
                at: datetime!(2027-01-02 11:00:00 UTC),
            }),
        },
    );
    check(
        "say_agent_stop_request",
        &SayAgentStopRequest {
            id: AgentStopId::from_uuid(uid(60)),
            over: true,
        },
    );
    check(
        "bot_post_request",
        &BotPostRequest {
            client_message_id: ClientMessageId::from_uuid(uid(50)),
            body: "Poll: lunch?".into(),
            reply_to: None,
            thread_root: Some(MessageId::from_uuid(uid(40))),
            components: Vec::new(),
        },
    );
    check(
        "bot_message_forwarded",
        &BotMessageDto {
            forwarded: true,
            ..message()
        },
    );
    check(
        "bot_message_order",
        &BotMessageDto {
            way: Some(yapp_protocol::agent_offer::AgentWay::Plan),
            model: Some("haiku".into()),
            effort: Some("low".into()),
            ..message()
        },
    );
    check(
        "bot_edit_request",
        &BotEditRequest {
            body: "Poll: lunch at 12?".into(),
            components: None,
        },
    );
    let ids = vec![UserId::from_uuid(uid(1)), UserId::from_uuid(uid(2))];
    check("bot_readers_request", &BotReadersRequest { ids });
    let ids = vec![UserId::from_uuid(uid(1))];
    check("bot_readers_response", &BotReadersResponse { ids });
    check(
        "bot_members_response",
        &BotMembersResponse {
            members: vec![
                BotMemberDto {
                    id: UserId::from_uuid(uid(1)),
                    username: "alice".into(),
                    display_name: "Alice".into(),
                    avatar: None,
                    bot: false,
                },
                BotMemberDto {
                    id: UserId::from_uuid(uid(20)),
                    username: "poll-bot".into(),
                    display_name: "Poll".into(),
                    avatar: None,
                    bot: true,
                },
            ],
        },
    );
}

#[test]
fn a_missing_scope_has_its_own_code() {
    assert_eq!(
        serde_json::to_value(ErrorCode::MissingScope).unwrap(),
        "missing_scope"
    );
}

#[test]
fn a_post_refuses_unknown_fields() {
    let r = serde_json::from_value::<BotPostRequest>(serde_json::json!({
        "client_message_id": uid(50), "body": "hi", "buttons": []
    }));
    assert!(r.is_err());
}

/// A server from before `bot.forwarded.v1` says nothing of a copy, which reads as one's own words:
/// so whoever goes by it looks at `features` first.
#[test]
fn an_older_servers_message_reads_as_not_forwarded() {
    let mut sent = serde_json::to_value(message()).unwrap();
    assert!(sent.get("forwarded").is_none(), "nor is it said of others");
    let read: BotMessageDto = serde_json::from_value(sent.clone()).unwrap();
    assert!(!read.forwarded);
    sent["forwarded"] = true.into();
    let read: BotMessageDto = serde_json::from_value(sent).unwrap();
    assert!(read.forwarded);
    assert_eq!(yapp_protocol::version::BOT_FORWARDED, "bot.forwarded.v1");
}
