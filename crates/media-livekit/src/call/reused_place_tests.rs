//! LiveKit gives the place in the connection of a voice that's gone to the next one that
//! comes. What you chose for the one must never be on the other.
//! Against a real LiveKit; skipped unless one is running (tests/calls.rs's header says how).

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::time::Duration;

use livekit::webrtc::native::playout_processing::PlayoutProcessor;
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::LiveKit;

use super::reconnect_tests::{T, Turn, livekit, pass, turn};
use super::voices_tests::{controls, someone, tone_from};
use super::*;
use crate::arriving::silent_once_gone;
use crate::arriving::witness::{Frame, Witness};
use crate::{Headless, Pace};

/// A voice is known by its tone.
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
    mostly(BO, &frame.came)
}

/// Whether most of these 10 ms is the tone `hz`. The first after a gap are part noise,
/// whoever's they are.
fn mostly(hz: f64, samples: &[i16]) -> bool {
    let (mut sine, mut cosine) = (0.0, 0.0);
    let step = TAU * hz / 100.0 / samples.len() as f64;
    for (n, sample) in samples.iter().enumerate() {
        let (sin, cos) = (step * n as f64).sin_cos();
        sine += sin * f64::from(*sample);
        cosine += cos * f64::from(*sample);
    }
    let of_it = sine.hypot(cosine) * 2.0 / samples.len() as f64;
    of_it > f64::from(loudest(samples)) / 2.0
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
            let tone = [ADA, BO].into_iter().find(|hz| mostly(*hz, samples));
            names.lock().unwrap().push((who.to_owned(), tone));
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
    let name = |person: &Room| person.local_participant().identity().to_string();
    let who = |tone: f64| name(if tone == ADA { ada } else { bo });
    for (goes, comes, tone) in [(bo, ada, ADA), (ada, bo, BO), (bo, ada, ADA)] {
        falls_silent(goes).await;
        heard.lock().unwrap().clear();
        speaks(comes, tone).await;
        let theirs = || {
            let heard = heard.lock().unwrap();
            heard
                .iter()
                .filter(|(_, heard)| *heard == Some(tone))
                .count()
        };
        let began = Instant::now();
        while theirs() < 50 {
            assert!(began.elapsed() < T, "nobody is heard");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // A last word of who goes may still come, under their own name.
        for (name, tone) in heard.lock().unwrap().iter() {
            if let Some(tone) = tone {
                assert_eq!(*name, who(*tone), "under another's name");
            }
        }
    }
    three.ends().await;
}

/// As it comes.
struct Untouched;
impl PlayoutProcessor for Untouched {
    fn process(&mut self, _: i32, _: usize, _: &mut [i16]) {}
}

/// The voice that came, or is gone.
fn whose(event: &RoomEvent) -> Option<TrackSid> {
    match event {
        RoomEvent::TrackSubscribed { publication, .. }
        | RoomEvent::TrackUnsubscribed { publication, .. } => Some(publication.sid()),
        _ => None,
    }
}

fn is_wanted(came: &RoomEvent) -> bool {
    matches!(came, RoomEvent::TrackSubscribed { publication, .. } if publication.is_desired())
}

/// The media server says by one way who left, and by another who comes, so a voice can be in
/// the place of one that nobody has said is gone yet. The word of that comes after, and ends
/// what's in the place by then: that must not leave the one who came silent for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_comes_before_the_word_that_another_left_is_heard() {
    let Some(three) = Three::in_a_call(None).await else {
        return;
    };
    let mut events = three.you.room.subscribe();
    let mut next = async |comes: bool| {
        let one = async {
            loop {
                let event = events.recv().await.expect("in the room");
                let (track, came) = match &event {
                    RoomEvent::TrackSubscribed { track, .. } => (track, true),
                    RoomEvent::TrackUnsubscribed { track, .. } => (track, false),
                    _ => continue,
                };
                if let RemoteTrack::Audio(voice) = track
                    && came == comes
                {
                    return (voice.rtc_track().id(), voice.clone(), event);
                }
            }
        };
        tokio::time::timeout(T, one).await.expect("it's said")
    };
    // A place is free only a moment after who had it is gone, so until she gets one of his.
    let mut bos = HashMap::new();
    let (bo, bo_came, bo_went, adas, ada_came) = loop {
        assert!(bos.len() < 10, "no place is used again");
        speaks(&three.bo, BO).await;
        let (place, _, came) = next(true).await;
        falls_silent(&three.bo).await;
        let (_, track, went) = next(false).await;
        bos.insert(place, (track, came, went));
        speaks(&three.ada, ADA).await;
        let (place, adas, ada_came) = next(true).await;
        // On a busy computer either may just have been given back, to be asked for anew:
        // then it's not passed on that they came.
        if let Some((bo, bo_came, bo_went)) = bos.remove(&place)
            && is_wanted(&bo_came)
            && is_wanted(&ada_came)
        {
            break (bo, bo_came, bo_went, adas, ada_came);
        }
        falls_silent(&three.ada).await;
        next(false).await;
    };
    three.ada_is_heard().await;

    // The same again, in the other order.
    let (say, said) = mpsc::unbounded_channel();
    let mut heard_of = silent_once_gone(Arc::downgrade(&three.you.room), said);
    let mut happens = async |event: &RoomEvent| {
        say.send(event.clone()).unwrap();
        // On a busy computer she may be said to have come once more in between.
        let passed_on = async { while whose(&heard_of.recv().await.unwrap()) != whose(event) {} };
        let passed_on = tokio::time::timeout(T, passed_on).await;
        passed_on.expect("it's passed on");
    };
    happens(&bo_came).await;
    happens(&ada_came).await;
    let hers = three.played.over(Box::new(Untouched));
    adas.rtc_track().set_playout_processor(hers);
    // The SDK does this before it says so, and so do we for someone muted.
    bo.disable();
    happens(&bo_went).await;
    three.ada_is_heard().await;

    // Even that he came may be said only now. In the end it's hers again.
    say.send(bo_came).unwrap();
    say.send(bo_went).unwrap();
    let again = async { while whose(&heard_of.recv().await.unwrap()) != Some(adas.sid()) {} };
    let again = tokio::time::timeout(T, again).await;
    again.expect("she's said to have come");

    // Someone you mute meanwhile isn't received by that.
    let who = three.ada.local_participant().identity();
    let muted = PersonVolume::default().muted(true);
    three.you.set_person_volume(who.as_str(), muted);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!adas.is_enabled(), "received, and muted");
    three.ends().await;
}
