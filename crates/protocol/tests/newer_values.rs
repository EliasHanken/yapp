#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The compatibility rule (ADR-0007): an app reads what a newer server sends. Every enum
//! and tagged union a client decodes from server output has an `Unknown` catch-all, so a
//! value added later decodes instead of failing the whole response or frame. The server
//! stays strict: requests refuse values it doesn't know.
//!
//! Each test takes a frozen golden file, puts in a value no build knows yet, and decodes.

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde_json::Value;
use yapp_domain::{ChannelKind, ChannelMedium, PollChoice, Presence, ProfileColour, Role, Status};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::events::{Event, EventEnvelope};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{
    ChannelDto, CreateChannelRequest, ErrorBody, ErrorCode, ListMembersResponse,
    ListWorkspacesResponse, MediaEngine, MediaGrantDto, MessageDto, ProfileDto, RateLimitKind,
    SetPresenceRequest, SetRoleRequest, UpdateProfileRequest,
};
use yapp_protocol::interactions::{InteractionAction, InteractionOutcome, OptionValue};
use yapp_protocol::polls::NewPoll;

fn golden(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// `name`'s golden file with `value` at `pointer` (set, or added to its object).
fn golden_with(name: &str, pointer: &str, value: Value) -> Value {
    let mut v = golden(name);
    let (parent, key) = pointer.rsplit_once('/').unwrap();
    v.pointer_mut(parent)
        .and_then(Value::as_object_mut)
        .unwrap_or_else(|| panic!("{name} has {parent}"))
        .insert(key.to_owned(), value);
    v
}

fn decode<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).expect("a value from a newer server decodes")
}

fn frame(v: Value) -> ServerFrame {
    ServerFrame::decode(&v.to_string())
        .expect("not an error")
        .expect("a frame this build knows")
}

/// A waveform is only a drawing: another kind of one doesn't lose the message.
#[test]
fn a_waveform_from_a_newer_server_is_drawn_flat() {
    use yapp_protocol::voice_messages::Waveform;
    for newer in [Value::from("0123"), Value::from(vec![1, 2, 3]), Value::Null] {
        let message: MessageDto = decode(golden_with(
            "message_with_voice",
            "/attachments/0/voice/waveform",
            newer,
        ));
        let voice = message.attachments[0].voice.unwrap();
        assert_eq!(voice.waveform, Waveform::FLAT);
        assert_eq!(voice.duration_ms, 23_480);
    }
}

#[test]
fn a_channel_medium_from_a_newer_server_is_unknown() {
    let list: ListWorkspacesResponse = decode(golden_with(
        "list_workspaces_response",
        "/workspaces/0/channels/0/medium",
        "gallery".into(),
    ));
    assert_eq!(
        list.workspaces[0].channels[0].medium,
        ChannelMedium::Unknown
    );
    let ch: ChannelDto = decode(golden_with("voice_channel", "/medium", "stage".into()));
    assert_eq!(ch.medium, ChannelMedium::Unknown);
}

#[test]
fn a_channel_kind_from_a_newer_server_is_unknown() {
    let list: ListWorkspacesResponse = decode(golden_with(
        "list_workspaces_response",
        "/workspaces/0/channels/0/kind",
        "announcement".into(),
    ));
    assert_eq!(list.workspaces[0].channels[0].kind, ChannelKind::Unknown);
}

#[test]
fn a_role_from_a_newer_server_is_unknown() {
    let members: ListMembersResponse = decode(golden_with(
        "list_members_response",
        "/members/0/role",
        "steward".into(),
    ));
    assert_eq!(members.members[0].role, Role::Unknown);
    let list: ListWorkspacesResponse = decode(golden_with(
        "list_workspaces_response",
        "/workspaces/0/role",
        "steward".into(),
    ));
    assert_eq!(list.workspaces[0].role, Role::Unknown);
}

#[test]
fn an_unknown_role_shows_as_a_member_and_may_not_manage() {
    assert_eq!(Role::Unknown.shown(), Role::Member);
    assert!(!Role::Unknown.manages_channels());
    for r in [Role::Owner, Role::Admin, Role::Member] {
        assert_eq!(r.shown(), r);
    }
}

#[test]
fn a_presence_from_a_newer_server_is_unknown_and_never_shows_online() {
    let f = frame(golden_with(
        "frame_presence_set",
        "/d/presence",
        "focus".into(),
    ));
    assert_eq!(
        f,
        ServerFrame::PresenceSet {
            presence: Presence::Unknown,
            status_text: None,
        }
    );
    assert_eq!(
        Presence::Unknown.shown(true),
        Status::Unknown,
        "not claimed online"
    );
    assert_eq!(Presence::Unknown.shown(false), Status::Offline);
    assert!(!Presence::ALL.contains(&Presence::Unknown), "never offered");
}

#[test]
fn a_status_from_a_newer_server_is_unknown() {
    let f = frame(golden_with(
        "frame_presence_updated",
        "/d/status",
        "in_a_call".into(),
    ));
    let ServerFrame::PresenceUpdated(entry) = f else {
        panic!("presence.updated");
    };
    assert_eq!(entry.status, Status::Unknown);
}

/// Listening to something, watching something: another day's kinds, whatever they hold.
#[test]
fn what_a_friend_does_in_a_newer_way_is_unknown() {
    use yapp_protocol::doing::DoingKind;
    let newer = [
        serde_json::json!({ "kind": "listening", "name": "A song" }),
        serde_json::json!({ "kind": "listening", "title": "A song", "by": ["Somebody"] }),
    ];
    for doing in newer {
        let ServerFrame::FriendDoing(now) =
            frame(golden_with("frame_friend_doing", "/d/doing", doing))
        else {
            panic!("friend.doing");
        };
        assert_eq!(now.doing.unwrap().kind, DoingKind::Unknown);
    }
}

/// No `Unknown` of its own: whatever else an agent does, it's working.
#[test]
fn a_kind_of_work_from_a_newer_server_is_work() {
    use yapp_protocol::agent_doing::AgentDoingKind;
    for newer in ["reviewing", "unknown", ""] {
        let ServerFrame::AgentDoing(now) = frame(golden_with(
            "frame_agent_doing",
            "/d/doing/kind",
            newer.into(),
        )) else {
            panic!("agent.doing");
        };
        let doing = now.doing.unwrap();
        assert_eq!(doing.kind, AgentDoingKind::Working, "{newer}");
    }
}

#[test]
fn a_poll_choice_from_a_newer_server_is_unknown() {
    let m: MessageDto = decode(golden_with(
        "message_with_poll",
        "/poll/choice",
        "ranked".into(),
    ));
    assert_eq!(m.poll.unwrap().choice, PollChoice::Unknown);
}

#[test]
fn a_bot_event_type_from_a_newer_server_is_unknown() {
    let mut v = golden("event_app_installed");
    v["type"] = "channel.created".into();
    let e: EventEnvelope = decode(v);
    assert_eq!(e.event, Event::Unknown);
    assert_eq!(e.event.type_name(), "unknown");
}

#[test]
fn every_event_this_build_knows_still_decodes_as_itself() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut seen = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let Some(stem) = name
            .strip_prefix("event_")
            .and_then(|n| n.strip_suffix(".json"))
        else {
            continue;
        };
        let e: EventEnvelope = decode(golden(&format!("event_{stem}")));
        assert_ne!(e.event, Event::Unknown, "{name}");
        seen.insert(e.event.type_name());
    }
    let known: std::collections::BTreeSet<_> = Event::KNOWN.iter().copied().collect();
    assert_eq!(
        seen, known,
        "a golden file for every known event, and no more"
    );
}

#[test]
fn a_bot_gateway_frame_from_a_newer_server_is_unknown() {
    let mut v = golden("bot_gateway_ready");
    v["type"] = "draining".into();
    let f: BotServerFrame = decode(v);
    assert_eq!(f, BotServerFrame::Unknown);
}

#[test]
fn an_interaction_kind_from_a_newer_server_is_unknown() {
    let e: EventEnvelope = decode(golden_with(
        "event_interaction_button",
        "/data/kind",
        "modal_submit".into(),
    ));
    let Event::Interaction(data) = e.event else {
        panic!("still an interaction");
    };
    assert_eq!(data.action, InteractionAction::Unknown);
}

#[test]
fn an_outcome_from_a_newer_server_is_unknown() {
    let newer = golden_with(
        "interaction_outcome_waiting",
        "/outcome",
        "handed_on".into(),
    );
    let outcome: InteractionOutcome = decode(newer);
    assert_eq!(outcome, InteractionOutcome::Unknown);
}

#[test]
fn an_option_value_kind_from_a_newer_server_is_unknown() {
    let e: EventEnvelope = decode(golden_with(
        "event_interaction_command_with_options",
        "/data/options/0/kind",
        "attachment".into(),
    ));
    let Event::Interaction(data) = e.event else {
        panic!("still an interaction");
    };
    let InteractionAction::Command { options, .. } = data.action else {
        panic!("still a command");
    };
    assert_eq!(options[0].name, "who");
    assert_eq!(options[0].value, OptionValue::Unknown);
    assert!(
        matches!(options[1].value, OptionValue::Time { .. }),
        "the rest"
    );
}

// Catch-alls from before this rule was written down, checked the same way.

#[test]
fn an_error_code_and_limit_from_a_newer_server_are_unknown() {
    let mut v = golden("error_rate_limited");
    v["error"]["code"] = "slow_mode".into();
    v["error"]["limit"] = "word_filter".into();
    let e: ErrorBody = decode(v);
    assert_eq!(e.error.code, ErrorCode::Unknown);
    assert_eq!(e.error.limit, Some(RateLimitKind::Unknown));
}

#[test]
fn a_media_engine_from_a_newer_server_is_unknown() {
    let g: MediaGrantDto = decode(golden_with(
        "media_grant_with_sharing",
        "/engine",
        "str0m".into(),
    ));
    assert_eq!(g.engine, MediaEngine::Unsupported);
}

// The server stays strict: what it doesn't know in a request is refused, never read as
// `Unknown`.

fn refused<T: DeserializeOwned + std::fmt::Debug>(v: Value) {
    let r = serde_json::from_value::<T>(v.clone());
    assert!(r.is_err(), "{v} was accepted as {r:?}");
}

#[test]
fn requests_refuse_values_the_server_does_not_know() {
    refused::<SetRoleRequest>(golden_with("set_role_request", "/role", "steward".into()));
    refused::<SetRoleRequest>(golden_with("set_role_request", "/role", "unknown".into()));
    refused::<CreateChannelRequest>(golden_with(
        "create_voice_channel_request",
        "/medium",
        "gallery".into(),
    ));
    refused::<CreateChannelRequest>(golden_with(
        "create_channel_request",
        "/kind",
        "announcement".into(),
    ));
    refused::<SetPresenceRequest>(golden_with(
        "set_presence_request",
        "/presence",
        "focus".into(),
    ));
    refused::<yapp_protocol::doing::SetDoingRequest>(golden_with(
        "set_doing_request",
        "/doing/kind",
        "listening".into(),
    ));
    refused::<NewPoll>(
        golden_with("post_message_request_poll", "/poll/choice", "ranked".into())["poll"].clone(),
    );
}

#[test]
fn requests_still_take_every_value_they_know() {
    let _: SetRoleRequest = decode(golden("set_role_request"));
    let _: CreateChannelRequest = decode(golden("create_voice_channel_request"));
    let _: CreateChannelRequest = decode(golden("create_channel_request"));
    let _: SetPresenceRequest = decode(golden("set_presence_request"));
}

#[test]
fn a_profile_colour_from_a_newer_server_is_unknown_and_a_request_refuses_it() {
    let profile: ProfileDto = decode(golden_with("profile_extras", "/colour", "mint".into()));
    assert_eq!(profile.colour, Some(ProfileColour::Unknown));
    let req = golden_with("update_profile_extras_request", "/colour", "mint".into());
    assert!(serde_json::from_value::<UpdateProfileRequest>(req).is_err());
}

#[test]
fn a_dm_choice_from_a_newer_server_is_unknown() {
    use yapp_protocol::dm_requests::DmSettingsDto;
    let settings: DmSettingsDto = decode(golden_with("dm_settings", "/from", "mutuals".into()));
    assert_eq!(settings.from, yapp_domain::DmFrom::Unknown);
}

#[test]
fn an_ai_scope_from_a_newer_server_is_unknown() {
    use yapp_protocol::ai_tokens::{AiScope, AiTokensResponse};
    let mut v = golden("ai_tokens_response");
    v["tokens"][0]["scopes"] = serde_json::json!(["channels:read", "files:read"]);
    let tokens: AiTokensResponse = decode(v);
    assert_eq!(
        tokens.tokens[0].scopes,
        vec![AiScope::ChannelsRead, AiScope::Unknown]
    );
}

#[test]
fn an_ai_tool_from_a_newer_server_is_unknown() {
    use yapp_protocol::ai_tokens::{AiTokenActivityResponse, AiTool};
    let mut v = golden("ai_token_activity_response");
    v["calls"][0]["tool"] = serde_json::json!("list_events");
    let activity: AiTokenActivityResponse = decode(v);
    assert_eq!(activity.calls[0].tool, AiTool::Unknown);
}

#[test]
fn friends_choices_and_outcomes_from_a_newer_server_are_unknown() {
    use yapp_protocol::friends::{
        FriendRequestOutcome, FriendSettingsDto, SendFriendRequestResponse,
    };
    let settings: FriendSettingsDto = decode(golden_with(
        "friend_settings",
        "/requests_from",
        "friends_of_friends".into(),
    ));
    assert_eq!(
        settings.requests_from,
        yapp_domain::FriendRequestsFrom::Unknown
    );
    let sent: SendFriendRequestResponse = decode(golden_with(
        "send_friend_request_response",
        "/outcome",
        "queued".into(),
    ));
    assert_eq!(sent.outcome, FriendRequestOutcome::Unknown);
}

#[test]
fn hosting_outcomes_and_reasons_from_a_newer_server_are_unknown() {
    use yapp_protocol::voice_host::{HeldBackBy, MoveOutcome, MovePeopleResponse};
    let moved: MovePeopleResponse = decode(golden_with(
        "move_people_response",
        "/people/0/outcome",
        "asked_them_first".into(),
    ));
    assert_eq!(moved.people[0].outcome, MoveOutcome::Unknown);
    let rights = frame(golden_with(
        "frame_voice_rights_muted",
        "/d/reason",
        "stage".into(),
    ));
    assert!(matches!(
        rights,
        ServerFrame::VoiceRights {
            reason: Some(HeldBackBy::Unknown),
            ..
        }
    ));
}

#[test]
fn direct_call_choices_and_offers_from_a_newer_server_are_unknown() {
    use yapp_protocol::direct_calls::{DirectOffer, DirectSettingsDto};
    use yapp_protocol::http::JoinVoiceResponse;
    let settings: DirectSettingsDto = decode(golden_with(
        "direct_settings",
        "/connections",
        "same_network".into(),
    ));
    assert_eq!(
        settings.connections,
        yapp_domain::DirectConnections::Unknown
    );
    let joined: JoinVoiceResponse = decode(golden_with(
        "join_voice_response_direct",
        "/direct",
        "through_a_tunnel".into(),
    ));
    assert_eq!(joined.direct, Some(DirectOffer::Unknown));
    let offer = frame(golden_with(
        "frame_call_direct",
        "/d/direct",
        "through_a_tunnel".into(),
    ));
    assert!(matches!(
        offer,
        ServerFrame::CallDirect {
            direct: DirectOffer::Unknown,
            ..
        }
    ));
}

#[test]
fn an_inbox_kind_from_a_newer_server_is_unknown() {
    use yapp_protocol::inbox::{InboxKind, InboxResponse};
    let list: InboxResponse = decode(golden_with(
        "inbox_response",
        "/items/0/kind",
        "reaction".into(),
    ));
    let kinds: Vec<InboxKind> = list.items.iter().map(|i| i.kind).collect();
    assert_eq!(
        kinds,
        [InboxKind::Unknown, InboxKind::Reply],
        "the rest reads on"
    );
}

#[test]
fn a_newer_choice_of_who_makes_rooms_reads_as_unknown() {
    use yapp_protocol::rooms::RoomSettingsDto;
    let settings: RoomSettingsDto =
        serde_json::from_str(r#"{ "who": "robots", "max_open": 3 }"#).unwrap();
    assert_eq!(settings.who, yapp_domain::RoomMakers::Unknown);
}

#[test]
fn newer_choices_about_events_read_as_unknown() {
    use yapp_domain::{EventMakers, RemindBefore};
    use yapp_protocol::channel_events::{EventSettingsDto, MyEventDto};
    let settings: EventSettingsDto = serde_json::from_str(r#"{ "who": "robots" }"#).unwrap();
    assert_eq!(settings.who, EventMakers::Unknown);
    let mine: MyEventDto = serde_json::from_str(r#"{ "remind": "fortnight" }"#).unwrap();
    assert_eq!(mine.remind, RemindBefore::Unknown);
}

#[test]
fn link_card_kinds_and_states_from_a_newer_server_are_unknown() {
    use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState};
    let card: LinkCardDto = decode(golden_with(
        "link_card_pull_request",
        "/kind",
        "discussion".into(),
    ));
    assert_eq!(card.kind, LinkCardKind::Unknown);
    let card: LinkCardDto = decode(golden_with(
        "link_card_pull_request",
        "/state",
        "queued_to_merge".into(),
    ));
    assert_eq!(card.state, LinkCardState::Unknown);
}

#[test]
fn a_use_of_a_channel_from_a_newer_server_is_unknown_and_holds_nobody_back() {
    use yapp_domain::ChannelUse;
    use yapp_protocol::channel_access::ChannelAccessResponse;
    let channel: ChannelDto = decode(golden_with(
        "channel_with_access",
        "/access/limits/0/what",
        "whisper".into(),
    ));
    assert_eq!(channel.access.limits[0].what, ChannelUse::Unknown);
    assert!(ChannelUse::ALL.iter().all(|u| channel.access.may(*u)));
    let access: ChannelAccessResponse = decode(golden_with(
        "channel_access_response",
        "/limits/0/what",
        "whisper".into(),
    ));
    assert_eq!(access.limits[0].what, ChannelUse::Unknown);
}

#[test]
fn a_kind_of_doc_from_a_newer_server_is_unknown() {
    use yapp_domain::DocKind;
    use yapp_protocol::docs::DocsResponse;
    let docs: DocsResponse = decode(golden_with(
        "docs_in_a_tree",
        "/docs/0/kind",
        "sheet".into(),
    ));
    assert_eq!(docs.docs[0].kind, DocKind::Unknown);
}

#[test]
fn who_changes_a_doc_on_a_newer_server_may_be_unknown() {
    use yapp_domain::DocChangers;
    use yapp_protocol::docs::DocAccessResponse;
    let newer = golden_with("doc_access", "/changers", "whoever_made_it".into());
    let access: DocAccessResponse = decode(newer);
    assert_eq!(access.changers, DocChangers::Unknown);
}

#[test]
fn how_a_step_of_a_job_stands_on_a_newer_server_may_be_unknown() {
    use yapp_protocol::agent_tabs::StepStands;
    use yapp_protocol::panels::PanelAnswer;
    let page = golden_with("panel_page_job", "/job/steps/0/how", "postponed".into());
    let PanelAnswer::Page { job: Some(job), .. } = decode(page) else {
        panic!("still a page with its job")
    };
    assert_eq!(job.steps[0].how, StepStands::Unknown);
    assert_eq!(job.steps[1].how, StepStands::Unfinished);
}
