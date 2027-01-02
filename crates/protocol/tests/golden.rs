#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Golden fixtures freeze the serialized form of every wire type (ADR-0007).
//! Regenerate with `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff:
//! a changed golden file is a protocol change.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{
    AttachmentId, ChannelId, ChannelKind, ChannelMedium, ClientMessageId, CustomEmojiId,
    CustomEmojiName, InviteId, MessageId, PollChoice, PollOptionId, Presence, ProfileColour,
    ProfileImageId, ReactionEmoji, RecoveryBatchId, Role, Seq, SessionId, Status, StickerId,
    StickerName, Tone, UserId, WorkspaceId,
};
use yapp_protocol::gateway::{
    ClientFrame, Hello, PresenceEntry, ReactionChange, Ready, ServerFrame,
};
use yapp_protocol::http::*;
use yapp_protocol::profile::StatusTextDto;
use yapp_protocol::version::{intersect_features, negotiate};

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn user() -> UserDto {
    UserDto {
        id: UserId::from_uuid(uid(1)),
        username: "alice".into(),
        display_name: "Alice".into(),
        avatar: None,
        bot: false,
    }
}

fn message() -> MessageDto {
    MessageDto {
        forum_post: None,
        forwarded: None,
        components: Vec::new(),
        id: MessageId::from_uuid(uid(4)),
        channel_id: ChannelId::from_uuid(uid(3)),
        seq: Some(Seq::try_from(42).unwrap()),
        author: user(),
        client_message_id: ClientMessageId::from_uuid(uid(5)),
        body: "hello 👋".into(),
        created_at: datetime!(2026-12-13 10:24:00 UTC),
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
        poll: None,
        event: None,
        play: None,
        ask: None,
        silent: false,
        link_cards: None,
    }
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

#[test]
fn golden_login() {
    check(
        "login_request",
        &LoginRequest {
            username: "alice".into(),
            password: "pw".into(),
            code: None,
        },
    );
    check(
        "login_response",
        &LoginResponse {
            token: "yapp_s_example".into(),
            expires_at: datetime!(2026-12-20 10:00:00 UTC),
            user: user(),
            landing_channel_id: None,
            recovery_codes: None,
            deletion_cancelled: false,
            two_factor_turned_off: false,
            passkeys_removed: false,
            bots_and_webhooks_ended: 0,
        },
    );
    check(
        "login_response_onboarding",
        &LoginResponse {
            token: "yapp_s_example".into(),
            expires_at: datetime!(2026-12-20 10:00:00 UTC),
            user: user(),
            landing_channel_id: Some(ChannelId::from_uuid(uid(3))),
            recovery_codes: Some(RecoveryCodesResponse {
                batch: RecoveryBatchId::from_uuid(uid(9)),
                recovery_codes: vec!["yapp_r_0000-0000-0000-0001".into()],
            }),
            deletion_cancelled: false,
            two_factor_turned_off: false,
            passkeys_removed: false,
            bots_and_webhooks_ended: 0,
        },
    );
    check(
        "recover_request",
        &RecoverRequest {
            username: "alice".into(),
            recovery_code: "yapp_r_0000-0000-0000-0001".into(),
            new_password: "pw".into(),
        },
    );
    check(
        "new_recovery_codes_request",
        &NewRecoveryCodesRequest {
            password: "pw".into(),
        },
    );
    check(
        "recovery_codes_response",
        &RecoveryCodesResponse {
            batch: RecoveryBatchId::from_uuid(uid(9)),
            recovery_codes: vec!["yapp_r_0000-0000-0000-0001".into()],
        },
    );
    check(
        "confirm_recovery_codes_request",
        &ConfirmRecoveryCodesRequest {
            batch: RecoveryBatchId::from_uuid(uid(9)),
        },
    );
}

#[test]
fn golden_workspaces() {
    check(
        "list_workspaces_response",
        &ListWorkspacesResponse {
            workspaces: vec![WorkspaceDto {
                id: WorkspaceId::from_uuid(uid(2)),
                name: "Dev Collective".into(),
                role: Role::Member,
                sign_up_allowed: false,
                channels: vec![ChannelDto {
                    id: ChannelId::from_uuid(uid(3)),
                    workspace_id: WorkspaceId::from_uuid(uid(2)),
                    name: "general".into(),
                    kind: ChannelKind::Public,
                    medium: ChannelMedium::Text,
                    latest_seq: Seq::try_from(42).unwrap(),
                    last_read_seq: Seq::try_from(40).unwrap(),
                    topic: String::new(),
                    muted: false,
                    muted_until: None,
                    slow_mode_s: 0,
                    room: None,
                    access: Default::default(),
                    repository: None,
                }],
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                welcome_waits: false,
                everyone_moves: false,
                may_start_rooms: false,
                may_make_events: false,
                everyone_starts_rooms: false,
                everyone_makes_events: false,
                link_cards_off: false,
                games_off: false,
                kept_out: Vec::new(),
                tone: Default::default(),
                soundboard: false,
                standing: None,
                sections: Vec::new(),
                look: Default::default(),
            }],
            direct: vec![DirectDto {
                id: ChannelId::from_uuid(uid(6)),
                members: vec![user()],
                latest_seq: Seq::try_from(3).unwrap(),
                last_read_seq: Seq::ZERO,
                muted: true,
                muted_until: None,
            }],
        },
    );
}

#[test]
fn golden_messages() {
    check(
        "post_message_request",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: "hello 👋".into(),
            attachment_ids: Vec::new(),
            reply_to: None,
            gif: None,
            thread_root: None,
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        },
    );
    check(
        "post_message_request_order",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: "@atlas is it blue?".into(),
            attachment_ids: Vec::new(),
            reply_to: None,
            gif: None,
            thread_root: None,
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: Some(yapp_protocol::agent_offer::AgentWay::Ask),
            model: Some("haiku".into()),
            effort: Some("low".into()),
        },
    );
    check("message", &message());
    check(
        "post_message_request_reply",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: "yes".into(),
            attachment_ids: Vec::new(),
            reply_to: Some(MessageId::from_uuid(uid(4))),
            gif: None,
            thread_root: None,
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        },
    );
    let mut reply = message();
    reply.reply_to = Some(ReplyRef {
        id: MessageId::from_uuid(uid(6)),
        seq: Some(Seq::try_from(41).unwrap()),
        thread_seq: None,
    });
    check("message_reply", &reply);
    check(
        "history_response",
        &HistoryResponse {
            messages: vec![message()],
            has_more: true,
        },
    );
    check(
        "search_response",
        &SearchResponse {
            messages: vec![message()],
            has_more: false,
        },
    );
}

/// Forums (`forum.v1`, forum slice 1): a new post, a post's root, and a page of them.
#[test]
fn golden_forums() {
    use yapp_protocol::forum::{CreatePostRequest, ForumPageResponse, ForumPostDto};
    check(
        "create_post_request",
        &CreatePostRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            title: "ALSA crackles after the update".into(),
            body: "Since 6.8 every call crackles.".into(),
            attachment_ids: Vec::new(),
            reply_to: None,
            gif: None,
        },
    );
    let post = MessageDto {
        forum_post: Some(ForumPostDto {
            title: Some("ALSA crackles after the update".into()),
            last_activity_at: datetime!(2026-12-17 09:30:00 UTC),
        }),
        ..message()
    };
    check("message_forum_post", &post);
    check("rate_limit_forum_posts", &RateLimitKind::ForumPosts);
    let deleted = MessageDto {
        body: String::new(),
        deleted: true,
        forum_post: Some(ForumPostDto {
            title: None,
            last_activity_at: datetime!(2026-12-17 09:30:00 UTC),
        }),
        ..message()
    };
    check(
        "forum_page_response",
        &ForumPageResponse {
            pinned: Vec::new(),
            posts: vec![post, deleted],
            next_cursor: Some("a.1797500000000000000.1797499800000000000.0190".into()),
        },
    );
}

#[test]
fn golden_error() {
    check(
        "error_not_found",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::NotFound,
                message: "not found".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
    check(
        "error_rate_limited",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::RateLimited,
                message: "rate limited".into(),
                limit: Some(RateLimitKind::Calls),
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
}

#[test]
fn an_error_from_an_older_server_names_no_limit() {
    let old: ErrorBody =
        serde_json::from_str(r#"{"error":{"code":"rate_limited","message":"rate limited"}}"#)
            .unwrap();
    assert_eq!(old.error.limit, None);
}

#[test]
fn golden_gateway_frames() {
    let mut resume = BTreeMap::new();
    resume.insert(ChannelId::from_uuid(uid(3)), Seq::try_from(41).unwrap());
    check(
        "frame_hello",
        &ClientFrame::Hello(Hello {
            protocol: 1,
            token: "yapp_s_example".into(),
            features: vec!["resume.v1".into()],
            resume,
            revisions: BTreeMap::from([(ChannelId::from_uuid(uid(3)), 7)]),
        }),
    );
    check(
        "frame_ready",
        &ServerFrame::Ready(Ready {
            protocol: 1,
            features: vec!["resume.v1".into()],
            user: user(),
            session_expires_at: datetime!(2026-12-20 10:00:00 UTC),
            presence: Presence::Online,
            max_attachment_bytes: None,
            public_origin: None,
            server_version: None,
            run: None,
        }),
    );
    check(
        "frame_ready_with_limits",
        &ServerFrame::Ready(Ready {
            protocol: 1,
            features: vec!["resume.v1".into()],
            user: user(),
            session_expires_at: datetime!(2026-12-20 10:00:00 UTC),
            presence: Presence::Online,
            max_attachment_bytes: Some(25 * 1024 * 1024),
            public_origin: None,
            server_version: None,
            run: None,
        }),
    );
    check(
        "frame_ready_with_public_origin",
        &ServerFrame::Ready(Ready {
            protocol: 1,
            features: vec!["resume.v1".into()],
            user: user(),
            session_expires_at: datetime!(2026-12-20 10:00:00 UTC),
            presence: Presence::Online,
            max_attachment_bytes: Some(25 * 1024 * 1024),
            public_origin: Some("https://chat.example.org".into()),
            server_version: None,
            run: None,
        }),
    );
    check(
        "frame_ready_with_server_version",
        &ServerFrame::Ready(Ready {
            protocol: 1,
            features: vec!["resume.v1".into()],
            user: user(),
            session_expires_at: datetime!(2026-12-20 10:00:00 UTC),
            presence: Presence::Online,
            max_attachment_bytes: None,
            public_origin: None,
            server_version: Some("0.0.1".into()),
            run: None,
        }),
    );
    check(
        "frame_ready_with_run",
        &ServerFrame::Ready(Ready {
            protocol: 1,
            features: vec!["voice.reclaim.v1".into()],
            user: user(),
            session_expires_at: datetime!(2026-12-20 10:00:00 UTC),
            presence: Presence::Online,
            max_attachment_bytes: None,
            public_origin: None,
            server_version: None,
            run: Some("4f1c8a52-7d0e-4a39-9b1e-2f6d5c3a8e70".into()),
        }),
    );
    check(
        "frame_message_created",
        &ServerFrame::MessageCreated { message: message() },
    );
    check(
        "frame_channel_reset",
        &ServerFrame::ChannelReset {
            channel_id: ChannelId::from_uuid(uid(3)),
            latest_seq: Seq::try_from(600).unwrap(),
        },
    );
    check(
        "frame_channel_unavailable",
        &ServerFrame::ChannelUnavailable {
            channel_id: ChannelId::from_uuid(uid(3)),
        },
    );
    check("frame_resync_required", &ServerFrame::ResyncRequired {});
}

#[test]
fn frames_roundtrip() {
    let f = ServerFrame::MessageCreated { message: message() };
    let s = serde_json::to_string(&f).unwrap();
    assert_eq!(ServerFrame::decode(&s).unwrap(), Some(f));
}

#[test]
fn every_server_frame_with_a_golden_is_known_to_decode() {
    // A frame left out of the known list would be dropped by every client as "from the
    // future", and its golden alone wouldn't notice.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !name.starts_with("frame_") || name == "frame_hello.json" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let frame = ServerFrame::decode(&text).unwrap();
        assert!(frame.is_some(), "{name} decodes as unknown");
        seen += 1;
    }
    assert!(seen > 10, "found the goldens");
}

#[test]
fn unknown_server_frame_is_ignored() {
    assert!(
        ServerFrame::decode(r#"{"t":"future.thing","d":{"x":1}}"#)
            .unwrap()
            .is_none()
    );
}

#[test]
fn unknown_fields_are_ignored() {
    let f = ServerFrame::decode(r#"{"t":"resync_required","d":{"extra":true}}"#).unwrap();
    assert!(matches!(f, Some(ServerFrame::ResyncRequired {})));
}

#[test]
fn malformed_server_frame_is_error() {
    assert!(ServerFrame::decode("not json").is_err());
    assert!(ServerFrame::decode(r#"{"t":"message.created","d":{}}"#).is_err());
}

#[test]
fn unknown_client_frame_is_error() {
    assert!(ClientFrame::decode(r#"{"t":"nope","d":{}}"#).is_err());
}

#[test]
fn negotiation() {
    assert_eq!(negotiate(1), Some(1));
    assert_eq!(negotiate(2), None);
    assert_eq!(negotiate(0), None);
    assert_eq!(
        intersect_features(&["resume.v1".into(), "x.v9".into()]),
        vec!["resume.v1".to_string()]
    );
    assert_eq!(
        intersect_features(&["mute.timed.v1".into()]),
        vec!["mute.timed.v1".to_string()],
        "a server says it mutes for a while"
    );
    assert_eq!(
        intersect_features(&["read.unread.v1".into()]),
        vec!["read.unread.v1".to_string()],
        "a server says it marks unread"
    );
    assert_eq!(
        yapp_protocol::version::FEATURES.last(),
        Some(&yapp_protocol::version::GAMES_NAMES),
        "new features go at the end"
    );
    assert_eq!(yapp_protocol::version::WEBHOOKS, "webhooks.v1");
    assert_eq!(yapp_protocol::version::DM_REQUESTS, "dm_requests.v1");
    assert_eq!(yapp_protocol::version::MCP, "mcp.v1");
    assert_eq!(yapp_protocol::version::VOICE_PING, "voice.ping.v1");
    assert_eq!(yapp_protocol::version::APPS_DEV, "apps.dev.v1");
    assert_eq!(yapp_protocol::version::FRIENDS, "friends.v1");
    assert_eq!(yapp_protocol::version::CALLS_DIRECT, "calls.direct.v1");
    assert_eq!(yapp_protocol::version::INBOX, "inbox.v1");
    assert_eq!(yapp_protocol::version::CAMERA, "camera.v1");
    assert_eq!(yapp_protocol::version::ROOMS, "rooms.v1");
    assert_eq!(yapp_protocol::version::MESSAGE_CARDS, "message_cards.v1");
    assert_eq!(yapp_protocol::version::LINK_CARDS, "link_cards.v1");
    assert_eq!(yapp_protocol::version::OFFICIAL_APPS, "official_apps.v1");
    assert_eq!(yapp_protocol::version::VOICE_MESSAGES, "voice_messages.v1");
    assert_eq!(yapp_protocol::version::VIDEOS, "videos.v1");
    assert_eq!(yapp_protocol::version::CHANNEL_BANS, "channel.bans.v1");
    assert_eq!(
        yapp_protocol::version::FILES_AND_LINKS,
        "files_and_links.v1"
    );
    assert_eq!(yapp_protocol::version::TONE, "tone.v1");
    assert_eq!(yapp_protocol::version::WAVES, "waves.v1");
    assert_eq!(yapp_protocol::version::CALLS_AGAIN, "calls.again.v1");
    assert_eq!(yapp_protocol::version::DOING, "doing.v1");
    assert_eq!(yapp_protocol::version::SOUNDBOARD, "soundboard.v1");
    assert_eq!(yapp_protocol::version::GAMES, "games.v1");
    assert_eq!(yapp_protocol::version::PANELS, "panels.v1");
    assert_eq!(yapp_protocol::version::APPS_MAKE, "apps.make.v1");
    assert_eq!(yapp_protocol::version::APPS_ANSWER, "apps.answer.v1");
    assert_eq!(yapp_protocol::version::GAMES_TOGETHER, "games.together.v1");
    assert_eq!(yapp_protocol::version::GAMES_TABLE, "games.table.v1");
    assert_eq!(yapp_protocol::version::GAMES_PROGRAM, "games.program.v1");
    assert_eq!(yapp_protocol::version::GAMES_NAMES, "games.names.v1");
    assert_eq!(yapp_protocol::version::GAMES_CARD, "games.card.v1");
    assert_eq!(yapp_protocol::version::GAMES_SCORE, "games.score.v1");
    assert_eq!(yapp_protocol::version::LINES, "lines.v1");
    assert_eq!(yapp_protocol::version::LINES_LIVE, "lines.live.v1");
    assert_eq!(yapp_protocol::version::AGENTS, "agents.v1");
    assert_eq!(yapp_protocol::version::AGENTS_WRITE, "agents.write.v1");
    assert_eq!(yapp_protocol::version::AGENTS_PAGES, "agents.pages.v1");
    assert_eq!(yapp_protocol::version::AGENTS_READERS, "agents.readers.v1");
    assert_eq!(yapp_protocol::version::AGENTS_TAB, "agents.tab.v1");
    assert_eq!(yapp_protocol::version::AGENTS_DOING, "agents.doing.v1");
    assert_eq!(yapp_protocol::version::AGENTS_TAB_2, "agents.tab.v2");
    assert_eq!(
        yapp_protocol::version::ACCOUNT_COMMENTS,
        "account.comments.v1"
    );
    assert_eq!(yapp_protocol::version::AGENTS_WAYS, "agents.ways.v1");
}

#[test]
fn post_request_rejects_unknown_fields() {
    let r = serde_json::from_str::<PostMessageRequest>(
        r#"{"client_message_id":"0190a000-0000-7000-8000-000000000005","body":"x","author_id":"x"}"#,
    );
    assert!(r.is_err());
}

#[test]
fn golden_sessions_and_password_change() {
    check(
        "list_sessions_response",
        &ListSessionsResponse {
            sessions: vec![SessionDto {
                id: SessionId::from_uuid(uid(9)),
                label: Some("YAPP desktop (macos)".into()),
                created_at: datetime!(2026-12-13 10:00:00 UTC),
                expires_at: datetime!(2026-12-20 10:00:00 UTC),
                current: true,
            }],
        },
    );
    check(
        "change_password_request",
        &ChangePasswordRequest {
            current_password: "old password".into(),
            new_password: "new password".into(),
            keep_passkeys: Vec::new(),
        },
    );
    check(
        "error_wrong_password",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::WrongPassword,
                message: "current password is wrong".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
}

#[test]
fn golden_invites_and_registration() {
    let invite = InviteDto {
        id: InviteId::from_uuid(uid(11)),
        workspace_id: Some(WorkspaceId::from_uuid(uid(2))),
        workspace_name: Some("Dev Collective".into()),
        max_uses: 1,
        uses: 0,
        creates_accounts: true,
        created_at: datetime!(2026-12-13 10:00:00 UTC),
        expires_at: datetime!(2026-12-20 10:00:00 UTC),
        created_by: None,
        landing_channel_id: None,
    };
    check(
        "invite_with_maker",
        &InviteDto {
            created_by: Some(user()),
            creates_accounts: false,
            ..invite.clone()
        },
    );
    check(
        "invite_onboarding",
        &InviteDto {
            landing_channel_id: Some(ChannelId::from_uuid(uid(3))),
            ..invite.clone()
        },
    );
    check(
        "create_invite_request",
        &CreateInviteRequest {
            workspace_id: Some(WorkspaceId::from_uuid(uid(2))),
            max_uses: Some(1),
            expires_in_hours: Some(168),
        },
    );
    check(
        "create_invite_response",
        &CreateInviteResponse {
            invite: invite.clone(),
            code: "yapp_i_example".into(),
        },
    );
    check(
        "list_invites_response",
        &ListInvitesResponse {
            invites: vec![invite],
            owner_makes_accounts: false,
        },
    );
    check(
        "list_invites_response_owner_makes_accounts",
        &ListInvitesResponse {
            invites: Vec::new(),
            owner_makes_accounts: true,
        },
    );
    check(
        "register_request",
        &RegisterRequest {
            invite: "yapp_i_example".into(),
            username: "dana".into(),
            display_name: "Dana".into(),
            password: "a long password".into(),
        },
    );
    check(
        "account_response",
        &AccountDto {
            user: user(),
            instance_admin: true,
            recovery_codes_left: None,
            may_register_apps: None,
        },
    );
    check(
        "account_response_developer",
        &AccountDto {
            user: user(),
            instance_admin: false,
            recovery_codes_left: None,
            may_register_apps: Some(true),
        },
    );
    check(
        "account_response_onboarding",
        &AccountDto {
            user: user(),
            instance_admin: false,
            recovery_codes_left: Some(9),
            may_register_apps: None,
        },
    );
    for (name, code, message) in [
        (
            "error_invalid_invite",
            ErrorCode::InvalidInvite,
            "invite is invalid, used or expired",
        ),
        (
            "error_invalid_recovery",
            ErrorCode::InvalidRecovery,
            "that username and recovery code don't work",
        ),
        (
            "error_recovery_codes_expired",
            ErrorCode::RecoveryCodesExpired,
            "those recovery codes are no longer waiting to be saved",
        ),
        (
            "error_username_taken",
            ErrorCode::UsernameTaken,
            "username is taken",
        ),
        ("error_forbidden", ErrorCode::Forbidden, "forbidden"),
    ] {
        check(
            name,
            &ErrorBody {
                error: ErrorDetail {
                    code,
                    message: message.into(),
                    limit: None,
                    user_id: None,
                    problems: Vec::new(),
                    near: Vec::new(),
                },
            },
        );
    }
}

#[test]
fn secrets_never_appear_in_debug_output() {
    let login = LoginRequest {
        username: "alice".into(),
        password: "hunter2-secret".into(),
        code: None,
    };
    let change = ChangePasswordRequest {
        current_password: "old-secret".into(),
        new_password: "new-secret".into(),
        keep_passkeys: Vec::new(),
    };
    let response = LoginResponse {
        token: "yapp_s_secret".into(),
        expires_at: datetime!(2026-12-20 10:00:00 UTC),
        user: user(),
        landing_channel_id: None,
        recovery_codes: Some(RecoveryCodesResponse {
            batch: RecoveryBatchId::from_uuid(uid(9)),
            recovery_codes: vec!["yapp_r_LOGIN-SECRET".into()],
        }),
        deletion_cancelled: false,
        two_factor_turned_off: false,
        passkeys_removed: false,
        bots_and_webhooks_ended: 0,
    };
    let recover = RecoverRequest {
        username: "alice".into(),
        recovery_code: "yapp_r_RECOVER-SECRET".into(),
        new_password: "recover-pw-secret".into(),
    };
    let renew = NewRecoveryCodesRequest {
        password: "renew-pw-secret".into(),
    };
    let codes = RecoveryCodesResponse {
        batch: RecoveryBatchId::from_uuid(uid(9)),
        recovery_codes: vec!["yapp_r_CODES-SECRET".into()],
    };
    let register = RegisterRequest {
        invite: "yapp_i_invite-secret".into(),
        username: "alice".into(),
        display_name: "Alice".into(),
        password: "register-secret".into(),
    };
    let created = CreateInviteResponse {
        invite: InviteDto {
            id: InviteId::from_uuid(uid(11)),
            workspace_id: None,
            workspace_name: None,
            max_uses: 1,
            uses: 0,
            creates_accounts: true,
            created_at: datetime!(2026-12-13 10:00:00 UTC),
            expires_at: datetime!(2026-12-20 10:00:00 UTC),
            created_by: None,
            landing_channel_id: None,
        },
        code: "yapp_i_created-secret".into(),
    };
    let join = JoinWorkspaceRequest {
        code: "yapp_i_join-secret".into(),
    };
    let preview = InvitePreviewRequest {
        code: "yapp_i_preview-secret".into(),
    };
    let all = format!(
        "{login:?} {change:?} {response:?} {register:?} {created:?} {join:?} {recover:?} \
         {renew:?} {codes:?} {preview:?}"
    );
    for secret in [
        "LOGIN-SECRET",
        "RECOVER-SECRET",
        "recover-pw-secret",
        "renew-pw-secret",
        "CODES-SECRET",
        "hunter2-secret",
        "yapp_i_join-secret",
        "yapp_i_preview-secret",
        "old-secret",
        "new-secret",
        "yapp_s_secret",
        "invite-secret",
        "register-secret",
        "created-secret",
    ] {
        assert!(!all.contains(secret), "{secret} leaked: {all}");
    }
    assert!(
        all.contains("alice"),
        "non-secret fields stay visible: {all}"
    );
}

#[test]
fn workspace_management_types() {
    let channel = ChannelDto {
        id: ChannelId::from_uuid(uid(3)),
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        name: "game-night".into(),
        kind: ChannelKind::Private,
        medium: ChannelMedium::Text,
        latest_seq: Seq::ZERO,
        last_read_seq: Seq::ZERO,
        topic: String::new(),
        muted: false,
        muted_until: None,
        slow_mode_s: 0,
        room: None,
        access: Default::default(),
        repository: None,
    };
    check(
        "create_workspace_request",
        &CreateWorkspaceRequest {
            name: "Board Games".into(),
            template: None,
            look: None,
        },
    );
    check(
        "create_workspace_response",
        &CreateWorkspaceResponse {
            workspace: WorkspaceDto {
                id: WorkspaceId::from_uuid(uid(2)),
                name: "Board Games".into(),
                role: Role::Owner,
                channels: vec![channel.clone()],
                sign_up_allowed: false,
                lockdown: None,
                timed_out_until: None,
                rules_pending: false,
                welcome_waits: false,
                everyone_moves: false,
                may_start_rooms: false,
                may_make_events: false,
                everyone_starts_rooms: false,
                everyone_makes_events: false,
                link_cards_off: false,
                games_off: false,
                kept_out: Vec::new(),
                tone: Default::default(),
                soundboard: false,
                standing: None,
                sections: Vec::new(),
                look: Default::default(),
            },
        },
    );
    check(
        "workspace_onboarding",
        &WorkspaceDto {
            id: WorkspaceId::from_uuid(uid(2)),
            name: "Board Games".into(),
            role: Role::Owner,
            channels: vec![],
            sign_up_allowed: true,
            lockdown: None,
            timed_out_until: None,
            rules_pending: false,
            welcome_waits: false,
            everyone_moves: false,
            may_start_rooms: false,
            may_make_events: false,
            everyone_starts_rooms: false,
            everyone_makes_events: false,
            link_cards_off: false,
            games_off: false,
            kept_out: Vec::new(),
            tone: Default::default(),
            soundboard: false,
            standing: None,
            sections: Vec::new(),
            look: Default::default(),
        },
    );
    check(
        "create_channel_request",
        &CreateChannelRequest {
            name: "Game Night".into(),
            kind: ChannelKind::Private,
            medium: ChannelMedium::Text,
        },
    );
    check(
        "create_channel_response",
        &CreateChannelResponse { channel },
    );
    check(
        "list_members_response",
        &ListMembersResponse {
            members: vec![MemberDto {
                user: user(),
                role: Role::Admin,
                roles: Vec::new(),
                level: None,
                given_by_you: Vec::new(),
            }],
        },
    );
    check("set_role_request", &SetRoleRequest { role: Role::Admin });
    check(
        "error_name_taken",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::NameTaken,
                message: "a channel with that name exists".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
}

/// Muting for a while (`mute.timed.v1`): how long is asked in seconds, and the listing
/// says when the mute ends.
#[test]
fn timed_mute_types() {
    check(
        "mute_request_for_an_hour",
        &MuteRequest {
            for_seconds: Some(3600),
        },
    );
    check("mute_request_until_unmuted", &MuteRequest::default());
    check(
        "channel_muted_for_a_while",
        &ChannelDto {
            id: ChannelId::from_uuid(uid(3)),
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            name: "general".into(),
            kind: ChannelKind::Public,
            medium: ChannelMedium::Text,
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            topic: String::new(),
            muted: true,
            muted_until: Some(datetime!(2026-12-18 17:00 UTC)),
            slow_mode_s: 0,
            room: None,
            access: Default::default(),
            repository: None,
        },
    );
    check(
        "direct_muted_for_a_while",
        &DirectDto {
            id: ChannelId::from_uuid(uid(6)),
            members: vec![user()],
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            muted: true,
            muted_until: Some(datetime!(2026-12-18 17:00 UTC)),
        },
    );
}

#[test]
fn direct_message_types() {
    let direct = DirectDto {
        id: ChannelId::from_uuid(uid(6)),
        members: vec![user()],
        latest_seq: Seq::try_from(3).unwrap(),
        last_read_seq: Seq::ZERO,
        muted: false,
        muted_until: None,
    };
    check(
        "open_direct_request",
        &OpenDirectRequest {
            user_ids: vec![UserId::from_uuid(uid(1))],
        },
    );
    check("open_direct_response", &OpenDirectResponse { direct });
    check(
        "list_people_response",
        &ListPeopleResponse {
            people: vec![user()],
        },
    );
}

#[test]
fn workspace_invite_types() {
    check(
        "create_workspace_invite_request",
        &CreateWorkspaceInviteRequest {
            max_uses: Some(25),
            expires_in_hours: Some(168),
            creates_accounts: false,
            landing_channel_id: None,
        },
    );
    // Beta slice 4 (`onboarding.v1`): a sign-up link that lands in a channel.
    check(
        "create_workspace_invite_request_onboarding",
        &CreateWorkspaceInviteRequest {
            max_uses: Some(25),
            expires_in_hours: Some(168),
            creates_accounts: true,
            landing_channel_id: Some(ChannelId::from_uuid(uid(3))),
        },
    );
    check(
        "join_workspace_request",
        &JoinWorkspaceRequest {
            code: "yapp_i_code".into(),
        },
    );
    check(
        "join_workspace_response",
        &JoinWorkspaceResponse {
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            landing_channel_id: None,
        },
    );
    check(
        "join_workspace_response_onboarding",
        &JoinWorkspaceResponse {
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            landing_channel_id: Some(ChannelId::from_uuid(uid(3))),
        },
    );
    check(
        "invite_preview_request",
        &InvitePreviewRequest {
            code: "yapp_i_code".into(),
        },
    );
    check(
        "invite_preview_response",
        &InvitePreviewResponse {
            workspace_name: Some("Dev Collective".into()),
            creates_accounts: true,
            look: None,
        },
    );
    check(
        "invite_preview_response_with_an_icon",
        &InvitePreviewResponse {
            workspace_name: Some("Dev Collective".into()),
            creates_accounts: true,
            look: Some(yapp_protocol::look::LookDto {
                colour: Some(yapp_domain::ProfileColour::Teal),
                shape: Some(yapp_domain::IconShape::Moon),
                icon: yapp_protocol::look::IconDto::Emoji {
                    emoji: "🦉".into()
                },
                ..Default::default()
            }),
        },
    );
}

#[test]
fn editing_types() {
    check(
        "edit_message_request",
        &EditMessageRequest {
            body: "hello, edited".into(),
            remove_attachments: Vec::new(),
            gif: GifChange::Keep,
        },
    );
    check(
        "edit_message_request_swapping_the_gif",
        &EditMessageRequest {
            body: String::new(),
            remove_attachments: Vec::new(),
            gif: GifChange::Replace {
                gif_id: "happy-cat-AbC123".into(),
                query: Some("happy cat".into()),
            },
        },
    );
    check(
        "edit_message_request_removing_the_gif",
        &EditMessageRequest {
            body: "words instead".into(),
            remove_attachments: Vec::new(),
            gif: GifChange::Remove,
        },
    );
    check(
        "edit_message_request_removing_files",
        &EditMessageRequest {
            body: String::new(),
            remove_attachments: vec![AttachmentId::from_uuid(uid(8))],
            gif: GifChange::Keep,
        },
    );
    let mut edited = message();
    edited.body = "hello, edited".into();
    edited.edited_at = Some(datetime!(2026-12-13 10:30:00 UTC));
    edited.rev = 7;
    check(
        "frame_message_updated",
        &ServerFrame::MessageUpdated { message: edited },
    );
    check(
        "frame_channel_revised",
        &ServerFrame::ChannelRevised {
            channel_id: ChannelId::from_uuid(uid(3)),
            rev: 7,
        },
    );
}

#[test]
fn profile_types() {
    let mut pictured = user();
    pictured.avatar = Some(ProfileImageId::from_uuid(uid(10)));
    check("user_with_avatar", &pictured);
    check(
        "profile",
        &ProfileDto {
            user: pictured.clone(),
            bio: "Builds things.\nLikes trains.".into(),
            banner: Some(ProfileImageId::from_uuid(uid(11))),
            ..ProfileDto::default_for(pictured.clone())
        },
    );
    check(
        "update_profile_request",
        &UpdateProfileRequest {
            display_name: Some("Alice L.".into()),
            ..Default::default()
        },
    );
    check(
        "user_updated_frame",
        &ServerFrame::UserUpdated { user: pictured },
    );
}

#[test]
fn presence_types() {
    check(
        "set_presence_request",
        &SetPresenceRequest {
            presence: Presence::DoNotDisturb,
        },
    );
    check("set_activity_request", &SetActivityRequest { idle: true });
    check(
        "frame_ready_invisible",
        &ServerFrame::Ready(Ready {
            protocol: 1,
            features: vec![],
            user: user(),
            session_expires_at: datetime!(2026-12-20 10:00:00 UTC),
            presence: Presence::Invisible,
            max_attachment_bytes: None,
            public_origin: None,
            server_version: None,
            run: None,
        }),
    );
    check(
        "frame_presence_snapshot",
        &ServerFrame::PresenceSnapshot {
            statuses: vec![PresenceEntry {
                user_id: UserId::from_uuid(uid(2)),
                status: Status::Idle,
                status_text: None,
            }],
        },
    );
    check(
        "frame_presence_updated",
        &ServerFrame::PresenceUpdated(PresenceEntry {
            user_id: UserId::from_uuid(uid(2)),
            status: Status::Offline,
            status_text: None,
        }),
    );
    check(
        "frame_presence_set",
        &ServerFrame::PresenceSet {
            presence: Presence::Idle,
            status_text: None,
        },
    );
}

#[test]
fn doing_types() {
    use yapp_protocol::doing::{DoingDto, DoingKind, FriendDoing, SetDoingRequest};
    let playing = DoingDto {
        kind: DoingKind::Playing,
        name: "Counter-Strike 2".into(),
    };
    check(
        "set_doing_request",
        &SetDoingRequest {
            doing: Some(playing.clone()),
        },
    );
    check(
        "set_doing_request_nothing",
        &SetDoingRequest { doing: None },
    );
    let frame = ServerFrame::FriendDoing(FriendDoing {
        user_id: UserId::from_uuid(uid(2)),
        doing: Some(playing),
    });
    check("frame_friend_doing", &frame);
    check(
        "frame_friend_doing_nothing",
        &ServerFrame::FriendDoing(FriendDoing {
            user_id: UserId::from_uuid(uid(2)),
            doing: None,
        }),
    );
    // An older app passes over it, and nobody's log gets the name.
    let text = serde_json::to_string(&frame).unwrap();
    let older = ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap();
    assert_eq!(older, None);
    assert!(!format!("{frame:?}").contains("Counter-Strike"));
}

#[test]
fn agent_doing_types() {
    use yapp_protocol::agent_doing::{
        AgentDoing, AgentDoingDto, AgentDoingKind, SayAgentDoingRequest,
    };
    check(
        "say_agent_doing_request",
        &SayAgentDoingRequest {
            kind: AgentDoingKind::LookingUp,
            helpers: None,
        },
    );
    check(
        "say_agent_doing_request_helpers",
        &SayAgentDoingRequest {
            kind: AgentDoingKind::Helpers,
            helpers: Some(3),
        },
    );
    let frame = |doing| {
        ServerFrame::AgentDoing(AgentDoing {
            channel_id: ChannelId::from_uuid(uid(3)),
            agent_id: UserId::from_uuid(uid(2)),
            order: MessageId::from_uuid(uid(4)),
            doing,
        })
    };
    let helpers = frame(Some(AgentDoingDto {
        kind: AgentDoingKind::Helpers,
        helpers: Some(3),
        since: datetime!(2027-01-01 10:00:00 UTC),
    }));
    check("frame_agent_doing", &helpers);
    check("frame_agent_doing_over", &frame(None));
    // An older app passes over it.
    let text = serde_json::to_string(&helpers).unwrap();
    let older = ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap();
    assert_eq!(older, None);
}

fn on_a_train() -> StatusTextDto {
    StatusTextDto {
        text: "On a train until 3".into(),
        clear_at: Some(datetime!(2026-12-19 15:00:00 UTC)),
    }
}

#[test]
fn profile_extras_types() {
    check(
        "profile_extras",
        &ProfileDto {
            status_text: Some(on_a_train()),
            utc_offset_minutes: Some(60),
            here_since: Some(datetime!(2026-12-14 00:00:00 UTC)),
            colour: Some(ProfileColour::Teal),
            ..ProfileDto::default_for(user())
        },
    );
    check(
        "update_profile_extras_request",
        &UpdateProfileRequest {
            status_text: Some(Some("On a train until 3".into())),
            status_clear_at: Some(Some(datetime!(2026-12-19 15:00:00 UTC))),
            local_time: Some(true),
            utc_offset_minutes: Some(60),
            colour: Some(Some(ProfileColour::Teal)),
            ..Default::default()
        },
    );
    check(
        "update_profile_clears_request",
        &UpdateProfileRequest {
            status_text: Some(None),
            local_time: Some(false),
            colour: Some(None),
            ..Default::default()
        },
    );
    check(
        "frame_presence_updated_with_status_text",
        &ServerFrame::PresenceUpdated(PresenceEntry {
            user_id: UserId::from_uuid(uid(2)),
            status: Status::DoNotDisturb,
            status_text: Some(on_a_train()),
        }),
    );
    check(
        "frame_presence_set_with_status_text",
        &ServerFrame::PresenceSet {
            presence: Presence::Online,
            status_text: Some(StatusTextDto {
                text: "Back Monday".into(),
                clear_at: None,
            }),
        },
    );
}

#[test]
fn a_profile_request_tells_null_from_missing() {
    let req: UpdateProfileRequest =
        serde_json::from_str(r#"{"status_text": null, "colour": null}"#).unwrap();
    assert_eq!(req.status_text, Some(None), "null clears");
    assert_eq!(req.colour, Some(None));
    assert_eq!(req.status_clear_at, None, "missing keeps");
    let req: UpdateProfileRequest = serde_json::from_str(r#"{"status_clear_at": null}"#).unwrap();
    assert_eq!(req.status_clear_at, Some(None));
    let back: serde_json::Value = serde_json::to_value(UpdateProfileRequest {
        status_text: Some(None),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(back, serde_json::json!({"status_text": null}));
}

#[test]
fn an_older_app_reads_extras_as_nothing_and_older_servers_send_none() {
    // What an older server sends decodes with none of the extras.
    let old: ProfileDto = serde_json::from_value(serde_json::json!({
        "user": serde_json::to_value(user()).unwrap(),
    }))
    .unwrap();
    assert_eq!(old, ProfileDto::default_for(user()));
    let old: PresenceEntry = serde_json::from_value(serde_json::json!({
        "user_id": UserId::from_uuid(uid(2)),
        "status": "online",
    }))
    .unwrap();
    assert_eq!(old.status_text, None);
}

#[test]
fn attachment_types() {
    let photo = AttachmentDto {
        id: AttachmentId::from_uuid(uid(8)),
        name: "cat.png".into(),
        size: 48_213,
        content_type: "image/png".into(),
        image: Some(ImageInfo {
            width: 800,
            height: 600,
        }),
        sticker: false,
        voice: None,
        video: None,
    };
    let file = AttachmentDto {
        id: AttachmentId::from_uuid(uid(9)),
        name: "notes.txt".into(),
        size: 12,
        content_type: "application/octet-stream".into(),
        image: None,
        sticker: false,
        voice: None,
        video: None,
    };
    let mut with_files = message();
    with_files.attachments = vec![photo.clone(), file];
    check("message_with_attachments", &with_files);
    check(
        "post_message_request_with_attachments",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: String::new(),
            attachment_ids: vec![photo.id],
            reply_to: None,
            gif: None,
            thread_root: None,
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        },
    );
}

/// A voice message (`voice_messages.v1`).
#[test]
fn voice_message_types() {
    use yapp_protocol::voice_messages::{FILE_NAME, VoiceDto, Waveform};
    let waveform: Waveform = "0123456789abcdef".repeat(4).parse().unwrap();
    let voice = AttachmentDto {
        id: AttachmentId::from_uuid(uid(8)),
        name: FILE_NAME.into(),
        size: 96_320,
        content_type: "application/octet-stream".into(),
        image: None,
        sticker: false,
        voice: Some(VoiceDto {
            duration_ms: 23_480,
            waveform,
        }),
        video: None,
    };
    let mut sent = message();
    sent.attachments = vec![voice];
    check("message_with_voice", &sent);
}

/// A video that plays in the message (`videos.v1`).
#[test]
fn video_types() {
    use yapp_protocol::videos::{VideoCodec, VideoDto};
    let video = VideoDto {
        duration_ms: 24_133,
        width: 1080,
        height: 1920,
        codec: VideoCodec::Hevc,
    };
    let file = AttachmentDto {
        id: AttachmentId::from_uuid(uid(8)),
        name: "beach.mov".into(),
        size: 18_403_112,
        content_type: "application/octet-stream".into(),
        image: None,
        sticker: false,
        voice: None,
        video: Some(video),
    };
    let mut sent = message();
    sent.attachments = vec![file];
    check("message_with_video", &sent);

    for codec in [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1] {
        assert_eq!(serde_json::to_value(codec).unwrap(), codec.as_str());
    }
    let newer: VideoCodec = serde_json::from_str("\"av9\"").unwrap();
    assert_eq!(
        newer,
        VideoCodec::Unknown,
        "still a video, if one we can't play"
    );
}

/// What an app from before voice messages makes of one: a file to save, under a name
/// that says what it is.
#[test]
fn an_older_app_reads_a_voice_message_as_a_file() {
    #[derive(serde::Deserialize)]
    struct Before {
        name: String,
        content_type: String,
        image: Option<ImageInfo>,
    }
    let frozen = include_str!("golden/message_with_voice.json");
    let mut message: serde_json::Value = serde_json::from_str(frozen).unwrap();
    let file: Before = serde_json::from_value(message["attachments"][0].take()).unwrap();
    assert_eq!(file.name, "Voice message.ogg");
    assert_eq!(file.content_type, "application/octet-stream");
    assert_eq!(file.image, None);
}

#[test]
fn a_waveform_is_64_levels_in_64_digits() {
    use yapp_protocol::voice_messages::Waveform;
    let mut levels = [0; Waveform::PARTS];
    (levels[0], levels[1], levels[63]) = (9, 200, 10);
    let text = Waveform::new(levels).to_string();
    assert_eq!(text, format!("9f{}a", "0".repeat(61)), "200 is the loudest");
    assert_eq!(text.parse(), Ok(Waveform::new(levels)));
    let not = [
        "",
        "f",
        &"F".repeat(64),
        &"0".repeat(65),
        &"g".repeat(64),
        &"é".repeat(32),
    ];
    for bad in not {
        assert!(bad.parse::<Waveform>().is_err(), "{bad:?}");
    }
}

#[test]
fn read_state_types() {
    check(
        "mark_read_request",
        &MarkReadRequest {
            seq: Seq::try_from(41).unwrap(),
        },
    );
    check(
        "frame_read_updated",
        &ServerFrame::ReadUpdated {
            channel_id: ChannelId::from_uuid(uid(3)),
            seq: Seq::try_from(41).unwrap(),
            exact: false,
        },
    );
}

/// Mark unread (`read.unread.v1`): from a message on, so the mark goes just before it,
/// and your other devices hear the mark moved back (`exact`). Older apps ignore `exact`
/// and keep it read; they never move a mark back.
#[test]
fn mark_unread_types() {
    check(
        "mark_unread_request",
        &MarkUnreadRequest {
            from: Seq::try_from(42).unwrap(),
        },
    );
    check(
        "frame_read_updated_back",
        &ServerFrame::ReadUpdated {
            channel_id: ChannelId::from_uuid(uid(3)),
            seq: Seq::try_from(41).unwrap(),
            exact: true,
        },
    );
}

#[test]
fn moderation_types() {
    check(
        "audit_log_response",
        &AuditLogResponse {
            entries: vec![AuditEntryDto {
                id: 7,
                action: AuditAction::MessageDeleted,
                actor: Some(user()),
                target: Some(user()),
                detail: "#general".into(),
                at: datetime!(2026-12-14 03:00:00 UTC),
            }],
            has_more: false,
        },
    );
    check(
        "ban_request",
        &BanRequest {
            reason: "spam".into(),
        },
    );
    check(
        "list_bans_response",
        &ListBansResponse {
            bans: vec![BanDto {
                user: user(),
                banned_by: Some(user()),
                reason: "spam".into(),
                at: datetime!(2026-12-14 03:00:00 UTC),
            }],
        },
    );
    check(
        "list_blocks_response",
        &ListBlocksResponse {
            users: vec![user()],
        },
    );
    check(
        "rate_limit_hits_response",
        &RateLimitHitsResponse {
            hits: vec![RateLimitHitDto {
                user: user(),
                limit: RateLimitKind::Messages,
                count: 3,
                first_at: datetime!(2026-12-14 03:00:00 UTC),
                last_at: datetime!(2026-12-14 03:00:40 UTC),
            }],
        },
    );
    let unknown: AuditAction = serde_json::from_str("\"something_new\"").unwrap();
    assert_eq!(
        unknown,
        AuditAction::Unknown,
        "newer servers' actions still decode"
    );
}

#[test]
fn voice_types() {
    let lounge = ChannelId::from_uuid(uid(3));
    let alice = UserId::from_uuid(uid(1));
    check(
        "create_voice_channel_request",
        &CreateChannelRequest {
            name: "Lounge".into(),
            kind: ChannelKind::Public,
            medium: ChannelMedium::Voice,
        },
    );
    check(
        "voice_channel",
        &ChannelDto {
            id: lounge,
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            name: "lounge".into(),
            kind: ChannelKind::Public,
            medium: ChannelMedium::Voice,
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            topic: String::new(),
            muted: false,
            muted_until: None,
            slow_mode_s: 0,
            room: None,
            access: Default::default(),
            repository: None,
        },
    );
    check(
        "join_voice_request",
        &JoinVoiceRequest {
            self_mute: true,
            self_deaf: false,
        },
    );
    check(
        "reclaim_voice_request",
        &ReclaimVoiceRequest {
            self_mute: true,
            self_deaf: false,
            sharing: Some(yapp_protocol::share::ShareDto {
                kind: Some(yapp_protocol::share::ShareKind::Window),
                since: datetime!(2026-12-22 18:00:00 UTC),
                sound: false,
            }),
            second_share: None,
            only_sound: None,
        },
    );
    let muted = VoiceStateDto {
        user_id: alice,
        channel_id: lounge,
        self_mute: true,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    };
    check(
        "join_voice_response",
        &JoinVoiceResponse {
            states: vec![muted],
            media: None,
            direct: None,
        },
    );
    check(
        "join_voice_response_with_media",
        &JoinVoiceResponse {
            states: vec![muted],
            media: Some(MediaGrantDto {
                engine: MediaEngine::LiveKit,
                url: "wss://media.example.org".into(),
                room: "01900000-0000-7000-8000-000000000003".into(),
                token: "header.claims.signature".into(),
                expires_at: time::macros::datetime!(2026-12-14 12:10 UTC),
                sources: vec![yapp_protocol::share::MediaSource::Microphone],
                share_max_kbps: None,
            }),
            direct: None,
        },
    );
    check(
        "update_voice_request",
        &UpdateVoiceRequest {
            self_mute: None,
            self_deaf: Some(true),
        },
    );
    check(
        "frame_voice_snapshot",
        &ServerFrame::VoiceSnapshot {
            states: vec![muted],
        },
    );
    check(
        "frame_voice_joined",
        &ServerFrame::VoiceJoined(VoiceStateDto {
            self_mute: true,
            self_deaf: true,
            ..muted
        }),
    );
    check(
        "frame_voice_left",
        &ServerFrame::VoiceLeft {
            user_id: alice,
            channel_id: lounge,
        },
    );
    check(
        "frame_stickers_changed_workspace",
        &ServerFrame::StickersChanged {
            workspace_id: Some(WorkspaceId::from_uuid(uid(9))),
        },
    );
    check(
        "frame_stickers_changed_mine",
        &ServerFrame::StickersChanged { workspace_id: None },
    );
    check(
        "frame_typing_started",
        &ServerFrame::TypingStarted {
            channel_id: lounge,
            user_id: alice,
        },
    );
    check("frame_directory_changed", &ServerFrame::DirectoryChanged);
    check(
        "frame_voice_seat_here",
        &ServerFrame::VoiceSeat {
            channel_id: Some(lounge),
        },
    );
    check(
        "frame_voice_seat_elsewhere",
        &ServerFrame::VoiceSeat { channel_id: None },
    );
}

// Screen sharing (M2b, `share.v1`).

#[test]
fn share_types() {
    use yapp_protocol::share::{MediaSource, ShareDto, ShareKind, StartShareRequest};
    check(
        "start_share_request",
        &StartShareRequest {
            kind: Some(ShareKind::Window),
            sound: false,
        },
    );
    check(
        "start_share_request_with_sound",
        &StartShareRequest {
            kind: Some(ShareKind::Window),
            sound: true,
        },
    );
    check(
        "share_with_sound",
        &ShareDto {
            kind: Some(ShareKind::Screen),
            since: datetime!(2026-12-15 18:30 UTC),
            sound: true,
        },
    );
    check(
        "start_share_request_without_kind",
        &StartShareRequest::default(),
    );
    check(
        "frame_voice_joined_sharing",
        &ServerFrame::VoiceJoined(VoiceStateDto {
            user_id: UserId::from_uuid(uid(1)),
            channel_id: ChannelId::from_uuid(uid(3)),
            self_mute: false,
            self_deaf: false,
            sharing: Some(ShareDto {
                kind: Some(ShareKind::Screen),
                since: datetime!(2026-12-15 18:30 UTC),
                sound: false,
            }),
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        }),
    );
    check(
        "media_grant_with_sharing",
        &MediaGrantDto {
            engine: MediaEngine::LiveKit,
            url: "wss://media.example.org".into(),
            room: "01900000-0000-7000-8000-000000000003".into(),
            token: "header.claims.signature".into(),
            expires_at: datetime!(2026-12-15 18:31 UTC),
            sources: vec![
                MediaSource::Microphone,
                MediaSource::ScreenShare,
                MediaSource::ScreenShareAudio,
            ],
            share_max_kbps: None,
        },
    );
    // A server whose owner set how much a share may use.
    check(
        "media_grant_with_share_limit",
        &MediaGrantDto {
            engine: MediaEngine::LiveKit,
            url: "wss://media.example.org".into(),
            room: "01900000-0000-7000-8000-000000000003".into(),
            token: "header.claims.signature".into(),
            expires_at: datetime!(2027-01-01 18:31 UTC),
            sources: vec![MediaSource::Microphone, MediaSource::ScreenShare],
            share_max_kbps: Some(12_000),
        },
    );
}

// Camera in calls (`camera.v1`, docs/plans/2026-12-21-camera.md).

#[test]
fn camera_types() {
    use yapp_protocol::share::MediaSource;
    check(
        "frame_voice_joined_camera",
        &ServerFrame::VoiceJoined(VoiceStateDto {
            user_id: UserId::from_uuid(uid(1)),
            channel_id: ChannelId::from_uuid(uid(3)),
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: true,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        }),
    );
    check(
        "media_grant_with_camera",
        &MediaGrantDto {
            engine: MediaEngine::LiveKit,
            url: "wss://media.example.org".into(),
            room: "01900000-0000-7000-8000-000000000003".into(),
            token: "header.claims.signature".into(),
            expires_at: datetime!(2026-12-21 18:31 UTC),
            sources: vec![
                MediaSource::Microphone,
                MediaSource::ScreenShare,
                MediaSource::ScreenShareAudio,
                MediaSource::Camera,
            ],
            share_max_kbps: None,
        },
    );
    check(
        "error_cameras_full",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::CamerasFull,
                message: "12 cameras are on in this call: that's as many as a call may have".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
    assert_eq!(yapp_protocol::version::CAMERA, "camera.v1");
    assert!(
        yapp_protocol::version::app_features().contains(&yapp_protocol::version::CAMERA),
        "the app turns a camera on (camera slice 3), so it names camera.v1"
    );
}

#[test]
fn a_camera_that_is_off_is_left_out() {
    let state = VoiceStateDto {
        user_id: UserId::from_uuid(uid(1)),
        channel_id: ChannelId::from_uuid(uid(3)),
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    };
    let text = serde_json::to_string(&state).unwrap();
    assert!(!text.contains("camera"), "{text}");
    let from_an_older_server: VoiceStateDto = serde_json::from_str(
        r#"{"user_id":"01900000-0000-7000-8000-000000000001","channel_id":"01900000-0000-7000-8000-000000000003"}"#,
    )
    .unwrap();
    assert_eq!(from_an_older_server, state, "no field reads as off");
}

// Hosting voice (`voice.host.v1`).

#[test]
fn voice_host_types() {
    use yapp_protocol::share::MediaSource;
    use yapp_protocol::voice_host::*;
    let (kim, mira) = (UserId::from_uuid(uid(1)), UserId::from_uuid(uid(6)));
    let (lounge, studio) = (ChannelId::from_uuid(uid(3)), ChannelId::from_uuid(uid(4)));
    check(
        "move_people_request",
        &MovePeopleRequest {
            to: studio,
            user_ids: vec![kim, mira],
        },
    );
    let outcomes = [
        MoveOutcome::Moved,
        MoveOutcome::NotThere,
        MoveOutcome::CannotJoin,
        MoveOutcome::RoomFull,
        MoveOutcome::AboveYou,
        MoveOutcome::Reconnecting,
        MoveOutcome::AppTooOld,
        MoveOutcome::TooOften,
    ];
    let people = outcomes.map(|outcome| MovedDto {
        user_id: kim,
        outcome,
    });
    check(
        "move_people_response",
        &MovePeopleResponse {
            people: people.to_vec(),
        },
    );
    check("voice_mute_request", &VoiceMuteRequest { minutes: 15 });
    check(
        "voice_settings_request",
        &VoiceSettingsRequest {
            everyone_moves: true,
        },
    );
    check("set_tone_request", &SetToneRequest { tone: Tone::Play });
    check(
        "frame_voice_moved",
        &ServerFrame::VoiceMoved {
            by: mira,
            from: lounge,
            to: studio,
        },
    );
    check(
        "frame_voice_disconnected",
        &ServerFrame::VoiceDisconnected {
            by: mira,
            channel_id: lounge,
        },
    );
    check(
        "frame_voice_rights_muted",
        &ServerFrame::VoiceRights {
            channel_id: lounge,
            sources: vec![
                MediaSource::ScreenShare,
                MediaSource::ScreenShareAudio,
                MediaSource::Camera,
            ],
            reason: Some(HeldBackBy::Mute),
            until: Some(datetime!(2026-12-22 15:40 UTC)),
        },
    );
    check(
        "frame_voice_rights_back",
        &ServerFrame::VoiceRights {
            channel_id: lounge,
            sources: vec![MediaSource::Microphone],
            reason: None,
            until: None,
        },
    );
    check(
        "held_back_by",
        &[
            HeldBackBy::TimeOut,
            HeldBackBy::Mute,
            HeldBackBy::Lockdown,
            HeldBackBy::Rules,
            HeldBackBy::Limited,
        ],
    );
    check(
        "frame_voice_joined_muted_by_staff",
        &ServerFrame::VoiceJoined(VoiceStateDto {
            user_id: kim,
            channel_id: lounge,
            self_mute: true,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: true,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        }),
    );
    check("rate_limit_voice_host", &RateLimitKind::VoiceHost);
    check("rate_limit_server_busy", &RateLimitKind::ServerBusy);
    check(
        "error_voice_muted",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::VoiceMuted,
                message: "a moderator muted you here until 2026-12-22 15:40".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
    check(
        "voice_audit_actions",
        &[
            AuditAction::VoiceMoved,
            AuditAction::VoiceDisconnected,
            AuditAction::VoiceMuted,
            AuditAction::VoiceUnmuted,
            AuditAction::VoiceSettingsChanged,
        ],
    );
    use yapp_protocol::version::{FEATURES, VOICE_HOST, app_features};
    assert_eq!(VOICE_HOST, "voice.host.v1");
    assert!(FEATURES.contains(&VOICE_HOST));
    assert!(
        app_features().contains(&VOICE_HOST),
        "the app says who moved you before your microphone opens"
    );
    use yapp_protocol::version::VOICE_RECLAIM;
    assert_eq!(VOICE_RECLAIM, "voice.reclaim.v1");
    assert!(FEATURES.contains(&VOICE_RECLAIM) && app_features().contains(&VOICE_RECLAIM));
}

// Terminals shared in calls (`terminal.v1`).

#[test]
fn terminal_types() {
    use yapp_domain::TerminalId;
    use yapp_protocol::terminal::*;
    let (kim, mira) = (UserId::from_uuid(uid(1)), UserId::from_uuid(uid(6)));
    let id = TerminalId::from_uuid(uid(9));
    let share = TerminalShareDto {
        id,
        since: datetime!(2026-12-22 15:40 UTC),
    };
    check("terminal_share", &share);
    let sharing = VoiceStateDto {
        user_id: kim,
        channel_id: ChannelId::from_uuid(uid(3)),
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: Some(share),
        aside: None,
        second_share: None,
        asking: None,
    };
    check(
        "frame_voice_joined_terminal",
        &ServerFrame::VoiceJoined(sharing),
    );
    check(
        "frame_terminal_watchers",
        &ServerFrame::TerminalWatchers {
            id,
            watchers: vec![kim, mira],
            fresh: vec![mira],
        },
    );
    check(
        "frame_terminal_watchers_nobody",
        &ServerFrame::TerminalWatchers {
            id,
            watchers: Vec::new(),
            fresh: Vec::new(),
        },
    );
    check(
        "frame_terminal_unwatched",
        &ServerFrame::TerminalUnwatched { user_id: mira, id },
    );
    let stopped = VoiceStateDto {
        terminal: None,
        ..sharing
    };
    let text = serde_json::to_string(&stopped).unwrap();
    assert!(!text.contains("terminal"), "left out when not: {text}");
    use yapp_protocol::version::{FEATURES, TERMINAL, app_features};
    assert_eq!(TERMINAL, "terminal.v1");
    assert!(FEATURES.contains(&TERMINAL));
    assert!(
        app_features().contains(&TERMINAL),
        "apps show and share one"
    );
}

#[test]
fn watching_a_terminal_names_its_person_in_the_body() {
    use yapp_protocol::terminal::{RemoveWatcherRequest, WatchTerminalRequest};
    use yapp_protocol::version::{TERMINAL_WATCHING, app_features};
    let user_id = UserId::from_uuid(uid(1));
    check("watch_terminal_request", &WatchTerminalRequest { user_id });
    check("remove_watcher_request", &RemoveWatcherRequest { user_id });
    assert_eq!(TERMINAL_WATCHING, "terminal.watching.v1");
    assert!(app_features().contains(&TERMINAL_WATCHING));
}

#[test]
fn voice_rate_limit() {
    check("rate_limit_voice", &RateLimitKind::Voice);
}

// Voice pings (fast voice slice 2a, `voice.ping.v1`).

#[test]
fn voice_ping_types() {
    use yapp_protocol::ping::{VoicePingDto, VoicePingRequest};
    check("voice_ping_request", &VoicePingRequest { rtt_ms: 42 });
    check(
        "frame_voice_pings",
        &ServerFrame::VoicePings {
            channel_id: ChannelId::from_uuid(uid(3)),
            pings: vec![
                VoicePingDto {
                    user_id: UserId::from_uuid(uid(1)),
                    rtt_ms: 12,
                },
                VoicePingDto {
                    user_id: UserId::from_uuid(uid(6)),
                    rtt_ms: 5_000,
                },
            ],
        },
    );
    check("rate_limit_voice_pings", &RateLimitKind::VoicePings);
}

#[test]
fn a_voice_ping_must_be_a_whole_number_of_milliseconds() {
    use yapp_protocol::ping::VoicePingRequest;
    for bad in [
        r#"{"rtt_ms":-1}"#,
        r#"{"rtt_ms":12.5}"#,
        r#"{"rtt_ms":"12"}"#,
        r#"{"rtt_ms":4294967296}"#,
        r#"{}"#,
    ] {
        assert!(
            serde_json::from_str::<VoicePingRequest>(bad).is_err(),
            "{bad} is refused"
        );
    }
}

#[test]
fn an_older_decoder_ignores_voice_pings() {
    let frame = ServerFrame::VoicePings {
        channel_id: ChannelId::from_uuid(uid(3)),
        pings: Vec::new(),
    };
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(
        ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap(),
        None
    );
    assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
}

#[test]
fn what_older_servers_send_reads_as_no_sharing() {
    use yapp_protocol::share::MediaSource;
    // As M2a's servers send it.
    let joined: JoinVoiceResponse = serde_json::from_str(
        r#"{
            "media": {
                "engine": "livekit",
                "expires_at": "2026-12-14T12:10:00Z",
                "room": "01900000-0000-7000-8000-000000000003",
                "token": "header.claims.signature",
                "url": "wss://media.example.org"
            },
            "states": [{
                "channel_id": "01900000-0000-7000-8000-000000000003",
                "self_mute": true,
                "user_id": "01900000-0000-7000-8000-000000000001"
            }]
        }"#,
    )
    .unwrap();
    let pass = joined.media.unwrap();
    assert_eq!(
        pass.sources,
        vec![MediaSource::Microphone],
        "a pass that doesn't list its sources is the microphone's"
    );
    assert_eq!(joined.states[0].sharing, None);
}

#[test]
fn sources_and_kinds_this_app_does_not_know_still_read() {
    use yapp_protocol::share::{MediaSource, ShareDto, ShareKind, StartShareRequest};
    let sources: Vec<MediaSource> = serde_json::from_str(r#"["microphone","hologram"]"#).unwrap();
    assert_eq!(sources, vec![MediaSource::Microphone, MediaSource::Unknown]);
    let share: ShareDto =
        serde_json::from_str(r#"{"kind":"application","since":"2026-12-15T18:30:00Z"}"#).unwrap();
    assert_eq!(share.kind, Some(ShareKind::Other));
    assert!(!share.sound, "nobody said that it has any");
    let start: StartShareRequest = serde_json::from_str(r#"{"kind":"application"}"#).unwrap();
    assert_eq!(
        start.kind,
        Some(ShareKind::Other),
        "a kind from a newer app reads as other"
    );
}

#[test]
fn reaction_types() {
    let thumbs = |count, me| ReactionDto {
        emoji: ReactionEmoji::parse("👍").unwrap(),
        count,
        me,
    };
    check(
        "reactions_response",
        &ReactionsResponse {
            reactions: vec![thumbs(2, true)],
            rev: 7,
        },
    );
    check(
        "frame_reaction_changed",
        &ServerFrame::ReactionChanged(ReactionChange {
            channel_id: ChannelId::from_uuid(uid(3)),
            message_id: MessageId::from_uuid(uid(4)),
            rev: 7,
            reactions: vec![thumbs(2, false)],
            user_id: UserId::from_uuid(uid(1)),
            emoji: ReactionEmoji::parse("👍").unwrap(),
            added: true,
        }),
    );
}

#[test]
fn custom_emoji_types() {
    let parrot = CustomEmojiDto {
        id: CustomEmojiId::from_uuid(uid(9)),
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        name: CustomEmojiName::parse("party_parrot").unwrap(),
        created_by: Some(UserId::from_uuid(uid(1))),
    };
    check(
        "custom_emoji_list",
        &CustomEmojiListResponse {
            emoji: vec![parrot],
        },
    );
    check(
        "frame_emoji_changed",
        &ServerFrame::EmojiChanged {
            workspace_id: WorkspaceId::from_uuid(uid(2)),
        },
    );
    check(
        "reaction_custom",
        &ReactionEmoji::parse(":party_parrot:").unwrap(),
    );
}

#[test]
fn sticker_types() {
    let image = ImageInfo {
        width: 160,
        height: 160,
    };
    check(
        "sticker_list",
        &StickerListResponse {
            stickers: vec![
                StickerDto {
                    id: StickerId::from_uuid(uid(10)),
                    name: StickerName::parse("Thumbs up").unwrap(),
                    workspace_id: Some(WorkspaceId::from_uuid(uid(2))),
                    image,
                },
                StickerDto {
                    id: StickerId::from_uuid(uid(11)),
                    name: StickerName::parse("Mine").unwrap(),
                    workspace_id: None,
                    image,
                },
            ],
        },
    );
    check(
        "sticker_attachment",
        &AttachmentDto {
            id: AttachmentId::from_uuid(uid(12)),
            name: "Thumbs up.png".into(),
            size: 2048,
            content_type: "image/png".into(),
            image: Some(image),
            sticker: true,
            voice: None,
            video: None,
        },
    );
}

#[test]
fn a_media_engine_this_app_does_not_know_reads_as_unsupported() {
    let grant: MediaGrantDto = serde_json::from_value(serde_json::json!({
        "engine": "some-future-engine",
        "url": "wss://media.example.org",
        "room": "r",
        "token": "t",
        "expires_at": "2026-12-14T12:10:00Z",
    }))
    .expect("still a pass");
    assert_eq!(grant.engine, MediaEngine::Unsupported);
}

#[test]
fn gif_types() {
    let file = |name: &str, px: u32| GifFileDto {
        url: format!("https://static.example.org/{name}"),
        width: px,
        height: px,
        size: 1234,
    };
    let gif = GifDto {
        id: "happy-cat-AbC123".into(),
        title: "Happy cat".into(),
        preview: file("sm.webp", 220),
        full: file("hd.webp", 498),
        still: file("sm.jpg", 220),
    };
    check(
        "gif_page",
        &GifPageDto {
            provider: "KLIPY".into(),
            gifs: vec![gif.clone()],
            next_page: Some(2),
        },
    );
    check(
        "send_gif_request",
        &SendGifRequest {
            client_message_id: ClientMessageId::from_uuid(Uuid::from_u128(9)),
            gif_id: "happy-cat-AbC123".into(),
            query: Some("happy cat".into()),
            reply_to: None,
        },
    );
    check(
        "post_message_request_with_gif",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: "look @bob".into(),
            attachment_ids: Vec::new(),
            reply_to: Some(MessageId::from_uuid(uid(4))),
            gif: Some(GifChoice {
                gif_id: "happy-cat-AbC123".into(),
                query: Some("happy cat".into()),
            }),
            thread_root: None,
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        },
    );
    check(
        "message_with_gif",
        &MessageDto {
            components: Vec::new(),
            body: String::new(),
            gif: Some(gif),
            ..message()
        },
    );
}

#[test]
fn call_types() {
    use yapp_protocol::gateway::{RingDto, RingEnd};
    let dm = ChannelId::from_uuid(uid(3));
    let ring = RingDto {
        channel_id: dm,
        from: UserId::from_uuid(uid(1)),
        since: datetime!(2026-12-15 09:00:00 UTC),
    };
    check(
        "frame_call_rings",
        &ServerFrame::CallRings { rings: vec![ring] },
    );
    check("frame_call_ringing", &ServerFrame::CallRinging(ring));
    check(
        "frame_call_ring_ended",
        &ServerFrame::CallRingEnded {
            channel_id: dm,
            reason: RingEnd::AnsweredElsewhere,
        },
    );
    check(
        "frame_call_declined",
        &ServerFrame::CallDeclined {
            channel_id: dm,
            user_id: UserId::from_uuid(uid(2)),
        },
    );
    check(
        "frame_call_rung",
        &ServerFrame::CallRung {
            channel_id: dm,
            user_id: UserId::from_uuid(uid(2)),
            rest_s: 60,
        },
    );
    check("rate_limit_rings", &RateLimitKind::Rings);
    let record = CallRecordDto {
        started_at: datetime!(2026-12-15 09:00:00 UTC),
        ended_at: datetime!(2026-12-15 09:12:30 UTC),
        missed: false,
    };
    assert_eq!(record.duration(), time::Duration::seconds(750));
    check(
        "message_call_record",
        &MessageDto {
            components: Vec::new(),
            body: "Call, 12 min".into(),
            call: Some(record),
            ..message()
        },
    );
    check(
        "message_missed_call",
        &MessageDto {
            components: Vec::new(),
            body: "Missed call".into(),
            call: Some(CallRecordDto {
                ended_at: record.started_at,
                missed: true,
                ..record
            }),
            ..message()
        },
    );
    check("rate_limit_calls", &RateLimitKind::Calls);
}

#[test]
fn a_ring_end_this_app_does_not_know_reads_as_unknown() {
    use yapp_protocol::gateway::RingEnd;
    let frame = ServerFrame::decode(
        r#"{"t":"call.ring_ended","d":{"channel_id":"01900000-0000-7000-8000-000000000003","reason":"some_future_reason"}}"#,
    )
    .unwrap();
    assert!(matches!(
        frame,
        Some(ServerFrame::CallRingEnded {
            reason: RingEnd::Unknown,
            ..
        })
    ));
}

fn thread() -> ThreadDto {
    ThreadDto {
        root_id: MessageId::from_uuid(uid(4)),
        channel_id: ChannelId::from_uuid(uid(3)),
        last_seq: Seq::try_from(3).unwrap(),
        reply_count: 3,
        last_reply_at: datetime!(2026-12-15 09:30:00 UTC),
        repliers: vec![UserDto {
            id: UserId::from_uuid(uid(2)),
            username: "bob".into(),
            display_name: "Bob".into(),
            avatar: None,
            bot: false,
        }],
        rev: 9,
    }
}

/// A reply only in the thread under `message()`: no channel seq.
fn thread_reply() -> MessageDto {
    MessageDto {
        components: Vec::new(),
        id: MessageId::from_uuid(uid(7)),
        seq: None,
        body: "in the thread".into(),
        reply_to: Some(ReplyRef {
            id: MessageId::from_uuid(uid(8)),
            seq: None,
            thread_seq: Some(Seq::try_from(2).unwrap()),
        }),
        thread_root: Some(MessageId::from_uuid(uid(4))),
        thread_seq: Some(Seq::try_from(3).unwrap()),
        ..message()
    }
}

#[test]
fn thread_types() {
    check(
        "post_message_request_in_thread",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: "in the thread".into(),
            attachment_ids: Vec::new(),
            reply_to: None,
            gif: None,
            thread_root: Some(MessageId::from_uuid(uid(4))),
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        },
    );
    check(
        "post_message_request_queued_in_thread",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(7)),
            body: "from the train".into(),
            attachment_ids: Vec::new(),
            reply_to: None,
            gif: None,
            thread_root: Some(MessageId::from_uuid(uid(4))),
            also_in_channel: false,
            poll: None,
            silent: false,
            thread_read_seq: Some(Seq::try_from(3).unwrap()),
            way: None,
            model: None,
            effort: None,
        },
    );
    check(
        "post_message_request_also_in_channel",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(6)),
            body: "here and there".into(),
            attachment_ids: Vec::new(),
            reply_to: Some(MessageId::from_uuid(uid(4))),
            gif: None,
            thread_root: Some(MessageId::from_uuid(uid(4))),
            also_in_channel: true,
            poll: None,
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        },
    );
    check(
        "frame_thread_reply",
        &ServerFrame::ThreadReply {
            message: thread_reply(),
        },
    );
    check(
        "frame_thread_reply_updated",
        &ServerFrame::ThreadReplyUpdated {
            message: MessageDto {
                components: Vec::new(),
                body: String::new(),
                deleted: true,
                rev: 10,
                ..thread_reply()
            },
        },
    );
    check(
        "frame_thread_updated",
        &ServerFrame::ThreadUpdated { thread: thread() },
    );
    let state = ThreadStateDto {
        channel_id: ChannelId::from_uuid(uid(2)),
        root_id: MessageId::from_uuid(uid(4)),
        following: true,
        read_seq: Seq::try_from(2).unwrap(),
    };
    check("frame_thread_state", &ServerFrame::ThreadState(state));
    check(
        "followed_threads_response",
        &FollowedThreadsResponse {
            threads: vec![FollowedThreadDto {
                root: MessageDto {
                    components: Vec::new(),
                    thread: Some(thread()),
                    ..message()
                },
                read_seq: Seq::try_from(2).unwrap(),
            }],
        },
    );
    check(
        "thread_page_response",
        &ThreadPageResponse {
            root: MessageDto {
                components: Vec::new(),
                thread: Some(thread()),
                ..message()
            },
            messages: vec![thread_reply()],
            has_more: false,
        },
    );
}

/// The frame types an app from before threads knows (its `KNOWN_SERVER_FRAMES`).
const BEFORE_THREADS: &[&str] = &[
    "ready",
    "message.created",
    "message.updated",
    "channel.revised",
    "read.updated",
    "user.updated",
    "presence.snapshot",
    "presence.updated",
    "presence.set",
    "voice.snapshot",
    "voice.joined",
    "voice.left",
    "voice.seat",
    "typing.started",
    "directory.changed",
    "reaction.changed",
    "emoji.changed",
    "stickers.changed",
    "call.rings",
    "call.ringing",
    "call.ring_ended",
    "call.declined",
    "channel.reset",
    "channel.unavailable",
    "resync_required",
];

#[test]
fn an_older_decoder_ignores_thread_frames() {
    let frames = [
        ServerFrame::ThreadReply {
            message: thread_reply(),
        },
        ServerFrame::ThreadReplyUpdated {
            message: thread_reply(),
        },
        ServerFrame::ThreadUpdated { thread: thread() },
    ];
    for frame in frames {
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(
            ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap(),
            None,
            "{text}"
        );
        assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
    }
    // A root with a summary still reads as a plain message to it.
    let root = ServerFrame::MessageCreated {
        message: MessageDto {
            components: Vec::new(),
            thread: Some(thread()),
            ..message()
        },
    };
    let text = serde_json::to_string(&root).unwrap();
    assert!(matches!(
        ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap(),
        Some(ServerFrame::MessageCreated { .. })
    ));
}

#[test]
fn a_message_with_a_seq_encodes_as_before_threads() {
    let encoded = serde_json::to_value(message()).unwrap();
    assert_eq!(encoded["seq"], 42);
    for field in ["thread_root", "thread_seq", "thread"] {
        assert!(encoded.get(field).is_none(), "{field} left out");
    }
}

#[test]
fn the_features_header_names_threads() {
    use yapp_protocol::version::{THREADS, header_names};
    assert!(header_names("threads.v1", THREADS));
    assert!(header_names("x.v1, threads.v1", THREADS));
    assert!(!header_names("threads.v10", THREADS));
    assert!(!header_names("", THREADS));
}

fn poll(mine: Option<Vec<PollOptionId>>) -> yapp_protocol::polls::PollDto {
    use yapp_protocol::polls::{PollDto, PollOptionDto};
    PollDto {
        options: vec![
            PollOptionDto {
                id: PollOptionId::from_uuid(uid(20)),
                text: "Pizza".into(),
                votes: 2,
            },
            PollOptionDto {
                id: PollOptionId::from_uuid(uid(21)),
                text: "Sushi".into(),
                votes: 1,
            },
        ],
        choice: PollChoice::One,
        ends_at: Some(datetime!(2026-12-14 10:24:00 UTC)),
        closed: false,
        voters: 3,
        mine,
    }
}

#[test]
fn poll_types() {
    use yapp_protocol::polls::*;
    let pizza = PollOptionId::from_uuid(uid(20));
    check(
        "post_message_request_poll",
        &PostMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: String::new(),
            attachment_ids: Vec::new(),
            reply_to: None,
            gif: None,
            thread_root: None,
            also_in_channel: false,
            poll: Some(NewPoll {
                question: "Lunch on Friday?".into(),
                options: vec!["Pizza".into(), "Sushi".into()],
                choice: PollChoice::Many,
                ends_in_secs: Some(86_400),
            }),
            silent: false,
            thread_read_seq: None,
            way: None,
            model: None,
            effort: None,
        },
    );
    check(
        "message_with_poll",
        &MessageDto {
            body: "Lunch on Friday?".into(),
            poll: Some(poll(Some(vec![pizza]))),
            event: None,
            ..message()
        },
    );
    check(
        "poll_response",
        &PollResponse {
            poll: poll(Some(vec![pizza])),
            rev: 9,
        },
    );
    check(
        "edit_poll_request",
        &EditPollRequest {
            question: "Lunch on Saturday?".into(),
            options: Some(vec!["Pizza".into(), "Tacos".into()]),
        },
    );
    check(
        "poll_voters_response",
        &PollVotersResponse {
            options: vec![
                OptionVoters {
                    option_id: pizza,
                    voters: vec![user()],
                },
                OptionVoters {
                    option_id: PollOptionId::from_uuid(uid(21)),
                    voters: Vec::new(),
                },
            ],
        },
    );
    check(
        "frame_poll_changed",
        &ServerFrame::PollChanged(PollChange {
            channel_id: ChannelId::from_uuid(uid(3)),
            message_id: MessageId::from_uuid(uid(4)),
            rev: 9,
            poll: poll(None),
            vote: Some(VoteDto {
                user_id: UserId::from_uuid(uid(1)),
                choices: vec![pizza],
            }),
        }),
    );
    check(
        "error_poll_closed",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::PollClosed,
                message: "this poll has ended".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
    check("rate_limit_votes", &RateLimitKind::Votes);
}

#[test]
fn an_app_from_before_polls_reads_the_question_as_text() {
    let frame = ServerFrame::PollChanged(yapp_protocol::polls::PollChange {
        channel_id: ChannelId::from_uuid(uid(3)),
        message_id: MessageId::from_uuid(uid(4)),
        rev: 9,
        poll: poll(None),
        vote: None,
    });
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(
        ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap(),
        None,
        "an unknown frame is skipped"
    );
    assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
    let created = ServerFrame::MessageCreated {
        message: MessageDto {
            body: "Lunch on Friday?".into(),
            poll: Some(poll(None)),
            event: None,
            ..message()
        },
    };
    let json = serde_json::to_value(&created).unwrap();
    assert_eq!(json["d"]["message"]["body"], "Lunch on Friday?");
    assert!(json["d"]["message"]["poll"].get("mine").is_none());
}

#[test]
fn golden_send_later_and_silently() {
    use yapp_domain::ScheduledMessageId;
    use yapp_protocol::scheduled::*;
    let waiting = ScheduledMessageDto {
        id: ScheduledMessageId::from_uuid(uid(30)),
        channel_id: ChannelId::from_uuid(uid(3)),
        client_message_id: ClientMessageId::from_uuid(uid(5)),
        body: "standup in five".into(),
        reply_to: None,
        thread_root: None,
        silent: true,
        send_at: datetime!(2026-12-17 08:00:00 UTC),
        failed: None,
    };
    check(
        "schedule_message_request",
        &ScheduleMessageRequest {
            client_message_id: ClientMessageId::from_uuid(uid(5)),
            body: "standup in five".into(),
            reply_to: None,
            thread_root: None,
            silent: true,
            send_at: datetime!(2026-12-17 08:00:00 UTC),
        },
    );
    check(
        "edit_scheduled_request",
        &EditScheduledRequest {
            body: Some("standup now".into()),
            send_at: None,
            silent: None,
        },
    );
    check(
        "scheduled_list_response",
        &ScheduledListResponse {
            messages: vec![
                waiting.clone(),
                ScheduledMessageDto {
                    id: ScheduledMessageId::from_uuid(uid(31)),
                    silent: false,
                    failed: Some("You can no longer post there.".into()),
                    ..waiting.clone()
                },
            ],
        },
    );
    check(
        "frame_scheduled_changed",
        &ServerFrame::ScheduledChanged(ScheduledListResponse {
            messages: vec![waiting],
        }),
    );
    check(
        "message_silent",
        &MessageDto {
            silent: true,
            ..message()
        },
    );
}

#[test]
fn an_older_servers_ready_has_no_version() {
    let text = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/frame_ready.json"),
    )
    .unwrap();
    let Some(ServerFrame::Ready(ready)) = ServerFrame::decode(&text).unwrap() else {
        panic!("expected ready");
    };
    assert_eq!(ready.server_version, None);
    assert_eq!(ready.run, None);
}

#[test]
fn report_types() {
    use yapp_domain::ReportId;
    use yapp_protocol::reports::*;
    check(
        "report_message_request",
        &ReportRequest {
            message: Some(ReportedMessage {
                channel_id: ChannelId::from_uuid(uid(3)),
                message_id: MessageId::from_uuid(uid(4)),
            }),
            user: None,
            friend_request: None,
            reason: ReportReason::Harassment,
            note: "again".into(),
            to_instance: false,
            look: None,
        },
    );
    check(
        "report_user_request",
        &ReportRequest {
            message: None,
            user: Some(ReportedUser {
                user_id: UserId::from_uuid(uid(1)),
                workspace_id: WorkspaceId::from_uuid(uid(2)),
            }),
            friend_request: None,
            reason: ReportReason::Illegal,
            note: String::new(),
            to_instance: true,
            look: None,
        },
    );
    check(
        "reports_response",
        &ReportsResponse {
            groups: vec![ReportGroupDto {
                workspace_id: Some(WorkspaceId::from_uuid(uid(2))),
                channel_id: Some(ChannelId::from_uuid(uid(3))),
                message_id: Some(MessageId::from_uuid(uid(4))),
                target: Some(user()),
                status: ReportStatus::Open,
                reports: vec![ReportEntryDto {
                    id: ReportId::from_uuid(uid(9)),
                    reporter: None,
                    reason: ReportReason::SelfHarm,
                    note: "worried".into(),
                    at: datetime!(2026-12-18 09:00:00 UTC),
                    friend_request_sent_at: None,
                    seen: Vec::new(),
                }],
                snapshot: Some(ReportSnapshotDto {
                    author: Some(user()),
                    body: "hello 👋".into(),
                    files: vec![SnapshotFileDto {
                        name: "a.png".into(),
                        size: 1024,
                    }],
                    people: Vec::new(),
                    channels: Vec::new(),
                    sent_at: datetime!(2026-12-13 10:24:00 UTC),
                    deleted_since: true,
                }),
                look: None,
            }],
        },
    );
    check(
        "resolve_report_request",
        &ResolveReportRequest {
            action: ResolveAction::Ban,
            reason: "spam".into(),
        },
    );
    check(
        "frame_reports_changed",
        &ServerFrame::ReportsChanged {
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            open: 3,
        },
    );
    check("rate_limit_reports", &RateLimitKind::Reports);
    check("rate_limit_crash_reports", &RateLimitKind::CrashReports);
    check("rate_limit_call_answers", &RateLimitKind::CallAnswers);
    check(
        "call_answer_request",
        &yapp_protocol::call_answers::CallAnswerRequest {
            answer: yapp_protocol::call_answers::CallAnswer::BadSound,
            app_version: "0.0.10".into(),
            os: "windows".into(),
        },
    );
    check(
        "crash_report_request",
        &yapp_protocol::crash::CrashReportRequest {
            app_version: "0.0.3".into(),
            os: "macos 15.2".into(),
            arch: "aarch64".into(),
            kind: yapp_protocol::crash::CrashKind::Panic,
            fingerprint: "8f3c1e0a9b2d4c17".into(),
            summary: "called `Option::unwrap()` on a `None` value".into(),
            location: Some("apps/desktop-gpui/src/message_list.rs:412:31".into()),
            thread: Some("main".into()),
            frames: vec![
                "yapp_gpui::message_list::MessageList::scroll_to".into(),
                "yapp_gpui::shell::Shell::select_channel".into(),
            ],
        },
    );
    check("role_moderator", &Role::Moderator);
    check("audit_action_report_resolved", &AuditAction::ReportResolved);
    check(
        "error_conflict",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::Conflict,
                message: "this report was closed already".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
}

#[test]
fn an_app_from_before_moderation_reads_a_moderator_as_a_member_and_skips_the_frame() {
    // Older apps decode the role as Unknown, shown as a member.
    let role: Role = serde_json::from_str("\"moderator\"").unwrap();
    assert_eq!(role, Role::Moderator);
    let frame = serde_json::to_string(&ServerFrame::ReportsChanged {
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        open: 1,
    })
    .unwrap();
    assert_eq!(
        ServerFrame::decode_knowing(&frame, BEFORE_THREADS).unwrap(),
        None
    );
    assert!(ServerFrame::decode(&frame).unwrap().is_some());
    // A reason or action this build doesn't know decodes, and the server refuses it.
    let reason: yapp_protocol::reports::ReportReason = serde_json::from_str("\"doxxing\"").unwrap();
    assert_eq!(reason, yapp_protocol::reports::ReportReason::Unknown);
    let req = serde_json::from_value::<yapp_protocol::reports::ReportRequest>(
        serde_json::json!({ "user": { "user_id": uid(1), "workspace_id": uid(2) }, "reason": "doxxing" }),
    );
    assert!(req.is_err());
}

#[test]
fn golden_reminders() {
    use yapp_protocol::reminders::{ReminderDto, RemindersResponse, SetReminderRequest};
    check(
        "set_reminder_request",
        &SetReminderRequest {
            remind_at: datetime!(2026-12-18 15:00:00 UTC),
            only_if_no_reply: true,
        },
    );
    let waiting = ReminderDto {
        message: message(),
        remind_at: datetime!(2026-12-18 15:00:00 UTC),
        only_if_no_reply: false,
        due_since: None,
    };
    check(
        "reminders_response",
        &RemindersResponse {
            reminders: vec![
                ReminderDto {
                    only_if_no_reply: true,
                    due_since: Some(datetime!(2026-12-18 14:30:00 UTC)),
                    ..waiting.clone()
                },
                waiting,
            ],
        },
    );
    check("frame_reminders_changed", &ServerFrame::RemindersChanged);
}

/// Activity (`inbox.v1`).
#[test]
fn golden_inbox() {
    use yapp_protocol::inbox::{InboxItemDto, InboxKind, InboxResponse, SetInboxDoneRequest};
    let mention = InboxItemDto {
        message: message(),
        kind: InboxKind::Mention,
        since: datetime!(2026-12-13 10:24:00 UTC),
        event_at: None,
        seen: false,
        done_at: None,
    };
    check(
        "inbox_response",
        &InboxResponse {
            items: vec![
                mention.clone(),
                InboxItemDto {
                    kind: InboxKind::Reply,
                    seen: true,
                    done_at: Some(datetime!(2026-12-13 11:00:00 UTC)),
                    ..mention
                },
            ],
            next_cursor: Some("o.1765621440000000.01900000000070008000000000000004".into()),
            done: vec![MessageId::from_uuid(uid(9))],
        },
    );
    check(
        "set_inbox_done_request",
        &SetInboxDoneRequest {
            message_ids: vec![MessageId::from_uuid(uid(4))],
            done: true,
        },
    );
    check("frame_inbox_changed", &ServerFrame::InboxChanged);
    let extra = r#"{"message_ids":[],"done":true,"until":"tomorrow"}"#;
    assert!(serde_json::from_str::<SetInboxDoneRequest>(extra).is_err());
}

#[test]
fn a_reminder_request_refuses_fields_it_doesnt_know() {
    use yapp_protocol::reminders::SetReminderRequest;
    let ok = r#"{"remind_at":"2026-12-18T15:00:00Z"}"#;
    let set: SetReminderRequest = serde_json::from_str(ok).unwrap();
    assert!(!set.only_if_no_reply, "off unless asked");
    let extra = r#"{"remind_at":"2026-12-18T15:00:00Z","repeat":"daily"}"#;
    assert!(serde_json::from_str::<SetReminderRequest>(extra).is_err());
}

/// Keeping the peace (beta slice 5b, `moderation.v1`): the moderators' requests, the
/// time-out list, the frames, and what the workspace list adds. An app without the
/// feature is sent none of it (`apps/server/tests/lockdown.rs`,
/// `older_apps_get_no_new_fields_or_frames`), so its goldens stay as they were.
#[test]
fn keep_the_peace_types() {
    use yapp_protocol::peace::{
        LockdownDto, LockdownRequest, SetSlowModeRequest, TimeOutRequest, TimeoutDto,
        TimeoutsResponse,
    };
    let since = datetime!(2026-12-18 14:05 UTC);
    let ws = WorkspaceId::from_uuid(uid(2));
    check("set_slow_mode_request", &SetSlowModeRequest { seconds: 30 });
    check(
        "time_out_request",
        &TimeOutRequest {
            minutes: 60,
            reason: "cool down".into(),
        },
    );
    check(
        "lockdown_request",
        &LockdownRequest {
            reason: "raid".into(),
        },
    );
    check(
        "timeouts_response",
        &TimeoutsResponse {
            timeouts: vec![TimeoutDto {
                user: user(),
                until: since,
                reason: "cool down".into(),
            }],
        },
    );
    let lockdown = LockdownDto {
        since,
        reason: "raid".into(),
    };
    check(
        "frame_workspace_lockdown",
        &ServerFrame::WorkspaceLockdown {
            workspace_id: ws,
            lockdown: Some(lockdown.clone()),
        },
    );
    check(
        "frame_workspace_lockdown_lifted",
        &ServerFrame::WorkspaceLockdown {
            workspace_id: ws,
            lockdown: None,
        },
    );
    check(
        "frame_moderation_you",
        &ServerFrame::ModerationYou {
            workspace_id: ws,
            timed_out_until: Some(since),
        },
    );
    check(
        "frame_suggest_lockdown",
        &ServerFrame::SuggestLockdown {
            workspace_id: ws,
            joins: 23,
        },
    );
    check(
        "workspace_kept_in_peace",
        &WorkspaceDto {
            id: ws,
            name: "Acme".into(),
            role: Role::Member,
            channels: vec![ChannelDto {
                id: ChannelId::from_uuid(uid(3)),
                workspace_id: ws,
                name: "general".into(),
                kind: ChannelKind::Public,
                medium: ChannelMedium::Text,
                latest_seq: Seq::try_from(42).unwrap(),
                last_read_seq: Seq::ZERO,
                topic: String::new(),
                muted: false,
                muted_until: None,
                slow_mode_s: 30,
                room: None,
                access: Default::default(),
                repository: None,
            }],
            sign_up_allowed: false,
            lockdown: Some(lockdown),
            timed_out_until: Some(since),
            rules_pending: false,
            welcome_waits: false,
            everyone_moves: false,
            may_start_rooms: false,
            may_make_events: false,
            everyone_starts_rooms: false,
            everyone_makes_events: false,
            link_cards_off: false,
            games_off: false,
            kept_out: Vec::new(),
            tone: Default::default(),
            soundboard: false,
            standing: None,
            sections: Vec::new(),
            look: Default::default(),
        },
    );
}

#[test]
fn account_deletion() {
    use yapp_protocol::account::{DeleteAccountRequest, DeleteAccountResponse};
    let req = DeleteAccountRequest {
        password: "delete-pw-secret".into(),
        username: "Alice".into(),
        delete_messages: true,
        delete_comments: false,
    };
    // As older servers know it: they'd refuse a field more.
    check("delete_account_request", &req);
    let with_comments = DeleteAccountRequest {
        delete_comments: true,
        ..req.clone()
    };
    check("delete_account_request_comments", &with_comments);
    assert!(!format!("{req:?}").contains("delete-pw-secret"));
    check(
        "delete_account_response",
        &DeleteAccountResponse {
            delete_at: datetime!(2026-12-25 10:00:00 UTC),
        },
    );
    check(
        "login_response_deletion_cancelled",
        &LoginResponse {
            token: "yapp_s_example".into(),
            expires_at: datetime!(2026-12-20 10:00:00 UTC),
            user: user(),
            landing_channel_id: None,
            recovery_codes: None,
            deletion_cancelled: true,
            two_factor_turned_off: false,
            passkeys_removed: false,
            bots_and_webhooks_ended: 0,
        },
    );
    // Off unless asked, and nothing it doesn't know.
    let plain: DeleteAccountRequest =
        serde_json::from_str(r#"{"password":"p","username":"alice"}"#).unwrap();
    assert!(!plain.delete_messages && !plain.delete_comments);
    let extra = r#"{"password":"p","username":"alice","keep_files":true}"#;
    assert!(serde_json::from_str::<DeleteAccountRequest>(extra).is_err());
}

/// The word filter and messages held for review (beta slice 5b): what owners and admins
/// manage, the author's receipt (never the entry it matched), the moderators' list, and
/// the frame they hear.
#[test]
fn word_filter_types() {
    use yapp_domain::{ClientMessageId, HeldMessageId, WordFilterEntryId};
    use yapp_protocol::peace::{
        AddWordFilterRequest, FilterAction, FilterNoteRequest, HeldDto, HeldForReviewDto,
        HeldResponse, WordFilterEntryDto, WordFilterResponse,
    };
    let at = datetime!(2026-12-18 14:05 UTC);
    check(
        "add_word_filter_request",
        &AddWordFilterRequest {
            pattern: "darn*".into(),
            action: FilterAction::Hold,
        },
    );
    check(
        "filter_note_request",
        &FilterNoteRequest {
            note: "Keep it kind".into(),
        },
    );
    check(
        "word_filter_response",
        &WordFilterResponse {
            entries: vec![WordFilterEntryDto {
                id: WordFilterEntryId::from_uuid(uid(7)),
                pattern: "darn*".into(),
                action: FilterAction::Block,
                created_at: at,
            }],
            note: "Keep it kind".into(),
        },
    );
    check(
        "held_receipt",
        &HeldDto {
            id: HeldMessageId::from_uuid(uid(8)),
            channel_id: ChannelId::from_uuid(uid(3)),
            client_message_id: ClientMessageId::from_uuid(uid(9)),
            held_at: at,
        },
    );
    check(
        "held_response",
        &HeldResponse {
            held: vec![HeldForReviewDto {
                id: HeldMessageId::from_uuid(uid(8)),
                channel_id: ChannelId::from_uuid(uid(3)),
                author: user(),
                body: "oh heck".into(),
                thread_root: None,
                matched: "heck".into(),
                held_at: at,
            }],
        },
    );
    check(
        "frame_held_changed",
        &ServerFrame::HeldChanged {
            workspace_id: WorkspaceId::from_uuid(uid(2)),
        },
    );
}

#[test]
fn account_export() {
    use yapp_protocol::account::{AccountExportResponse, ExportDto, ExportRequest};
    let req = ExportRequest {
        password: "export-pw-secret".into(),
    };
    check("export_request", &req);
    assert!(!format!("{req:?}").contains("export-pw-secret"));
    let extra = r#"{"password":"p","include":"everything"}"#;
    assert!(serde_json::from_str::<ExportRequest>(extra).is_err());

    let requested_at = datetime!(2026-12-18 10:00:00 UTC);
    check(
        "export_building",
        &AccountExportResponse {
            export: Some(ExportDto::Building { requested_at }),
        },
    );
    let ready = ExportDto::Ready {
        requested_at,
        ready_at: datetime!(2026-12-18 10:02:00 UTC),
        expires_at: datetime!(2026-12-25 10:02:00 UTC),
        size: 1_234_567,
    };
    check(
        "export_ready",
        &AccountExportResponse {
            export: Some(ready.clone()),
        },
    );
    check(
        "export_failed",
        &AccountExportResponse {
            export: Some(ExportDto::Failed { requested_at }),
        },
    );
    check("export_none", &AccountExportResponse { export: None });
    check("frame_account_export", &ServerFrame::AccountExport(ready));
    check("rate_limit_export", &RateLimitKind::Export);

    // A state a newer server knows reads as unknown, not as an error.
    let newer: AccountExportResponse =
        serde_json::from_str(r#"{"export":{"state":"queued","position":3}}"#).unwrap();
    assert_eq!(newer.export, Some(ExportDto::Unknown));
}

#[test]
fn golden_welcome() {
    use yapp_protocol::welcome::{
        AcceptRulesRequest, SetWelcomeRequest, SuggestedChannelDto, WelcomeDto,
    };
    let ws = WorkspaceId::from_uuid(uid(1));
    let general = ChannelId::from_uuid(uid(3));
    check(
        "create_workspace_from_template_request",
        &CreateWorkspaceRequest {
            name: "Open Sauce".into(),
            template: Some(yapp_domain::WorkspaceTemplate::OpenSource),
            look: None,
        },
    );
    check(
        "welcome_response",
        &WelcomeDto {
            description: "A place to build things together.".into(),
            rules: "Be kind.\nNo spam.".into(),
            rules_version: 2,
            rules_changed_at: Some(datetime!(2026-12-18 09:00:00 UTC)),
            accepted_version: 1,
            must_accept: true,
            suggested: vec![SuggestedChannelDto {
                channel_id: general,
                name: "general".into(),
                topic: "Talk about the project".into(),
                to_do: String::new(),
                done: false,
            }],
        },
    );
    check(
        "set_welcome_request",
        &SetWelcomeRequest {
            description: "A place to build things together.".into(),
            rules: "Be kind.\nNo spam.".into(),
            suggested: vec![general],
            to_do: None,
        },
    );
    check(
        "set_welcome_request_with_things_to_do",
        &SetWelcomeRequest {
            suggested: vec![general],
            to_do: Some([(general, "Say hello".into())].into()),
            ..SetWelcomeRequest::default()
        },
    );
    check(
        "suggested_channel_with_something_to_do",
        &SuggestedChannelDto {
            channel_id: general,
            name: "general".into(),
            topic: String::new(),
            to_do: "Say hello".into(),
            done: true,
        },
    );
    check(
        "accept_rules_request",
        &AcceptRulesRequest { rules_version: 2 },
    );
    check(
        "workspace_with_rules_pending",
        &WorkspaceDto {
            id: ws,
            name: "Acme".into(),
            role: Role::Member,
            channels: vec![],
            sign_up_allowed: false,
            lockdown: None,
            timed_out_until: None,
            rules_pending: true,
            welcome_waits: true,
            everyone_moves: false,
            may_start_rooms: false,
            may_make_events: false,
            everyone_starts_rooms: false,
            everyone_makes_events: false,
            link_cards_off: false,
            games_off: false,
            kept_out: Vec::new(),
            tone: Default::default(),
            soundboard: false,
            standing: None,
            sections: Vec::new(),
            look: Default::default(),
        },
    );
    check(
        "error_rules_not_accepted",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::RulesNotAccepted,
                message: "read and agree to this workspace's rules first (update YAPP if you \
                          can't see them)"
                    .into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
}

#[test]
fn two_factor_types() {
    use yapp_protocol::http::ErrorCode;
    use yapp_protocol::two_factor::{
        TwoFactorDisableRequest, TwoFactorEnableRequest, TwoFactorSetup, TwoFactorSetupRequest,
        TwoFactorStatus,
    };
    let login = LoginRequest {
        username: "alice".into(),
        password: "pw-secret".into(),
        code: Some("123456".into()),
    };
    check("login_request_with_code", &login);
    let shown = format!("{login:?}");
    assert!(
        !shown.contains("pw-secret") && !shown.contains("123456"),
        "{shown}"
    );
    check(
        "two_factor_status_on",
        &TwoFactorStatus {
            enabled_at: Some(datetime!(2026-12-19 10:00:00 UTC)),
        },
    );
    check(
        "two_factor_status_off",
        &TwoFactorStatus { enabled_at: None },
    );
    let setup = TwoFactorSetup {
        secret: "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP".into(),
        uri: "otpauth://totp/YAPP:alice?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=YAPP&algorithm=SHA1&digits=6&period=30".into(),
    };
    check("two_factor_setup", &setup);
    assert!(!format!("{setup:?}").contains("JBSWY3DP"));
    let req = TwoFactorSetupRequest {
        password: "pw-secret".into(),
    };
    check("two_factor_setup_request", &req);
    assert!(!format!("{req:?}").contains("pw-secret"));
    let req = TwoFactorEnableRequest {
        code: "123456".into(),
    };
    check("two_factor_enable_request", &req);
    assert!(!format!("{req:?}").contains("123456"));
    let req = TwoFactorDisableRequest {
        password: "pw-secret".into(),
        code: "123456".into(),
    };
    check("two_factor_disable_request", &req);
    let shown = format!("{req:?}");
    assert!(!shown.contains("pw-secret") && !shown.contains("123456"));
    check("error_two_factor_required", &ErrorCode::TwoFactorRequired);
    check("error_invalid_two_factor", &ErrorCode::InvalidTwoFactor);
    // Requests stay strict: an unknown field is a mistake, not a feature.
    assert!(serde_json::from_str::<TwoFactorEnableRequest>(r#"{"code":"1","x":1}"#).is_err());
    // An older app's sign-in still reads.
    let old: LoginRequest = serde_json::from_str(r#"{"username":"a","password":"p"}"#).unwrap();
    assert_eq!(old.code, None);
}

#[test]
fn webhook_types() {
    use yapp_domain::WebhookId;
    use yapp_protocol::webhooks::{
        CreateWebhookRequest, IncomingWebhookRequest, WebhookCreatedResponse, WebhookDto,
        WebhookSecrets, WebhooksResponse,
    };
    let bot = UserDto {
        id: UserId::from_uuid(uid(70)),
        username: "github-hook".into(),
        display_name: "GitHub".into(),
        avatar: None,
        bot: true,
    };
    let webhook = WebhookDto {
        id: WebhookId::from_uuid(uid(71)),
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        channel_id: ChannelId::from_uuid(uid(3)),
        name: "GitHub".into(),
        bot,
        created_by: Some(user()),
        created_at: datetime!(2026-12-19 10:00:00 UTC),
        last_used_at: Some(datetime!(2026-12-19 11:30:00 UTC)),
        needs_address: false,
    };
    check(
        "webhooks_response",
        &WebhooksResponse {
            webhooks: vec![webhook.clone()],
        },
    );
    let never_used = WebhookDto {
        created_by: None,
        last_used_at: None,
        ..webhook.clone()
    };
    check("webhook_never_used", &never_used);
    let ended = WebhookDto {
        needs_address: true,
        ..never_used
    };
    check("webhook_needs_address", &ended);
    let req = CreateWebhookRequest {
        name: "GitHub".into(),
        channel_id: ChannelId::from_uuid(uid(3)),
        proof: None,
    };
    check("create_webhook_request", &req);
    assert!(
        serde_json::from_str::<CreateWebhookRequest>(
            r#"{"name":"a","channel_id":"01900000-0000-7000-8000-000000000003","x":1}"#
        )
        .is_err()
    );
    let secrets = WebhookSecrets {
        path: "/v1/hooks/01900000-0000-7000-8000-000000000047/yapp_wh_tok-SECRET".into(),
        origin: Some("https://yapp.example".into()),
        github_secret: "yapp_whsig_gh-SECRET".into(),
    };
    check(
        "webhook_created_response",
        &WebhookCreatedResponse {
            webhook,
            secrets: secrets.clone(),
        },
    );
    let shown = format!("{secrets:?}");
    assert!(
        !shown.contains("tok-SECRET") && !shown.contains("gh-SECRET"),
        "{shown}"
    );
    // The URL: the server's public origin when it has one, else the app's own.
    assert_eq!(
        secrets.url("http://127.0.0.1:7171"),
        "https://yapp.example/v1/hooks/01900000-0000-7000-8000-000000000047/yapp_wh_tok-SECRET"
    );
    assert_eq!(
        secrets.github_url("http://127.0.0.1:7171"),
        "https://yapp.example/v1/hooks/01900000-0000-7000-8000-000000000047/yapp_wh_tok-SECRET/github"
    );
    let no_origin = WebhookSecrets {
        origin: None,
        ..secrets
    };
    assert_eq!(
        no_origin.url("http://127.0.0.1:7171/"),
        "http://127.0.0.1:7171/v1/hooks/01900000-0000-7000-8000-000000000047/yapp_wh_tok-SECRET"
    );
    // What senders post: Slack's simplest body works; names and pictures are ignored.
    let incoming: IncomingWebhookRequest = serde_json::from_str(
        r#"{"text":"Deployed","username":"Alice","avatar_url":"https://x/a.png","blocks":[]}"#,
    )
    .unwrap();
    assert_eq!(incoming.text, "Deployed");
    check(
        "incoming_webhook_request",
        &IncomingWebhookRequest {
            text: "Deployed **v1.2**".into(),
        },
    );
    for action in [
        AuditAction::WebhookCreated,
        AuditAction::WebhookRegenerated,
        AuditAction::WebhookDeleted,
        AuditAction::WebhookEnded,
    ] {
        let name = serde_json::to_value(action).unwrap();
        assert!(name.as_str().unwrap().starts_with("webhook_"), "{name}");
    }
    check("rate_limit_kind_webhooks", &RateLimitKind::Webhooks);
}

#[test]
fn dm_safety_types_are_frozen() {
    use yapp_domain::DmFrom;
    use yapp_protocol::dm_requests::{
        DmRequestDto, DmRequestPreviewDto, DmRequestsResponse, DmSettingsDto,
        UpdateDmSettingsRequest,
    };
    check(
        "dm_settings",
        &DmSettingsDto {
            from: DmFrom::Requests,
        },
    );
    check(
        "update_dm_settings_request",
        &UpdateDmSettingsRequest {
            from: DmFrom::Existing,
        },
    );
    let bob = UserDto {
        id: UserId::from_uuid(uid(2)),
        username: "bob".into(),
        display_name: "Bob".into(),
        avatar: None,
        bot: false,
    };
    check(
        "dm_requests_response",
        &DmRequestsResponse {
            requests: vec![
                DmRequestDto {
                    id: ChannelId::from_uuid(uid(3)),
                    members: vec![user(), bob.clone()],
                    latest_seq: Seq::try_from(2).unwrap(),
                    latest: DmRequestPreviewDto {
                        author_id: bob.id,
                        text: "hi, we met at the meetup".into(),
                        attachments: 0,
                        sent_at: datetime!(2026-12-20 09:30:00 UTC),
                    },
                },
                DmRequestDto {
                    id: ChannelId::from_uuid(uid(6)),
                    members: vec![user(), bob.clone()],
                    latest_seq: Seq::try_from(1).unwrap(),
                    latest: DmRequestPreviewDto {
                        author_id: bob.id,
                        text: String::new(),
                        attachments: 2,
                        sent_at: datetime!(2026-12-20 09:00:00 UTC),
                    },
                },
            ],
        },
    );
    check("frame_dm_requests_changed", &ServerFrame::DmRequestsChanged);
    check(
        "error_dm_closed",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::DmClosed,
                message: "Bob only takes messages from people they already talk to".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
}

#[test]
fn a_dm_settings_request_refuses_choices_and_fields_it_doesnt_know() {
    use yapp_protocol::dm_requests::UpdateDmSettingsRequest;
    let ok: UpdateDmSettingsRequest = serde_json::from_str(r#"{"from":"requests"}"#).unwrap();
    assert_eq!(ok.from, yapp_domain::DmFrom::Requests);
    let friends: UpdateDmSettingsRequest = serde_json::from_str(r#"{"from":"friends"}"#).unwrap();
    assert_eq!(friends.from, yapp_domain::DmFrom::Friends);
    for bad in [
        r#"{"from":"mutuals"}"#,
        r#"{"from":"unknown"}"#,
        r#"{"from":"requests","also":true}"#,
        r#"{}"#,
    ] {
        assert!(
            serde_json::from_str::<UpdateDmSettingsRequest>(bad).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn ai_token_types_are_frozen() {
    use yapp_domain::AccessTokenId;
    use yapp_protocol::ai_tokens::{
        AiScope, AiTokenCreatedResponse, AiTokenDto, AiTokensResponse, AiToolsResponse,
        CreateAiTokenRequest, MemberAiTokenDto, SetAiToolsRequest,
    };
    let token = AiTokenDto {
        id: AccessTokenId::from_uuid(uid(80)),
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        name: "Claude on my laptop".into(),
        scopes: vec![AiScope::ChannelsRead, AiScope::MessagesRead],
        private_channels: false,
        created_at: datetime!(2026-12-20 10:00:00 UTC),
        expires_at: datetime!(2027-01-19 10:00:00 UTC),
        last_used_at: Some(datetime!(2026-12-20 11:30:00 UTC)),
    };
    check(
        "ai_tokens_response",
        &AiTokensResponse {
            tokens: vec![token.clone()],
            workspaces: vec![WorkspaceId::from_uuid(uid(2))],
        },
    );
    let never_used = AiTokenDto {
        last_used_at: None,
        private_channels: true,
        ..token.clone()
    };
    check("ai_token_never_used", &never_used);
    let created = AiTokenCreatedResponse {
        token: token.clone(),
        secret: "yapp_mcp_tok-SECRET".into(),
    };
    check("ai_token_created_response", &created);
    assert!(!format!("{created:?}").contains("tok-SECRET"));
    let req = CreateAiTokenRequest {
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        name: "Claude on my laptop".into(),
        scopes: vec![AiScope::MessagesRead, AiScope::MembersRead],
        private_channels: false,
        expires_in_days: 30,
        password: "pw-secret".into(),
        code: Some("123456".into()),
    };
    check("create_ai_token_request", &req);
    let shown = format!("{req:?}");
    assert!(
        !shown.contains("pw-secret") && !shown.contains("123456"),
        "{shown}"
    );
    // Left out: no scopes besides channels:read, private channels off, 30 days.
    let least: CreateAiTokenRequest = serde_json::from_str(
        r#"{"workspace_id":"01900000-0000-7000-8000-000000000002","name":"a","password":"p"}"#,
    )
    .unwrap();
    assert!(least.scopes.is_empty() && !least.private_channels);
    assert_eq!(least.expires_in_days, 30);
    assert_eq!(least.code, None);
    check(
        "ai_tools_response",
        &AiToolsResponse {
            enabled: true,
            tokens: vec![MemberAiTokenDto {
                user: user(),
                token,
            }],
        },
    );
    check(
        "set_ai_tools_request",
        &SetAiToolsRequest { enabled: false },
    );
    for action in [
        AuditAction::AiToolsEnabled,
        AuditAction::AiToolsDisabled,
        AuditAction::AiTokenCreated,
        AuditAction::AiTokenRevoked,
    ] {
        let name = serde_json::to_value(action).unwrap();
        assert!(name.as_str().unwrap().starts_with("ai_"), "{name}");
    }
}

#[test]
fn ai_token_activity_is_frozen() {
    use yapp_protocol::ai_tokens::{AiScope, AiTokenActivityResponse, AiTokenCallDto, AiTool};
    check(
        "ai_token_activity_response",
        &AiTokenActivityResponse {
            calls: vec![
                AiTokenCallDto {
                    tool: AiTool::SearchMessages,
                    channel_id: None,
                    result_count: 3,
                    search: Some("venue plans".into()),
                    ok: true,
                    at: datetime!(2026-12-20 12:00:00 UTC),
                },
                AiTokenCallDto {
                    tool: AiTool::ReadChannel,
                    channel_id: Some(ChannelId::from_uuid(uid(10))),
                    result_count: 0,
                    search: None,
                    ok: false,
                    at: datetime!(2026-12-20 11:59:00 UTC),
                },
            ],
        },
    );
    // A tool's name is the MCP tool's, and what it needs.
    for tool in AiTool::ALL {
        assert_eq!(serde_json::to_value(tool).unwrap(), tool.as_str());
        assert_eq!(AiTool::named(tool.as_str()), Some(tool));
    }
    assert_eq!(AiTool::named("unknown"), None);
    assert_eq!(AiTool::About.scope(), AiScope::ChannelsRead);
    assert_eq!(AiTool::ListMembers.scope(), AiScope::MembersRead);
    assert!(AiTool::ReadThread.returns_messages() && !AiTool::ListChannels.returns_messages());
}

#[test]
fn write_scopes_dont_parse() {
    use yapp_protocol::ai_tokens::{AiScope, CreateAiTokenRequest, SetAiToolsRequest};
    let with = |scopes: &str| {
        format!(
            r#"{{"workspace_id":"01900000-0000-7000-8000-000000000002","name":"a","password":"p","scopes":{scopes}}}"#
        )
    };
    for bad in [
        r#"["messages:write"]"#,
        r#"["messages:read","admin"]"#,
        r#"["unknown"]"#,
        r#"["*"]"#,
        r#""messages:read""#,
    ] {
        assert!(
            serde_json::from_str::<CreateAiTokenRequest>(&with(bad)).is_err(),
            "{bad}"
        );
    }
    let ok: CreateAiTokenRequest =
        serde_json::from_str(&with(r#"["channels:read","messages:read","members:read"]"#)).unwrap();
    assert_eq!(ok.scopes, AiScope::ALL.to_vec());
    // Requests stay strict about fields too.
    assert!(
        serde_json::from_str::<CreateAiTokenRequest>(
            r#"{"workspace_id":"01900000-0000-7000-8000-000000000002","name":"a","password":"p","write":true}"#
        )
        .is_err()
    );
    assert!(serde_json::from_str::<SetAiToolsRequest>(r#"{"enabled":true,"x":1}"#).is_err());
}

#[test]
fn friends_types_are_frozen() {
    use yapp_domain::{DmFrom, FriendRequestId, FriendRequestsFrom};
    use yapp_protocol::dm_requests::DmSettingsDto;
    use yapp_protocol::friends::{
        FriendDto, FriendRequestOutcome, FriendSettingsDto, FriendsResponse,
        IncomingFriendRequestDto, OutgoingFriendRequestDto, SendFriendRequest,
        SendFriendRequestResponse, UpdateFriendSettingsRequest,
    };
    use yapp_protocol::reports::{ReportReason, ReportRequest, ReportedFriendRequest};
    let bob = UserDto {
        id: UserId::from_uuid(uid(2)),
        username: "bob".into(),
        display_name: "Bob".into(),
        avatar: None,
        bot: false,
    };
    check(
        "send_friend_request_by_username",
        &SendFriendRequest {
            username: Some("mira".into()),
            user_id: None,
        },
    );
    check(
        "send_friend_request_by_id",
        &SendFriendRequest {
            username: None,
            user_id: Some(bob.id),
        },
    );
    check(
        "send_friend_request_response",
        &SendFriendRequestResponse {
            outcome: FriendRequestOutcome::Friends,
        },
    );
    check(
        "friends_response",
        &FriendsResponse {
            friends: vec![FriendDto {
                user: bob.clone(),
                since: datetime!(2026-12-20 09:00:00 UTC),
            }],
            incoming: vec![IncomingFriendRequestDto {
                user: user(),
                sent_at: datetime!(2026-12-20 09:30:00 UTC),
            }],
            outgoing: vec![
                OutgoingFriendRequestDto {
                    id: FriendRequestId::from_uuid(uid(8)),
                    username: "Mira".into(),
                    user_id: None,
                    user: None,
                    sent_at: datetime!(2026-12-21 10:00:00 UTC),
                },
                OutgoingFriendRequestDto {
                    id: FriendRequestId::from_uuid(uid(9)),
                    username: "bob".into(),
                    user_id: Some(bob.id),
                    user: Some(bob.clone()),
                    sent_at: datetime!(2026-12-21 09:00:00 UTC),
                },
            ],
        },
    );
    check(
        "friend_settings",
        &FriendSettingsDto {
            requests_from: FriendRequestsFrom::Workspaces,
        },
    );
    check(
        "update_friend_settings_request",
        &UpdateFriendSettingsRequest {
            requests_from: FriendRequestsFrom::Nobody,
        },
    );
    check("frame_friends_changed", &ServerFrame::FriendsChanged);
    check(
        "frame_friend_waved",
        &ServerFrame::FriendWaved {
            from: UserId::from_uuid(uid(1)),
        },
    );
    check("rate_limit_waves", &RateLimitKind::Waves);
    check(
        "dm_settings_friends_only",
        &DmSettingsDto {
            from: DmFrom::Friends,
        },
    );
    check(
        "rate_limit_kind_friend_requests",
        &RateLimitKind::FriendRequests,
    );
    check(
        "report_friend_request",
        &ReportRequest {
            message: None,
            user: None,
            friend_request: Some(ReportedFriendRequest { user_id: bob.id }),
            reason: ReportReason::Harassment,
            note: String::new(),
            to_instance: false,
            look: None,
        },
    );
    for (name, code, message) in [
        (
            "error_friend_request_refused",
            ErrorCode::FriendRequestRefused,
            "couldn't send a request to that name: check the spelling; they may not take friend requests",
        ),
        (
            "error_already_friends",
            ErrorCode::AlreadyFriends,
            "you're friends already",
        ),
        (
            "error_too_many_requests_out",
            ErrorCode::TooManyRequestsOut,
            "you have 100 friend requests waiting: cancel some first",
        ),
        (
            "error_friends_full",
            ErrorCode::FriendsFull,
            "they have as many friends as anyone may",
        ),
        (
            "error_you_blocked_them",
            ErrorCode::YouBlockedThem,
            "you blocked them: unblock them to send a friend request",
        ),
    ] {
        check(
            name,
            &ErrorBody {
                error: ErrorDetail {
                    code,
                    message: message.into(),
                    limit: None,
                    user_id: None,
                    problems: Vec::new(),
                    near: Vec::new(),
                },
            },
        );
    }
}

#[test]
fn friend_requests_refuse_choices_and_fields_they_dont_know() {
    use yapp_protocol::friends::{SendFriendRequest, UpdateFriendSettingsRequest};
    let ok: UpdateFriendSettingsRequest =
        serde_json::from_str(r#"{"requests_from":"nobody"}"#).unwrap();
    assert_eq!(ok.requests_from, yapp_domain::FriendRequestsFrom::Nobody);
    for bad in [
        r#"{"requests_from":"friends_of_friends"}"#,
        r#"{"requests_from":"unknown"}"#,
        r#"{"requests_from":"everyone","also":true}"#,
        r#"{}"#,
    ] {
        assert!(
            serde_json::from_str::<UpdateFriendSettingsRequest>(bad).is_err(),
            "{bad}"
        );
    }
    assert!(
        serde_json::from_str::<SendFriendRequest>(r#"{"username":"mira","note":"hi"}"#).is_err(),
        "a request is a name and nothing more"
    );
}

// Direct one-to-one calls (fast voice slice 6, `calls.direct.v1`).

#[test]
fn direct_call_types() {
    use yapp_domain::DirectConnections;
    use yapp_protocol::direct_calls::{
        CallSignalRequest, DirectOffer, DirectSettingsDto, UpdateDirectSettingsRequest,
    };
    check(
        "direct_settings",
        &DirectSettingsDto {
            connections: DirectConnections::Talk,
        },
    );
    check(
        "update_direct_settings_request",
        &UpdateDirectSettingsRequest {
            connections: DirectConnections::Never,
        },
    );
    check(
        "join_voice_response_direct",
        &JoinVoiceResponse {
            states: Vec::new(),
            media: None,
            direct: Some(DirectOffer::Offered),
        },
    );
    check(
        "call_signal_request",
        &CallSignalRequest {
            signal: "v=0".into(),
        },
    );
    check(
        "frame_call_direct",
        &ServerFrame::CallDirect {
            channel_id: ChannelId::from_uuid(uid(3)),
            direct: DirectOffer::Offered,
        },
    );
    check(
        "frame_call_signal",
        &ServerFrame::CallSignal {
            channel_id: ChannelId::from_uuid(uid(3)),
            from: UserId::from_uuid(uid(6)),
            signal: "v=0".into(),
        },
    );
    check(
        "frame_call_direct_withdrawn",
        &ServerFrame::CallDirect {
            channel_id: ChannelId::from_uuid(uid(3)),
            direct: DirectOffer::Withdrawn,
        },
    );
    check(
        "frame_call_direct_still_offered",
        &ServerFrame::CallDirect {
            channel_id: ChannelId::from_uuid(uid(3)),
            direct: DirectOffer::StillOffered,
        },
    );
    check("rate_limit_call_signals", &RateLimitKind::CallSignals);
}

#[test]
fn a_signal_is_never_printed() {
    use yapp_protocol::direct_calls::CallSignalRequest;
    let signal = "candidate 192.0.2.7";
    let request = CallSignalRequest {
        signal: signal.into(),
    };
    let frame = ServerFrame::CallSignal {
        channel_id: ChannelId::from_uuid(uid(3)),
        from: UserId::from_uuid(uid(6)),
        signal: signal.into(),
    };
    for shown in [format!("{request:?}"), format!("{frame:#?}")] {
        assert!(!shown.contains("192.0.2.7"), "{shown}");
        assert!(shown.contains("<19 bytes>"), "{shown}");
    }
}

#[test]
fn the_app_doesnt_name_a_feature_before_it_speaks_it() {
    use yapp_protocol::version::{
        AGENTS, AGENTS_DOING, AGENTS_TAB, AGENTS_WRITE, APPS_ANSWER, CALLS_DIRECT, DOCS_COMMENTS,
        DOCS_SEARCH, FEATURES, GAMES_CARD, GAMES_PROGRAM, LINES, LINES_LIVE, SERVER_ONLY_FEATURES,
        VOICE_ASIDE, app_features,
    };
    assert_eq!(SERVER_ONLY_FEATURES, [CALLS_DIRECT]);
    let named = app_features();
    assert!(named.contains(&APPS_ANSWER), "the app makes them");
    assert!(named.contains(&LINES), "the app draws them");
    let shows_it = "the app shows who talks aside, and can turn it off";
    assert!(named.contains(&VOICE_ASIDE), "{shows_it}");
    assert!(named.contains(&LINES_LIVE), "and follows them");
    assert!(
        named.contains(&yapp_protocol::version::DOCS_LIVE),
        "client-core opens pages"
    );
    assert!(named.contains(&DOCS_COMMENTS), "and comments on them");
    assert!(named.contains(&DOCS_SEARCH), "and finds words in them");
    assert!(named.contains(&AGENTS), "`yapp-cli agent` makes them");
    assert!(named.contains(&AGENTS_WRITE), "and lets them in to write");
    assert!(named.contains(&AGENTS_TAB), "and says which may make tabs");
    assert!(
        named.contains(&AGENTS_DOING),
        "client-core keeps what they do"
    );
    let keeps = "what a game with a program stores it keeps apart";
    assert!(named.contains(&GAMES_PROGRAM), "{keeps}");
    assert!(named.contains(&GAMES_CARD), "Play is on the message");
    assert!(!named.contains(&CALLS_DIRECT), "switched off for now");
    assert!(SERVER_ONLY_FEATURES.iter().all(|f| !named.contains(f)));
    let rest: Vec<&str> = FEATURES
        .iter()
        .copied()
        .filter(|f| !SERVER_ONLY_FEATURES.contains(f))
        .collect();
    assert_eq!(named, rest, "everything else, in the same order");
}

#[test]
fn golden_games() {
    use yapp_domain::{GameDigest, GameId, GameLabel};
    use yapp_protocol::games::{GameDto, GameKind, GameListResponse};
    let label = |text| GameLabel::parse(text).unwrap();
    let list = GameListResponse {
        games: vec![GameDto {
            id: GameId::from_uuid(uid(9)),
            kind: GameKind::Web,
            name: label("2048"),
            maker: label("Gabriele Cirulli"),
            version: label("478b6ec"),
            licence: label("MIT"),
            by_keyboard: true,
            places: None,
            size: 301_422,
            digest: GameDigest::parse(&"0f".repeat(32)).unwrap(),
            program: None,
            only_in: None,
            comes_with_server: false,
        }],
    };
    check("game_list", &list);
    // One that comes with the server. An app from before `only_in` reads it as any other.
    let mut some = list.clone();
    some.games[0].only_in = Some(vec![WorkspaceId::from_uuid(uid(3))]);
    some.games[0].comes_with_server = true;
    check("game_list_only_in", &some);
    assert!(
        !list.games[0].comes_with_server,
        "a server that doesn't say so"
    );
    assert!(list.games[0].is_in(None));
    let mut newer = serde_json::to_value(&list).unwrap();
    newer["games"][0]["kind"] = "box".into();
    let read: GameListResponse = serde_json::from_value(newer).unwrap();
    assert_eq!(
        read.games[0].kind,
        GameKind::Unknown,
        "one it can leave out"
    );
}

#[test]
fn golden_soundboard() {
    use yapp_domain::{SoundId, SoundName};
    use yapp_protocol::soundboard::{
        EditSoundRequest, PlaySoundRequest, SetSoundboardRequest, SoundDto, SoundListResponse,
    };
    let workspace_id = WorkspaceId::from_uuid(uid(2));
    let sound_id = SoundId::from_uuid(uid(9));
    let horn = SoundDto {
        id: sound_id,
        workspace_id,
        name: SoundName::parse("Airhorn").unwrap(),
        emoji: Some(ReactionEmoji::parse("📯").unwrap()),
        duration_ms: 1_480,
        created_by: Some(UserId::from_uuid(uid(1))),
    };
    let bare = SoundDto {
        id: SoundId::from_uuid(uid(10)),
        name: SoundName::parse("Bo's laugh").unwrap(),
        emoji: None,
        created_by: None,
        ..horn.clone()
    };
    check(
        "sound_list",
        &SoundListResponse {
            sounds: vec![horn, bare],
        },
    );
    check(
        "edit_sound_request",
        &EditSoundRequest {
            name: SoundName::parse("Horn").unwrap(),
            emoji: Some(ReactionEmoji::parse("📯").unwrap()),
        },
    );
    check(
        "set_soundboard_request",
        &SetSoundboardRequest { enabled: true },
    );
    check("play_sound_request", &PlaySoundRequest { sound_id });
    check(
        "frame_voice_sound",
        &ServerFrame::VoiceSound {
            channel_id: ChannelId::from_uuid(uid(3)),
            by: UserId::from_uuid(uid(1)),
            sound_id,
        },
    );
    check(
        "frame_sounds_changed",
        &ServerFrame::SoundsChanged { workspace_id },
    );
    check("rate_limit_sounds", &RateLimitKind::Sounds);
    check(
        "audit_actions_sounds",
        &[
            AuditAction::SoundAdded,
            AuditAction::SoundRenamed,
            AuditAction::SoundRemoved,
            AuditAction::SoundboardChanged,
        ],
    );
    assert!(serde_json::from_str::<EditSoundRequest>(r#"{"name":"a","x":1}"#).is_err());
    assert!(serde_json::from_str::<EditSoundRequest>(r#"{"name":" "}"#).is_err());
}

#[test]
fn golden_docs() {
    use yapp_domain::{DocId, DocKind};
    use yapp_protocol::docs::{
        DocBinResponse, DocDto, DocInBinDto, DocSummaryDto, DocVersionsResponse, DocsResponse,
        MoveDocRequest, NewDocRequest, SaveDocRequest,
    };
    let summary = DocSummaryDto {
        id: DocId::from_uuid(uid(9)),
        workspace_id: WorkspaceId::from_uuid(uid(2)),
        kind: DocKind::Page,
        parent: None,
        closed: false,
        may_change: None,
        may_delete: None,
        title: "House rules".into(),
        version: 2,
        changed_by: Some(user()),
        changed_at: datetime!(2026-12-27 10:00:00 UTC),
        authors: vec![
            user(),
            UserDto {
                id: UserId::from_uuid(uid(3)),
                username: "tom".into(),
                display_name: "Tom".into(),
                ..user()
            },
        ],
        more_authors: 2,
    };
    let first = DocSummaryDto {
        version: 1,
        changed_by: None,
        authors: Vec::new(),
        more_authors: 0,
        ..summary.clone()
    };
    check(
        "docs",
        &DocsResponse {
            docs: vec![summary.clone()],
            may_write: true,
            may_set_access: None,
        },
    );
    // A tree (`docs.tree.v1`): a folder, and a page in it.
    let folder = DocSummaryDto {
        id: DocId::from_uuid(uid(10)),
        kind: DocKind::Folder,
        closed: true,
        may_change: Some(true),
        may_delete: Some(false),
        title: "For members".into(),
        ..first.clone()
    };
    let inside = DocSummaryDto {
        parent: Some(folder.id),
        ..summary.clone()
    };
    check(
        "docs_in_a_tree",
        &DocsResponse {
            docs: vec![folder.clone(), inside],
            may_write: false,
            may_set_access: Some(false),
        },
    );
    check(
        "doc_bin",
        &DocBinResponse {
            docs: vec![DocInBinDto {
                doc: folder.clone(),
                inside: 2,
                place_gone: true,
                deleted_at: datetime!(2026-12-27 11:00:00 UTC),
                deleted_by: Some(user()),
            }],
        },
    );
    check(
        "new_folder_request",
        &NewDocRequest {
            title: "For members".into(),
            text: String::new(),
            kind: DocKind::Folder,
            parent: Some(folder.id),
        },
    );
    for (name, parent) in [
        ("move_doc_request", Some(folder.id)),
        ("move_doc_to_the_top_request", None),
    ] {
        check(name, &MoveDocRequest { parent });
    }
    check(
        "doc_versions",
        &DocVersionsResponse {
            versions: vec![summary.clone(), first],
            changed_since: true,
        },
    );
    let text = "# House rules\n\n- Be kind".to_owned();
    check(
        "doc",
        &DocDto {
            summary,
            text: text.clone(),
            number: Some(7),
        },
    );
    let title = "House rules".to_owned();
    check(
        "new_doc_request",
        &NewDocRequest {
            title: title.clone(),
            text: text.clone(),
            kind: DocKind::Page,
            parent: None,
        },
    );
    check(
        "save_doc_request",
        &SaveDocRequest {
            title,
            text,
            version: 1,
            number: Some(7),
        },
    );
    check(
        "audit_actions_docs",
        &[
            AuditAction::DocAdded,
            AuditAction::DocChanged,
            AuditAction::DocDeleted,
            AuditAction::DocMoved,
            AuditAction::DocAccessChanged,
            AuditAction::DocRestored,
            AuditAction::DocCommentDeleted,
        ],
    );
    assert!(serde_json::from_str::<SaveDocRequest>(r#"{"title":"a","text":""}"#).is_err());
    assert!(serde_json::from_str::<NewDocRequest>(r#"{"title":"a","x":1}"#).is_err());
    assert!(serde_json::from_str::<NewDocRequest>(r#"{"title":"a","kind":"sheet"}"#).is_err());
}

/// A picture for a doc (`docs.pictures.v1`).
#[test]
fn golden_doc_picture() {
    let id = yapp_domain::DocPictureId::from_uuid(uid(10));
    check(
        "doc_picture",
        &yapp_protocol::docs::DocPictureDto {
            id,
            width: 640,
            height: 480,
        },
    );
    assert_eq!(
        yapp_protocol::docs::picture_address(id),
        "yapp:01900000-0000-7000-8000-00000000000a"
    );
}

/// Words found in the text of pages (`docs.search.v1`).
#[test]
fn golden_doc_search() {
    use yapp_protocol::docs_search::{DocHitDto, DocSearchResponse};
    let hit = DocHitDto {
        doc_id: yapp_domain::DocId::from_uuid(uid(9)),
        at: 412,
        piece: "…the **raid** starts at eight…".into(),
    };
    let found = DocSearchResponse {
        hits: vec![hit],
        has_more: true,
    };
    check("doc_search_response", &found);
}

/// Who sees and who changes a doc (`docs.access.v1`).
#[test]
fn golden_doc_access() {
    use yapp_domain::{DocChangers, RoleId};
    use yapp_protocol::docs::{DocAccessResponse, SetDocAccessRequest};
    let (raids, writers) = (RoleId::from_uuid(uid(2)), RoleId::from_uuid(uid(3)));
    let open = DocAccessResponse {
        version: 1,
        everyone: true,
        roles: Vec::new(),
        people: Vec::new(),
        changers: DocChangers::AsAbove,
        change_roles: Vec::new(),
        change_people: Vec::new(),
        agents: Vec::new(),
    };
    check("doc_access_open", &open);
    check(
        "doc_access",
        &DocAccessResponse {
            version: 4,
            everyone: false,
            roles: vec![raids],
            people: vec![user()],
            changers: DocChangers::Some,
            change_roles: vec![writers],
            change_people: vec![user()],
            agents: Vec::new(),
        },
    );
    check(
        "set_doc_access_request",
        &SetDocAccessRequest {
            from: 4,
            everyone: false,
            roles: vec![raids],
            people: vec![UserId::from_uuid(uid(1))],
            changers: DocChangers::Some,
            change_roles: vec![writers],
            change_people: vec![UserId::from_uuid(uid(1))],
        },
    );
    check("doc_changers", &DocChangers::ALL);
    for refused in [
        r#"{"from":1}"#,
        r#"{"from":1,"everyone":true,"who":"all"}"#,
        r#"{"from":1,"everyone":true,"changers":"the_moon"}"#,
    ] {
        assert!(serde_json::from_str::<SetDocAccessRequest>(refused).is_err());
    }
}

#[test]
fn golden_thrown_reactions() {
    use yapp_protocol::thrown::{ReactionThrownDto, Spot, ThrowReactionRequest, ThrownAt};
    let user_id = UserId::from_uuid(uid(2));
    let emoji = ReactionEmoji::parse("🎉").unwrap();
    let thrown = ThrowReactionRequest {
        user_id,
        at: ThrownAt::Screen,
        spot: Spot { x: 2_500, y: 9_000 },
        emoji: emoji.clone(),
    };
    check("throw_reaction_request", &thrown);
    check(
        "frame_voice_reaction",
        &ServerFrame::VoiceReaction(ReactionThrownDto {
            channel_id: ChannelId::from_uuid(uid(3)),
            by: UserId::from_uuid(uid(1)),
            user_id,
            at: ThrownAt::Person,
            spot: Spot::MIDDLE,
            emoji,
        }),
    );
    check("rate_limit_call_reactions", &RateLimitKind::CallReactions);
    assert_eq!(yapp_protocol::version::VOICE_REACT, "voice.react.v1");
    let all = [ThrownAt::Person, ThrownAt::Screen, ThrownAt::SecondScreen];
    check("thrown_at", &all);
    let newer: ThrownAt = serde_json::from_str(r#""table""#).unwrap();
    assert_eq!(newer, ThrownAt::Unknown);
    for (x, y, is_in) in [(0, 10_000, true), (10_001, 0, false), (0, 10_001, false)] {
        assert_eq!(Spot { x, y }.is_in(), is_in);
    }
}

#[test]
fn direct_call_requests_are_strict() {
    use yapp_protocol::direct_calls::{CallSignalRequest, UpdateDirectSettingsRequest};
    for bad in [
        r#"{"connections":"everyone"}"#,
        r#"{"connections":"unknown"}"#,
        r#"{"connections":"talk","until":"tomorrow"}"#,
        r#"{}"#,
    ] {
        assert!(
            serde_json::from_str::<UpdateDirectSettingsRequest>(bad).is_err(),
            "{bad} is refused"
        );
    }
    for bad in [
        r#"{"signal":{"sdp":"v=0"}}"#,
        r#"{"signal":"v=0","to":"01900000-0000-7000-8000-000000000006"}"#,
        r#"{}"#,
    ] {
        assert!(
            serde_json::from_str::<CallSignalRequest>(bad).is_err(),
            "{bad} is refused"
        );
    }
}

#[test]
fn an_older_app_reads_a_direct_offer_as_a_plain_join_and_skips_its_frames() {
    use yapp_protocol::direct_calls::DirectOffer;
    /// A join's answer as an app from before direct calls reads it.
    #[derive(serde::Deserialize)]
    struct OldJoinVoiceResponse {
        states: Vec<VoiceStateDto>,
    }
    let offered = JoinVoiceResponse {
        states: Vec::new(),
        media: None,
        direct: Some(DirectOffer::Offered),
    };
    let text = serde_json::to_string(&offered).unwrap();
    assert!(
        serde_json::from_str::<OldJoinVoiceResponse>(&text)
            .unwrap()
            .states
            .is_empty()
    );
    // And an answer from a server before direct calls offers nothing.
    let old: JoinVoiceResponse = serde_json::from_str(r#"{"states":[]}"#).unwrap();
    assert_eq!(old.direct, None);

    for frame in [
        ServerFrame::CallDirect {
            channel_id: ChannelId::from_uuid(uid(3)),
            direct: DirectOffer::Offered,
        },
        ServerFrame::CallSignal {
            channel_id: ChannelId::from_uuid(uid(3)),
            from: UserId::from_uuid(uid(6)),
            signal: "".into(),
        },
    ] {
        let text = serde_json::to_string(&frame).unwrap();
        assert_eq!(
            ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap(),
            None
        );
        assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
    }
}

#[test]
fn golden_passkeys() {
    use yapp_domain::PasskeyId;
    use yapp_protocol::passkeys::*;
    let hand_back = HandBack {
        challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".into(),
        port: 49_152,
    };
    check("sign_in_options", &SignInOptions { passkeys: true });
    check("passkey_hand_back", &hand_back);
    let add = AddPasskeyRequest {
        password: "add-pw-secret".into(),
        code: Some("123456".into()),
        hand_back,
    };
    check("add_passkey_request", &add);
    let page = PasskeyPageResponse {
        url: "https://chat.example.org/passkeys/page-secret".into(),
        expires_in_s: PAGE_SECONDS,
    };
    check("passkey_page_response", &page);
    let finish = FinishPasskeyRequest {
        code: "code-secret".into(),
        secret: "app-secret".into(),
    };
    check("finish_passkey_request", &finish);
    let remove = RemovePasskeyRequest {
        password: "remove-pw-secret".into(),
    };
    check("remove_passkey_request", &remove);
    let shown = format!("{add:?} {page:?} {finish:?} {remove:?}");
    assert!(!shown.contains("-secret") && !shown.contains("123456"));
    check(
        "passkeys_response",
        &PasskeysResponse {
            passkeys: vec![PasskeyDto {
                id: PasskeyId::from_uuid(uid(1)),
                name: "Blue security key".into(),
                created_at: datetime!(2026-12-22 10:00:00 UTC),
                last_used_at: None,
                works: true,
            }],
        },
    );
    check(
        "rename_passkey_request",
        &RenamePasskeyRequest {
            name: "Work laptop".into(),
        },
    );
    check("frame_passkeys_changed", &ServerFrame::PasskeysChanged);
    check(
        "frame_recovery_code_made",
        &ServerFrame::RecoveryCodeMade {
            at: datetime!(2026-12-28 10:00:00 UTC),
        },
    );
    check(
        "change_password_request_keeping_passkeys",
        &ChangePasswordRequest {
            current_password: "old password".into(),
            new_password: "new password".into(),
            keep_passkeys: vec![PasskeyId::from_uuid(uid(1))],
        },
    );
    check(
        "error_passkey_refused",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::PasskeyRefused,
                message: "that passkey didn't work: start again".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
    // An older app's password change names none.
    let older: ChangePasswordRequest =
        serde_json::from_str(r#"{"current_password":"a","new_password":"b"}"#).unwrap();
    assert!(older.keep_passkeys.is_empty());
}

// Temporary voice rooms (`rooms.v1`, docs/plans/2026-12-22-temporary-rooms.md).

#[test]
fn room_types() {
    use yapp_domain::RoomMakers;
    use yapp_protocol::rooms::{
        RoomDto, RoomSettingsDto, StartRoomRequest, StartRoomResponse, UpdateRoomSettingsRequest,
    };
    check("start_room_request", &StartRoomRequest::default());
    check(
        "start_room_request_private",
        &StartRoomRequest { private: true },
    );
    check(
        "start_room_response",
        &StartRoomResponse {
            channel: ChannelDto {
                id: ChannelId::from_uuid(uid(3)),
                workspace_id: WorkspaceId::from_uuid(uid(2)),
                name: "adas-room".into(),
                kind: ChannelKind::Public,
                medium: ChannelMedium::Voice,
                latest_seq: Seq::ZERO,
                last_read_seq: Seq::ZERO,
                topic: "A room for now.".into(),
                muted: false,
                muted_until: None,
                slow_mode_s: 0,
                room: Some(RoomDto {
                    made_by: Some(UserId::from_uuid(uid(1))),
                }),
                access: Default::default(),
                repository: None,
            },
        },
    );
    check(
        "room_settings",
        &RoomSettingsDto {
            who: RoomMakers::Moderators,
            max_open: 10,
        },
    );
    check(
        "audit_actions_rooms",
        &[AuditAction::RoomSettingsChanged, AuditAction::RoomEnded],
    );
    check("rate_limit_rooms", &RateLimitKind::Rooms);

    // Asking is strict: a choice this server doesn't know isn't taken for another.
    let set = |who: &str| {
        serde_json::from_value::<UpdateRoomSettingsRequest>(
            serde_json::json!({ "who": who, "max_open": 5 }),
        )
    };
    assert_eq!(set("nobody").unwrap().who, RoomMakers::Nobody);
    assert!(set("robots").is_err());
}

#[test]
fn golden_channel_bans() {
    use yapp_protocol::channel_bans::{
        ChannelBanDto, ChannelBansResponse, KeepOutRequest, KeptOutDto,
    };
    check(
        "keep_out_request",
        &KeepOutRequest {
            minutes: Some(60),
            reason: "spam".into(),
        },
    );
    check("keep_out_request_until_lifted", &KeepOutRequest::default());
    assert!(
        serde_json::from_str::<KeepOutRequest>(r#"{"until":"2027-01-01T00:00:00Z"}"#).is_err(),
        "requests are strict"
    );
    let ban = ChannelBanDto {
        user: user(),
        banned_by: Some(user()),
        reason: "spam".into(),
        at: datetime!(2026-12-22 14:05:00 UTC),
        until: Some(datetime!(2026-12-22 15:05:00 UTC)),
    };
    let open_ended = ChannelBanDto {
        banned_by: None,
        reason: String::new(),
        until: None,
        ..ban.clone()
    };
    check(
        "channel_bans_response",
        &ChannelBansResponse {
            bans: vec![ban, open_ended],
        },
    );
    check(
        "kept_out",
        &vec![
            KeptOutDto {
                channel_id: ChannelId::from_uuid(uid(3)),
                until: Some(datetime!(2026-12-22 15:05:00 UTC)),
            },
            KeptOutDto {
                channel_id: ChannelId::from_uuid(uid(4)),
                until: None,
            },
        ],
    );
    for (action, name) in [
        (AuditAction::ChannelBanAdded, "channel_ban_added"),
        (AuditAction::ChannelBanLifted, "channel_ban_lifted"),
    ] {
        assert_eq!(serde_json::to_value(action).unwrap(), name);
    }
}

#[test]
fn golden_roles() {
    use yapp_domain::{Level, RoleIcon, RoleId, Switch};
    use yapp_protocol::roles::{
        BuiltInRole, CreateRoleRequest, EditRoleRequest, ListRolesResponse, RoleDto,
        RolesWentResponse, StandingDto, StillRoleDto, WentRoleDto,
    };
    use yapp_protocol::version::{FEATURES, ROLES};
    assert_eq!(ROLES, "roles.v1");
    assert!(FEATURES.contains(&ROLES));
    let role = |n, built_in, name: &str, switches| RoleDto {
        id: RoleId::from_uuid(uid(n)),
        built_in,
        name: name.into(),
        icon: RoleIcon::Smile,
        colour: built_in.is_none().then_some(ProfileColour::Teal),
        mentionable: built_in.is_none(),
        version: 3,
        switches,
        opens_unseen: false,
    };
    let helper = Some(vec![Switch::DeleteMessages, Switch::HandleReports]);
    check(
        "roles_response_staff",
        &ListRolesResponse {
            roles: vec![
                role(1, Some(BuiltInRole::Everyone), "Everyone", Some(vec![])),
                role(2, None, "Helper", helper),
            ],
        },
    );
    check(
        "roles_response_member",
        &ListRolesResponse {
            roles: vec![role(2, None, "Helper", None)],
        },
    );
    check(
        "create_role_request",
        &CreateRoleRequest {
            name: "Helper".into(),
            icon: RoleIcon::Shield,
            colour: Some(ProfileColour::Rose),
            mentionable: false,
            switches: vec![Switch::TimeOut],
        },
    );
    check(
        "edit_role_request",
        &EditRoleRequest {
            from: Some(3),
            colour: Some(None),
            switches: Some(vec![]),
            ..EditRoleRequest::default()
        },
    );
    check(
        "roles_went_response",
        &RolesWentResponse {
            went: vec![WentRoleDto {
                id: RoleId::from_uuid(uid(2)),
                name: "Helper".into(),
            }],
            still: vec![StillRoleDto {
                id: RoleId::from_uuid(uid(3)),
                name: "Bouncer".into(),
                switches: vec![Switch::TimeOut],
            }],
        },
    );
    check(
        "standing",
        &StandingDto {
            level: Level::Staff,
            switches: vec![Switch::MovePeople, Switch::TimeOut],
            roles: vec![RoleId::from_uuid(uid(2))],
        },
    );
    check(
        "member_with_roles",
        &MemberDto {
            user: user(),
            role: Role::Member,
            roles: vec![RoleId::from_uuid(uid(2))],
            level: Some(Level::Staff),
            given_by_you: vec![RoleId::from_uuid(uid(2))],
        },
    );
    check(
        "audit_actions_roles",
        &[
            AuditAction::RoleCreated,
            AuditAction::RoleEdited,
            AuditAction::RoleDeleted,
            AuditAction::RoleGiven,
            AuditAction::RoleTaken,
        ],
    );
    check("rate_limit_roles", &RateLimitKind::Roles);
}

/// Asking is strict, so nobody makes a role that isn't what they meant; reading isn't.
#[test]
fn what_nobody_knows_is_refused_when_asked_and_read_as_unknown() {
    use yapp_domain::{RoleIcon, Switch};
    use yapp_protocol::roles::{CreateRoleRequest, EditRoleRequest, RoleDto};
    let make = r#"{"name":"Pilot","switches":["move_people","fly"]}"#;
    assert!(serde_json::from_str::<CreateRoleRequest>(make).is_err());
    for (what, value) in [
        ("switches", r#"["fly"]"#),
        ("icon", r#""volcano""#),
        ("colour", r##""#ff0000""##),
    ] {
        let change = format!(r#"{{"{what}":{value}}}"#);
        assert!(serde_json::from_str::<EditRoleRequest>(&change).is_err());
        let make = format!(r#"{{"name":"Pilot","{what}":{value}}}"#);
        assert!(serde_json::from_str::<CreateRoleRequest>(&make).is_err());
    }
    let left_out: EditRoleRequest = serde_json::from_str(r#"{"name":"Pilot"}"#).unwrap();
    assert_eq!((left_out.switches, left_out.colour), (None, None));
    let plain: CreateRoleRequest = serde_json::from_str(r#"{"name":"Pilot"}"#).unwrap();
    assert_eq!((plain.icon, plain.colour), (RoleIcon::People, None));
    assert!(plain.mentionable);
    let read = serde_json::json!({
        "id": uid(1), "name": "Pilot", "icon": "volcano", "colour": "ultraviolet",
        "mentionable": true, "version": 1, "switches": ["fly"],
    });
    let read: RoleDto = serde_json::from_value(read).unwrap();
    assert_eq!(read.switches, Some(vec![Switch::Unknown]));
    assert_eq!(read.icon, RoleIcon::Unknown);
    assert_eq!(read.colour, Some(ProfileColour::Unknown));
}

fn link_card() -> yapp_protocol::link_cards::LinkCardDto {
    use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState};
    LinkCardDto {
        url: "https://github.com/acme/app/pull/412".into(),
        kind: LinkCardKind::PullRequest,
        repo: "acme/app".into(),
        number: 412,
        title: "Make the login faster".into(),
        state: LinkCardState::Open,
        assignees: Vec::new(),
        workflow: None,
        branch: None,
        name: None,
        author: None,
        lines: None,
        as_of: datetime!(2026-12-22 14:05:00 UTC),
    }
}

#[test]
fn golden_link_cards() {
    use yapp_protocol::link_cards::{
        FileLinesDto, LinkCardDto, LinkCardKind, LinkCardState, LinkCardsChange,
        SetLinkCardsRequest,
    };
    check("link_card_pull_request", &link_card());
    check(
        "link_card_issue",
        &LinkCardDto {
            url: "https://github.com/acme/app/issues/7".into(),
            kind: LinkCardKind::Issue,
            number: 7,
            title: "The login is slow".into(),
            state: LinkCardState::NotPlanned,
            assignees: vec!["ada".into(), "bo".into()],
            ..link_card()
        },
    );
    check(
        "link_card_run",
        &LinkCardDto {
            url: "https://github.com/acme/app/actions/runs/50963213819".into(),
            kind: LinkCardKind::Run,
            number: 1201,
            state: LinkCardState::TimedOut,
            workflow: Some("CI".into()),
            branch: Some("faster-login".into()),
            ..link_card()
        },
    );
    check(
        "link_card_commit",
        &LinkCardDto {
            url: "https://github.com/acme/app/commit/1a2b3c4d".into(),
            kind: LinkCardKind::Commit,
            number: 0,
            state: LinkCardState::Plain,
            name: Some("1a2b3c4".into()),
            author: Some("ada".into()),
            ..link_card()
        },
    );
    check(
        "link_card_release",
        &LinkCardDto {
            url: "https://github.com/acme/app/releases/tag/v1.2.0".into(),
            kind: LinkCardKind::Release,
            number: 0,
            title: "Faster login".into(),
            state: LinkCardState::PreRelease,
            name: Some("v1.2.0".into()),
            author: Some("ada".into()),
            ..link_card()
        },
    );
    check(
        "link_card_file",
        &LinkCardDto {
            url: "https://github.com/acme/app/blob/main/src/login.rs#L3-L4".into(),
            kind: LinkCardKind::File,
            number: 0,
            title: "src/login.rs".into(),
            state: LinkCardState::Plain,
            name: Some("main".into()),
            lines: Some(FileLinesDto {
                first: 3,
                last: 4,
                text: vec!["fn login() {".into(), "    go();".into()],
            }),
            ..link_card()
        },
    );
    check(
        "frame_link_card_changed",
        &ServerFrame::LinkCardChanged(LinkCardsChange {
            channel_id: ChannelId::from_uuid(uid(3)),
            message_id: MessageId::from_uuid(uid(4)),
            rev: 9,
            cards: vec![link_card()],
        }),
    );
    check(
        "set_link_cards_request",
        &SetLinkCardsRequest { enabled: false },
    );
    for (action, name) in [
        (AuditAction::LinkCardsEnabled, "link_cards_enabled"),
        (AuditAction::LinkCardsDisabled, "link_cards_disabled"),
        (AuditAction::LinkCardsHidden, "link_cards_hidden"),
    ] {
        assert_eq!(serde_json::to_value(action).unwrap(), name);
    }
    assert!(
        serde_json::from_str::<SetLinkCardsRequest>(r#"{"enabled":true,"x":1}"#).is_err(),
        "requests are strict"
    );
}

#[test]
fn golden_channel_repository() {
    use yapp_protocol::link_cards::{NumberResponse, SetChannelRepositoryRequest};
    assert_eq!(
        yapp_protocol::version::CHANNEL_REPOSITORY,
        "channel.repository.v1"
    );
    let chosen = SetChannelRepositoryRequest {
        repository: Some("acme/app".into()),
    };
    check("set_channel_repository_request", &chosen);
    check("number", &NumberResponse { card: None });
    for refused in [r#"{}"#, r#"{"repository":null,"x":1}"#] {
        let read = serde_json::from_str::<SetChannelRepositoryRequest>(refused);
        assert!(read.is_err(), "{refused}");
    }
    assert_eq!(
        serde_json::to_value(AuditAction::ChannelRepositoryChanged).unwrap(),
        "channel_repository_changed"
    );
    // A channel says which it has, and an older server's says nothing.
    let channel = serde_json::json!({
        "id": uid(3), "workspace_id": uid(2), "name": "dev", "kind": "public", "latest_seq": 0,
    });
    let read: ChannelDto = serde_json::from_value(channel.clone()).unwrap();
    assert_eq!(read.repository, None);
    let has = ChannelDto {
        repository: Some("acme/app".into()),
        ..read.clone()
    };
    let written = serde_json::to_value(&has).unwrap();
    assert_eq!(written["repository"], "acme/app");
    assert!(
        serde_json::to_value(&read)
            .unwrap()
            .get("repository")
            .is_none()
    );
}

#[test]
fn an_app_from_before_link_cards_skips_the_frame() {
    let frame = ServerFrame::LinkCardChanged(yapp_protocol::link_cards::LinkCardsChange {
        channel_id: ChannelId::from_uuid(uid(3)),
        message_id: MessageId::from_uuid(uid(4)),
        rev: 9,
        cards: Vec::new(),
    });
    let text = serde_json::to_string(&frame).unwrap();
    assert_eq!(
        ServerFrame::decode_knowing(&text, BEFORE_THREADS).unwrap(),
        None
    );
    assert_eq!(ServerFrame::decode(&text).unwrap(), Some(frame));
}

/// Asked again and told the same is no news, though it's from later.
#[test]
fn a_card_says_the_same_whenever_it_was_looked_at() {
    use yapp_protocol::link_cards::{LinkCardDto, LinkCardState};
    let later = LinkCardDto {
        as_of: datetime!(2026-12-22 16:05:00 UTC),
        ..link_card()
    };
    assert!(link_card().says_the_same(&later));
    let merged = LinkCardDto {
        state: LinkCardState::Merged,
        ..later
    };
    assert!(!link_card().says_the_same(&merged));
}

/// Channels in sections (`sections.v1`).
#[test]
fn golden_sections() {
    use yapp_domain::SectionId;
    use yapp_protocol::sections::{
        ArrangeRequest, ArrangedChannel, ArrangedSection, ListedOrder, PlaceChannelRequest,
        PlaceSectionRequest, SectionDto, SectionNameRequest,
    };
    let work = SectionId::from_uuid(uid(7));
    let channel = |n| ChannelId::from_uuid(uid(n));
    check(
        "section",
        &SectionDto {
            id: work,
            name: "Work".into(),
            channels: vec![channel(3), channel(4)],
        },
    );
    check(
        "section_name_request",
        &SectionNameRequest {
            name: "Work".into(),
        },
    );
    check(
        "place_section_request",
        &PlaceSectionRequest { before: Some(work) },
    );
    check(
        "place_channel_request",
        &PlaceChannelRequest {
            section: Some(work),
            before: Some(channel(4)),
        },
    );
    // To the end of those in no section.
    check(
        "place_channel_request_last",
        &PlaceChannelRequest::default(),
    );
    check(
        "audit_actions_sections",
        &[
            AuditAction::SectionCreated,
            AuditAction::SectionRenamed,
            AuditAction::SectionDeleted,
            AuditAction::ChannelMoved,
        ],
    );
    // In one step (`sections.arrange.v1`): they change places.
    check(
        "arrange_request",
        &ArrangeRequest {
            from: ListedOrder {
                channels: vec![channel(3)],
                sections: vec![SectionDto {
                    id: work,
                    name: "Work".into(),
                    channels: vec![channel(4)],
                }],
            },
            channels: vec![ArrangedChannel::Id(channel(4))],
            sections: vec![ArrangedSection {
                id: work,
                channels: vec![ArrangedChannel::Id(channel(3))],
            }],
        },
    );
    // Nothing in it that this server doesn't know is left out without a word.
    for wrong in [
        r#"{"channels": []}"#,
        r#"{"from": {}, "chanels": []}"#,
        r#"{"from": {}, "channels": [{"name": "x"}]}"#,
    ] {
        assert!(
            serde_json::from_str::<ArrangeRequest>(wrong).is_err(),
            "{wrong}"
        );
    }
    // A mistyped field isn't taken for "to the end".
    assert!(serde_json::from_str::<PlaceChannelRequest>(r#"{"befor": null}"#).is_err());
    // An older server says nothing of sections; an empty one says only its name.
    let empty: SectionDto =
        serde_json::from_value(serde_json::json!({ "id": work, "name": "Work" })).unwrap();
    assert!(empty.channels.is_empty());
}

/// How a workspace looks (`look.v1`).
#[test]
fn golden_look() {
    use yapp_domain::{IconShape, LookPictureId, ReportId};
    use yapp_protocol::look::{
        BannerDto, IconDto, LastLookDto, LookDto, LookPageDto, LookPictureDto, PutLookBackRequest,
        RenameWorkspaceRequest, SetLookRequest,
    };
    use yapp_protocol::reports::*;
    use yapp_protocol::version::{FEATURES, LOOK};
    assert_eq!(LOOK, "look.v1");
    assert!(FEATURES.contains(&LOOK));
    let picture = |n| LookPictureId::from_uuid(uid(n));
    let pictures = LookDto {
        colour: Some(ProfileColour::Teal),
        shape: Some(IconShape::Moon),
        icon: IconDto::Picture {
            picture: picture(7),
        },
        banner: BannerDto::Picture {
            picture: picture(8),
        },
    };
    let emoji = LookDto {
        icon: IconDto::Emoji {
            emoji: "🎲".into()
        },
        banner: BannerDto::Drawn,
        ..LookDto::default()
    };
    let letters = LookDto {
        icon: IconDto::Letters {
            letters: "NO".into(),
        },
        ..LookDto::default()
    };
    check("look_with_pictures", &pictures);
    check(
        "create_workspace_with_look_request",
        &yapp_protocol::http::CreateWorkspaceRequest {
            name: "Board Games".into(),
            template: Some(yapp_domain::WorkspaceTemplate::Friends),
            look: Some(LookDto {
                banner: BannerDto::None,
                ..emoji.clone()
            }),
        },
    );
    check("look_with_an_emoji", &emoji);
    check("look_with_letters", &letters);
    check("look_made_up", &LookDto::default());
    check(
        "look_page",
        &LookPageDto {
            look: pictures.clone(),
            version: 4,
            changed_by: Some(user()),
            changed_at: Some(datetime!(2026-12-23 20:00:00 UTC)),
            last: Some(LastLookDto {
                look: emoji.clone(),
                until: datetime!(2026-12-30 20:00:00 UTC),
            }),
            locked: false,
            name_locked: false,
        },
    );
    check(
        "set_look_request",
        &SetLookRequest {
            look: emoji,
            version: 4,
        },
    );
    check("put_look_back_request", &PutLookBackRequest { version: 4 });
    check("look_picture", &LookPictureDto { id: picture(7) });
    check(
        "rename_workspace_request",
        &RenameWorkspaceRequest {
            name: "Night Owls".into(),
        },
    );
    check(
        "audit_actions_look",
        &[
            AuditAction::LookChanged,
            AuditAction::LookRemoved,
            AuditAction::LookAllowed,
            AuditAction::WorkspaceRenamed,
            AuditAction::NameRemoved,
        ],
    );
    let workspace_id = WorkspaceId::from_uuid(uid(2));
    check(
        "report_look_request",
        &ReportRequest {
            message: None,
            user: None,
            friend_request: None,
            look: Some(ReportedLook { workspace_id }),
            reason: ReportReason::Hate,
            note: String::new(),
            to_instance: false,
        },
    );
    check(
        "report_group_look",
        &ReportGroupDto {
            workspace_id: None,
            channel_id: None,
            message_id: None,
            target: None,
            status: ReportStatus::Open,
            reports: vec![ReportEntryDto {
                id: ReportId::from_uuid(uid(9)),
                reporter: Some(user()),
                reason: ReportReason::Hate,
                note: String::new(),
                at: datetime!(2026-12-23 21:00:00 UTC),
                friend_request_sent_at: None,
                seen: vec![SeenLookDto {
                    name: "Owls".into(),
                    look: pictures.clone(),
                }],
            }],
            snapshot: None,
            look: Some(WorkspaceLookDto {
                workspace_id,
                name: "Night Owls".into(),
                look: LookDto::default(),
                last: Some(pictures),
                changed_since: true,
                locked: true,
                name_locked: true,
            }),
        },
    );
    check(
        "take_look_away_request",
        &ResolveReportRequest {
            action: ResolveAction::TakeLookAway,
            reason: String::new(),
        },
    );

    // Saving is strict: a part this server doesn't know isn't taken for a made-up one.
    for part in [
        serde_json::json!({ "colour": "beige" }),
        serde_json::json!({ "shape": "spiral" }),
        serde_json::json!({ "icon": { "kind": "hologram" } }),
        serde_json::json!({ "banner": { "kind": "film" } }),
    ] {
        let asked = serde_json::json!({ "look": part, "version": 0 });
        assert!(serde_json::from_value::<SetLookRequest>(asked).is_err());
    }
    // An app reads what a newer server says, and draws what it can.
    let newer: LookDto = serde_json::from_value(serde_json::json!({
        "colour": "beige", "shape": "spiral", "glow": true,
        "icon": { "kind": "hologram", "depth": 3 },
        "banner": { "kind": "film", "seconds": 5 },
    }))
    .unwrap();
    assert_eq!(
        (newer.icon, newer.banner),
        (IconDto::Unknown, BannerDto::Unknown)
    );
}

/// Who can see and use a channel (`channel.access.v1`).
#[test]
fn golden_channel_access() {
    use yapp_domain::{ChannelUse, RoleId};
    use yapp_protocol::channel_access::{
        ChannelAccessDto, ChannelAccessResponse, LimitDto, LimitedTo, NamedRoleDto,
        SetChannelAccessRequest,
    };
    use yapp_protocol::version::{CHANNEL_ACCESS, FEATURES};
    assert_eq!(CHANNEL_ACCESS, "channel.access.v1");
    assert!(FEATURES.contains(&CHANNEL_ACCESS));
    let (raids, announcers) = (RoleId::from_uuid(uid(2)), RoleId::from_uuid(uid(3)));
    let named = |id, name: &str| NamedRoleDto {
        id,
        name: name.into(),
    };
    check(
        "channel_with_access",
        &ChannelDto {
            id: ChannelId::from_uuid(uid(3)),
            workspace_id: WorkspaceId::from_uuid(uid(2)),
            name: "raid-plans".into(),
            kind: ChannelKind::Private,
            medium: ChannelMedium::Text,
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            topic: String::new(),
            muted: false,
            muted_until: None,
            slow_mode_s: 0,
            room: None,
            access: ChannelAccessDto {
                opened_by: vec![named(raids, "Raid team")],
                limits: vec![
                    LimitDto {
                        what: ChannelUse::Post,
                        roles: vec![named(announcers, "Announcers")],
                        you_may: false,
                    },
                    LimitDto {
                        what: ChannelUse::Commands,
                        roles: Vec::new(),
                        you_may: true,
                    },
                ],
            },
            repository: None,
        },
    );
    let limits = vec![LimitedTo {
        what: ChannelUse::Post,
        roles: vec![announcers],
    }];
    check(
        "channel_access_response",
        &ChannelAccessResponse {
            version: 4,
            everyone: false,
            roles: vec![raids],
            people: vec![user()],
            limits: limits.clone(),
            may_open: true,
        },
    );
    check(
        "set_channel_access_request",
        &SetChannelAccessRequest {
            from: 4,
            everyone: false,
            roles: vec![raids],
            add: vec![UserId::from_uuid(uid(1))],
            limits,
        },
    );
    check("channel_uses", &ChannelUse::ALL);
    check(
        "audit_action_channel_access",
        &AuditAction::ChannelAccessChanged,
    );
    check("audit_action_channel_closed", &AuditAction::ChannelClosed);
    let open = r#"{ "from": 1, "everyone": true, "who": "all" }"#;
    assert!(serde_json::from_str::<SetChannelAccessRequest>(open).is_err());
}

#[test]
fn golden_channel_events() {
    use time::macros::{date, time};
    use yapp_domain::{ChannelEventId, EventMakers, RemindBefore};
    use yapp_protocol::channel_events::{
        ChangeEventRequest, EventChange, EventDateDto, EventDay, EventDto, EventInput,
        EventReminderDto, EventSettingsDto, EventTimeDto, GoingRequest, InterestRequest,
        MyEventDto, NewEvent, UpdateEventSettingsRequest,
    };
    use yapp_protocol::inbox::InboxKind;

    let starts = EventTimeDto {
        day: date!(2027 - 01 - 08),
        clock: time!(20:00),
        zone: "Europe/London".into(),
    };
    let input = EventInput {
        name: "Board games".into(),
        text: "Bring snacks".into(),
        starts: starts.clone(),
        minutes: 120,
        voice_channel: Some(ChannelId::from_uuid(uid(5))),
    };
    check(
        "new_event",
        &NewEvent {
            client_message_id: ClientMessageId::from_uuid(uid(4)),
            event: input.clone(),
        },
    );
    check(
        "change_event_request",
        &ChangeEventRequest {
            version: 3,
            event: EventInput {
                text: String::new(),
                voice_channel: None,
                ..input
            },
        },
    );
    let starts_at = datetime!(2027-01-08 20:00:00 UTC);
    let event = EventDto {
        id: ChannelEventId::from_uuid(uid(7)),
        channel_id: ChannelId::from_uuid(uid(2)),
        message_id: MessageId::from_uuid(uid(3)),
        message_seq: Seq::try_from(12).unwrap(),
        made_by: user(),
        name: "Board games".into(),
        text: "Bring snacks".into(),
        starts,
        minutes: 120,
        in_voice: true,
        cancelled: false,
        dates: vec![EventDateDto {
            day: date!(2027 - 01 - 08),
            starts_at,
            going_count: 1,
            going: vec![user()],
        }],
        version: 3,
        mine: Some(MyEventDto {
            interested: true,
            remind: RemindBefore::Hour,
            going: vec![EventDay(date!(2027 - 01 - 08))],
            asked_again: vec![EventDay(date!(2027 - 01 - 15))],
            voice_channel: Some(ChannelId::from_uuid(uid(5))),
            reminder: Some(EventReminderDto {
                starts_at,
                since: datetime!(2027-01-08 19:00:00 UTC),
            }),
        }),
    };
    check("channel_event_with_mine", &event);
    check(
        "frame_event_changed",
        &ServerFrame::EventChanged(Box::new(EventChange {
            channel_id: event.channel_id,
            message_id: event.message_id,
            rev: 9,
            event: event.shared(),
        })),
    );
    check("frame_events_changed", &ServerFrame::EventsChanged);
    check(
        "channel_event_settings",
        &EventSettingsDto {
            who: EventMakers::Moderators,
        },
    );
    check(
        "audit_actions_events",
        &[
            AuditAction::EventSettingsChanged,
            AuditAction::EventChanged,
            AuditAction::EventCancelled,
        ],
    );
    check(
        "inbox_kinds_events",
        &[
            InboxKind::EventMoved,
            InboxKind::EventCancelled,
            InboxKind::EventRemoved,
        ],
    );

    // Asking is strict: a choice this server doesn't know isn't taken for another.
    let interest = |remind: &str| {
        serde_json::from_value::<InterestRequest>(
            serde_json::json!({ "interested": true, "remind": remind }),
        )
    };
    assert_eq!(interest("day").unwrap().remind, RemindBefore::Day);
    assert!(interest("fortnight").is_err());
    let going = GoingRequest {
        going: true,
        starts_at,
    };
    check("going_request", &going);
    let left_out: InterestRequest = serde_json::from_str(r#"{"interested":false}"#).unwrap();
    assert_eq!(left_out.remind, RemindBefore::TenMinutes);
    assert!(serde_json::from_str::<GoingRequest>(r#"{"going":true,"day":"x"}"#).is_err());
    assert!(serde_json::from_str::<UpdateEventSettingsRequest>(r#"{"who":"robots"}"#).is_err());
    for clock in ["24:00", "8pm", "20:00:30"] {
        let written = serde_json::json!({ "day": "2027-01-08", "clock": clock, "zone": "UTC" });
        assert!(
            serde_json::from_value::<EventTimeDto>(written).is_err(),
            "{clock}"
        );
    }
    assert_eq!(EventDay::parse("2027-02-30"), None);
    let day = EventDay::parse("2027-01-08").unwrap();
    assert_eq!(day.to_string(), "2027-01-08");
}

// Asking a bot aloud (`voice.ask.v1`).

#[test]
fn ask_types() {
    use yapp_protocol::ask::AskRequest;
    let (kim, atlas) = (UserId::from_uuid(uid(1)), UserId::from_uuid(uid(6)));
    check("ask_request", &AskRequest { to: atlas });
    let state = |asking| VoiceStateDto {
        user_id: kim,
        channel_id: ChannelId::from_uuid(uid(3)),
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking,
    };
    check(
        "frame_voice_joined_asking",
        &ServerFrame::VoiceJoined(state(Some(atlas))),
    );
    let nobody = serde_json::to_string(&state(None)).unwrap();
    assert!(!nobody.contains("asking"), "left out when not: {nobody}");
}

// Side talk (`voice.aside.v1`).

#[test]
fn aside_types() {
    use yapp_protocol::aside::*;
    let (kim, mira, alex) = (
        UserId::from_uuid(uid(1)),
        UserId::from_uuid(uid(6)),
        UserId::from_uuid(uid(7)),
    );
    check(
        "aside_request",
        &AsideRequest {
            to: vec![mira, alex],
        },
    );
    check("aside_talking_request", &AsideTalkingRequest { on: true });
    check("aside_settings", &AsideSettingsDto { reachable: true });
    check(
        "update_aside_settings_request",
        &UpdateAsideSettingsRequest { reachable: false },
    );
    let chosen = AsideDto {
        to: [alex, mira, alex].into_iter().collect(),
        talking: false,
    };
    let state = |aside| VoiceStateDto {
        user_id: kim,
        channel_id: ChannelId::from_uuid(uid(3)),
        self_mute: false,
        self_deaf: false,
        sharing: None,
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside,
        second_share: None,
        asking: None,
    };
    check(
        "frame_voice_joined_aside",
        &ServerFrame::VoiceJoined(state(Some(chosen))),
    );
    check(
        "frame_voice_joined_talking_aside",
        &ServerFrame::VoiceJoined(state(Some(AsideDto {
            talking: true,
            ..chosen
        }))),
    );
    let nobody = serde_json::to_string(&state(None)).unwrap();
    assert!(!nobody.contains("aside"), "left out when not: {nobody}");
    check("rate_limit_asides", &RateLimitKind::Asides);
    check(
        "error_aside_unreachable",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::AsideUnreachable,
                message: "Mira can't be reached aside".into(),
                limit: None,
                user_id: Some(mira),
                problems: Vec::new(),
                near: Vec::new(),
            },
        },
    );
}

#[test]
fn whom_someone_talks_aside_to_is_a_few_people_each_once() {
    use yapp_protocol::aside::*;
    let ids: Vec<UserId> = (1..=5).map(|n| UserId::from_uuid(uid(n))).collect();
    let to: AsideTo = [ids[2], ids[0], ids[2]].into_iter().collect();
    assert_eq!(to.people().collect::<Vec<_>>(), [ids[0], ids[2]]);
    assert!(to.has(ids[0]) && !to.has(ids[1]) && !to.is_empty());
    // From a server that allows more: whoever is cut hears nothing.
    let list = serde_json::to_string(&ids).unwrap();
    let cut: AsideTo = serde_json::from_str(&list).unwrap();
    assert_eq!(cut.people().collect::<Vec<_>>(), ids[..MAX_ASIDE]);
    let none: AsideTo = serde_json::from_str("[]").unwrap();
    assert!(none.is_empty());
    assert!(serde_json::from_str::<AsideRequest>(r#"{"to":[],"room":1}"#).is_err());
}
