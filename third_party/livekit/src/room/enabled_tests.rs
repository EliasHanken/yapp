//! YAPP: `RemoteTrackPublication::set_enabled` while something else changes the same track.

use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Barrier,
};

use libwebrtc::{
    prelude::{RtcVideoSource, VideoResolution},
    video_source::native::NativeVideoSource,
};

use super::*;

/// Someone's video, as it is once it's received, and its publication.
fn received() -> (RemoteTrackPublication, RemoteTrack) {
    let info = proto::TrackInfo {
        sid: "TR_video".into(),
        r#type: proto::TrackType::Video as i32,
        ..Default::default()
    };
    let source = NativeVideoSource::new(VideoResolution { width: 64, height: 64 }, false);
    let local = LocalVideoTrack::create_video_track("video", RtcVideoSource::Native(source));
    let publication = RemoteTrackPublication::new(info, None, true);
    let track = RemoteVideoTrack::new(publication.sid(), "video".into(), local.rtc_track());
    (publication, RemoteTrack::Video(track))
}

/// Upstream asks whether the track is there and then takes it as if it still were: it panics
/// if the track went in between.
#[tokio::test]
async fn a_track_that_goes_as_it_is_switched_is_left_alone() {
    let (publication, track) = received();
    let over = AtomicBool::new(false);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            while !over.load(Ordering::Relaxed) {
                publication.set_track(Some(track.clone()));
                publication.set_track(None);
            }
        });
        let switching = threads.spawn(|| {
            for round in 0..200_000 {
                publication.set_enabled(round % 2 == 0);
            }
        });
        let switched = switching.join();
        // Before the check, or the other thread would never end.
        over.store(true, Ordering::Relaxed);
        assert!(switched.is_ok(), "set_enabled panicked");
    });
}

/// Upstream reads the switch a second time and flips what it finds: of two that ask for "on",
/// the later one turned it off.
#[tokio::test]
async fn a_track_is_on_after_two_asked_for_it_at_once() {
    let (publication, track) = received();
    publication.set_track(Some(track.clone()));
    let (start, off) = (Barrier::new(2), AtomicUsize::new(0));
    let ask = || {
        for _ in 0..20_000 {
            if start.wait().is_leader() {
                track.disable();
            }
            start.wait();
            publication.set_enabled(true);
            start.wait();
            // Counted, for a panic here would leave the other one waiting.
            if !publication.is_enabled() {
                off.fetch_add(1, Ordering::Relaxed);
            }
            start.wait();
        }
    };
    std::thread::scope(|threads| {
        threads.spawn(ask);
        threads.spawn(ask);
    });
    assert_eq!(off.into_inner(), 0, "times it was off after both asked for on");
}
