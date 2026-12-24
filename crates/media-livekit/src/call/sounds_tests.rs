//! A soundboard's sound plays in the call once someone is heard there, not before.
//! Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use livekit::webrtc::native::playout_source::PlayoutSource;
use yapp_client_core::call::StopSound;
use yapp_domain::ChannelId;
use yapp_ogg_opus::Writer;

use super::reconnect_tests::{T, placed_in, turn};
use super::*;
use crate::{Headless, Pace};

fn silent() -> Headless {
    Headless {
        say: Arc::new(|_, samples| samples.fill(0)),
        hear: None,
        pace: Pace::default(),
    }
}

/// Two seconds. What's in it doesn't matter here.
fn sound() -> SoundToPlay {
    let mut file = Writer::new(0);
    for _ in 0..100 {
        file.push(&[31 << 3; 80]).unwrap();
    }
    SoundToPlay {
        file: file.finish(96_000).unwrap().into(),
        volume: 1.0,
        stop: StopSound::default(),
    }
}

/// Says when it's let go of.
struct Left(Arc<AtomicBool>);

impl PlayoutSource for Left {
    fn fill(&mut self, _: &mut [i16]) -> bool {
        false
    }
}

impl Drop for Left {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sound_plays_in_the_call_once_someone_is_heard_there() {
    let _turn = turn().await;
    let channel = ChannelId::new();
    let Some(ada) = placed_in(channel, silent()).await else {
        return;
    };
    let route = async |call: &LiveKitCall| call.play_sound(sound()).await.unwrap();
    assert_eq!(route(&ada.call).await, SoundRoute::Speakers, "alone");

    let bo = placed_in(channel, silent()).await.unwrap();
    let in_the_call = async {
        while route(&ada.call).await != SoundRoute::Call {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(T, in_the_call)
        .await
        .expect("not alone");

    // It's this call's: what plays then goes with it, while Bo's goes on.
    let slot = LkRuntime::instance().pc_factory().playout_source();
    Box::new(ada.call).hang_up().await;
    let left = Arc::new(AtomicBool::new(false));
    if slot.set(Box::new(Left(left.clone()))) {
        slot.clear();
    }
    assert!(left.load(Ordering::SeqCst));
    Box::new(bo.call).hang_up().await;
}

/// As when leaving the last call wasn't over yet: what is heard there isn't heard here, and
/// a sound put among it would be cut off once it goes.
#[tokio::test(flavor = "multi_thread")]
async fn alone_in_a_call_a_sound_doesnt_play_among_another_calls_voices() {
    let _turn = turn().await;
    let last = ChannelId::new();
    let Some(ada) = placed_in(last, silent()).await else {
        return;
    };
    let bo = placed_in(last, silent()).await.unwrap();
    let slot = LkRuntime::instance().pc_factory().playout_source();
    let heard = async {
        while !slot.set(Box::new(Left(Arc::default()))) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(T, heard)
        .await
        .expect("the last call's");
    slot.clear();

    let next = placed_in(ChannelId::new(), silent()).await.unwrap();
    let route = next.call.play_sound(sound()).await.unwrap();
    assert_eq!(route, SoundRoute::Speakers);
    for call in [next.call, ada.call, bo.call] {
        Box::new(call).hang_up().await;
    }
}
