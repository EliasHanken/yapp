//! Your direct connections follow who is handed what you say, whatever the room's connection
//! does: one goes on while the room has neither of your tracks, and may begin at any time.

use std::sync::Arc;

use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::prelude::{AudioSourceOptions, RtcAudioSource};
use yapp_client_core::call::{DirectTry, DirectWay};

use super::super::microphone::{On, Turn};
use super::*;
use crate::gate::{Feed, Gate};

const THEM: &str = "Cem";

struct You {
    microphone: Microphone,
    direct: Direct,
    worker: tokio::task::JoinHandle<()>,
}

impl You {
    /// The room has nothing of you, as while it's connecting again.
    fn outside_the_room() -> You {
        let options = AudioSourceOptions::default();
        let source = RtcAudioSource::Native(NativeAudioSource::new(options, 48_000, 1, 1000));
        let track = LocalAudioTrack::create_audio_track("microphone", source.clone());
        let told = Arc::new(|_| {});
        let microphone = Microphone::new(track, Gate::default(), true, true, told, None);
        let direct = Direct::alone(source);
        direct.send(true);
        direct.joined(THEM);
        microphone.new_aside();
        microphone.tried_aside();
        let worker = tokio::spawn(microphone.clone().hand_over(direct.clone()));
        You {
            microphone,
            direct,
            worker,
        }
    }

    async fn begins(&self, number: u64) {
        self.direct.offer(DirectTry(number), THEM).await.unwrap();
    }

    fn talks(&self, on: On) {
        let feed = match on {
            On::Aside => Feed::Behind,
            On::Room => Feed::Silent,
        };
        self.microphone.take_turn(Turn { feed, on });
    }

    async fn until(&self, is: impl Fn(&Microphone) -> bool) {
        let so = async {
            while !is(&self.microphone) {
                tokio::time::sleep(LOOK).await;
            }
        };
        let so = tokio::time::timeout(Duration::from_secs(10), so).await;
        so.expect("it's so in the end");
    }

    /// Whether the direct connection there is would be handed what you say.
    fn is_handed_directly(&self) -> bool {
        let encodings = self.direct.ends().0.parameters().encodings;
        assert!(!encodings.is_empty(), "nothing to stop it by");
        encodings.iter().any(|encoding| encoding.active)
    }
}

impl Drop for You {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_track_in_the_room_a_direct_connection_is_stopped_while_you_talk_aside() {
    let you = You::outside_the_room();
    you.begins(1).await;
    assert!(you.is_handed_directly());
    for _ in 0..3 {
        you.talks(On::Aside);
        you.until(Microphone::is_handed_to_few).await;
        assert!(!you.is_handed_directly(), "it's for a few");
        you.talks(On::Room);
        you.until(Microphone::is_emptied).await;
        assert!(you.is_handed_directly(), "it's for all again");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_connection_that_begins_while_you_talk_aside_is_stopped_from_the_start() {
    let you = You::outside_the_room();
    you.talks(On::Aside);
    you.until(Microphone::is_handed_to_few).await;
    for number in 1..4 {
        you.begins(number).await;
        assert!(!you.is_handed_directly(), "it's for a few");
    }
    you.talks(On::Room);
    you.until(Microphone::is_emptied).await;
    assert!(you.is_handed_directly(), "it's for all again");
    you.begins(4).await;
    assert!(you.is_handed_directly());
}
