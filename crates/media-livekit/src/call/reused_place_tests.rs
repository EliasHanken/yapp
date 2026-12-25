//! LiveKit gives the place in the connection of a voice that's gone to the next one that
//! comes. What you chose for the one must never be on the other.
//! Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::time::Duration;

use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::LiveKit;

use super::reconnect_tests::{T, Turn, livekit, pass, turn};
use super::voices_tests::{controls, someone, tone_from};
use super::*;
use crate::arriving::witness::{Frame, Witness};
use crate::{Headless, Pace};

/// A voice is known by its tone: in 10 ms ada's crosses zero 8 times, bo's 24.
const ADA: f64 = 400.0;
const BO: f64 = 1_200.0;

/// You in a call with ada, whom you hear, and bo, whom you muted; what's played is seen.
struct Three {
    _turn: Turn,
    media: LiveKit,
    channel: ChannelId,
    ada: Room,
    bo: Room,
    you: LiveKitCall,
    played: Witness,
}

impl Three {
    async fn in_a_call(hear: Option<Hear>) -> Option<Three> {
        let turn = turn().await;
        let media = livekit()?;
        let channel = ChannelId::new();
        let ada = someone(&media, channel).await;
        let bo = someone(&media, channel).await;
        let engine = LiveKitEngine::headless(Headless {
            say: Arc::new(|_, samples| samples.fill(0)),
            hear,
            pace: Pace::default(),
        });
        let played = Witness::default();
        engine.voices.witnessed_by(played.clone());
        let id = bo.local_participant().identity().as_str().parse().unwrap();
        let (you, _) = LiveKitCall::connect(
            engine,
            pass(&media, channel, &[MediaSource::Microphone]),
            controls(false),
            PersonVolumes::from([(id, PersonVolume::default().muted(true))]),
            DeviceSelection::default(),
            CallEvents::channel().0,
        )
        .await
        .unwrap();
        Some(Three {
            _turn: turn,
            media,
            channel,
            ada,
            bo,
            you,
            played,
        })
    }

    /// Something new of ada is played.
    async fn ada_is_heard(&self) {
        let (from, before) = (Instant::now(), self.played.frames().len());
        let new = || {
            let frames = self.played.frames();
            let hers = frames[before..].iter().filter(|frame| !is_bos(frame));
            hers.filter(|frame| loudest(&frame.played) > 100).count()
        };
        while new() < 20 {
            assert!(from.elapsed() < T, "ada isn't heard");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn bo_was_never_heard(&self) {
        for frame in self.played.frames().iter().filter(|frame| is_bos(frame)) {
            assert!(loudest(&frame.played) <= 1, "bo is heard");
        }
    }

    /// The places voices have in your connection.
    fn places(&self) -> Vec<String> {
        owners(&self.you.room, &self.you.watchers)
            .into_keys()
            .collect()
    }

    async fn ends(self) {
        Box::new(self.you).hang_up().await;
        self.ada.close().await.ok();
        self.bo.close().await.ok();
    }
}

fn is_bos(frame: &Frame) -> bool {
    let pairs = frame.came.windows(2);
    pairs.filter(|w| (w[0] < 0) != (w[1] < 0)).count() > 16
}

fn loudest(samples: &[i16]) -> u16 {
    samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}

/// `person` begins to say a tone.
async fn speaks(person: &Room, hz: f64) {
    tone_from(person, TrackSource::Microphone, hz)
        .await
        .unwrap();
}

/// Their voice leaves the room, if it's there.
async fn falls_silent(person: &Room) {
    let me = person.local_participant();
    for sid in me.track_publications().keys() {
        me.unpublish_track(sid).await.unwrap();
    }
}

/// At once, and one a moment after the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whom_you_muted_isnt_heard_in_the_place_of_another_nor_the_other_silent() {
    let Some(three) = Three::in_a_call(None).await else {
        return;
    };
    let mut places = Vec::new();
    for apart in [0, 30, 300, 1_000].map(Duration::from_millis) {
        let later = || tokio::time::sleep(apart);
        tokio::join!(falls_silent(&three.bo), async {
            later().await;
            speaks(&three.ada, ADA).await;
        });
        three.ada_is_heard().await;
        places.extend(three.places());
        tokio::join!(falls_silent(&three.ada), async {
            later().await;
            speaks(&three.bo, BO).await;
        });
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        places.extend(three.places());
        three.bo_was_never_heard();
    }
    let voices = places.len();
    places.sort();
    places.dedup();
    assert!(places.len() < voices, "no place was used twice");
    three.ends().await;
}

/// The app is too busy to notice that ada's voice went and that another took its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whom_you_muted_isnt_heard_in_the_place_of_another_while_the_app_is_busy() {
    let Some(three) = Three::in_a_call(None).await else {
        return;
    };
    speaks(&three.ada, ADA).await;
    three.ada_is_heard().await;
    let adas = three.places();

    let busy = three.you.own_volumes.held_up();
    // What the app is busy with.
    let cy = someone(&three.media, three.channel).await;
    speaks(&cy, ADA).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    falls_silent(&three.ada).await;
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    speaks(&three.bo, BO).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    // A voice that's nobody's yet may be given back and asked for anew just now: its place
    // is there again a moment later.
    let taken = async {
        while !adas.iter().all(|place| three.places().contains(place)) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let taken = tokio::time::timeout(T, taken).await;
    taken.expect("it's another place");
    three.bo_was_never_heard();
    drop(busy);
    three.ada_is_heard().await;
    three.bo_was_never_heard();
    cy.close().await.ok();
    three.ends().await;
}

/// What's handed on of a voice comes under the name of who said it, not of who had its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_heard_comes_under_the_name_of_who_said_it() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let names = heard.clone();
    let hear = move |who: &str, samples: &[i16]| {
        if loudest(samples) > 100 {
            names.lock().unwrap().push(who.to_owned());
        }
    };
    let Some(three) = Three::in_a_call(Some(Arc::new(hear))).await else {
        return;
    };
    let (ada, bo) = (&three.ada, &three.bo);
    three.you.set_person_volume(
        bo.local_participant().identity().as_str(),
        PersonVolume::default(),
    );
    for (goes, comes) in [(bo, ada), (ada, bo), (bo, ada)] {
        falls_silent(goes).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        heard.lock().unwrap().clear();
        speaks(comes, ADA).await;
        let began = Instant::now();
        while heard.lock().unwrap().len() < 50 {
            assert!(began.elapsed() < T, "nobody is heard");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let who = comes.local_participant().identity();
        let all_right = heard
            .lock()
            .unwrap()
            .iter()
            .all(|name| name == who.as_str());
        assert!(all_right, "under another's name");
    }
    three.ends().await;
}
