//! A bot that plays in a call, through a real LiveKit (`bots.voice.v1`, T189): people in the room
//! get its sound, and it gets nothing of theirs, whatever it asks for. What the server decides is
//! tested without one, in `apps/server/tests/bot_voice.rs`.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::time::Duration;

use livekit::DataPacket;
use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use support::camera_rig::media;
use support::{T, eventually, livekit};
use time::OffsetDateTime;
use tokio::sync::mpsc::UnboundedReceiver;
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::bot_voice::TRACK_NAME;
use yapp_server::media::{
    MaySend, MediaBackend, MediaRights, Occupant, Pass, SPEAKS, SpeakerPass, sources,
};

/// Longer than anything that was coming takes.
const QUIET: Duration = Duration::from_secs(2);

/// Publish a track (with no sound) in `room`.
async fn publish(
    room: &Room,
    name: &str,
    source: TrackSource,
) -> RoomResult<LocalTrackPublication> {
    let sound = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 2, 100);
    let track = LocalAudioTrack::create_audio_track(name, RtcAudioSource::Native(sound));
    let options = TrackPublishOptions {
        source,
        ..Default::default()
    };
    let me = room.local_participant();
    let publishing = me.publish_track(LocalTrack::Audio(track), options);
    (tokio::time::timeout(T, publishing).await).expect("LiveKit answers the publication")
}

/// Send those in `to` in `room` a message, or everyone if that's nobody.
async fn say(room: &Room, text: &str, to: &[UserId]) -> RoomResult<()> {
    let packet = DataPacket {
        payload: text.as_bytes().to_vec(),
        reliable: true,
        destination_identities: to.iter().map(|who| who.to_string().into()).collect(),
        ..Default::default()
    };
    room.local_participant().publish_data(packet).await
}

/// What came so far.
fn came(events: &mut UnboundedReceiver<RoomEvent>) -> Vec<RoomEvent> {
    std::iter::from_fn(|| events.try_recv().ok()).collect()
}

fn received(events: &[RoomEvent]) -> usize {
    let got = |event: &&RoomEvent| {
        matches!(
            event,
            RoomEvent::TrackSubscribed { .. } | RoomEvent::DataReceived { .. }
        )
    };
    events.iter().filter(got).count()
}

/// The messages among `events`.
fn said(events: &[RoomEvent]) -> Vec<&str> {
    let mut said = Vec::new();
    for event in events {
        if let RoomEvent::DataReceived { payload, .. } = event {
            said.push(std::str::from_utf8(payload).unwrap());
        }
    }
    said
}

#[tokio::test]
async fn a_bots_pass_plays_to_the_room_and_hears_none_of_it() {
    let Some(env) = livekit() else { return };
    let _one = crate::one_call().await;
    let media = media(&env);
    let (alice, carol) = (UserId::new(), UserId::new());
    let (bot, lounge) = (UserId::new(), ChannelId::new());
    let now = OffsetDateTime::now_utc();
    let (not_before, expires_at) = (
        now - time::Duration::seconds(5),
        now + time::Duration::minutes(5),
    );
    let pass = |user| {
        media.admit(&Pass {
            user,
            channel: lounge,
            not_before,
            expires_at,
            sources: sources(MediaRights::ALL),
        })
    };
    let (hers, carols) = (pass(alice), pass(carol));
    let its = media.admit_speaker(&SpeakerPass {
        bot,
        room: lounge,
        not_before,
        expires_at,
    });
    let connect = async |url: &str, token: &str| {
        let room = Room::connect(url, token, RoomOptions::default());
        room.await.unwrap()
    };
    let (person, mut person_hears) = connect(&hers.url, &hers.token).await;
    publish(&person, "mic", TrackSource::Microphone)
        .await
        .unwrap();
    let (other, mut other_hears) = connect(&carols.url, &carols.token).await;
    let (player, mut player_hears) = connect(&its.url, &its.token).await;

    // Its own sound comes through.
    let played = publish(&player, TRACK_NAME, TrackSource::ScreenshareAudio).await;
    played.unwrap();
    let mut got = Vec::new();
    let arrived = async {
        while received(&got) == 0 {
            got.extend(person_hears.recv().await);
        }
    };
    let arrived = tokio::time::timeout(T, arrived).await;
    assert!(arrived.is_ok(), "she gets the bot's sound");

    // And the server sees of it what its own check goes by.
    let who = Occupant::of(bot, lounge);
    let one_sound = MaySend {
        sources: vec![SPEAKS],
        data: false,
    };
    let as_it_should = async || {
        let there = media.in_room(&who.room).await.unwrap();
        let bot = there.into_iter().find(|p| p.who == who).unwrap();
        bot.may_send.is_none()
            && bot.only_sends.as_ref() == Some(&one_sound)
            && bot.sends == [SPEAKS]
    };
    assert!(eventually(async || as_it_should().await).await);

    // It asks for hers: by itself, and again once it knows what there is.
    for other in player.remote_participants().values() {
        for track in other.track_publications().values() {
            track.set_subscribed(false);
            track.set_subscribed(true);
        }
    }
    // And she sends data, as while she shares a terminal.
    let shares_terminal = MaySend {
        sources: sources(MediaRights::ALL),
        data: true,
    };
    let her = Occupant::of(alice, lounge);
    media.restrict(&her, &shares_terminal).await.unwrap();
    let may = async || {
        person
            .local_participant()
            .permission()
            .is_some_and(|p| p.can_publish_data)
    };
    assert!(eventually(may).await);
    say(&person, "to all", &[]).await.unwrap();
    say(&person, "to carol", &[carol]).await.unwrap();
    tokio::time::sleep(QUIET).await;
    assert_eq!(said(&came(&mut other_hears)), ["to all", "to carol"]);
    let heard = came(&mut player_hears);
    // LiveKit gives what's sent to everyone also to one who may subscribe to nothing. So no app
    // of ours sends that (`packets.rs`).
    assert_eq!(said(&heard), ["to all"]);
    assert_eq!(received(&heard), 1, "nor any track: {heard:?}");

    // Nor does it send anything else.
    came(&mut person_hears);
    for source in [
        TrackSource::Microphone,
        TrackSource::Camera,
        TrackSource::Unknown,
    ] {
        assert!(
            publish(&player, "more", source).await.is_err(),
            "{source:?}"
        );
    }
    let _ = say(&player, "psst", &[]).await;
    tokio::time::sleep(QUIET).await;
    let got = came(&mut person_hears);
    assert_eq!(received(&got), 0, "{got:?}");

    // Taken out, its pass is worth nothing.
    media.evict(&who).await.unwrap();
    let back = Room::connect(&its.url, &its.token, RoomOptions::default());
    assert!(back.await.is_err());
    for room in [person, other, player] {
        room.close().await.ok();
    }
}
