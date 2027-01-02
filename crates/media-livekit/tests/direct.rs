//! Two headless calls through a real LiveKit that also connect directly (fast voice slice
//! 7a): they go direct and back, and the delay of both ways is measured in one call, with
//! the rig's bursts (tests/support/onset.rs, tests/mouth_to_ear.rs says what that delay
//! holds and leaves out).
//!
//! What the two send each other to connect is carried by the test here, as the server does
//! in the app. Skipped unless a LiveKit is running: tests/calls.rs's header says how.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;
#[path = "support/wire.rs"]
mod wire;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use support::onset::{Bursts, Onsets, RATE, Summary};
use support::{LiveKitEnv, T, livekit};
use tokio::sync::mpsc;
use wire::Wire;
use yapp_client_core::call::{
    Call, CallControls, CallEngine, CallEvent, CallEvents, DeviceSelection, DirectNews, DirectTry,
    DirectWay, MediaPass, NoiseSuppression, PersonVolume, PersonVolumes,
};
use yapp_domain::{ChannelId, UserId};
use yapp_media_livekit::{Headless, LiveKitEngine, Pace};
use yapp_protocol::share::MediaSource;
use yapp_server::media::livekit::{ApiSecret, LiveKit, LiveKitConfig};
use yapp_server::media::{MaySend, MediaBackend as _, Occupant, Pass};

const TRY: DirectTry = DirectTry(1);
/// A word every half second, 200 ms long: with a pause to change in.
const WORDS: Bursts = Bursts {
    every: 50,
    length: 20,
};
/// How many words each way is timed over.
const TIMED: usize = 20;

/// Someone in the call, who says [`WORDS`].
struct Person {
    id: UserId,
    call: Box<dyn Call>,
    direct: Arc<dyn DirectWay>,
    news: mpsc::UnboundedReceiver<CallEvent>,
    /// When each frame they said was made.
    made: Arc<Mutex<Vec<Instant>>>,
    /// When each word they heard began.
    onsets: Arc<Mutex<Vec<Instant>>>,
}

struct Two {
    media: LiveKit,
    room: ChannelId,
    ada: Person,
    bob: Person,
    wire: Wire,
}

const CONTROLS: CallControls = CallControls {
    send: true,
    deafened: false,
    noise_suppression: NoiseSuppression::Off,
    even_voices: true,
    quieter_shares: true,
    voice_places: false,
};

fn samples(n: usize) -> Duration {
    Duration::from_secs_f64(n as f64 / RATE as f64)
}

impl Person {
    async fn joins(media: &LiveKit, room: ChannelId) -> Person {
        let id = UserId::new();
        let now = time::OffsetDateTime::now_utc();
        let pass = media.admit(&Pass {
            user: id,
            channel: room,
            not_before: now - time::Duration::seconds(5),
            expires_at: now + time::Duration::minutes(5),
            sources: vec![MediaSource::Microphone],
        });
        let pass = MediaPass {
            url: pass.url,
            token: pass.token,
            microphone: true,
            share_max_kbps: None,
        };
        let made = Arc::new(Mutex::new(Vec::new()));
        let onsets = Arc::new(Mutex::new(Vec::new()));
        let say = {
            let made = made.clone();
            Arc::new(move |n: u64, frame: &mut [i16]| {
                made.lock().unwrap().push(Instant::now());
                WORDS.fill(n, frame);
            })
        };
        let hear = {
            let (onsets, found) = (onsets.clone(), Mutex::new(Onsets::default()));
            Arc::new(move |_: &str, heard: &[i16]| {
                let arrived = Instant::now();
                if let Some(i) = found.lock().unwrap().feed(heard) {
                    onsets.lock().unwrap().push(arrived + samples(i));
                }
            })
        };
        let engine = LiveKitEngine::headless(Headless {
            say,
            hear: Some(hear),
            pace: Pace::Live,
        });
        let (events, news) = CallEvents::channel();
        let connected = engine
            .connect(
                pass,
                CONTROLS,
                PersonVolumes::new(),
                DeviceSelection::default(),
                events,
            )
            .await
            .unwrap();
        let direct = connected
            .call
            .direct()
            .expect("this engine connects directly");
        Person {
            id,
            call: connected.call,
            direct,
            news,
            made,
            onsets,
        }
    }

    /// What becomes of their direct connection next.
    async fn news(&mut self) -> DirectNews {
        let news = async {
            loop {
                if let CallEvent::Direct(TRY, news) = self.news.recv().await.unwrap() {
                    return news;
                }
            }
        };
        tokio::time::timeout(T, news).await.unwrap()
    }

    /// Waits until their direct connection works. On a busy machine it may be said to be quiet
    /// first.
    async fn works(&mut self) {
        loop {
            match self.news().await {
                DirectNews::Works => return,
                DirectNews::Quiet => {}
                DirectNews::Over => panic!("it was given up"),
            }
        }
    }

    /// Waits for the end of their direct connection. On a busy machine it may go quiet first.
    async fn over(&mut self) {
        while self.news().await != DirectNews::Over {}
    }

    fn hears_since(&self, since: Instant) -> usize {
        let onsets = self.onsets.lock().unwrap();
        onsets.iter().filter(|at| **at > since).count()
    }

    /// Two more words of `them`, whichever way they come.
    async fn hears_again(&self, them: &Person) {
        let since = Instant::now();
        let heard = async {
            while self.hears_since(since) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        if tokio::time::timeout(T, heard).await.is_ok() {
            return;
        }
        // What was sent and what came tells where it got lost.
        let numbers = || async { (them.call.stats().await, self.call.stats().await) };
        let _since = numbers().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let (sent, came) = numbers().await;
        let made = them.made.lock().unwrap().len();
        let words = self.onsets.lock().unwrap().len();
        panic!("no word in {T:?}, {words} before: {made} frames said, {sent:?}, {came:?}");
    }

    async fn hears_nothing(&self) {
        // What was on its way arrives.
        tokio::time::sleep(Duration::from_millis(700)).await;
        let since = Instant::now();
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert_eq!(self.hears_since(since), 0);
    }
}

impl Two {
    async fn talk(lk: &LiveKitEnv) -> Two {
        let media = LiveKit::new(LiveKitConfig {
            public_url: lk.url.clone(),
            api_url: lk.api_url.clone(),
            api_key: lk.key.clone(),
            api_secret: ApiSecret::new(lk.secret.clone()),
        })
        .unwrap();
        let room = ChannelId::new();
        let ada = Person::joins(&media, room).await;
        let bob = Person::joins(&media, room).await;
        ada.hears_again(&bob).await;
        bob.hears_again(&ada).await;
        Two {
            media,
            room,
            ada,
            bob,
            wire: Wire::default(),
        }
    }

    /// They connect directly, over the wire if it's to be cut.
    async fn connect(&mut self, wired: bool) {
        let (ada, bob) = (self.ada.id.to_string(), self.bob.id.to_string());
        let mut offer = self.ada.direct.offer(TRY, &bob).await.unwrap();
        if wired {
            offer = self.wire.plug(0, &offer);
        }
        let mut answer = self.bob.direct.answer(TRY, &ada, offer).await.unwrap();
        if wired {
            answer = self.wire.plug(1, &answer);
        }
        self.ada.direct.accept(TRY, answer).await.unwrap();
        self.ada.works().await;
        self.bob.works().await;
    }

    fn listen(&self, directly: bool) {
        self.ada.direct.listen(TRY, directly);
        self.bob.direct.listen(TRY, directly);
    }

    /// The delay of the next [`TIMED`] words from ada to bob, in ms.
    async fn delay(&self) -> Summary {
        // The change waits for a pause.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let first = self.ada.made.lock().unwrap().len() / WORDS.every + 1;
        let long = WORDS.every * (TIMED + 2);
        tokio::time::sleep(Duration::from_millis(10) * long as u32).await;
        let made = self.ada.made.lock().unwrap();
        let onsets = self.bob.onsets.lock().unwrap();
        let delays: Vec<f64> = (first..first + TIMED)
            .filter_map(|word| {
                let onset = WORDS.onset(word);
                let frame = RATE / 100;
                let said = made[onset / frame] + samples(onset % frame);
                let heard = onsets.iter().find(|at| **at > said)?;
                let delay = heard.duration_since(said);
                // Later than that it's the next word.
                (delay < Duration::from_millis(400)).then_some(delay.as_secs_f64() * 1_000.0)
            })
            .collect();
        assert_eq!(delays.len(), TIMED, "each word is heard");
        Summary::of(&delays).unwrap()
    }

    async fn hang_up(self) {
        self.ada.call.hang_up().await;
        self.bob.call.hang_up().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_headless_calls_go_direct_on_loopback_and_back_to_the_relay() {
    let Some(lk) = livekit() else { return };
    let mut two = Two::talk(&lk).await;
    let relay = two.delay().await;
    two.connect(false).await;
    let beside = two.delay().await;
    two.listen(true);
    let direct = two.delay().await;
    two.listen(false);
    let back = two.delay().await;
    for (way, delay) in [
        ("through the server", relay),
        ("the same, a direct connection beside it", beside),
        ("direct", direct),
        ("through the server again", back),
    ] {
        eprintln!(
            "{way}: median {:.1} ms, {:.1} to {:.1}, p90 {:.1}, {} words",
            delay.median, delay.min, delay.max, delay.p90, delay.count
        );
    }
    two.hang_up().await;
}

/// Cut in the middle of a word, that word and those after it are each heard once: none is
/// missing, and none falls apart into two (a silence of 100 ms would begin it anew).
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_path_loses_no_word() {
    let Some(lk) = livekit() else { return };
    let mut two = Two::talk(&lk).await;
    two.connect(true).await;
    two.listen(true);
    // The change waits for a pause.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let said = |two: &Two| two.ada.made.lock().unwrap().len();
    let word = said(&two) / WORDS.every + 1;
    while said(&two) < word * WORDS.every + WORDS.length / 2 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let from = Instant::now();
    two.wire.cut(true);
    assert_eq!(two.bob.news().await, DirectNews::Quiet);
    eprintln!("cut: noticed after {:?}", from.elapsed());
    tokio::time::sleep(Duration::from_secs(3)).await;
    let began = |word: usize| two.ada.made.lock().unwrap()[word * WORDS.every];
    let (first, after) = (began(word), began(word + 5));
    let heard = two.bob.onsets.lock().unwrap().clone();
    let heard = heard.iter().filter(|at| (first..after).contains(*at));
    assert_eq!(heard.count(), 5, "five words, from the one that was cut");
    two.hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn mute_deafen_and_a_persons_volume_act_on_both_ways() {
    let Some(lk) = livekit() else { return };
    let mut two = Two::talk(&lk).await;
    two.connect(false).await;
    two.listen(true);
    two.bob.hears_again(&two.ada).await;
    let apply = |person: &Person, send, deafened| {
        person.call.apply(CallControls {
            send,
            deafened,
            ..CONTROLS
        });
    };
    apply(&two.ada, false, false);
    two.bob.hears_nothing().await;
    apply(&two.ada, true, false);
    two.bob.hears_again(&two.ada).await;
    apply(&two.bob, true, true);
    two.bob.hears_nothing().await;
    apply(&two.bob, true, false);
    two.bob.hears_again(&two.ada).await;
    // And one person alone, muted by you for you.
    let ada = two.ada.id.to_string();
    let mute = |muted| {
        let volume = PersonVolume::default().muted(muted);
        two.bob.call.set_person_volume(&ada, volume);
    };
    mute(true);
    two.bob.hears_nothing().await;
    mute(false);
    two.bob.hears_again(&two.ada).await;
    two.hang_up().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_who_is_in_the_call_gets_an_address() {
    let Some(lk) = livekit() else { return };
    let mut two = Two::talk(&lk).await;
    let stranger = UserId::new().to_string();
    assert!(two.ada.direct.offer(TRY, &stranger).await.is_err());
    two.connect(false).await;
    let bob = two.bob.id.to_string();
    two.bob.call.hang_up().await;
    two.ada.over().await;
    assert!(two.ada.direct.offer(TRY, &bob).await.is_err());
    two.ada.call.hang_up().await;
}

/// The media server has the last word: someone it lets speak no more is silent directly,
/// too, even with an app that would go on sending.
#[tokio::test(flavor = "multi_thread")]
async fn who_may_not_speak_any_more_isnt_heard_directly() {
    let Some(lk) = livekit() else { return };
    let mut two = Two::talk(&lk).await;
    two.connect(false).await;
    two.listen(true);
    two.bob.hears_again(&two.ada).await;
    let ada = Occupant {
        room: two.room.to_string(),
        identity: two.ada.id.to_string(),
    };
    let nothing = MaySend::default();
    assert!(two.media.restrict(&ada, &nothing).await.unwrap().is_some());
    two.bob.over().await;
    two.ada.over().await;
    two.bob.hears_nothing().await;
    two.hang_up().await;
}
