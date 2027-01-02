#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Bots that play sound in a voice room (`bots.voice.v1`): how it's written, and what older
//! apps and bots make of it. Regenerate the golden files with
//! `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::bot_gateway::BotServerFrame;
use yapp_protocol::bot_voice::{
    AppVoiceRoomDto, AppVoiceRoomsResponse, BotVoiceRoomDto, BotVoiceRooms, CantPlay, HereRequest,
    HereResponse, PlaceEnded, PlaceRequest, PlaceResponse, SpeakPass,
};
use yapp_protocol::company::{OnlySoundDto, VoiceCompanyDto};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{AuditAction, ErrorCode, UserDto};
use yapp_protocol::version::{BOTS_VOICE, FEATURES, app_features};

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn user(n: u128) -> UserId {
    UserId::from_uuid(uid(n))
}

fn room() -> ChannelId {
    ChannelId::from_uuid(uid(3))
}

const SINCE: OffsetDateTime = datetime!(2026-12-30 20:00:00 UTC);

fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let text = serde_json::to_string_pretty(&actual).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
    }
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {name}"));
    let expected: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(actual, expected, "golden mismatch for {name}");
    let back: T = serde_json::from_value(actual).unwrap();
    assert_eq!(&back, value, "{name} round-trips");
}

fn pass() -> SpeakPass {
    SpeakPass {
        url: "wss://media.example.org".into(),
        token: "a.secret.token".into(),
    }
}

#[test]
fn golden_what_a_bot_asks_and_gets() {
    let playing = Some("Paper lanterns – The Harbour Lights".to_owned());
    check("bot_voice_place_request", &PlaceRequest { playing });
    check("bot_voice_place_request_silent", &PlaceRequest::default());
    let came_in = PlaceResponse {
        since: SINCE,
        pass: Some(pass()),
    };
    check("bot_voice_place_response", &came_in);
    let new_words = PlaceResponse {
        pass: None,
        ..came_in
    };
    check("bot_voice_place_response_words", &new_words);
    let ids = vec![user(1), user(2)];
    check("bot_voice_here_request", &HereRequest { ids });
    check(
        "bot_voice_here_response",
        &HereResponse { ids: vec![user(2)] },
    );
    let lounge = BotVoiceRoomDto {
        channel_id: room(),
        name: "Lounge".into(),
        anyone: true,
        everyone: true,
    };
    check(
        "bot_voice_rooms",
        &BotVoiceRooms {
            rooms: vec![lounge],
        },
    );
}

#[test]
fn golden_what_a_bot_hears() {
    let state = BotServerFrame::VoiceRoom {
        channel_id: room(),
        allowed: true,
        anyone: true,
        listened: false,
        everyone: true,
    };
    check("bot_gateway_voice_room", &state);
    let ended = |why| BotServerFrame::VoiceEnded {
        channel_id: room(),
        why,
    };
    check("bot_gateway_voice_ended", &ended(PlaceEnded::SentOut));
    let names = [
        PlaceEnded::Empty,
        PlaceEnded::SentOut,
        PlaceEnded::NotAllowed,
        PlaceEnded::Gone,
    ];
    let names = serde_json::to_value(names).unwrap();
    assert_eq!(names, json!(["empty", "sent_out", "not_allowed", "gone"]));
}

#[test]
fn golden_why_a_bot_cant_come_in() {
    let why = [
        ErrorCode::RoomEmpty,
        ErrorCode::BotsFull,
        ErrorCode::TooManyRooms,
    ];
    check("error_codes_bot_voice", &why);
}

/// Without a word on it, a room isn't taken for one that everybody sees.
#[test]
fn a_room_is_everybodys_only_if_the_server_says_so() {
    let room = json!({ "channel_id": room(), "name": "Lounge", "anyone": true });
    let read: BotVoiceRoomDto = serde_json::from_value(room.clone()).unwrap();
    assert!(!read.everyone);
    let frame = json!({
        "type": "voice.room", "channel_id": room["channel_id"],
        "allowed": true, "anyone": true, "listened": true,
    });
    let read: BotServerFrame = serde_json::from_value(frame).unwrap();
    assert!(matches!(
        read,
        BotServerFrame::VoiceRoom {
            everyone: false,
            ..
        }
    ));
}

#[test]
fn golden_what_the_log_says() {
    let actions = [AuditAction::AppVoiceAllowed, AuditAction::AppVoiceStopped];
    check("audit_actions_bot_voice", &actions);
}

#[test]
fn golden_what_an_admin_sees() {
    let room = |n, allowed, why_not: Option<CantPlay>| AppVoiceRoomDto {
        channel_id: ChannelId::from_uuid(uid(n)),
        allowed,
        bot_can_enter: why_not.is_none(),
        why_not,
    };
    let rooms = vec![
        room(3, true, None),
        room(4, false, Some(CantPlay::Private)),
        room(5, true, Some(CantPlay::Role)),
        room(6, true, Some(CantPlay::KeptOut)),
        room(7, true, Some(CantPlay::Lockdown)),
    ];
    let mut list = AppVoiceRoomsResponse {
        rooms,
        token_holder_gone: None,
    };
    check("app_voice_rooms_response", &list);
    list.rooms.truncate(1);
    list.token_holder_gone = Some(UserDto {
        id: user(1),
        username: "ada".into(),
        display_name: "Ada".into(),
        avatar: None,
        bot: false,
    });
    check("app_voice_rooms_holder_gone", &list);
}

#[test]
fn a_reason_nobody_told_us_of_yet_is_still_a_no() {
    let mut said = serde_json::json!({
        "channel_id": uid(3), "allowed": true, "bot_can_enter": false, "why_not": "full_moon",
    });
    let room: AppVoiceRoomDto = serde_json::from_value(said.clone()).unwrap();
    assert_eq!(
        (room.bot_can_enter, room.why_not),
        (false, Some(CantPlay::Unknown))
    );
    said.as_object_mut().unwrap().remove("why_not");
    let room: AppVoiceRoomDto = serde_json::from_value(said).unwrap();
    assert_eq!((room.bot_can_enter, room.why_not), (false, None));
}

fn company() -> VoiceCompanyDto {
    let sound = |n, from: &str, bot| OnlySoundDto {
        user_id: user(n),
        from: Some(from.into()),
        since: SINCE,
        listeners: vec![user(1)],
        bot,
    };
    VoiceCompanyDto {
        sounds: vec![sound(6, "Player", false), sound(9, "Paper lanterns", true)],
        ..VoiceCompanyDto::none(room())
    }
}

#[test]
fn a_bots_sound_is_one_of_the_calls() {
    check(
        "frame_voice_company_bot",
        &ServerFrame::VoiceCompany(company()),
    );
    let person = json!({ "user_id": user(6), "since": "2026-12-30T20:00:00Z" });
    let person: OnlySoundDto = serde_json::from_value(person).unwrap();
    assert!(!person.bot, "from a server without bots that play");
}

/// Apps from 0.0.9 to 0.0.13 read this much of a sound.
#[test]
fn an_older_app_reads_a_bots_sound_as_a_persons() {
    #[derive(Deserialize)]
    struct OlderSound {
        user_id: UserId,
        from: Option<String>,
        #[serde(with = "time::serde::rfc3339")]
        since: OffsetDateTime,
        listeners: Vec<UserId>,
    }
    let sounds = serde_json::to_value(company().sounds).unwrap();
    let read: Vec<OlderSound> = serde_json::from_value(sounds).unwrap();
    assert_eq!(read[1].user_id, user(9));
    assert_eq!(read[1].from.as_deref(), Some("Paper lanterns"));
    assert_eq!((read[1].since, &read[1].listeners), (SINCE, &vec![user(1)]));
}

/// A bot from before this reads frames by the names it knows, and skips the others.
#[test]
fn an_older_bot_skips_the_new_frames() {
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(tag = "type")]
    enum OlderFrame {
        #[serde(rename = "panel.watching")]
        Watching { on: bool },
        #[serde(other)]
        Unknown,
    }
    let frames = [
        BotServerFrame::VoiceRoom {
            channel_id: room(),
            allowed: true,
            anyone: false,
            listened: false,
            everyone: false,
        },
        BotServerFrame::VoiceEnded {
            channel_id: room(),
            why: PlaceEnded::Gone,
        },
    ];
    for frame in frames {
        let frame = serde_json::to_value(frame).unwrap();
        let read: OlderFrame = serde_json::from_value(frame).unwrap();
        assert_eq!(read, OlderFrame::Unknown);
    }
}

#[test]
fn a_reason_of_a_newer_server_is_one_we_dont_know() {
    let frame = json!({ "type": "voice.ended", "channel_id": room(), "why": "on_fire" });
    let read: BotServerFrame = serde_json::from_value(frame).unwrap();
    let why = PlaceEnded::Unknown;
    let channel_id = room();
    assert_eq!(read, BotServerFrame::VoiceEnded { channel_id, why });
}

#[test]
fn a_request_with_something_unknown_is_refused() {
    let place = json!({ "playing": "Jazz", "listen": true });
    assert!(serde_json::from_value::<PlaceRequest>(place).is_err());
    let here = json!({ "ids": [], "names": true });
    assert!(serde_json::from_value::<HereRequest>(here).is_err());
}

#[test]
fn neither_a_pass_nor_whats_played_is_written_out() {
    let playing = Some("Secret song".to_owned());
    let asked = format!("{:?}", PlaceRequest { playing });
    assert!(!asked.contains("Secret"), "{asked}");
    let answered = PlaceResponse {
        since: SINCE,
        pass: Some(pass()),
    };
    let answered = format!("{answered:?}");
    assert!(!answered.contains("secret"), "{answered}");
}

#[test]
fn both_the_server_and_the_app_name_it() {
    assert_eq!(BOTS_VOICE, "bots.voice.v1");
    assert!(FEATURES.contains(&BOTS_VOICE));
    assert!(app_features().contains(&BOTS_VOICE));
}
