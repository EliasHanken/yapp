//! Against a real LiveKit, if there's one to test with: `YAPP_TEST_LIVEKIT_URL`, `…_KEY` and
//! `…_SECRET`, as for crates/media-livekit's (tests/calls.rs there says how to start it). No
//! device is opened, and nothing is played aloud.

use std::f64::consts::TAU;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::StreamExt as _;
use hmac::{Hmac, KeyInit, Mac};
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::time::timeout;
use yapp_domain::ChannelId;

use super::*;
use crate::clock::Clock;
use crate::sound::Frame;

struct Trial {
    url: String,
    key: String,
    secret: String,
    room: String,
}

fn livekit() -> Option<Trial> {
    let var = |name: &str| std::env::var(format!("YAPP_TEST_LIVEKIT_{name}")).ok();
    let Some(url) = var("URL").filter(|url| !url.is_empty()) else {
        eprintln!("skipped: set YAPP_TEST_LIVEKIT_URL, _KEY and _SECRET");
        return None;
    };
    Some(Trial {
        url,
        key: var("KEY").expect("a key with the URL"),
        secret: var("SECRET").expect("a secret with the URL"),
        room: ChannelId::new().to_string(),
    })
}

impl Trial {
    fn pass(&self, who: &str, mut may: Value) -> SpeakPass {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        may["room"] = json!(self.room);
        may["roomJoin"] = json!(true);
        let claims =
            json!({"iss": self.key, "sub": who, "nbf": now - 5, "exp": now + 60, "video": may});
        let body = [json!({"alg": "HS256", "typ": "JWT"}), claims]
            .map(|part| URL_SAFE_NO_PAD.encode(part.to_string()))
            .join(".");
        let mut mac = Hmac::<Sha256>::new_from_slice(self.secret.as_bytes()).unwrap();
        mac.update(body.as_bytes());
        let signed = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
        SpeakPass {
            url: self.url.clone(),
            token: format!("{body}.{signed}"),
        }
    }

    fn bots(&self) -> SpeakPass {
        self.pass(
            "bot",
            json!({"canSubscribe": false, "canPublish": true, "canPublishData": false,
                   "canPublishSources": ["screen_share_audio"]}),
        )
    }
}

/// How loud a tone at `hz` is in `samples`.
fn tone(samples: &[f64], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, s) in samples.iter().enumerate() {
        let turn = TAU * hz * i as f64 / f64::from(RATE);
        re += s * turn.cos();
        im += s * turn.sin();
    }
    2.0 * re.hypot(im) / samples.len() as f64
}

/// 440 Hz on the left and 660 on the right.
fn two_tones(n: u32) -> Frame {
    let mut frame = [0; FRAME];
    for (i, sample) in frame.iter_mut().enumerate() {
        let t = f64::from(n) / 100.0 + (i / 2) as f64 / f64::from(RATE);
        let hz = if i % 2 == 0 { 440.0 } else { 660.0 };
        *sample = ((TAU * hz * t).sin() * 8000.0) as i16;
    }
    frame
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_hears_the_bot_in_stereo_and_the_bot_hears_nobody() {
    let Some(trial) = livekit() else { return };
    let persons = trial.pass("ada", json!({"canSubscribe": true, "canPublish": true}));
    let (person, mut events) = Room::connect(&persons.url, &persons.token, RoomOptions::default())
        .await
        .unwrap();
    let Connected { mut line, mut news } = LiveKit.connect(&trial.bots()).await.unwrap();
    let sending = tokio::spawn(async move {
        let mut clock = Clock::default();
        for n in 0..1000 {
            tokio::time::sleep_until(clock.next(tokio::time::Instant::now())).await;
            line.send(&two_tones(n));
            clock.sent(tokio::time::Instant::now());
        }
        line
    });

    let heard = async {
        loop {
            if let Some(RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                publication,
                ..
            }) = events.recv().await
            {
                assert_eq!(publication.name(), TRACK_NAME);
                assert_eq!(publication.source(), TrackSource::ScreenshareAudio);
                return track;
            }
        }
    };
    let track = timeout(Duration::from_secs(15), heard).await.unwrap();
    let mut stream = NativeAudioStream::new(track.rtc_track(), RATE as i32, 2);
    let mut ears: [Vec<f64>; 2] = Default::default();
    for n in 0..300 {
        let frame = timeout(Duration::from_secs(5), stream.next()).await;
        let frame = frame.unwrap().unwrap();
        // It settles first.
        if n >= 200 {
            for both in frame.data.as_chunks::<2>().0 {
                ears[0].push(f64::from(both[0]));
                ears[1].push(f64::from(both[1]));
            }
        }
    }
    let [left, right] = &ears;
    for (own, others) in [
        (tone(left, 440.0), tone(right, 440.0)),
        (tone(right, 660.0), tone(left, 660.0)),
    ] {
        assert!(own > 4000.0 && others < own / 5.0, "{own} against {others}");
    }

    sending.await.unwrap().close().await;
    let over = timeout(Duration::from_secs(5), news.recv()).await.unwrap();
    assert_eq!(
        over,
        Some(LineNews::Lost(Loss::Broken)),
        "it closed, and that's the end"
    );
    person.close().await.unwrap();
}

/// Who is in the room, as the media server tells somebody who comes in now.
async fn who_is_in(trial: &Trial, asks: &str) -> Vec<String> {
    let pass = trial.pass(asks, json!({"canSubscribe": true, "canPublish": false}));
    let (room, _events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
        .await
        .unwrap();
    let there = room.remote_participants();
    room.close().await.unwrap();
    there.keys().map(|who| who.to_string()).collect()
}

/// The connection is up before the sound is on its way: given up at any moment in between, and
/// dropped after it, it's closed. LiveKit's library sees to that only until it's up.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_given_up_halfway_is_closed() {
    let Some(trial) = livekit() else { return };
    let trying = async {
        let (mut halfway, mut stayed) = (0, Vec::new());
        for after in [0, 1, 2, 4, 8, 15, 30, 300] {
            let pass = trial.bots();
            let connecting = Room::connect(&pass.url, &pass.token, room_options());
            let (room, events) = connecting.await.unwrap();
            let sending = LiveKit::send_in(room, events);
            match timeout(Duration::from_millis(after), sending).await {
                Ok(connected) => drop(connected.unwrap()),
                Err(_) => halfway += 1,
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            if who_is_in(&trial, "eve").await.contains(&"bot".to_owned()) {
                stayed.push(after);
            }
        }
        assert!(halfway > 0, "it was never given up halfway");
        assert!(stayed.is_empty(), "still there after {stayed:?} ms");
    };
    let tried = timeout(Duration::from_secs(60), trying).await;
    tried.expect("each step ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_bot_connecting_again_takes_over_and_the_first_is_told() {
    let Some(trial) = livekit() else { return };
    let mut first = LiveKit.connect(&trial.bots()).await.unwrap();
    let second = LiveKit.connect(&trial.bots()).await.unwrap();
    let told = timeout(Duration::from_secs(10), first.news.recv()).await;
    assert_eq!(told.unwrap(), Some(LineNews::Lost(Loss::Replaced)));
    second.line.close().await;
}
