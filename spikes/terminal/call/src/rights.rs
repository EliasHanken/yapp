//! Can data rights be given and taken from someone already in a call?
use std::time::{Duration, Instant};

use anyhow::Result;
use livekit::options::TrackPublishOptions;
use livekit::track::{LocalAudioTrack, LocalTrack, TrackSource};
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::prelude::RtcAudioSource;
use serde_json::json;

use crate::room::{self, Person, ROOM, admin, allow_data, grant, pass, permission};

async fn wait(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Send a numbered packet every 2 ms for `ms`; the send errors.
async fn stream(p: &Person, ms: u64, to: &[&str]) -> Vec<String> {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut errors = Vec::new();
    while Instant::now() < end {
        if let Err(e) = p.send(b"x".to_vec(), to).await {
            errors.push(e);
        }
        wait(2).await;
    }
    errors
}

pub async fn run() -> Result<()> {
    let (a, b, c) = (Person::join(&pass("anna")).await?, Person::join(&pass("ben")).await?, Person::join(&pass("cara")).await?);
    let source = NativeAudioSource::new(AudioSourceOptions::default(), 48_000, 1, 1000);
    let mic = LocalAudioTrack::create_audio_track("mic", RtcAudioSource::Native(source));
    a.room.local_participant().publish_track(LocalTrack::Audio(mic), TrackPublishOptions { source: TrackSource::Microphone, ..Default::default() }).await?;
    wait(1000).await;
    let tracks = |p: &Person| p.room.remote_participants().values().map(|r| r.track_publications().len()).sum::<usize>();
    println!("1. as today, permission {}", permission("anna").await?);
    let errors = stream(&a, 500, &[]).await;
    wait(500).await;
    println!("   without the right: ben got {}, cara got {}, the SDK said {:?}", b.count(), c.count(), errors.first());

    let mut given = Vec::new();
    let mut taken = Vec::new();
    for round in 0..20 {
        b.clear();
        let at = Instant::now();
        let ask = allow_data("anna", true);
        let (r, _) = tokio::join!(ask, stream(&a, 150, &["ben"]));
        r?;
        wait(50).await;
        let first = b.seen.lock().unwrap().data.first().map(|d| (d.0 - at).as_secs_f64() * 1e3);
        given.push(first.unwrap_or(f64::NAN));
        let at = Instant::now();
        let ask = allow_data("anna", false);
        let (r, _) = tokio::join!(ask, stream(&a, 150, &["ben"]));
        r?;
        wait(50).await;
        let last = b.seen.lock().unwrap().data.last().map(|d| d.0.saturating_duration_since(at).as_secs_f64() * 1e3);
        taken.push(last.unwrap_or(f64::NAN));
        b.clear();
        stream(&a, 50, &["ben"]).await;
        wait(100).await;
        anyhow::ensure!(b.count() == 0, "round {round}: data after it was taken back");
    }
    println!("2. given: first packet after {:?} ms", room::percentiles(given));
    println!("   taken: last packet after {:?} ms, then nothing in 20 of 20 rounds", room::percentiles(taken));
    println!("   anna's microphone still published to ben ({}) and cara ({}); anna saw {:?}", tracks(&b), tracks(&c), summary(&a));

    allow_data("anna", true).await?;
    wait(100).await;
    (b.clear(), c.clear());
    stream(&a, 200, &["ben"]).await;
    wait(200).await;
    println!("3. addressed to ben: ben got {}, cara got {}", b.count(), c.count());
    let from: Vec<_> = b.seen.lock().unwrap().data.iter().map(|d| (d.1.clone(), d.2.clone())).collect();
    println!("   ben sees them from {:?} (all the same: {})", from.first(), from.iter().all(|f| f == &from[0]));
    (b.clear(), a.clear());
    stream(&c, 200, &[]).await;
    wait(200).await;
    println!("   cara, never given the right: anna got {}, ben got {}", a.count(), b.count());

    println!("4. permission now {}", permission("anna").await?);
    admin("UpdateParticipant", json!({ "room": ROOM, "identity": "ben", "permission": { "canPublishData": true } })).await?;
    println!("   sending only canPublishData: {}", permission("ben").await?);
    admin("UpdateParticipant", json!({ "room": ROOM, "identity": "ben", "permission": { "canSubscribe": true, "canPublish": true, "canPublishData": false } })).await?;
    println!("   sending no sources: {}", permission("ben").await?);

    let tokens: Vec<String> = a.seen.lock().unwrap().tokens.iter().map(|t| t.1.clone()).collect();
    println!("5. LiveKit sent anna {} tokens of its own meanwhile; the last: {}", tokens.len(), tokens.last().map(|t| grant(t)).unwrap_or_default());
    allow_data("anna", false).await?;
    wait(500).await;
    let after = a.seen.lock().unwrap().tokens.last().map(|t| t.1.clone());
    println!("   after taking it back, the last: {}", after.as_deref().map(grant).unwrap_or_default());
    let with_data = tokens.iter().rev().find(|t| grant(t)["video"]["canPublishData"] == true).cloned();
    if let Some(old) = with_data {
        a.room.close().await.ok();
        wait(500).await;
        match Person::join(&old).await {
            Ok(again) => {
                wait(500).await;
                b.clear();
                stream(&again, 200, &["ben"]).await;
                wait(200).await;
                println!("   back in with the token from while it was given: permission {}, ben got {}", permission("anna").await?, b.count());
                again.room.close().await.ok();
            }
            Err(e) => println!("   back in with the token from while it was given: refused, {e}"),
        }
        wait(500).await;
    } else {
        println!("   no token with data in it was ever sent");
        a.room.close().await.ok();
    }
    let again = Person::join(&pass("anna")).await?;
    println!("6. rejoined with a fresh pass of ours: {}", permission("anna").await?);
    again.room.close().await.ok();
    (b.room.close().await.ok(), c.room.close().await.ok());
    Ok(())
}

fn summary(p: &Person) -> std::collections::BTreeMap<String, usize> {
    let mut m = std::collections::BTreeMap::new();
    for (_, n) in &p.seen.lock().unwrap().other {
        *m.entry(n.clone()).or_default() += 1;
    }
    m
}
