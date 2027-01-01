//! Opening someone's share opens that one only: when they stop it and share again, the next
//! isn't received before it's opened too, however late word of either comes here. Against a
//! real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use livekit::SimulateScenario;
use livekit::options::TrackPublishOptions;
use livekit::webrtc::prelude::{I420Buffer, VideoFrame, VideoResolution, VideoRotation};
use livekit::webrtc::video_source::RtcVideoSource;
use livekit::webrtc::video_source::native::NativeVideoSource;
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::reconnect_tests::{Placed, Turn, livekit, pass, placed_in, turn};
use super::two_shares_tests::{Came, eventually, silent};
use super::*;
use crate::share::CODEC;
use crate::share::watch::tracks_of;

const SCREEN: ShareTarget = ShareTarget::Screen(1);
const ANOTHER: ShareTarget = ShareTarget::Screen(2);
/// What isn't received stays so for this long.
const QUIET: Duration = Duration::from_secs(1);

/// Ada, who shares, and you in the same call.
struct Two {
    _turn: Turn,
    ada: Placed,
    you: Placed,
}

impl Two {
    async fn in_a_call() -> Option<Two> {
        let turn = turn().await;
        let channel = ChannelId::new();
        Some(Two {
            _turn: turn,
            ada: placed_in(channel, silent()).await?,
            you: placed_in(channel, silent()).await?,
        })
    }

    fn ada(&self) -> String {
        name_of(&self.ada)
    }

    /// Ada shares in `slot`, with the sound if there can be one, and you hear of both.
    async fn shares(&self, slot: ShareSlot) {
        let call = &self.ada.call;
        call.share(slot, SCREEN, true).await.unwrap();
        self.you_know(source_of(slot)).await;
        if slot == ShareSlot::First {
            call.share_sound(true, 0);
            self.you_know(TrackSource::ScreenshareAudio).await;
        }
    }

    /// Until the track from `source` that LiveKit tells you of is the one Ada has there now.
    async fn you_know(&self, source: TrackSource) {
        let told = async || {
            let hers = self.ada.sids(source);
            let theirs: Vec<_> = self.theirs(source).iter().map(|t| t.sid()).collect();
            !hers.is_empty() && theirs == hers
        };
        assert!(eventually(told).await, "{source:?}");
    }

    fn theirs(&self, source: TrackSource) -> Vec<RemoteTrackPublication> {
        tracks_of(&self.you.call.room, &self.ada(), source)
    }

    fn opens(&self, slot: ShareSlot) -> Came {
        let came = Came::default();
        self.you.call.watch(&self.ada(), slot, came.frames());
        came
    }

    fn closes(&self, slot: ShareSlot) {
        self.you.call.unwatch(&self.ada(), slot);
    }

    /// You receive the sound of Ada's share.
    async fn is_heard(&self) -> bool {
        let there = |t: &RemoteTrackPublication| t.is_subscribed() && t.is_enabled();
        let sound = TrackSource::ScreenshareAudio;
        eventually(async || self.theirs(sound).iter().any(there)).await
    }

    /// Nothing of what Ada shares in `slot` now is asked for, nor comes to `came`.
    async fn stays_closed(&self, slot: ShareSlot, came: &Came) {
        let before = came.so_far();
        tokio::time::sleep(QUIET).await;
        assert_eq!(came.so_far(), before, "{slot:?}: pictures came");
        let mut sources = vec![source_of(slot)];
        if slot == ShareSlot::First {
            sources.push(TrackSource::ScreenshareAudio);
        }
        for source in sources {
            let theirs = self.theirs(source);
            assert_eq!(theirs.len(), 1, "{source:?}");
            assert!(!theirs[0].is_desired(), "{source:?} was asked for");
        }
    }

    async fn over(self) {
        Box::new(self.you.call).hang_up().await;
        Box::new(self.ada.call).hang_up().await;
    }
}

fn name_of(one: &Placed) -> String {
    let me = one.call.room.local_participant();
    me.identity().to_string()
}

async fn more_come(came: &Came) -> bool {
    let before = came.so_far();
    eventually(async || came.so_far() > before + 5).await
}

async fn is_back(one: &mut Placed) {
    let over = |heard| matches!(heard, CallEvent::Reconnected).then_some(());
    one.hears(over).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_share_isnt_received_until_its_opened_too() {
    let Some(call) = Two::in_a_call().await else {
        return;
    };
    for slot in ShareSlot::BOTH {
        call.shares(slot).await;
        let came = call.opens(slot);
        assert!(more_come(&came).await, "{slot:?}");
        assert!(slot == ShareSlot::Second || call.is_heard().await);

        // Word that it's over hasn't come from our server: it's open here still.
        call.ada.call.stop_sharing(slot).await;
        call.shares(slot).await;
        call.stays_closed(slot, &came).await;

        call.closes(slot);
        let came = call.opens(slot);
        assert!(more_come(&came).await, "{slot:?}: opened too");
        assert!(slot == ShareSlot::Second || call.is_heard().await);
        call.ada.call.stop_sharing(slot).await;
        call.closes(slot);
    }
    call.over().await;
}

/// As the SDK gives every track back and takes it in again.
#[tokio::test(flavor = "multi_thread")]
async fn a_share_goes_on_through_a_full_reconnect_of_either_side() {
    let Some(mut call) = Two::in_a_call().await else {
        return;
    };
    call.shares(ShareSlot::First).await;
    let came = call.opens(ShareSlot::First);
    assert!(more_come(&came).await && call.is_heard().await);

    call.you.reconnect_in_full().await;
    is_back(&mut call.you).await;
    assert!(more_come(&came).await, "after yours");
    assert!(call.is_heard().await, "after yours");

    call.ada.reconnect_in_full().await;
    is_back(&mut call.ada).await;
    call.you_know(TrackSource::Screenshare).await;
    call.you_know(TrackSource::ScreenshareAudio).await;
    assert!(more_come(&came).await, "after Ada's");
    assert!(call.is_heard().await, "after Ada's");
    call.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_begun_while_you_reconnect_isnt_taken_for_the_last() {
    for how in [
        SimulateScenario::FullReconnect,
        SimulateScenario::SignalReconnect,
    ] {
        let Some(mut call) = Two::in_a_call().await else {
            return;
        };
        call.shares(ShareSlot::First).await;
        let came = call.opens(ShareSlot::First);
        assert!(more_come(&came).await && call.is_heard().await);

        call.you.call.room.simulate_scenario(how).await.unwrap();
        call.ada.call.stop_sharing(ShareSlot::First).await;
        call.shares(ShareSlot::First).await;
        is_back(&mut call.you).await;
        call.you_know(TrackSource::Screenshare).await;
        call.you_know(TrackSource::ScreenshareAudio).await;
        call.stays_closed(ShareSlot::First, &came).await;
        call.over().await;
    }
}

/// It's the same share, and so is its sound, turned on anew after each.
#[tokio::test(flavor = "multi_thread")]
async fn who_watches_goes_on_watching_when_something_else_is_shown() {
    let Some(mut call) = Two::in_a_call().await else {
        return;
    };
    call.shares(ShareSlot::First).await;
    let came = call.opens(ShareSlot::First);
    assert!(more_come(&came).await && call.is_heard().await);
    for (switched, target) in [(1, ANOTHER), (2, SCREEN)] {
        let switch = (call.ada.call).switch_share(ShareSlot::First, target, true);
        switch.await.unwrap();
        let shown = |heard| matches!(heard, CallEvent::ShareSwitched(..)).then_some(());
        call.ada.hears(shown).await;
        assert!(more_come(&came).await, "{target:?}");
        let sound = TrackSource::ScreenshareAudio;
        assert!(eventually(async || call.theirs(sound).is_empty()).await);
        call.ada.call.share_sound(true, switched);
        call.you_know(sound).await;
        assert!(call.is_heard().await, "{target:?}");
    }
    call.over().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_open_shares_the_next_of_one_stays_closed_and_the_other_goes_on() {
    let Some(call) = Two::in_a_call().await else {
        return;
    };
    for (stops, goes_on) in [
        (ShareSlot::First, ShareSlot::Second),
        (ShareSlot::Second, ShareSlot::First),
    ] {
        call.shares(stops).await;
        call.shares(goes_on).await;
        let (stopped, on) = (call.opens(stops), call.opens(goes_on));
        assert!(more_come(&stopped).await && more_come(&on).await);

        call.ada.call.stop_sharing(stops).await;
        call.shares(stops).await;
        call.stays_closed(stops, &stopped).await;
        assert!(more_come(&on).await, "{goes_on:?}");
        for slot in ShareSlot::BOTH {
            call.closes(slot);
            call.ada.call.stop_sharing(slot).await;
        }
    }
    call.over().await;
}

/// Someone whose app is from before a share had an id: every one of theirs has the same name,
/// and is asked for as it was then. Our server's word closes it ([`yapp_client_core`]).
#[tokio::test(flavor = "multi_thread")]
async fn a_share_from_an_app_from_before_is_received_as_it_was() {
    let Some(media) = livekit() else { return };
    let _turn = turn().await;
    let channel = ChannelId::new();
    let you = placed_in(channel, silent()).await.expect("LiveKit");
    let before = pass(&media, channel, &[MediaSource::ScreenShare]);
    let (ada, _events) = Room::connect(&before.url, &before.token, RoomOptions::default())
        .await
        .unwrap();
    let me = ada.local_participant();
    let name = me.identity().to_string();
    let theirs = || tracks_of(&you.call.room, &name, TrackSource::Screenshare);
    let came = Came::default();
    you.call.watch(&name, ShareSlot::First, came.frames());
    for which in ["the first", "the next"] {
        let size = VideoResolution {
            width: 640,
            height: 360,
        };
        let source = NativeVideoSource::new(size, true);
        let _draws = Draws::into(source.clone());
        let track = LocalVideoTrack::create_video_track("screen", RtcVideoSource::Native(source));
        let options = TrackPublishOptions {
            source: TrackSource::Screenshare,
            video_codec: CODEC,
            simulcast: false,
            ..Default::default()
        };
        let published = me.publish_track(LocalTrack::Video(track), options);
        let published = published.await.unwrap();
        let asked_for = async || theirs().iter().any(|t| t.is_desired());
        assert!(eventually(asked_for).await, "{which}");
        assert!(which == "the next" || more_come(&came).await);
        me.unpublish_track(&published.sid()).await.unwrap();
        assert!(eventually(async || theirs().is_empty()).await, "{which}");
    }
    ada.close().await.unwrap();
    Box::new(you.call).hang_up().await;
}

/// Gives pictures while held, each another than the last.
struct Draws(Arc<AtomicBool>);

impl Draws {
    fn into(source: NativeVideoSource) -> Draws {
        let goes_on = Arc::new(AtomicBool::new(true));
        let wanted = goes_on.clone();
        std::thread::spawn(move || {
            for shade in (0..=255).cycle() {
                if !wanted.load(Ordering::SeqCst) {
                    return;
                }
                let mut buffer = I420Buffer::new_black(640, 360);
                buffer.data_mut().0.fill(shade);
                source.capture_frame(&VideoFrame {
                    rotation: VideoRotation::VideoRotation0,
                    timestamp_us: 0,
                    frame_metadata: None,
                    buffer,
                });
                std::thread::sleep(Duration::from_millis(33));
            }
        });
        Draws(goes_on)
    }
}

impl Drop for Draws {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Which share a track is of is in its name, the same for the picture and the sound. An app
/// from before finds both by their source, and takes any sound for a screen's that isn't
/// named as a program's is.
#[tokio::test(flavor = "multi_thread")]
async fn the_tracks_of_one_share_are_named_alike_and_the_nexts_otherwise() {
    let Some(call) = Two::in_a_call().await else {
        return;
    };
    let mut seen = Vec::new();
    for _ in 0..2 {
        call.shares(ShareSlot::First).await;
        let of = |source| call.theirs(source)[0].name();
        let (picture, sound) = (
            of(TrackSource::Screenshare),
            of(TrackSource::ScreenshareAudio),
        );
        let (kind, id) = picture.split_once(':').expect("an id");
        assert_eq!(kind, "screen");
        assert_eq!(sound, format!("screen_audio:{id}"));
        assert!(!id.is_empty() && !seen.contains(&id.to_owned()), "{id}");
        seen.push(id.to_owned());
        call.ada.call.stop_sharing(ShareSlot::First).await;
    }
    call.over().await;
}
