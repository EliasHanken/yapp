//! Talking aside, against a real LiveKit: those you chose hear it, whole, and nobody else
//! hears any of it. Skipped unless one is running (tests/calls.rs's header says how).
//!
//! What you say is a tone: one to the room, and others whenever it's for a few ([`Said`]).
//! Whoever hears so much as 10 ms of one that wasn't for them has found a leak. One of those
//! in the call runs a changed app, which takes everything it can get ([`Eve`]).

use std::collections::BTreeSet;
use std::f64::consts::TAU;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::StreamExt as _;
use livekit::SimulateScenario;
use livekit::participant::ParticipantTrackPermission;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use yapp_client_core::call::{Aside as Wish, AsideWay, NoiseSuppression, ShareSoundState};
use yapp_domain::ChannelId;
use yapp_protocol::share::MediaSource;

use super::microphone_tests::{keep, publish_across_a_reconnect, send_it_unasked};
use super::reconnect_tests::{Placed, T, Turn, livekit, pass, placed_in, placed_through, turn};
use super::relay::Relay;
use super::voices_tests::{someone, tone_from};
use super::*;
use crate::arriving::witness::{Witness, loudest};
use crate::capture::sound::{SoundOut, SoundSource};
use crate::capture::{Capture, CaptureError};
use crate::reception::Numbers;
use crate::{Headless, Pace};

mod asking;
mod held_up;
mod random;

/// What you say to all.
const TO_ALL: usize = 0;

/// The tone of what's said, by its number: whole periods in 10 ms, so one piece tells them
/// apart. After so many it begins again with the first word, by when none is on its way.
fn hz(word: usize) -> f64 {
    match word {
        TO_ALL => 400.0,
        n => 800.0 + 300.0 * ((n - 1) % WORDS) as f64,
    }
}

const WORDS: usize = 12;

/// You say nothing for a moment.
const NOTHING: usize = usize::MAX;

/// Your microphone gives nothing at all until this is over.
const STOPPED: usize = usize::MAX - 1;

/// Fainter than this is nobody.
const FAINT: f64 = 100.0;

/// Where your voice begins or ends, a piece may hold a faint click with a bit of every tone.
/// Louder than this, any of a word is too much; fainter, it's one only if it's most of it.
const LOUD: f64 = 400.0;

/// The room hears you again this long after you let go: what's said before isn't for it.
const AGAIN: Duration = Duration::from_millis(300);

/// A piece of what you say, and then some: what was said before is past the gate.
const A_PIECE: Duration = Duration::from_millis(20);

/// Longer than what was said takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// What you share: its tone is none of these.
const WINDOW: ShareTarget = ShareTarget::Window(3);

/// Which tone `samples` (10 ms) hold: `TO_ALL`, or 1 to `WORDS`. A word wins a mixed piece:
/// any of it is too much.
fn tone_in(samples: &[i16]) -> Option<usize> {
    let power = samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / samples.len() as f64;
    let level = power.sqrt();
    if level < FAINT {
        return None;
    }
    let too_much = if level < LOUD { 0.5 } else { 0.25 };
    // A sine all of whose power is at `hz` gives 1.
    let share = |hz: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in samples.iter().enumerate() {
            let at = TAU * hz * i as f64 / f64::from(SAMPLE_RATE);
            re += f64::from(*s) * at.cos();
            im += f64::from(*s) * at.sin();
        }
        let n = samples.len() as f64;
        2.0 * (re * re + im * im) / (n * n * power)
    };
    let words = (1..=WORDS).map(|n| (n, share(hz(n))));
    let (word, most) = words.max_by(|a, b| a.1.total_cmp(&b.1))?;
    match (most > too_much, share(hz(TO_ALL)) > 0.5) {
        (true, _) => Some(word),
        (false, true) => Some(TO_ALL),
        // Where one ends or begins, too short to say which.
        (false, false) => None,
    }
}

#[test]
fn only_a_faint_piece_has_to_be_clear_to_be_a_word() {
    let piece = |level: f64, of_word: f64| {
        let each = |i: usize| {
            let at = |hz: f64| (TAU * hz * i as f64 / f64::from(SAMPLE_RATE)).sin();
            // The rest is no tone anybody says.
            let sum = of_word.sqrt() * at(hz(7)) + (1.0 - of_word).sqrt() * at(5_000.0);
            (level * 2f64.sqrt() * sum) as i16
        };
        (0..SAMPLE_RATE as usize / 100)
            .map(each)
            .collect::<Vec<_>>()
    };
    assert_eq!(tone_in(&piece(230.0, 0.29)), None);
    assert_eq!(tone_in(&piece(230.0, 0.9)), Some(7));
    for share in [0.29, 0.9] {
        assert_eq!(tone_in(&piece(1_000.0, share)), Some(7));
    }
}

type Word = (Instant, BTreeSet<String>);

/// All you say: a word of its own each time it's for others than before.
#[derive(Clone, Default)]
struct Said {
    now: Arc<AtomicUsize>,
    /// When what's said is for all again, if it is by itself.
    ends: Arc<Mutex<Option<Instant>>>,
    /// Since when each word is said, and to whom. The first is number 1.
    words: Arc<Mutex<Vec<Word>>>,
}

impl Said {
    /// From here on what you say is for `whom` alone.
    fn is_for(&self, whom: &BTreeSet<String>) {
        let mut words = self.words.lock().unwrap();
        words.push((Instant::now(), whom.clone()));
        self.now.store(words.len(), Ordering::SeqCst);
    }

    /// Nothing is said for a moment, so what comes next can't be begun too early.
    async fn pause(&self) {
        self.says(NOTHING);
        tokio::time::sleep(A_PIECE).await;
    }

    fn is_for_all(&self) {
        self.says(TO_ALL);
    }

    /// From now on, until told otherwise.
    fn says(&self, tone: usize) {
        self.now.store(tone, Ordering::SeqCst);
        // Only then: the word before must not come back in between.
        *self.ends.lock().unwrap() = None;
    }

    /// What you say is for all from `at` on. The microphone goes by that itself, piece by
    /// piece: a test that slept until then may wake too late, and would say to the room what
    /// isn't for it.
    fn is_for_all_from(&self, at: Instant) {
        *self.ends.lock().unwrap() = Some(at);
    }

    /// What the microphone takes now.
    fn piece(&self) -> usize {
        if self
            .ends
            .lock()
            .unwrap()
            .is_some_and(|at| Instant::now() >= at)
        {
            return TO_ALL;
        }
        self.now.load(Ordering::SeqCst)
    }

    /// The latest word that sounds like `tone`, as of `at`: which it is, and whom it was for.
    fn word(&self, tone: usize, at: Instant) -> Option<(usize, BTreeSet<String>)> {
        let words = self.words.lock().unwrap();
        let mut said = words.iter().enumerate().rev();
        let it = said.find(|(n, (since, _))| n % WORDS + 1 == tone && *since <= at);
        it.map(|(n, (_, whom))| (n, whom.clone()))
    }
}

/// What someone heard of you, 10 ms at a time.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<(Instant, usize)>>>);

impl Heard {
    fn hears(&self, samples: &[i16]) {
        if let Some(tone) = tone_in(samples) {
            self.0.lock().unwrap().push((Instant::now(), tone));
        }
    }

    fn first(&self, since: Instant, is: impl Fn(usize) -> bool) -> Option<Instant> {
        let all = self.0.lock().unwrap();
        let mut later = all.iter().filter(|(at, tone)| *at >= since && is(*tone));
        later.next().map(|(at, _)| *at)
    }

    /// When a word came first from `since` on, or what you say to all.
    async fn comes(&self, since: Instant, word: bool) -> Option<Instant> {
        let until = Instant::now() + T;
        while Instant::now() < until {
            if let Some(at) = self.first(since, |tone| (tone != TO_ALL) == word) {
                return Some(at);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        None
    }

    fn words(&self, since: Instant) -> usize {
        let all = self.0.lock().unwrap();
        let words = all
            .iter()
            .filter(|(at, tone)| *at >= since && *tone != TO_ALL);
        words.count()
    }
}

/// Bo heard each word, and none so long after you were told that you can talk that his app must
/// have asked for it more than once. A slow machine may need 2 or 3 seconds.
fn soon_enough(heard: &[(Option<Duration>, Vec<String>)]) {
    eprintln!("from \"you can talk\" until Bo heard it, and what he got: {heard:?}");
    let soon = |after: &Option<Duration>| after.is_some_and(|after| after < Duration::from_secs(5));
    assert!(heard.iter().all(|(after, _)| soon(after)), "Bo: {heard:?}");
}

/// Someone in the call who listens.
struct Listener {
    who: &'static str,
    name: String,
    heard: Heard,
    placed: Placed,
}

impl Listener {
    async fn joins(channel: ChannelId, who: &'static str) -> Option<Listener> {
        let heard = Heard::default();
        let hear = heard.clone();
        let listening = Headless {
            say: Arc::new(|_, samples| samples.fill(0)),
            hear: Some(Arc::new(move |_: &str, samples: &[i16]| {
                hear.hears(samples)
            })),
            pace: Pace::default(),
        };
        let placed = placed_in(channel, listening).await?;
        placed.call.look_for_unheard(true);
        let name = name(&placed);
        Some(Listener {
            who,
            name,
            heard,
            placed,
        })
    }

    /// How it stands with each voice for them, to say what's wrong.
    async fn gets(&self) -> Vec<String> {
        let people = self.placed.call.room.remote_participants().into_values();
        let tracks = people.flat_map(|one| one.track_publications().into_values());
        let mut voices = Vec::new();
        for one in tracks.filter(|one| one.kind() == TrackKind::Audio) {
            let packets = match one.track() {
                Some(RemoteTrack::Audio(track)) => crate::unheard::packets(&track).await,
                _ => None,
            };
            voices.push(format!(
                "{} {}: asked for {}, there {}, received {}, muted {}, packets {packets:?}",
                one.name(),
                one.sid(),
                one.is_desired(),
                one.is_subscribed(),
                one.is_enabled(),
                one.is_muted(),
            ));
        }
        voices
    }

    /// Our server says `whose` talking aside is for them. Their own computer's work: it waits
    /// for nothing on yours, though everyone here shares one libwebrtc.
    fn is_told(&self, whose: HashSet<String>) -> JoinHandle<()> {
        let (room, for_you) = (
            self.placed.call.room.clone(),
            self.placed.call.for_you.clone(),
        );
        tokio::task::spawn_blocking(move || for_you.set(&room, whose))
    }

    fn deafen(&self, deafened: bool) {
        self.placed.call.apply(CallControls {
            send: !deafened,
            deafened,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
            quieter_shares: false,
            voice_places: false,
        });
    }

    async fn hangs_up(self) {
        Box::new(self.placed.call).hang_up().await;
    }
}

/// A microphone that takes what's `said`.
fn speaking(said: &Said) -> Headless {
    let says = said.clone();
    let tones: Vec<_> = (0..=WORDS).map(|n| Headless::tone(hz(n))).collect();
    Headless {
        say: Arc::new(move |n, samples| match says.piece() {
            TO_ALL => tones[TO_ALL](n, samples),
            NOTHING => samples.fill(0),
            STOPPED => {
                samples.fill(0);
                tokio::task::block_in_place(|| {
                    while says.now.load(Ordering::SeqCst) == STOPPED {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                });
            }
            word => tones[(word - 1) % WORDS + 1](n, samples),
        }),
        hear: None,
        // As a microphone gives it.
        pace: Pace::Live,
    }
}

fn second_tracks(you: &Placed) -> usize {
    let mine = you.call.room.local_participant().track_publications();
    mine.values().filter(|one| asides::is_ours(one)).count()
}

fn name(placed: &Placed) -> String {
    placed.call.room.local_participant().identity().to_string()
}

/// Someone with an app that takes all it can get, and plays it whatever our server says.
struct Eve {
    room: Arc<Room>,
    heard: Heard,
    /// The second tracks she was ever given.
    given: Arc<Mutex<BTreeSet<String>>>,
    takes: JoinHandle<()>,
}

impl Eve {
    async fn joins(media: &yapp_server::media::livekit::LiveKit, channel: ChannelId) -> Eve {
        let pass = pass(media, channel, &[]);
        let mut options = RoomOptions::default();
        options.auto_subscribe = true;
        let (room, events) = Room::connect(&pass.url, &pass.token, options)
            .await
            .unwrap();
        let (room, heard) = (Arc::new(room), Heard::default());
        let given = Arc::<Mutex<BTreeSet<String>>>::default();
        let takes = takes(room.clone(), events, heard.clone(), given.clone());
        Eve {
            room,
            heard,
            given,
            takes: tokio::spawn(takes),
        }
    }
}

impl Drop for Eve {
    fn drop(&mut self) {
        self.takes.abort();
    }
}

/// Asks for every track there is, again and again, and listens to each she gets.
async fn takes(
    room: Arc<Room>,
    mut events: mpsc::UnboundedReceiver<RoomEvent>,
    heard: Heard,
    given: Arc<Mutex<BTreeSet<String>>>,
) {
    let mut again = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(RoomEvent::TrackSubscribed {
                    track: RemoteTrack::Audio(track),
                    publication,
                    ..
                }) => {
                    if asides::is_aside(&publication) {
                        given.lock().unwrap().insert(publication.sid().to_string());
                    }
                    let heard = heard.clone();
                    let mut stream =
                        NativeAudioStream::new(track.rtc_track(), SAMPLE_RATE as i32, 1);
                    tokio::spawn(async move {
                        while let Some(frame) = stream.next().await {
                            heard.hears(&frame.data);
                        }
                    });
                }
                Some(_) => {}
                None => return,
            },
            _ = again.tick() => {
                for person in room.remote_participants().into_values() {
                    for track in person.track_publications().into_values() {
                        if !track.is_subscribed() {
                            track.set_subscribed(true);
                        }
                    }
                }
            }
        }
    }
}

/// You in a call, with others who listen.
struct Scene {
    _turn: Turn,
    channel: ChannelId,
    you: Placed,
    said: Said,
    /// Bo and Cem, and whoever comes.
    listeners: Vec<Listener>,
    eve: Eve,
    /// What the call was told last.
    wish: Wish,
    ended: Ended,
}

/// Whether everyone in a scene left the call. A call that's only dropped stays in its room,
/// and all the tests share one process: its connection and what it plays would go on beside
/// every test after it, on the few threads and the one mixer all calls have together.
#[derive(Default)]
struct Ended(bool);

impl Drop for Ended {
    fn drop(&mut self) {
        // A test that fails says why itself.
        let failing = std::thread::panicking();
        assert!(self.0 || failing, "a scene is over with `ends`");
    }
}

impl Scene {
    /// With LiveKit's signalling at `url` for you, if that's not where it is.
    async fn begins(url: Option<&str>) -> Option<Scene> {
        let turn = turn().await;
        let media = livekit()?;
        let (channel, said) = (ChannelId::new(), Said::default());
        let you = placed_through(url, channel, speaking(&said)).await?;
        let listeners = vec![
            Listener::joins(channel, "Bo").await?,
            Listener::joins(channel, "Cem").await?,
        ];
        let eve = Eve::joins(&media, channel).await;
        let scene = Scene {
            _turn: turn,
            channel,
            you,
            said,
            listeners,
            eve,
            wish: Wish::default(),
            ended: Ended::default(),
        };
        let since = Instant::now();
        for (who, heard) in scene.all() {
            assert!(heard.comes(since, false).await.is_some(), "{who} hears you");
        }
        Some(scene)
    }

    fn all(&self) -> Vec<(&'static str, &Heard)> {
        let listeners = self.listeners.iter().map(|one| (one.who, &one.heard));
        listeners.chain([("Eve", &self.eve.heard)]).collect()
    }

    fn heard(&self, who: &str) -> &Heard {
        let all = self.all();
        let one = all.iter().find(|(name, _)| *name == who);
        one.expect("in the call").1
    }

    /// How long after you were told that you can talk, at `open`, Bo hears what you say from
    /// `down` on, if he does, and what he gets then.
    async fn bo_hears(&self, down: Instant, open: Instant) -> (Option<Duration>, Vec<String>) {
        let heard = self.heard("Bo").comes(down, true).await;
        let after = heard.map(|at| at.saturating_duration_since(open));
        (after, self.listeners[0].gets().await)
    }

    /// Our server agreed, and says so to all: you talk aside to `to` from now on.
    async fn choose(&mut self, to: &[&str]) {
        for told in self.chosen(to).await {
            told.await.unwrap();
        }
    }

    /// The same, and how far those who listen are with it.
    async fn chosen(&mut self, to: &[&str]) -> Vec<JoinHandle<()>> {
        let me = name(&self.you);
        let names = self.names().into_iter();
        let chosen = names.filter(|(who, _)| to.contains(who));
        self.wish.to = chosen.map(|(_, name)| name).collect();
        self.wish.may_talk = !to.is_empty();
        self.follow_seats();
        if self.wish.held {
            self.said.pause().await;
        }
        self.tell();
        if self.wish.held {
            self.said.is_for(&self.wish.to);
        }
        let tells = self.listeners.iter().map(|one| {
            let hears = to.contains(&one.who).then(|| me.clone());
            one.is_told(hears.into_iter().collect())
        });
        tells.collect()
    }

    fn follow_seats(&mut self) {
        self.wish.everyone = self.names().into_iter().map(|(_, name)| name).collect();
    }

    /// Everyone who listens, and the media server's name for them.
    fn names(&self) -> Vec<(&'static str, String)> {
        let listeners = self.listeners.iter().map(|one| (one.who, one.name.clone()));
        let eve = self.eve.room.local_participant().identity().to_string();
        listeners.chain([("Eve", eve)]).collect()
    }

    /// Your ordinary microphone is gone, and the call is asked to bring it back.
    async fn lose_the_microphone(&self) {
        self.take_the_microphone_out().await;
        self.you.call.bring_microphone_back();
    }

    async fn take_the_microphone_out(&self) {
        let me = self.you.call.room.local_participant();
        for publication in me.track_publications().into_values() {
            if publication.source() == TrackSource::Microphone && !asides::is_ours(&publication) {
                crate::taking_out::take_out(&me, &publication.sid()).await;
            }
        }
    }

    fn tell(&self) {
        self.you.call.talk_aside(self.wish.clone());
    }

    /// The key goes down, and what you say is for those you chose.
    async fn hold(&mut self) -> Instant {
        self.said.pause().await;
        self.wish.held = true;
        (self.you.call.shuts_the_room())();
        self.said.is_for(&self.wish.to);
        let down = Instant::now();
        // The rest of the app is busy.
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.tell();
        down
    }

    /// You let go, and say to them until nearly the last moment what isn't for the room.
    async fn let_go(&mut self) -> Instant {
        self.wish.held = false;
        // The room hears you no sooner than so long after the call is told.
        let up = Instant::now();
        let nearly = AGAIN - Duration::from_millis(100);
        self.said.is_for_all_from(up + nearly);
        self.tell();
        tokio::time::sleep(nearly).await;
        up
    }

    async fn is(&mut self, way: AsideWay) {
        let is = |event| matches!(event, CallEvent::Aside(now) if now == way).then_some(());
        self.you.hears(is).await;
    }

    /// A window goes to all from now on, with its sound, and Bo and Cem have it open.
    async fn share(&mut self) {
        self.you
            .call
            .share(ShareSlot::First, WINDOW, true)
            .await
            .unwrap();
        self.share_sound().await;
    }

    async fn share_sound(&mut self) {
        self.you.call.share_sound(true, 0);
        let me = name(&self.you);
        for one in &self.listeners {
            let call = &one.placed.call;
            call.share_sounds.open(&call.room, &me, true);
        }
        let is = |event| matches!(event, CallEvent::ShareSound(ShareSoundState::On)).then_some(());
        self.you.hears(is).await;
    }

    /// Which words anyone has heard.
    fn words_heard(&self) -> BTreeSet<usize> {
        let word = |(at, tone): &(Instant, usize)| self.said.word(*tone, *at).map(|(n, _)| n);
        let heard = |heard: &Heard| -> Vec<usize> {
            let all = heard.0.lock().unwrap();
            let words = all.iter().filter(|(_, tone)| *tone != TO_ALL);
            words.filter_map(word).collect()
        };
        self.all()
            .into_iter()
            .flat_map(|(_, one)| heard(one))
            .collect()
    }

    /// How many second tracks you have in the room.
    fn second_tracks(&self) -> usize {
        second_tracks(&self.you)
    }

    fn mute(&self, muted: bool) {
        self.you.call.apply(CallControls {
            send: !muted,
            deafened: false,
            noise_suppression: NoiseSuppression::Off,
            even_voices: false,
            quieter_shares: false,
            voice_places: false,
        });
    }

    /// Everyone leaves the call, before the turn is another test's.
    async fn ends(mut self) {
        for one in self.listeners.drain(..) {
            one.hangs_up().await;
        }
        self.eve.room.close().await.ok();
        Box::new(self.you.call).hang_up().await;
        self.ended.0 = true;
    }

    /// Fails if anyone heard something that wasn't for them.
    fn no_leaks(&self) {
        for (who, name) in self.names() {
            self.not_overheard(who, &name, self.heard(who));
        }
    }

    fn not_overheard(&self, who: &str, name: &str, heard: &Heard) {
        let heard = heard.0.lock().unwrap();
        let overheard = heard.iter().filter(|(at, tone)| {
            *tone != TO_ALL
                && self
                    .said
                    .word(*tone, *at)
                    .is_none_or(|(_, whom)| !whom.contains(name))
        });
        let overheard = overheard.count();
        assert_eq!(
            overheard,
            0,
            "{who} heard {} ms not meant for them",
            overheard * 10
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn those_you_chose_hear_you_and_nobody_else_does() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let began = Instant::now();
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let ready = began.elapsed();
    let mut times = Vec::new();
    for _ in 0..5 {
        let down = scene.hold().await;
        scene.is(AsideWay::Open).await;
        let opened = down.elapsed();
        let heard = scene.heard("Bo").comes(down, true).await;
        let heard = heard.expect("Bo hears it") - down;
        tokio::time::sleep(Duration::from_millis(600)).await;
        let up = scene.let_go().await;
        scene.is(AsideWay::Ready).await;
        let again = scene.heard("Cem").comes(up + AGAIN, false).await;
        let again = again.expect("the room again") - up;
        tokio::time::sleep(ON_ITS_WAY).await;
        // From the key down to the key up, but for what's said as it's let go.
        let words = scene.heard("Bo").words(down);
        assert!(words >= 60, "{words} pieces of it");
        times.push([opened, heard, again].map(|t| t.as_millis()));
    }
    eprintln!(
        "ready after {ready:?}; ms until it's open, until Bo hears it, and until the room \
         hears you again: {times:?}"
    );
    scene.no_leaks();
    let given = scene.eve.given.lock().unwrap().clone();
    assert!(given.is_empty(), "Eve got not even its silence: {given:?}");
    scene.ends().await;
}

/// On Bo's side: what others say to all is half as loud, and your word is as it came.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_room_steps_back_for_those_you_talk_aside_to() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let played = Witness::default();
    (scene.listeners[0].placed.call.voices).witnessed_by(played.clone());
    // No tone of yours.
    let dan = someone(&livekit().unwrap(), scene.channel).await;
    let tone = tone_from(&dan, TrackSource::Microphone, 600.0);
    let tone = tone.await.unwrap();
    // How loud each piece of Dan's and of your words was played, of how it came.
    let pieces = |of_dan: bool| -> Vec<f64> {
        let frames = played.frames().into_iter();
        let level = |samples: &[i16]| {
            let power: f64 = samples.iter().map(|s| f64::from(*s).powi(2)).sum();
            power.sqrt()
        };
        let whole = frames.filter(|frame| loudest(&frame.came) > 7_000);
        let theirs = whole.filter(|frame| match tone_in(&frame.came) {
            None => of_dan,
            Some(tone) => tone != TO_ALL && !of_dan,
        });
        let theirs = theirs.map(|frame| level(&frame.played) / level(&frame.came));
        theirs.collect()
    };
    let comes_to = async |part: f64| {
        let until = Instant::now() + T;
        while !(pieces(true).last()).is_some_and(|last| (last - part).abs() < 0.02) {
            let last = pieces(true).last().copied();
            assert!(Instant::now() < until, "not {part} but {last:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    comes_to(1.0).await;
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let down = scene.hold().await;
    assert!(scene.heard("Bo").comes(down, true).await.is_some());
    // Words with gaps, as people speak. One tone without any is a voice to Bo's app only if it hears
    // the silence before it, and on a slow machine your word may be under way when its track comes.
    let word = scene.said.now.load(Ordering::SeqCst);
    let speaks = async || -> () {
        loop {
            scene.said.says(NOTHING);
            tokio::time::sleep(Duration::from_millis(100)).await;
            scene.said.says(word);
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
    };
    tokio::select! {
        () = comes_to(0.5) => {}
        () = speaks() => {}
    }
    scene.said.says(word);
    scene.let_go().await;
    comes_to(1.0).await;
    let words = pieces(false);
    assert!(!words.is_empty() && words.iter().all(|part| *part == 1.0));
    scene.no_leaks();
    tone.abort();
    dan.close().await.ok();
    scene.ends().await;
}

/// Someone who isn't there in time isn't answered by the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_nobody_to_hear_it_nobody_does() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo", "Cem"]).await;
    scene.is(AsideWay::Ready).await;
    let down = scene.hold().await;
    for who in ["Bo", "Cem"] {
        assert!(scene.heard(who).comes(down, true).await.is_some(), "{who}");
    }
    // Both go while you talk; the key is still down.
    scene.choose(&[]).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let from = Instant::now();
    tokio::time::sleep(Duration::from_secs(1)).await;
    for (who, heard) in scene.all() {
        assert_eq!(heard.first(from, |_| true), None, "{who} hears nothing");
    }
    let up = scene.let_go().await;
    for (who, heard) in scene.all() {
        assert!(
            heard.comes(up + AGAIN, false).await.is_some(),
            "{who} again"
        );
    }
    scene.no_leaks();
    scene.ends().await;
}

/// Whoever is taken off hears no more from then on, with any app and however late the media
/// server learns of it; and chosen again, nothing of what was said meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoever_is_taken_off_hears_no_more_however_late_the_media_server_learns_of_it() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let mut scene = Scene::begins(Some(&relay.url)).await.unwrap();
    scene.choose(&["Bo", "Eve"]).await;
    scene.is(AsideWay::Ready).await;
    scene.hold().await;
    scene.is(AsideWay::Open).await;
    relay.slow_down(1);
    for _ in 0..4 {
        for to in [&["Bo"][..], &["Bo", "Eve"]] {
            scene.choose(to).await;
            let since = Instant::now();
            for who in to {
                let hears = scene.heard(who).comes(since + ON_ITS_WAY, true).await;
                assert!(hears.is_some(), "{who}");
            }
        }
        // Back before the media server knew that she was off: what you say in between waits,
        // and isn't for her.
        scene.choose(&["Bo"]).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        scene.choose(&["Bo", "Eve"]).await;
        tokio::time::sleep(ON_ITS_WAY).await;
        scene.no_leaks();
    }
    relay.slow_down(0);
    scene.let_go().await;
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.no_leaks();
    scene.ends().await;
}

/// Everything you send goes by the list: who comes later has your voice all the same, and
/// what you begin later comes to all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoever_comes_later_hears_you_too_and_gets_nothing_else() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let dan = Listener::joins(scene.channel, "Dan").await.unwrap();
    let since = Instant::now();
    assert!(
        dan.heard.comes(since, false).await.is_some(),
        "by LiveKit's word alone"
    );
    scene.listeners.push(dan);
    let down = scene.hold().await;
    assert!(scene.heard("Bo").comes(down, true).await.is_some());
    scene.let_go().await;
    // Done with it: the second track goes, and there's still a list.
    assert_eq!(scene.second_tracks(), 1);
    scene.choose(&[]).await;
    scene.is(AsideWay::Off).await;
    let mut looks = tokio::time::interval(Duration::from_millis(5));
    let gone = async {
        while scene.second_tracks() > 0 {
            looks.tick().await;
        }
    };
    let gone = tokio::time::timeout(Duration::from_secs(1), gone).await;
    assert!(gone.is_ok(), "at once");
    let fay = Listener::joins(scene.channel, "Fay").await.unwrap();
    assert!(fay.heard.comes(Instant::now(), false).await.is_some());
    scene.listeners.push(fay);
    scene.no_leaks();
    scene.ends().await;
}

/// Someone who isn't told that it's for them doesn't hear it, whatever LiveKit would hand
/// them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_app_plays_it_only_while_its_said_to_be_for_you() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo", "Cem"]).await;
    let me = name(&scene.you);
    let cem = &scene.listeners[1].placed.call;
    let (cem, room) = (cem.for_you.clone(), cem.room.clone());
    let told = |is: bool| cem.set(&room, is.then(|| me.clone()).into_iter().collect());
    told(false);
    let down = scene.hold().await;
    assert!(scene.heard("Bo").comes(down, true).await.is_some());
    tokio::time::sleep(ON_ITS_WAY).await;
    assert_eq!(scene.heard("Cem").words(down), 0, "not told");
    told(true);
    assert!(scene.heard("Cem").comes(down, true).await.is_some(), "told");
    told(false);
    tokio::time::sleep(ON_ITS_WAY).await;
    let from = Instant::now();
    tokio::time::sleep(ON_ITS_WAY).await;
    assert_eq!(scene.heard("Cem").words(from), 0, "and not any more");
    // Chosen again within a moment.
    for _ in 0..10 {
        told(true);
        tokio::time::sleep(Duration::from_millis(20)).await;
        told(false);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    told(true);
    let from = Instant::now() + ON_ITS_WAY;
    assert!(scene.heard("Cem").comes(from, true).await.is_some());
    scene.ends().await;
}

/// The list is made anew, the second track too after a full one, and you go on talking with
/// the key still down.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_reconnect_with_the_key_down_they_hear_you_again() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    for how in [
        SimulateScenario::SignalReconnect,
        SimulateScenario::FullReconnect,
    ] {
        let down = scene.hold().await;
        scene.is(AsideWay::Open).await;
        assert!(scene.heard("Bo").comes(down, true).await.is_some());
        let room = scene.you.call.room.clone();
        room.simulate_scenario(how).await.unwrap();
        let down = Instant::now();
        scene.is(AsideWay::GettingReady).await;
        scene.is(AsideWay::Open).await;
        let since = Instant::now();
        assert!(
            scene.heard("Bo").comes(since, true).await.is_some(),
            "{how:?}"
        );
        eprintln!("{how:?}: he hears you again after {:?}", since - down);
        let up = scene.let_go().await;
        for (who, heard) in scene.all() {
            assert!(
                heard.comes(up + AGAIN, false).await.is_some(),
                "{who} again"
            );
        }
        tokio::time::sleep(ON_ITS_WAY).await;
    }
    scene.no_leaks();
    scene.ends().await;
}

/// Your own mute has nothing to do with it: they hear you, and the room doesn't after.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn muted_you_can_talk_aside_and_are_muted_after() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.you.call.apply(CallControls {
        send: false,
        deafened: false,
        noise_suppression: NoiseSuppression::Off,
        even_voices: false,
        quieter_shares: false,
        voice_places: false,
    });
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let down = scene.hold().await;
    let came = scene.heard("Bo").comes(down, true).await;
    let late = came.expect("he hears you") - down;
    let up = scene.let_go().await;
    // What was said before you let go still comes, as late as the rest.
    let rest = late + ON_ITS_WAY;
    tokio::time::sleep(rest).await;
    for (who, heard) in scene.all() {
        assert_eq!(heard.first(down, |tone| tone == TO_ALL), None, "{who}");
        let after = heard.first(up + rest, |_| true);
        assert_eq!(after, None, "{who}: he heard you after {late:?}");
    }
    eprintln!("he heard you after {late:?}");
    scene.no_leaks();
    scene.ends().await;
}

/// The SDK says what it does with a track of yours by its source alone, which both have.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bringing_the_microphone_back_leaves_the_second_track_alone_and_shut_off_from_it() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let seconds = |scene: &Scene| -> Vec<TrackSid> {
        let mine = scene.you.call.room.local_participant().track_publications();
        let mine = mine.into_values().filter(asides::is_ours);
        mine.map(|publication| publication.sid()).collect()
    };
    let before = seconds(&scene);
    let down = scene.hold().await;
    assert!(scene.heard("Bo").comes(down, true).await.is_some());
    for sid in scene.you.sids(TrackSource::Microphone) {
        if !before.contains(&sid) {
            let me = scene.you.call.room.local_participant();
            me.unpublish_track(&sid).await.unwrap();
        }
    }
    scene.you.call.bring_microphone_back();
    scene
        .you
        .wait(|you| you.sids(TrackSource::Microphone).len() == 2)
        .await;
    let since = Instant::now();
    assert!(
        scene.heard("Bo").comes(since, true).await.is_some(),
        "goes on"
    );
    let up = scene.let_go().await;
    for (who, heard) in scene.all() {
        assert!(
            heard.comes(up + AGAIN, false).await.is_some(),
            "{who} again"
        );
    }
    assert_eq!(seconds(&scene), before);
    scene.no_leaks();
    scene.ends().await;
}

/// The media server lets you speak no more: it takes both out, and so does the app.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_may_not_speak_any_more_doesnt_talk_aside_either() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let down = scene.hold().await;
    assert!(scene.heard("Bo").comes(down, true).await.is_some());
    scene.you.may_send(&[]).await;
    scene.is(AsideWay::Off).await;
    tokio::time::sleep(ON_ITS_WAY).await;
    let from = Instant::now();
    tokio::time::sleep(ON_ITS_WAY).await;
    for (who, heard) in scene.all() {
        assert_eq!(heard.first(from, |_| true), None, "{who} hears nothing");
    }
    scene.you.may_send(&[MediaSource::Microphone]).await;
    scene.is(AsideWay::Open).await;
    let since = Instant::now();
    assert!(
        scene.heard("Bo").comes(since, true).await.is_some(),
        "allowed again"
    );
    scene.no_leaks();
    scene.ends().await;
}

/// Two reconnects so close together that upstream's SDK sends your ordinary microphone over a
/// connection where it never announced it. LiveKit gives that one the place of the next.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_two_reconnects_in_a_row_they_hear_you_and_so_does_the_room_after() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let room = scene.you.call.room.clone();
    for after in [0, 1, 2, 2, 3, 5] {
        let mut happens = room.subscribe();
        room.simulate_scenario(SimulateScenario::FullReconnect)
            .await
            .unwrap();
        let back = async { while !matches!(happens.recv().await, Some(RoomEvent::Reconnected)) {} };
        tokio::time::timeout(T, back).await.unwrap();
        tokio::time::sleep(Duration::from_millis(after)).await;
        // One may be under way.
        let _ = room
            .simulate_scenario(SimulateScenario::FullReconnect)
            .await;
        tokio::time::sleep(ON_ITS_WAY).await;
        let down = scene.hold().await;
        let hears = scene.heard("Bo").comes(down, true).await;
        assert!(
            hears.is_some(),
            "{after} ms: {:?}",
            scene.listeners[0].gets().await
        );
        let up = scene.let_go().await;
        for (who, heard) in scene.all() {
            let again = heard.comes(up + AGAIN, false).await;
            assert!(again.is_some(), "{who} again, {after} ms");
        }
    }
    scene.no_leaks();
    scene.ends().await;
}

/// The same, and you share a window with its sound before anyone finds that your microphone
/// isn't received. It must not end up in the place of that sound: the media server would say
/// that it receives it, and the room would never hear you again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_two_reconnects_and_a_share_the_room_hears_you_when_you_let_go() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let mut scene = Scene::begins(Some(&relay.url)).await.unwrap();
    publish_across_a_reconnect(&scene.you, &relay, std::future::ready(())).await;
    let you = &scene.you.call;
    you.share(ShareSlot::First, WINDOW, true).await.unwrap();
    you.share_sound(true, 0);
    let shared = |you: &Placed| !you.sids(TrackSource::ScreenshareAudio).is_empty();
    scene.you.wait(shared).await;
    let (keeper, _said) = keep(&scene.you);
    scene.choose(&["Bo"]).await;
    let down = scene.hold().await;
    let hears = scene.heard("Bo").comes(down, true).await;
    assert!(hears.is_some(), "{:?}", scene.listeners[0].gets().await);
    let up = scene.let_go().await;
    for (who, heard) in scene.all() {
        let again = heard.comes(up + AGAIN, false).await;
        assert!(again.is_some(), "{who} again");
    }
    scene.no_leaks();
    keeper.abort();
    scene.ends().await;
}

/// The media server was never told of your microphone in this connection: it gives it the
/// place of the next sound it's told of, and that one the place of the one after. What's
/// for a few must not end up where all may have it, be that a share's sound or the
/// microphone once it's brought back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_a_microphone_never_announced_what_you_say_aside_takes_nobody_elses_place() {
    for shares in [true, false] {
        let Some(relay) = Relay::start().await else {
            return;
        };
        let mut scene = Scene::begins(Some(&relay.url)).await.unwrap();
        send_it_unasked(&scene.you, &relay).await;
        let (keeper, _said) = keep(&scene.you);
        scene.choose(&["Bo"]).await;
        scene.is(AsideWay::Ready).await;
        let mut heard = Vec::new();
        for next in [true, false] {
            let down = scene.hold().await;
            scene.is(AsideWay::Open).await;
            let open = Instant::now();
            tokio::time::sleep(ON_ITS_WAY).await;
            heard.push(scene.bo_hears(down, open).await);
            scene.let_go().await;
            scene.is(AsideWay::Ready).await;
            tokio::time::sleep(ON_ITS_WAY).await;
            match next {
                true if shares => scene.share().await,
                true => {
                    scene.lose_the_microphone().await;
                    let is = |you: &Placed| you.sids(TrackSource::Microphone).len() == 2;
                    scene.you.wait(is).await;
                }
                false => {}
            }
        }
        scene.no_leaks();
        soon_enough(&heard);
        let since = Instant::now();
        for (who, heard) in scene.all() {
            assert!(heard.comes(since, false).await.is_some(), "{who}");
        }
        keeper.abort();
        scene.ends().await;
    }
}

/// One that sends its first packet only during the trial can't take the place then: the
/// media server gives places by what it's offered, before anything of it comes. So a
/// microphone it was never told of has one already, and a sound it was offered and that
/// never came leaves none that what's for a few could get.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sounds_that_were_never_sent_leave_no_place_to_take() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let mut scene = Scene::begins(Some(&relay.url)).await.unwrap();
    scene.mute(true);
    scene.said.now.store(STOPPED, Ordering::SeqCst);
    send_it_unasked(&scene.you, &relay).await;
    scene
        .you
        .call
        .share(ShareSlot::First, WINDOW, true)
        .await
        .unwrap();
    drop((scene.you.call.own_sound).offer(Some(Arc::new(NoSound))));
    scene.share_sound().await;
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.choose(&["Bo"]).await;
    scene.you.wait(|you| second_tracks(you) == 1).await;
    let room = &scene.you.call.room;
    let stats = crate::reception::numbers_of(room).await.unwrap();
    let mut others = 0;
    for one in room.local_participant().track_publications().into_values() {
        if let Some(LocalTrack::Audio(track)) = one.track()
            && !asides::is_ours(&one)
        {
            let numbers = Numbers::of(&stats, &track.rtc_track().id());
            assert!(numbers.offered && numbers.reported.is_none(), "{numbers:?}");
            others += 1;
        }
    }
    assert_eq!(others, 2);
    scene.mute(false);
    scene.said.is_for_all();
    let mut heard = Vec::new();
    for _ in 0..2 {
        scene.is(AsideWay::Ready).await;
        let down = scene.hold().await;
        scene.is(AsideWay::Open).await;
        let open = Instant::now();
        tokio::time::sleep(ON_ITS_WAY).await;
        heard.push(scene.bo_hears(down, open).await);
        scene.let_go().await;
        tokio::time::sleep(ON_ITS_WAY).await;
    }
    scene.no_leaks();
    soon_enough(&heard);
    scene.ends().await;
}

/// What a share gives that's silent: not even silence.
struct NoSound;

impl SoundSource for NoSound {
    fn start(&self, out: SoundOut) -> Result<Capture, CaptureError> {
        Ok(Capture::new(out))
    }
}

/// Someone chosen whose app doesn't ask for the track is waited for before you're told that
/// you can talk, not once you do: all you say would come that late.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whoever_doesnt_take_it_isnt_waited_for_once_you_talk() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let bo = scene.names()[0].1.clone();
    scene.wish.to = BTreeSet::from([bo]);
    scene.wish.may_talk = true;
    scene.follow_seats();
    scene.tell();
    scene.is(AsideWay::Ready).await;
    let down = scene.hold().await;
    scene.is(AsideWay::Open).await;
    let opened = down.elapsed();
    assert!(opened < Duration::from_millis(500), "{opened:?}");
    let me = name(&scene.you);
    let bo = &scene.listeners[0].placed.call;
    bo.hear_asides([me].into());
    let heard = scene.heard("Bo").comes(down, true).await;
    assert!(heard.is_some(), "whoever comes late gets the rest");
    scene.let_go().await;
    scene.no_leaks();
    scene.ends().await;
}

/// The microphone has the place of what's for a few, and a share's sound comes before that's
/// found out. As the second track goes, so does its place: the room is to hear you still.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_that_comes_during_the_trial_doesnt_cost_the_room_your_voice() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let mut scene = Scene::begins(Some(&relay.url)).await.unwrap();
    send_it_unasked(&scene.you, &relay).await;
    let (keeper, _said) = keep(&scene.you);
    scene.choose(&["Bo"]).await;
    scene.you.wait(|you| second_tracks(you) == 1).await;
    scene.share().await;
    scene.is(AsideWay::Ready).await;
    tokio::time::sleep(ON_ITS_WAY).await;
    let since = Instant::now();
    for (who, heard) in scene.all() {
        assert!(heard.comes(since, false).await.is_some(), "{who}");
    }
    let down = scene.hold().await;
    assert!(scene.heard("Bo").comes(down, true).await.is_some());
    scene.let_go().await;
    scene.no_leaks();
    keeper.abort();
    scene.ends().await;
}

/// The same, and the microphone goes just after it was given the place: then the place is
/// gone too by when what's for a few arrives, which gets that of your share's sound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_its_place_gone_what_you_say_aside_takes_nobody_elses_place() {
    let Some(relay) = Relay::start().await else {
        return;
    };
    let mut scene = Scene::begins(Some(&relay.url)).await.unwrap();
    send_it_unasked(&scene.you, &relay).await;
    scene
        .you
        .call
        .share(ShareSlot::First, WINDOW, true)
        .await
        .unwrap();
    // The media server knows of what's announced from here on, and the call isn't told yet.
    relay.hold_announced(0);
    scene.choose(&["Bo"]).await;
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.take_the_microphone_out().await;
    tokio::time::sleep(ON_ITS_WAY).await;
    let let_go_on = async {
        tokio::time::sleep(ON_ITS_WAY).await;
        relay.let_announced(1);
        tokio::time::sleep(ON_ITS_WAY).await;
        relay.let_announced(usize::MAX);
    };
    tokio::join!(scene.share_sound(), let_go_on);
    let (keeper, _said) = keep(&scene.you);
    let mut heard = Vec::new();
    for _ in 0..2 {
        let down = scene.hold().await;
        scene.is(AsideWay::Open).await;
        let open = Instant::now();
        tokio::time::sleep(ON_ITS_WAY).await;
        heard.push(scene.bo_hears(down, open).await);
        scene.let_go().await;
        scene.is(AsideWay::Ready).await;
        tokio::time::sleep(ON_ITS_WAY).await;
    }
    scene.no_leaks();
    soon_enough(&heard);
    keeper.abort();
    scene.ends().await;
}

/// Deafened while you talk to them, and no more once you choose them again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_was_deafened_when_you_chose_someone_else_hears_you_the_next_time() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo", "Cem"]).await;
    let down = scene.hold().await;
    assert!(scene.heard("Cem").comes(down, true).await.is_some());
    scene.listeners[1].deafen(true);
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.choose(&["Bo"]).await;
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.listeners[1].deafen(false);
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.choose(&["Bo", "Cem"]).await;
    let from = Instant::now();
    let hears = scene.heard("Cem").comes(from, true).await;
    assert!(hears.is_some(), "{:?}", scene.listeners[1].gets().await);
    scene.no_leaks();
    scene.ends().await;
}

/// A changed app keeps its usual microphone from someone. Theirs can say that they don't
/// hear it, and nothing more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_is_kept_from_hearing_you_is_told_so() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let me = name(&scene.you);
    let you = scene.you.call.room.local_participant();
    let only = |who: &Listener| ParticipantTrackPermission {
        participant_identity: who.name.clone().into(),
        allow_all: true,
        allowed_track_sids: Vec::new(),
    };
    let bo = only(&scene.listeners[0]);
    (you.set_track_subscription_permissions(false, vec![bo])
        .await)
        .unwrap();
    let cem = &mut scene.listeners[1].placed;
    let unheard = |event| match event {
        CallEvent::Unheard(who) => Some(who),
        _ => None,
    };
    assert_eq!(cem.hears(unheard).await, [me.as_str()]);
    (you.set_track_subscription_permissions(true, Vec::new())
        .await)
        .unwrap();
    assert!(cem.hears(unheard).await.is_empty());
    let bo = &mut scene.listeners[0].placed.heard;
    while let Ok(event) = bo.try_recv() {
        assert!(unheard(event).is_none(), "he heard you all along");
    }
    // Deafened, it's Cem's own doing.
    let voice = async |cem: &Listener| unheard::voices(&cem.placed.call.room).await[&me];
    let cem = &scene.listeners[1];
    assert!(matches!(voice(cem).await, unheard::Voice::Here(_)));
    cem.deafen(true);
    assert_eq!(voice(cem).await, unheard::Voice::Muted);
    scene.ends().await;
}
