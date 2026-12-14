//! The LiveKit spike (M2a slice 0): does a real LiveKit server accept the passes our
//! server mints, carry audio between SDK participants, and drop someone our server
//! removes? Every pass here comes from `yapp_server::media`, unchanged.
//!
//! Run from `spikes/livekit` against a local LiveKit, as in "Rerunning it" in
//! docs/research/livekit-spike.md:
//!
//! ```text
//! cargo run --release -p livekit-spike-voice -- voice
//! cargo run --release -p livekit-spike-voice -- refresh
//! cargo run --release -p livekit-spike-voice -- revoke   # LiveKit with token_revocation on
//! cargo run --release -p livekit-spike-voice -- devices
//! ```
//!
//! Reads `LIVEKIT_URL` (clients), `LIVEKIT_API_URL` (server API), `LIVEKIT_API_KEY` and
//! `LIVEKIT_API_SECRET`. The secret and the passes are never printed.

use std::f64::consts::TAU;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use futures_util::StreamExt;
use livekit::prelude::*;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use yapp_domain::{ChannelId, UserId};
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{self, MediaBackend, Occupant, Pass};

const SAMPLE_RATE: u32 = 48_000;
const SAMPLES_PER_FRAME: u32 = SAMPLE_RATE / 100;
const TONE_HZ: f64 = 440.0;
/// A sample louder than this means the tone, not silence or comfort noise.
const LOUD: u16 = 1_000;
/// How long the talker is heard before being removed.
const TALK_FOR: Duration = Duration::from_secs(3);
const WAIT: Duration = Duration::from_secs(10);
/// Where the parent hands a cold listener process its pass (never on the command line).
const PASS_URL: &str = "SPIKE_PASS_URL";
const PASS_TOKEN: &str = "SPIKE_PASS_TOKEN";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("voice") => voice().await,
        Some("cold-listen") => cold_listen().await,
        Some("refresh") => refresh().await,
        Some("revoke") => revoke().await,
        Some("devices") => devices(),
        _ => bail!("usage: livekit-spike-voice voice|refresh|revoke|devices"),
    }
}

fn backend(secret: &str) -> anyhow::Result<LiveKit> {
    let var = |name: &str| std::env::var(name).with_context(|| format!("{name} is not set"));
    LiveKit::new(LiveKitConfig {
        public_url: var("LIVEKIT_URL")?,
        api_url: var("LIVEKIT_API_URL")?,
        api_key: var("LIVEKIT_API_KEY")?,
        api_secret: ApiSecret::new(secret.to_owned()),
    })
}

async fn voice() -> anyhow::Result<()> {
    let process = Instant::now();
    let secret = std::env::var("LIVEKIT_API_SECRET").context("LIVEKIT_API_SECRET is not set")?;
    let media = backend(&secret)?;
    let channel = ChannelId::new();
    let (talker, listener, late) = (UserId::new(), UserId::new(), UserId::new());
    let now = OffsetDateTime::now_utc();
    let talker_pass = media::grant(&media, talker, channel, now);
    println!(
        "passes from yapp_server::media::grant: engine {:?}, url {}, room {}, expires {}",
        talker_pass.engine, talker_pass.url, talker_pass.room, talker_pass.expires_at
    );

    // The talker joins first, so its connect also pays for starting libwebrtc.
    let join = Instant::now();
    let (talker_room, mut talker_events) =
        Room::connect(&talker_pass.url, &talker_pass.token, RoomOptions::default())
            .await
            .context("talker could not join with our pass")?;
    let joined = join.elapsed();
    let source = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let track = LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(source.clone()));
    let microphone = TrackPublishOptions {
        source: TrackSource::Microphone,
        ..Default::default()
    };
    talker_room
        .local_participant()
        .publish_track(LocalTrack::Audio(track), microphone)
        .await
        .context("publishing the microphone track")?;
    println!(
        "talker joined in {joined:?} (first connect of the process, starts libwebrtc), published a microphone track {:?} after starting to join",
        join.elapsed()
    );
    let tone = tokio::spawn(send_tone(source));

    // Someone joining a call in progress, from a fresh process: nothing warmed up.
    let late_pass = media::grant(&media, late, channel, OffsetDateTime::now_utc());
    let child = tokio::process::Command::new(std::env::current_exe()?)
        .arg("cold-listen")
        .env(PASS_URL, &late_pass.url)
        .env(PASS_TOKEN, &late_pass.token)
        .stdout(Stdio::piped())
        .output()
        .await
        .context("running the cold listener")?;
    for line in String::from_utf8_lossy(&child.stdout).lines() {
        println!("[cold listener process] {line}");
    }

    // The same, in this process: libwebrtc is already running.
    let listener_pass = media::grant(&media, listener, channel, OffsetDateTime::now_utc());
    let join = Instant::now();
    let (listener_room, listener_events) = Room::connect(
        &listener_pass.url,
        &listener_pass.token,
        RoomOptions::default(),
    )
    .await
    .context("listener could not join with our pass")?;
    let joined = join.elapsed();
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (left_tx, mut talker_left) = mpsc::unbounded_channel();
    tokio::spawn(listen(listener_events, heard.clone(), left_tx));
    let first = wait_for_first_frame(&heard).await?;
    println!(
        "warm listener joined in {joined:?}; first audio frame {:?} after starting to join",
        first - join
    );

    // Our pass allows the microphone only: anything else must be refused.
    let other = LocalAudioTrack::create_audio_track(
        "not-a-mic",
        RtcAudioSource::Native(NativeAudioSource::new(
            AudioSourceOptions::default(),
            SAMPLE_RATE,
            1,
            100,
        )),
    );
    let refused = talker_room
        .local_participant()
        .publish_track(
            LocalTrack::Audio(other),
            TrackPublishOptions {
                source: TrackSource::ScreenshareAudio,
                ..Default::default()
            },
        )
        .await;
    println!(
        "publishing a screen-share audio track with a microphone-only pass: {}",
        match refused {
            Ok(_) => "ACCEPTED (pass scope not enforced)".to_owned(),
            Err(e) => format!("refused ({e})"),
        }
    );

    tokio::time::sleep(TALK_FOR).await;
    let names = |o: &[Occupant]| {
        describe(
            o,
            &[
                (talker, "talker"),
                (listener, "listener"),
                (late, "cold listener"),
            ],
        )
    };
    let listing = Instant::now();
    let before = media.occupants().await.context("listing occupants")?;
    println!(
        "occupants() before removal, in {:?}: {}",
        listing.elapsed(),
        names(&before)
    );
    let at_removal = heard.lock().map(|h| h.clone()).unwrap_or_default();
    println!("listener so far: {}", at_removal.summary());

    // Removal, the way the server's revoker does it.
    let removing = Instant::now();
    media
        .evict(&Occupant::of(talker, channel))
        .await
        .context("evict")?;
    let evict_call = removing.elapsed();
    let reason = loop {
        match tokio::time::timeout(WAIT, talker_events.recv()).await {
            Ok(Some(RoomEvent::Disconnected { reason })) => break Some(reason),
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break None,
        }
    };
    let talker_out = removing.elapsed();
    println!(
        "evict() returned in {evict_call:?}; the talker's SDK reported {} {talker_out:?} after the call began; its room is now {:?}",
        match reason {
            Some(r) => format!("Disconnected({r:?})"),
            None => "NO disconnect".to_owned(),
        },
        talker_room.connection_state()
    );
    match tokio::time::timeout(WAIT, talker_left.recv()).await {
        Ok(Some(at)) => println!(
            "listener saw the talker leave {:?} after evict began",
            at - removing
        ),
        _ => println!("listener did NOT see the talker leave within {WAIT:?}"),
    }
    // Does the SDK try to reconnect after being removed? Give it time, then look.
    // And does audio stop? Frames still buffered arrive first, then none.
    let frames = || heard.lock().map(|h| h.frames).unwrap_or_default();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let one = frames();
    tokio::time::sleep(Duration::from_secs(1)).await;
    println!(
        "listener frames: {} at removal, {one} one second later, {} two seconds later",
        at_removal.frames,
        frames()
    );
    println!(
        "talker room 2 s after removal: {:?} (no reconnect attempt if still Disconnected)",
        talker_room.connection_state()
    );
    tone.abort();
    let after = media.occupants().await.context("listing occupants")?;
    println!("occupants() after removal: {}", names(&after));

    // Someone who isn't there, and a room that doesn't exist: both "already out".
    let again = media.evict(&Occupant::of(talker, channel)).await;
    println!(
        "evict() of someone already out: {:?}",
        again.map_err(|e| e.to_string())
    );
    let nowhere = media.evict(&Occupant::of(talker, ChannelId::new())).await;
    println!(
        "evict() in a room that doesn't exist: {:?}",
        nowhere.map_err(|e| e.to_string())
    );

    // The pass is still within its minute: does removal void it?
    match Room::connect(&talker_pass.url, &talker_pass.token, RoomOptions::default()).await {
        Ok((room, _)) => {
            println!(
                "rejoining with the removed talker's unexpired pass: ACCEPTED (removal does not void a pass)"
            );
            room.close().await.ok();
            media.evict(&Occupant::of(talker, channel)).await?;
        }
        Err(e) => println!("rejoining with the removed talker's unexpired pass: refused ({e})"),
    }

    // A pass past its expiry, and one signed with the wrong secret.
    let then = now - time::Duration::minutes(5);
    let expired = media.admit(&Pass {
        user: talker,
        channel,
        not_before: then,
        expires_at: then + media::GRANT_TTL,
    });
    println!(
        "joining with an expired pass: {}",
        try_join(&expired.url, &expired.token).await
    );
    let forged = backend("not-the-secret-at-all-not-the-secret")?.admit(&Pass {
        user: talker,
        channel,
        not_before: now,
        expires_at: now + media::GRANT_TTL,
    });
    println!(
        "joining with a pass signed by the wrong secret: {}",
        try_join(&forged.url, &forged.token).await
    );

    listener_room.close().await.ok();
    println!("total {:?}", process.elapsed());
    Ok(())
}

/// LiveKit hands connected clients fresh tokens of its own. How long do they last, and
/// can someone our server removed use one to come back after our pass has expired?
async fn refresh() -> anyhow::Result<()> {
    let secret = std::env::var("LIVEKIT_API_SECRET").context("LIVEKIT_API_SECRET is not set")?;
    let media = backend(&secret)?;
    let (user, channel) = (UserId::new(), ChannelId::new());
    let pass = media::grant(&media, user, channel, OffsetDateTime::now_utc());
    println!("our pass: {}", claims(&pass.token));
    let joined = Instant::now();
    let (room, mut events) = Room::connect(&pass.url, &pass.token, RoomOptions::default())
        .await
        .context("could not join with our pass")?;
    let wait = Duration::from_secs(6 * 60);
    let refreshed = loop {
        match tokio::time::timeout(wait, events.recv()).await {
            Ok(Some(RoomEvent::TokenRefreshed { token })) => break token,
            Ok(Some(_)) => {}
            _ => {
                println!("no token from LiveKit within {wait:?} of joining");
                return Ok(());
            }
        }
    };
    println!(
        "LiveKit's token arrived {:?} after joining: {}",
        joined.elapsed(),
        claims(&refreshed)
    );
    media.evict(&Occupant::of(user, channel)).await?;
    drop(room);
    // Wait until our own pass has expired, then try LiveKit's.
    let expired = pass.expires_at + time::Duration::seconds(2) - OffsetDateTime::now_utc();
    if expired.is_positive() {
        tokio::time::sleep(expired.unsigned_abs()).await;
    }
    println!(
        "removed, our pass expired; joining with LiveKit's token: {}",
        try_join(&pass.url, &refreshed).await
    );
    media.evict(&Occupant::of(user, channel)).await?;
    Ok(())
}

/// With LiveKit's `token_revocation` on: does removal keep someone out, as our adapter
/// removes them today and with `revokeTokenTs` set; and can they come back with a new pass?
async fn revoke() -> anyhow::Result<()> {
    let secret = std::env::var("LIVEKIT_API_SECRET").context("LIVEKIT_API_SECRET is not set")?;
    let media = backend(&secret)?;
    for with_ts in [false, true] {
        let how = if with_ts {
            "RemoveParticipant with revokeTokenTs = now"
        } else {
            "our evict() as it is"
        };
        let (user, channel) = (UserId::new(), ChannelId::new());
        let pass = media::grant(&media, user, channel, OffsetDateTime::now_utc());
        let (room, mut events) =
            Room::connect(&pass.url, &pass.token, RoomOptions::default()).await?;
        let refreshed = loop {
            match tokio::time::timeout(WAIT, events.recv()).await {
                Ok(Some(RoomEvent::TokenRefreshed { token })) => break token,
                Ok(Some(_)) => {}
                _ => bail!("no token from LiveKit"),
            }
        };
        // Removal comes some time after joining; within the same second the cutoff
        // equals the pass's nbf and revokes nothing.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let who = Occupant::of(user, channel);
        if with_ts {
            remove_revoking(&secret, &who).await?;
        } else {
            media.evict(&who).await?;
        }
        drop(room);
        println!("{how}:");
        println!(
            "  our unexpired pass: {}",
            try_join(&pass.url, &pass.token).await
        );
        media.evict(&who).await?;
        println!(
            "  LiveKit's 10-minute token: {}",
            try_join(&pass.url, &refreshed).await
        );
        media.evict(&who).await?;
        let fresh = media::grant(&media, user, channel, OffsetDateTime::now_utc());
        println!(
            "  a new pass minted right after: {}",
            try_join(&fresh.url, &fresh.token).await
        );
        media.evict(&who).await?;
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        let fresh = media::grant(&media, user, channel, OffsetDateTime::now_utc());
        println!(
            "  a new pass minted a second later: {}",
            try_join(&fresh.url, &fresh.token).await
        );
        media.evict(&who).await?;
    }
    // Whether LiveKit revokes at all shows in its answer for someone who isn't there.
    let nobody = Occupant::of(UserId::new(), ChannelId::new());
    print!("removing someone who isn't there, with revokeTokenTs:");
    remove_revoking(&secret, &nobody).await?;
    Ok(())
}

/// `RemoveParticipant` with `revokeTokenTs`: the call `media/livekit.rs` would make.
async fn remove_revoking(secret: &str, who: &Occupant) -> anyhow::Result<()> {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use hmac::{KeyInit, Mac};
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let claims = serde_json::json!({
        "iss": std::env::var("LIVEKIT_API_KEY")?,
        "nbf": now,
        "exp": now + 60,
        "video": { "room": who.room, "roomAdmin": true },
    });
    let signed = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes())?;
    mac.update(signed.as_bytes());
    let jwt = format!(
        "{signed}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    );
    let url = format!(
        "{}/twirp/livekit.RoomService/RemoveParticipant",
        std::env::var("LIVEKIT_API_URL")?.trim_end_matches('/')
    );
    let body =
        serde_json::json!({ "room": who.room, "identity": who.identity, "revokeTokenTs": now });
    let status = yapp_server::tls::service_client(Duration::from_secs(10))?
        .post(url)
        .bearer_auth(jwt)
        .json(&body)
        .send()
        .await?
        .status();
    println!("  RemoveParticipant with revokeTokenTs answered {status}");
    Ok(())
}

/// A token's lifetime and grant, without its signature.
fn claims(token: &str) -> String {
    use base64::Engine as _;
    let Some(body) = token.split('.').nth(1) else {
        return "not a JWT".to_owned();
    };
    let Ok(json) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(body) else {
        return "unreadable".to_owned();
    };
    let Ok(claims) = serde_json::from_slice::<serde_json::Value>(&json) else {
        return "unreadable".to_owned();
    };
    let at = |k: &str| claims[k].as_i64();
    let lifetime = match (at("nbf"), at("exp")) {
        (Some(nbf), Some(exp)) => format!("valid {} s (nbf to exp)", exp - nbf),
        (_, Some(exp)) => format!(
            "expires {} s from now",
            exp - OffsetDateTime::now_utc().unix_timestamp()
        ),
        _ => "no expiry".to_owned(),
    };
    format!("{lifetime}, grant {}", claims["video"])
}

/// A fresh process joining a room where someone is talking: the cold connect time.
async fn cold_listen() -> anyhow::Result<()> {
    let process = Instant::now();
    let url = std::env::var(PASS_URL)?;
    let token = std::env::var(PASS_TOKEN)?;
    let (room, events) = Room::connect(&url, &token, RoomOptions::default())
        .await
        .context("cold listener could not join")?;
    let joined = process.elapsed();
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (left_tx, _left) = mpsc::unbounded_channel();
    tokio::spawn(listen(events, heard.clone(), left_tx));
    let first = wait_for_first_frame(&heard).await? - process;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let heard = heard.lock().map(|h| h.clone()).unwrap_or_default();
    room.close().await.ok();
    println!(
        "joined {joined:?} after process start; first audio frame {first:?} after process start"
    );
    println!("one second later: {}", heard.summary());
    Ok(())
}

async fn wait_for_first_frame(heard: &Mutex<Heard>) -> anyhow::Result<Instant> {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if let Some(at) = heard.lock().ok().and_then(|h| h.first_loud) {
            return Ok(at);
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    bail!("no audio frame arrived within {WAIT:?}")
}

async fn try_join(url: &str, token: &str) -> String {
    // RoomOptions is non-exhaustive: set the field on a default.
    let mut options = RoomOptions::default();
    options.join_retries = 0;
    match Room::connect(url, token, options).await {
        Ok((room, _)) => {
            room.close().await.ok();
            "ACCEPTED".to_owned()
        }
        Err(e) => format!("refused ({e})"),
    }
}

fn describe(occupants: &[Occupant], known: &[(UserId, &str)]) -> String {
    let names: Vec<_> = occupants
        .iter()
        .map(|o| {
            known
                .iter()
                .find(|(user, _)| o.identity == user.to_string())
                .map_or("someone else", |(_, name)| name)
        })
        .collect();
    format!("{} {names:?}", occupants.len())
}

/// A 440 Hz sine wave, 10 ms at a time; `capture_frame` waits while its queue is full,
/// which paces this at real time.
async fn send_tone(source: NativeAudioSource) {
    let mut phase = 0.0_f64;
    let step = TAU * TONE_HZ / f64::from(SAMPLE_RATE);
    loop {
        let samples: Vec<i16> = (0..SAMPLES_PER_FRAME)
            .map(|_| {
                phase = (phase + step) % TAU;
                (phase.sin() * 8_000.0) as i16
            })
            .collect();
        let frame = AudioFrame {
            data: samples.into(),
            sample_rate: SAMPLE_RATE,
            num_channels: 1,
            samples_per_channel: SAMPLES_PER_FRAME,
        };
        if source.capture_frame(&frame).await.is_err() {
            return;
        }
    }
}

/// What a listener has received of the talker's track so far.
#[derive(Debug, Clone, Default)]
struct Heard {
    first_loud: Option<Instant>,
    frames: u64,
    samples: u64,
    energy: f64,
    crossings: u64,
    last: i16,
}

impl Heard {
    fn add(&mut self, frame: &AudioFrame<'_>) {
        self.frames += 1;
        if self.first_loud.is_none() && frame.data.iter().any(|s| s.unsigned_abs() > LOUD) {
            self.first_loud = Some(Instant::now());
        }
        if self.first_loud.is_none() {
            return;
        }
        for &s in frame.data.iter() {
            self.energy += f64::from(s) * f64::from(s);
            self.samples += 1;
            if (self.last < 0) != (s < 0) {
                self.crossings += 1;
            }
            self.last = s;
        }
    }

    fn summary(&self) -> String {
        let seconds = self.samples as f64 / f64::from(SAMPLE_RATE);
        format!(
            "{} frames of 10 ms, {seconds:.2} s of sound, RMS {:.0}, tone ~{:.1} Hz (sent {TONE_HZ} Hz, RMS ~5657)",
            self.frames,
            (self.energy / self.samples.max(1) as f64).sqrt(),
            self.crossings as f64 / 2.0 / seconds.max(f64::EPSILON),
        )
    }
}

async fn listen(
    mut events: mpsc::UnboundedReceiver<RoomEvent>,
    heard: Arc<Mutex<Heard>>,
    left: mpsc::UnboundedSender<Instant>,
) {
    while let Some(event) = events.recv().await {
        match event {
            RoomEvent::TrackSubscribed {
                track: RemoteTrack::Audio(track),
                ..
            } => {
                let heard = heard.clone();
                tokio::spawn(async move {
                    let mut stream =
                        NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
                    while let Some(frame) = stream.next().await {
                        if let Ok(mut heard) = heard.lock() {
                            heard.add(&frame);
                        }
                    }
                });
            }
            RoomEvent::ParticipantDisconnected(_) => {
                let _ = left.send(Instant::now());
            }
            _ => {}
        }
    }
}

/// Lists audio devices through libwebrtc's device module and reports which echo
/// cancellation, noise suppression and gain control it would use. Doesn't record.
fn devices() -> anyhow::Result<()> {
    let started = Instant::now();
    let audio = PlatformAudio::new().context("starting the platform audio device module")?;
    println!("device module started in {:?}", started.elapsed());
    println!("recording devices:");
    for d in audio.recording_devices() {
        println!("  [{}] {}", d.index, d.name);
    }
    println!("playout devices:");
    for d in audio.playout_devices() {
        println!("  [{}] {}", d.index, d.name);
    }
    println!(
        "hardware available: AEC {}, AGC {}, NS {}",
        audio.is_hardware_aec_available(),
        audio.is_hardware_agc_available(),
        audio.is_hardware_ns_available()
    );
    println!(
        "active (defaults): AEC {:?}, AGC {:?}, NS {:?}",
        audio.active_aec_type(),
        audio.active_agc_type(),
        audio.active_ns_type()
    );
    Ok(())
}
