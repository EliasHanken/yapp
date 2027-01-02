#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Who watches a shared screen in a call, who shares only sound and who listens
//! (`voice.company.v1`, `voice.listen.v1`): how it's written, and what older apps and
//! servers make of it. Regenerate the golden files with
//! `UPDATE_GOLDEN=1 cargo test -p yapp-protocol`, then review the diff.

use std::path::PathBuf;

use serde::Serialize;
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::company::{
    ListenRequest, OnlySoundDto, OnlySoundGoingOn, OnlySoundRequest, StopRequest, VoiceCompanyDto,
    WatchRequest, WatchedShareDto,
};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::http::{ReclaimVoiceRequest, VoiceStateDto};
use yapp_protocol::share::ShareSlot;
use yapp_protocol::version::{FEATURES, VOICE_COMPANY, VOICE_LISTEN, app_features};

fn uid(n: u128) -> Uuid {
    Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0000 | n)
}

fn user(n: u128) -> UserId {
    UserId::from_uuid(uid(n))
}

fn room() -> ChannelId {
    ChannelId::from_uuid(uid(3))
}

fn check<T: Serialize>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let text = serde_json::to_string_pretty(&actual).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {name}"));
    let expected: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(actual, expected, "golden mismatch for {name}");
}

fn company() -> VoiceCompanyDto {
    VoiceCompanyDto {
        channel_id: room(),
        shares: vec![WatchedShareDto {
            user_id: user(1),
            watchers: vec![user(2), user(6)],
            up_to: None,
        }],
        second_shares: Vec::new(),
        sounds: vec![OnlySoundDto {
            user_id: user(6),
            from: Some("Music".into()),
            since: datetime!(2026-12-26 20:00:00 UTC),
            listeners: vec![user(1)],
            bot: false,
        }],
        silent: vec![user(7)],
    }
}

#[test]
fn company_types() {
    check("frame_voice_company", &ServerFrame::VoiceCompany(company()));
    let none = VoiceCompanyDto::none(room());
    check("frame_voice_company_none", &ServerFrame::VoiceCompany(none));
    let from = Some("Music".to_owned());
    check(
        "only_sound_request",
        &OnlySoundRequest {
            channel_id: room(),
            from: from.clone(),
        },
    );
    let unnamed = OnlySoundRequest {
        channel_id: room(),
        from: None,
    };
    check("only_sound_request_unnamed", &unnamed);
    let watch = WatchRequest {
        channel_id: room(),
        user_id: user(1),
        second: false,
        up_to: None,
    };
    check("watch_request", &watch);
    let second = WatchRequest {
        second: true,
        ..watch
    };
    check("watch_request_second", &second);
    let large = WatchRequest {
        up_to: Some(1440),
        ..watch
    };
    check("watch_request_large", &large);
    let mut watched = company();
    watched.shares[0].up_to = Some(1440);
    check(
        "frame_voice_company_large",
        &ServerFrame::VoiceCompany(watched),
    );
    let watched = VoiceCompanyDto {
        second_shares: vec![WatchedShareDto {
            user_id: user(1),
            watchers: vec![user(6)],
            up_to: None,
        }],
        ..VoiceCompanyDto::none(room())
    };
    check(
        "frame_voice_company_second_share",
        &ServerFrame::VoiceCompany(watched),
    );
    let listen = ListenRequest {
        channel_id: room(),
        user_id: user(6),
    };
    check("listen_request", &listen);
    let stop = StopRequest { channel_id: room() };
    check("stop_only_sound_or_listening_request", &stop);
    let since = datetime!(2026-12-26 20:00:00 UTC);
    let going_on = ReclaimVoiceRequest {
        only_sound: Some(OnlySoundGoingOn { from, since }),
        ..ReclaimVoiceRequest::default()
    };
    check("reclaim_voice_request_only_sound", &going_on);
}

/// An app from before second shares says and reads the first as it did.
#[test]
fn a_second_share_is_told_apart_from_the_first() {
    let old: WatchRequest =
        serde_json::from_value(json!({ "channel_id": room(), "user_id": user(1) })).unwrap();
    assert!(!old.second && old.up_to.is_none());
    let since = datetime!(2026-12-27 20:00:00 UTC);
    let seat = json!({
        "user_id": user(1),
        "channel_id": room(),
        "second_share": { "kind": "window", "since": "2026-12-27T20:00:00Z" },
    });
    let seat: VoiceStateDto = serde_json::from_value(seat).unwrap();
    assert_eq!(seat.share(ShareSlot::First), None);
    assert_eq!(seat.share(ShareSlot::Second).map(|s| s.since), Some(since));
    assert!(seat.shares_a_screen());
    check("voice_state_second_share", &seat);
}

#[test]
fn an_app_names_only_what_it_does() {
    assert_eq!(VOICE_COMPANY, "voice.company.v1");
    assert_eq!(VOICE_LISTEN, "voice.listen.v1");
    assert!(FEATURES.contains(&VOICE_COMPANY) && FEATURES.contains(&VOICE_LISTEN));
    let app = app_features();
    assert!(app.contains(&VOICE_COMPANY) && app.contains(&VOICE_LISTEN));
}

#[test]
fn an_older_app_taking_its_seat_back_shares_no_sound() {
    let old = json!({ "self_mute": true });
    let read: ReclaimVoiceRequest = serde_json::from_value(old).unwrap();
    assert_eq!(read.only_sound, None);
}

#[test]
fn what_a_newer_server_adds_is_ignored() {
    let mut text = serde_json::to_value(ServerFrame::VoiceCompany(company())).unwrap();
    text["d"]["dancing"] = json!([user(1)]);
    text["d"]["shares"][0]["since"] = json!("later");
    let read = ServerFrame::decode(&text.to_string()).unwrap();
    assert_eq!(read, Some(ServerFrame::VoiceCompany(company())));
}

/// What someone listens to is theirs: it's in no log, not even by way of a whole frame.
#[test]
fn a_programs_name_isnt_written_out() {
    let from = Some("Secret player".to_owned());
    let since = time::OffsetDateTime::UNIX_EPOCH;
    let asked = yapp_protocol::company::OnlySoundRequest {
        channel_id: room(),
        from: from.clone(),
    };
    let going_on = yapp_protocol::company::OnlySoundGoingOn {
        from: from.clone(),
        since,
    };
    let sound = yapp_protocol::company::OnlySoundDto {
        user_id: yapp_domain::UserId::new(),
        from,
        since,
        listeners: Vec::new(),
        bot: false,
    };
    for written in [
        format!("{asked:?}"),
        format!("{going_on:?}"),
        format!("{sound:?}"),
    ] {
        assert!(!written.contains("Secret"), "{written}");
        assert!(written.contains("left out"), "{written}");
    }
}
