//! Two devices in this process, connected directly over this computer's own network, and
//! a stand-in for the media server's copy of the voice: a second connection between them.
//! No media server and no sound card: what is played is what libwebrtc's mixer gets.
//! With a real media server: tests/direct.rs.

#[path = "../../tests/support/wire.rs"]
mod wire;

use std::sync::atomic::AtomicBool;

use livekit::rtc_engine::lk_runtime::LkRuntime;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::data_channel::DataChannelInit;
use livekit::webrtc::media_stream_track::MediaStreamTrack;
use livekit::webrtc::native::playout_processing::OnlyProcessed;
use livekit::webrtc::peer_connection::{AnswerOptions, OfferOptions, PeerConnection};
use livekit::webrtc::peer_connection_factory::RtcConfiguration;
use livekit::webrtc::stats::RtcStats;
use tokio::sync::mpsc;
use yapp_client_core::call::PersonVolumes;

use super::*;
use crate::call::reconnect_tests::{Turn, turn};
use crate::gate::Gated;
use crate::headless::{self, Headless, Pace, SAMPLE_RATE};
use wire::Wire;

/// How long anything may take. A change of ways waits for a steady connection, and beside
/// tests that keep every core busy (the noise models') there may be none until they're done.
const T: Duration = Duration::from_secs(90);
/// Louder than this is the tone, which is at 8000: not noise, nor the start of a fade.
const LOUD: u16 = 1_000;
const TRY: DirectTry = DirectTry(1);
const WITHOUT_ROOM: Duration = Duration::from_secs(2);
/// Longer than the pause a change waits for, on both ways.
const PAUSE: Duration = Duration::from_millis(400);
const FOR_THEM: Duration = Duration::from_millis(500);
/// In a change both ways are heard for so many rounds of the mixer at most: one fades in,
/// and the other out, in the same round or, if it was asked first, in the next.
const OVERLAP: usize = 2;

/// A way that brings nothing while the other does is left by itself after 15 rounds
/// (`switch::UNMATCHED`), counted from when it has died away.
const APART: usize = 20;
/// So many rounds round a change a silence may come from it: half a second, where a change itself
/// takes [`OVERLAP`].
const NEAR: usize = 50;

/// A frame, before its gate and after it.
#[derive(Debug, Clone, Copy)]
struct Played {
    way: Way,
    /// It came with her voice in it, loud enough to be loud in the middle of a fade, too.
    came: bool,
    /// Its way is the one to be heard.
    on: bool,
    /// The mixer got her voice in it.
    loud: bool,
}

/// Ada, who says a steady tone, and bob, who hears her.
struct Call {
    /// She pauses for breath.
    pauses: Arc<AtomicBool>,
    _turn: Turn,
    ada: Direct,
    bob: Direct,
    /// Ada's track in the media server's room.
    ada_track: LocalAudioTrack,
    /// What bob's speakers get of ada.
    played: Arc<Mutex<Vec<Played>>>,
    ada_news: mpsc::UnboundedReceiver<CallEvent>,
    bob_news: mpsc::UnboundedReceiver<CallEvent>,
    wire: Wire,
    talking: JoinHandle<()>,
    relay: [PeerConnection; 2],
    /// Held as the room holds it: its gate goes with it.
    _relayed: RtcAudioTrack,
}

/// `from`'s addresses, passed on to `to`.
fn trickle(from: &PeerConnection, to: &PeerConnection) {
    let to = to.clone();
    let (tx, mut found) = mpsc::unbounded_channel();
    from.on_ice_candidate(Some(Box::new(move |c| drop(tx.send(c)))));
    tokio::spawn(async move {
        // Once both know each other.
        while to.current_remote_description().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        while let Some(candidate) = found.recv().await {
            let _ = to.add_ice_candidate(candidate).await;
        }
    });
}

/// Sends `track` over a connection of its own, and gives back what arrives.
async fn relayed(track: &LocalAudioTrack) -> (RtcAudioTrack, [PeerConnection; 2]) {
    let runtime = LkRuntime::instance();
    let peer = || {
        let factory = runtime.pc_factory();
        factory
            .create_peer_connection(RtcConfiguration::default())
            .unwrap()
    };
    let (from, to) = (peer(), peer());
    trickle(&from, &to);
    trickle(&to, &from);
    let (tx, mut tracks) = mpsc::unbounded_channel();
    to.on_track(Some(Box::new(move |event| drop(tx.send(event.track)))));
    from.add_track(track.rtc_track().into(), &["room"]).unwrap();
    let offer = from.create_offer(OfferOptions::default()).await.unwrap();
    from.set_local_description(offer.clone()).await.unwrap();
    to.set_remote_description(offer).await.unwrap();
    let answer = to.create_answer(AnswerOptions::default()).await.unwrap();
    to.set_local_description(answer.clone()).await.unwrap();
    from.set_remote_description(answer).await.unwrap();
    let arrived = tokio::time::timeout(T, tracks.recv()).await.unwrap();
    let Some(MediaStreamTrack::Audio(track)) = arrived else {
        panic!("a voice arrives");
    };
    (track, [from, to])
}

fn beside(source: &NativeAudioSource) -> (Beside, mpsc::UnboundedReceiver<CallEvent>) {
    let (events, news) = CallEvents::channel();
    let source = RtcAudioSource::Native(source.clone());
    let beside = Beside {
        source,
        voices: Arc::default(),
        own_volumes: Arc::new(OwnVolumes::new(false, PersonVolumes::new())),
        hear: None,
        set_chain: None,
        events,
        patience: Patience {
            without_room: WITHOUT_ROOM,
            for_them: FOR_THEM,
        },
    };
    (beside, news)
}

fn side(source: &NativeAudioSource) -> (Direct, mpsc::UnboundedReceiver<CallEvent>) {
    let (beside, news) = beside(source);
    let direct = Direct::new(beside);
    direct.send(true);
    (direct, news)
}

impl Call {
    /// Bob hears ada through the media server.
    async fn new() -> Call {
        let turn = turn().await;
        let microphone =
            || NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 0);
        let (hers, his) = (microphone(), microphone());
        let ((ada, ada_news), (bob, bob_news)) = (side(&hers), side(&his));
        let ada_track =
            LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Native(hers.clone()));
        let pauses = Arc::new(AtomicBool::new(false));
        let says = {
            let (tone, pauses) = (Headless::tone(440.0), pauses.clone());
            Arc::new(
                move |n, frame: &mut [i16]| match pauses.load(Ordering::SeqCst) {
                    true => frame.fill(0),
                    false => tone(n, frame),
                },
            )
        };
        // As a microphone does: on a busy machine she's late, and still says all of it. From a
        // queue that has run dry, silence would be sent in between.
        let talking = headless::speak(hers, says, Pace::Live, Gated::passing());
        let (track, relay) = relayed(&ada_track).await;
        ada.joined("bob");
        bob.joined("ada");
        bob.relayed("ada", &track, bob.0.call.own_volumes.plays_at("ada"));
        let played = Arc::new(Mutex::new(Vec::new()));
        bob.tap("ada", {
            let played = played.clone();
            Arc::new(move |way, came, on, left| {
                let (came, loud) = (came > 2 * LOUD, left > LOUD);
                let frame = Played {
                    way,
                    came,
                    on,
                    loud,
                };
                played.lock().unwrap().push(frame);
            })
        });
        let call = Call {
            pauses,
            _turn: turn,
            ada,
            bob,
            ada_track,
            played,
            ada_news,
            bob_news,
            wire: Wire::default(),
            talking,
            relay,
            _relayed: track,
        };
        call.plays(Way::Relay).await;
        call
    }

    /// They connect directly.
    async fn connect(&mut self) {
        self.connect_on(&tokio::runtime::Handle::current()).await;
    }

    /// They connect directly, and bob's app watches the connection on `his` runtime.
    async fn connect_on(&mut self, his: &tokio::runtime::Handle) {
        let offer = self.ada.offer(TRY, "bob").await.unwrap();
        let offer = self.wire.plug(0, &offer);
        let bob = self.bob.clone();
        let answer = his.spawn(async move { bob.answer(TRY, "ada", offer).await });
        let answer = answer.await.unwrap().unwrap();
        let answer = self.wire.plug(1, &answer);
        self.ada.accept(TRY, answer).await.unwrap();
        works(&mut self.bob_news).await;
        works(&mut self.ada_news).await;
    }

    async fn connected() -> Call {
        let mut call = Call::new().await;
        call.connect().await;
        call
    }

    /// Waits until bob's speakers get her by `way`, and by that one only, without a pause
    /// in what she says.
    async fn plays(&self, way: Way) {
        let heard = self.heard(|round| {
            // The one it's played by brings something, and the other nothing.
            round.iter().any(|p| p.loud) && round.iter().all(|p| p.loud == (p.way == way))
        });
        match way {
            Way::Relay => heard.await,
            Way::Direct => self.asking(heard).await,
        }
    }

    /// Waits for `heard`, which needs the direct way. On a busy machine the beats may stop for
    /// a moment: the app asks again then, too.
    async fn asking(&self, heard: impl Future<Output = ()>) {
        let asks = async {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                self.bob.listen(TRY, true);
            }
        };
        tokio::select! {
            () = heard => {}
            () = asks => {}
        }
    }

    /// Bob asks to hear her directly, and does.
    async fn goes_direct(&self) {
        self.bob.listen(TRY, true);
        self.pausing(self.plays(Way::Direct)).await;
    }

    /// Waits for `heard` while she pauses now and then, as people do: with no pause at all a
    /// change to the direct way needs 3 s in which the beats never stop, which a busy machine
    /// may not have in a while. Not before measuring a silence: the pause may still be on its
    /// way through the media server.
    async fn pausing(&self, heard: impl Future<Output = ()>) {
        let pauses = async {
            loop {
                self.pauses.store(true, Ordering::SeqCst);
                tokio::time::sleep(PAUSE).await;
                self.pauses.store(false, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        };
        tokio::select! {
            () = heard => {}
            () = pauses => {}
        }
        self.pauses.store(false, Ordering::SeqCst);
    }

    /// Whether anything of ada's microphone goes out on the direct way.
    fn sends_directly(&self) -> bool {
        let state = self.ada.lock();
        state.current.as_ref().unwrap().path.ours().is_enabled()
    }

    /// Only where nothing can be heard from then on. A silence that the relay soon ends, as it
    /// does when the direct way falls silent, may be over before this has seen it.
    async fn is_silent(&self) {
        self.heard(|round| round.iter().all(|p| !p.loud)).await;
    }

    /// Waits until ten rounds of the mixer in a row are as `is` says.
    async fn heard(&self, is: impl Fn(&[Played]) -> bool) {
        let waited = async {
            loop {
                let rounds = rounds(&self.played.lock().unwrap());
                if rounds.len() > 11 && rounds.iter().rev().skip(1).take(10).all(|r| is(r)) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let waited = tokio::time::timeout(T, waited).await;
        assert!(waited.is_ok(), "{}", self.shown());
    }

    /// The last second of what bob's speakers got ([`shown`]).
    fn shown(&self) -> String {
        let rounds = rounds(&self.played.lock().unwrap());
        let works = self.bob.lock().current.as_ref().map(|live| live.works);
        let last = rounds.len().saturating_sub(100);
        format!("works: {works:?}, {}", shown(&rounds[last..]))
    }

    /// What bob's speakers got since this was last asked. The round that may still be going
    /// on is for the next time: half of it would look like a silence.
    fn since(&self) -> Since {
        let mut played = self.played.lock().unwrap();
        let mut rounds = rounds(&played);
        let going_on = rounds.pop().unwrap_or_default();
        *played = going_on;
        Since(rounds)
    }

    fn end(self) {
        self.talking.abort();
        self.ada.stop();
        self.bob.stop();
        self.relay.iter().for_each(PeerConnection::close);
    }
}

/// What the mixer got, by its rounds: it asks each stream once in each.
fn rounds(played: &[Played]) -> Vec<Vec<Played>> {
    let mut rounds: Vec<Vec<Played>> = Vec::new();
    for &frame in played {
        match rounds.last_mut() {
            Some(round) if round.iter().all(|p| p.way != frame.way) => round.push(frame),
            _ => rounds.push(vec![frame]),
        }
    }
    rounds
}

/// A word for each round: `R` and `D` for her voice, heard by the relay and directly. Small
/// where it came and wasn't let through, with a `!` if it should have been. `-` and `=` where
/// that way brought nothing. How often in a row stands behind it.
fn shown(rounds: &[Vec<Played>]) -> String {
    let word = |p: &Played| match (p.way, p.loud, p.came) {
        (Way::Relay, true, _) => "R",
        (Way::Relay, _, true) if p.on => "r!",
        (Way::Relay, _, true) => "r",
        (Way::Relay, ..) => "-",
        (Way::Direct, true, _) => "D",
        (Way::Direct, _, true) if p.on => "d!",
        (Way::Direct, _, true) => "d",
        (Way::Direct, ..) => "=",
    };
    let words = rounds.iter().map(|r| r.iter().map(word).collect());
    let words: Vec<String> = words.collect();
    let times = |same: &[String]| format!("{}*{}", same[0], same.len());
    let shown: Vec<_> = words.chunk_by(|a, b| a == b).map(times).collect();
    shown.join(" ")
}

/// Whole rounds of the mixer, 10 ms each.
struct Since(Vec<Vec<Played>>);

impl Since {
    /// The most rounds in one silence in which her voice was there to be heard. In the others
    /// neither way brought it: her computer or the network stood still, which no change of
    /// ways can help. One way brings the start and the end of such a hole before the other.
    /// So there, and only there, her voice on the way that isn't on is no loss for as long as
    /// that way may be waited for. What came by the way that is on always is. And far from any
    /// change a packet that came late by the way that's on is no loss of a change either.
    fn lost(&self) -> usize {
        let silent = |round: &[Played]| round.iter().all(|p| !p.loud);
        let changes = self.changes();
        let mut at = 0;
        let runs = self.0.chunk_by(|a, b| silent(a) == silent(b)).map(|run| {
            at += run.len();
            (at - run.len()..at, run)
        });
        let lost = runs.filter(|(_, run)| silent(&run[0])).map(|(at, run)| {
            let near = at.start.saturating_sub(NEAR)..at.end + NEAR;
            let changes = changes.iter().any(|change| near.contains(change));
            let rounds = |is: fn(&[Played]) -> bool| run.iter().filter(|r| is(r)).count();
            let hole = rounds(|round| round.iter().all(|p| !p.came)) > 0;
            let held_back = rounds(|round| round.iter().any(|p| p.came && p.on));
            let there = rounds(|round| round.iter().any(|p| p.came));
            if (hole || !changes) && there - held_back <= APART {
                held_back
            } else {
                there
            }
        });
        lost.max().unwrap_or(0)
    }

    /// The rounds from which on the other way is the one to be heard.
    fn changes(&self) -> Vec<usize> {
        let on = |round: &[Played]| round.iter().find(|p| p.on).map(|p| p.way);
        let ways = self.0.iter().enumerate();
        let ways: Vec<_> = ways.filter_map(|(at, r)| Some((at, on(r)?))).collect();
        let changed = ways.windows(2).filter(|two| two[0].1 != two[1].1);
        changed.map(|two| two[1].0).collect()
    }

    /// The most rounds in which she was heard both ways in one change. On a busy machine the
    /// beats may stop just after a change, and then there's another one right behind it.
    fn double(&self) -> usize {
        let (mut most, mut now) = (0, 0);
        let mut was_on = [None; 2];
        for round in &self.0 {
            for p in round {
                let was = was_on[usize::from(p.way == Way::Direct)].replace(p.on);
                if p.on && was == Some(false) {
                    now = 0;
                }
            }
            now += usize::from(round.iter().filter(|p| p.loud).count() > 1);
            most = most.max(now);
        }
        most
    }

    fn assert_lost_at_most(&self, rounds: usize) {
        let (lost, double) = (self.lost(), self.double());
        assert!(lost <= rounds, "{lost} rounds lost: {}", shown(&self.0));
        assert!(
            double <= OVERLAP,
            "{double} of both in one change: {}",
            shown(&self.0)
        );
    }
}

/// What the tests below take for a loss, and what not.
#[test]
fn a_silence_is_only_a_loss_if_there_was_something_to_hear() {
    // As [`shown`] writes it, with the relay on; and after a change `q` is the relay, which isn't.
    let round = |word: &str| -> Vec<Played> {
        let frame = |way, came, on, loud| Played {
            way,
            came,
            on,
            loud,
        };
        let frames = word.chars().map(|c| match c {
            'R' => frame(Way::Relay, true, true, true),
            'r' => frame(Way::Relay, true, true, false),
            '-' => frame(Way::Relay, false, true, false),
            'q' => frame(Way::Relay, true, false, false),
            'D' => frame(Way::Direct, true, true, true),
            'd' => frame(Way::Direct, true, false, false),
            _ => frame(Way::Direct, false, false, false),
        });
        frames.collect()
    };
    let late = |rounds: usize| format!("Rd -d -d {}qD", "Rd ".repeat(rounds));
    let waited_for = |rounds: usize| format!("Rd -= {}Rd", "-d ".repeat(rounds));
    for (played, lost) in [
        (waited_for(APART).as_str(), 0),
        (waited_for(APART + 1).as_str(), APART + 1),
        ("Rd Rd Rd", 0),
        ("Rd rd Rd", 1),
        // A late packet is the change's fault only near one.
        ("Rd -d Rd", 0),
        ("Rd -d qD", 1),
        ("qD qD -d Rd", 1),
        (late(NEAR).as_str(), 0),
        (late(NEAR - 1).as_str(), 2),
        ("Rd qd qd qD", 2),
        ("Rd r= Rd", 1),
        ("Rd rd Rd rd rd Rd", 2),
        // A hole in what she says, on one way just before the other.
        ("Rd R= -= -= -d Rd", 0),
        ("Rd -d -= -= R= Rd", 0),
        // Something is lost beside it.
        ("Rd rd -= -= Rd", 1),
    ] {
        let since = Since(played.split(' ').map(round).collect());
        assert_eq!(since.lost(), lost, "{played}");
    }
}

/// Two changes right behind each other are two, and a long one is long.
#[test]
fn both_ways_at_once_are_counted_for_each_change() {
    // Heard by the way that's on, and in small by one that fades out.
    let round = |word: &str| -> Vec<Played> {
        let frame = |way, on| Played {
            way,
            came: true,
            on,
            loud: true,
        };
        let silent = |way| Played {
            loud: false,
            ..frame(way, false)
        };
        let frames = word.chars().map(|c| match c {
            'R' => frame(Way::Relay, true),
            'r' => frame(Way::Relay, false),
            '-' => silent(Way::Relay),
            'D' => frame(Way::Direct, true),
            'd' => frame(Way::Direct, false),
            _ => silent(Way::Direct),
        });
        frames.collect()
    };
    for (played, double) in [
        ("R= R= R=", 0),
        ("R= RD rD -D", 2),
        ("=R Dr D-", 1),
        // There, and at once back again.
        ("R= RD rD Rd R=", 2),
        ("R= RD rD rD -D", 3),
        ("-D Rd Rd Rd R=", 3),
        ("R= RD rD -D Rd Rd Rd R=", 3),
    ] {
        let since = Since(played.split(' ').map(round).collect());
        assert_eq!(since.double(), double, "{played}");
    }
}

async fn news(from: &mut mpsc::UnboundedReceiver<CallEvent>) -> DirectNews {
    match tokio::time::timeout(T, from.recv()).await.unwrap().unwrap() {
        CallEvent::Direct(TRY, news) => news,
        other => panic!("{other:?}"),
    }
}

/// Waits until a connection works. A busy machine may take longer than it should, which is
/// said first; but it isn't given up.
async fn works(of: &mut mpsc::UnboundedReceiver<CallEvent>) {
    loop {
        match news(of).await {
            DirectNews::Works => return,
            DirectNews::Quiet => {}
            DirectNews::Over => panic!("it was given up"),
        }
    }
}

/// What was said of a connection and not read yet.
fn waiting(of: &mut mpsc::UnboundedReceiver<CallEvent>) -> Vec<DirectNews> {
    let came = std::iter::from_fn(|| of.try_recv().ok());
    came.map(|event| match event {
        CallEvent::Direct(TRY, news) => news,
        other => panic!("{other:?}"),
    })
    .collect()
}

/// Holds the only thread of `app`, until what comes back is dropped.
async fn stands_still(app: &tokio::runtime::Runtime) -> std::sync::mpsc::Sender<()> {
    let (stands, still) = tokio::sync::oneshot::channel();
    let (goes_on, waits) = std::sync::mpsc::channel();
    app.spawn(async move {
        stands.send(()).unwrap();
        let _ = waits.recv();
    });
    still.await.unwrap();
    goes_on
}

/// Waits for the end of a connection, whatever came before it.
async fn over(of: &mut mpsc::UnboundedReceiver<CallEvent>) {
    while news(of).await != DirectNews::Over {}
}

/// On a computer or a network that stalls again and again, the two reach each other long
/// before the beats come steadily. Ada's end is in the test's hands here, with her beats.
#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_stalls_from_the_start_isnt_given_up() {
    let microphone = || NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let (bob, mut bob_news) = side(&microphone());
    bob.joined("ada");
    let voice = bob.0.call.voices.voice("bob", Arc::new(AtomicU8::new(100)));
    let gate = Gate::new(Arc::default(), Way::Direct, Box::new(voice));
    let ada = Path::new(
        RtcAudioSource::Native(microphone()),
        false,
        true,
        gate,
        None,
    )
    .unwrap();
    let offer = ada.offer(|| ()).await.unwrap();
    let answer = bob.answer(TRY, "ada", offer).await.unwrap();
    ada.accept(&answer, &Mutex::default()).await.unwrap();

    let beats = async |every: Duration| -> () {
        loop {
            ada.beat();
            tokio::time::sleep(every).await;
        }
    };
    // Each comes long after the one before has stopped counting.
    tokio::select! {
        first = news(&mut bob_news) => assert_eq!(first, DirectNews::Quiet),
        () = beats(Duration::from_millis(200)) => {}
    }
    tokio::select! {
        () = works(&mut bob_news) => {}
        () = beats(Duration::from_millis(20)) => {}
    }
    bob.stop();
}

/// The plan's checks before building on it: a second track of the same microphone sends
/// while the first is muted, and what comes to a connection of our own is played by the
/// same mixer as the room's.
#[tokio::test(flavor = "multi_thread")]
async fn a_track_of_its_own_goes_on_while_the_rooms_is_muted_and_the_other_way_round() {
    let call = Call::connected().await;
    call.ada_track.mute();
    call.is_silent().await;
    call.goes_direct().await;

    call.ada_track.unmute();
    call.ada.send(false);
    // The relay takes over from a direct way that fell silent, so that's what stays.
    let by_the_relay_only = |p: &Played| p.came == (p.way == Way::Relay);
    call.heard(|round| round.iter().all(by_the_relay_only))
        .await;
    call.bob.listen(TRY, false);
    call.plays(Way::Relay).await;
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn going_direct_and_back_is_never_silent_and_overlaps_for_20_ms_at_most() {
    let call = Call::connected().await;
    call.since();
    for (directly, way) in [(true, Way::Direct), (false, Way::Relay)] {
        call.bob.listen(TRY, directly);
        call.plays(way).await;
        call.since().assert_lost_at_most(0);
    }
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_cut_in_mid_sentence_gives_way_to_the_relay_and_comes_back() {
    let mut call = Call::connected().await;
    call.bob.listen(TRY, true);
    call.plays(Way::Direct).await;
    call.since();
    let cut = Instant::now();
    call.wire.cut(true);
    assert_eq!(news(&mut call.bob_news).await, DirectNews::Quiet);
    let noticed = cut.elapsed();
    call.plays(Way::Relay).await;
    let since = call.since();
    eprintln!(
        "cut: noticed after {noticed:?}, {} rounds lost: {}",
        since.lost(),
        shown(&since.0)
    );
    since.assert_lost_at_most(10);

    call.wire.cut(false);
    assert_eq!(news(&mut call.bob_news).await, DirectNews::Works);
    call.plays(Way::Relay).await;
    call.goes_direct().await;
    call.end();
}

/// On a busy computer the app may come late to everything, and the sound plays on. Whoever
/// listens hears no more of that than the cut itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_is_bridged_as_fast_while_the_app_stands_still() {
    let his = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let mut call = Call::new().await;
    call.connect_on(his.handle()).await;
    call.bob.listen(TRY, true);
    call.plays(Way::Direct).await;
    // The beats stop for a moment, as they may on a busy computer: what's said of it waits.
    call.wire.cut(true);
    tokio::time::sleep(Duration::from_millis(100)).await;
    call.wire.cut(false);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut before = Vec::new();
    let goes_on = loop {
        call.bob.listen(TRY, true);
        call.plays(Way::Direct).await;
        let goes_on = stands_still(&his).await;
        // Once it's been quiet, the relay may play until the app asks again. So it's only cut
        // when no news came since the last look, and it played directly.
        let waited = waiting(&mut call.bob_news);
        if waited.is_empty() {
            break goes_on;
        }
        drop(goes_on);
        if waited.last() != Some(&DirectNews::Works) {
            works(&mut call.bob_news).await;
        }
        before.push(waited);
    };
    call.since();
    call.wire.cut(true);
    call.plays(Way::Relay).await;
    let since = call.since();
    let knows = waiting(&mut call.bob_news);
    let rounds = format!("{} rounds lost: {}", since.lost(), shown(&since.0));
    eprintln!("cut: {rounds}; news before it: {before:?}");
    assert!(
        knows.is_empty(),
        "the app stands still and knows of it: {knows:?}; before it: {before:?}; {rounds}"
    );
    since.assert_lost_at_most(10);
    // It hears of it once it goes on.
    drop(goes_on);
    assert_eq!(news(&mut call.bob_news).await, DirectNews::Quiet);
    // Once: what it hears next is that it works again.
    call.wire.cut(false);
    assert_eq!(news(&mut call.bob_news).await, DirectNews::Works);
    call.end();
    his.shutdown_background();
}

#[tokio::test(flavor = "multi_thread")]
async fn one_side_ending_it_leaves_the_other_no_gap() {
    let mut call = Call::connected().await;
    call.bob.listen(TRY, true);
    call.plays(Way::Direct).await;
    call.since();
    call.ada.close();
    over(&mut call.bob_news).await;
    call.plays(Way::Relay).await;
    call.since().assert_lost_at_most(0);
    // It's over: there's nothing to listen to.
    call.bob.listen(TRY, true);
    call.plays(Way::Relay).await;
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_heard_directly_of_who_isnt_in_the_room() {
    let mut call = Call::connected().await;
    call.goes_direct().await;
    // The media server goes on for the test's sake: only the direct way may stop here.
    call.ada_track.mute();
    call.bob.gone("ada");
    over(&mut call.bob_news).await;
    call.is_silent().await;
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_room_connects_again_the_direct_way_goes_on() {
    let mut call = Call::connected().await;
    call.goes_direct().await;
    call.bob.reconnecting();
    call.bob.gone("ada");
    call.goes_direct().await;
    call.bob.reconnected(&[Present {
        identity: "ada".into(),
        microphone: true,
    }]);
    call.goes_direct().await;
    // Back without her: she may not be heard any more.
    call.ada_track.mute();
    call.bob.reconnecting();
    call.bob.reconnected(&[]);
    over(&mut call.bob_news).await;
    call.is_silent().await;
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn deafened_or_silenced_nothing_comes_or_goes_directly() {
    let mut call = Call::connected().await;
    call.goes_direct().await;
    call.bob.deafen(true);
    // Both ways bring her, and the direct one is on: it's the one that isn't let through. What
    // the relay brings is the room's to silence, and it's heard here if the beats stop.
    let nothing_of_both =
        |round: &[Played]| round.len() == 2 && round.iter().all(|p| p.came && !p.loud);
    call.pausing(call.asking(call.heard(nothing_of_both))).await;
    call.bob.deafen(false);
    call.goes_direct().await;

    call.ada_track.mute();
    call.ada.may_speak(false);
    // Unmuting doesn't bring it back, on what is left of it either.
    call.ada.send(true);
    over(&mut call.ada_news).await;
    over(&mut call.bob_news).await;
    call.is_silent().await;
    let refused = call.ada.offer(DirectTry(2), "bob").await;
    assert!(refused.is_err(), "{refused:?}");
    call.end();
}

/// What only the media server says doesn't reach this device then.
#[tokio::test(flavor = "multi_thread")]
async fn a_room_that_stays_away_ends_the_direct_way() {
    let mut call = Call::connected().await;
    call.goes_direct().await;
    // Away and back in time: that one is over with.
    call.bob.reconnecting();
    call.bob.reconnected(&[Present {
        identity: "ada".into(),
        microphone: true,
    }]);
    tokio::time::sleep(WITHOUT_ROOM / 2).await;
    call.ada_track.mute();
    call.bob.reconnecting();
    tokio::time::sleep(WITHOUT_ROOM * 3 / 4).await;
    assert!(call.bob.measure().is_some(), "it goes on for a while");
    over(&mut call.bob_news).await;
    call.is_silent().await;
    call.end();
}

/// Who takes a seat in the call is only in the room a moment later.
#[tokio::test(flavor = "multi_thread")]
async fn a_try_waits_a_moment_for_someone_still_on_their_way() {
    let call = Call::new().await;
    call.ada.left("bob");
    let later = async {
        tokio::time::sleep(FOR_THEM / 5).await;
        call.ada.joined("bob");
    };
    let from = Instant::now();
    assert!(call.ada.offer(TRY, "bob").await.is_err(), "not here");
    assert!(from.elapsed() < FOR_THEM / 5, "a try itself doesn't wait");
    tokio::join!(call.ada.arrives("bob"), later);
    assert!(call.ada.offer(TRY, "bob").await.is_ok());
    // Not for ever.
    call.ada.arrives("nobody").await;
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_measures_the_way_that_is_heard() {
    let call = Call::connected().await;
    let measured = async || call.bob.measure().unwrap().read().await;
    assert!(!measured().await.heard);
    let way = || call.bob.lock().current.as_ref().unwrap().route.hears();
    // On a busy machine the relay may take over again before the numbers are read, and rightly:
    // only those read while she's heard directly say anything.
    let directly = async {
        loop {
            call.goes_direct().await;
            let before = way();
            let now = measured().await;
            if before == Way::Direct && way() == Way::Direct {
                return now;
            }
        }
    };
    let now = tokio::time::timeout(T, directly).await.unwrap();
    assert!(now.heard);
    assert_eq!(now.identity, "ada");
    let of_ada = |s: &RtcStats| matches!(s, RtcStats::InboundRtp(i) if i.inbound.track_identifier == now.track);
    assert!(now.stats.iter().any(of_ada), "her voice is among them");
    call.bob.close();
    assert!(call.bob.measure().is_none());
    call.end();
}

/// A try's offer and answer hold this device's addresses.
#[tokio::test(flavor = "multi_thread")]
async fn who_isnt_in_the_call_gets_no_address() {
    let call = Call::new().await;
    let offer = call.ada.offer(TRY, "bob").await.unwrap();
    assert!(call.ada.offer(TRY, "nobody").await.is_err());
    let answer = call.bob.answer(TRY, "nobody", offer.clone()).await;
    assert!(answer.is_err());
    // Nor does anyone while the room can't say who is in it.
    call.bob.reconnecting();
    assert!(call.bob.answer(TRY, "ada", offer).await.is_err());
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn who_leaves_while_an_offer_is_made_doesnt_get_it() {
    let call = Call::new().await;
    let offer = call.ada.offer(TRY, "bob");
    let (offered, ()) = tokio::join!(offer, async { call.ada.left("bob") });
    assert!(offered.is_err());
    call.end();
}

/// Bob's microphone was never in ada's room here.
#[tokio::test(flavor = "multi_thread")]
async fn it_ends_when_someone_leaves_who_had_no_microphone() {
    let mut call = Call::connected().await;
    call.ada.left("bob");
    over(&mut call.ada_news).await;
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn it_ends_when_the_room_comes_back_without_someone_who_had_no_microphone() {
    let mut call = Call::connected().await;
    call.ada.reconnecting();
    call.ada.reconnected(&[]);
    over(&mut call.ada_news).await;
    call.end();
}

/// Ada's app announces another source than the one it sends.
async fn announce_another_source(call: &Call) {
    let offer = call.ada.offer(TRY, "bob").await.unwrap();
    let source = offer.split("a=ssrc:").nth(1).unwrap();
    let source = source.split(' ').next().unwrap();
    let other = source.parse::<u32>().unwrap() ^ 1;
    let offer = offer.replace(&format!("a=ssrc:{source}"), &format!("a=ssrc:{other}"));
    let answer = call.bob.answer(TRY, "ada", offer).await.unwrap();
    call.ada.accept(TRY, answer).await.unwrap();
}

/// libwebrtc plays what nobody announced, and no gate is on it.
#[tokio::test(flavor = "multi_thread")]
async fn a_source_nobody_announced_isnt_played() {
    let call = Call::new().await;
    let before = OnlyProcessed::silenced();
    announce_another_source(&call).await;
    let silenced = async {
        while OnlyProcessed::silenced() == before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let silenced = tokio::time::timeout(T, silenced).await;
    assert!(silenced.is_ok(), "it came, and was silenced");
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_nobody_announced_ends_the_connection() {
    let mut call = Call::new().await;
    announce_another_source(&call).await;
    over(&mut call.bob_news).await;
    call.end();
}

/// The volume you chose for someone goes for both ways.
#[tokio::test(flavor = "multi_thread")]
async fn someone_you_muted_for_yourself_is_silent_directly_too() {
    let call = Call::connected().await;
    call.goes_direct().await;
    let own = call.bob.0.call.own_volumes.plays_at("ada");
    own.store(0, Ordering::Relaxed);
    call.is_silent().await;
    own.store(100, Ordering::Relaxed);
    call.goes_direct().await;
    call.end();
}

/// As through the media server: RED around Opus at 64 kbit/s, and next to nothing sent
/// in a pause. And one voice comes, no more.
#[tokio::test(flavor = "multi_thread")]
async fn the_voice_goes_out_as_it_does_through_the_media_server() {
    let call = Call::connected().await;
    let path = call.ada.lock().current.as_ref().unwrap().path.clone();
    let sent = || async {
        let stats = path.stats().await;
        let sent = stats.iter().find_map(|s| match s {
            RtcStats::OutboundRtp(out) => Some((out.sent.bytes_sent, out.sent.packets_sent)),
            _ => None,
        });
        sent.unwrap()
    };
    let kilobits = |bytes: u64, over: Duration| bytes as f64 * 8.0 / 1_000.0 / over.as_secs_f64();
    let before = sent().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = sent().await;
    // For each second of sound, not of the clock: on a busy machine she says less in two.
    let packets = u32::try_from(after.1 - before.1).unwrap();
    assert!(packets > 10, "{packets}");
    let talking = kilobits(after.0 - before.0, Duration::from_millis(20) * packets);
    call.ada.send(false);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (before, from) = (sent().await, Instant::now());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let muted = kilobits(sent().await.0 - before.0, from.elapsed());
    eprintln!("direct: {talking:.0} kbit/s talking, {muted:.0} muted");
    // Each packet twice (RED: the stats only name the Opus inside it), at 64 at most.
    assert!((100.0..=140.0).contains(&talking), "{talking}");
    assert!(muted < 10.0, "{muted}");
    assert!(!path.has_strangers().await);
    drop(path);
    call.end();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_makes_no_sense_is_refused_without_a_word_of_it() {
    let call = Call::new().await;
    let offer = call.ada.offer(TRY, "bob").await.unwrap();
    for bad in [
        "",
        "hello",
        offer
            .replace("a=fingerprint:", "a=fingerprint:192.0.2.7")
            .as_str(),
    ] {
        let refused = call.bob.answer(TRY, "ada", bad.to_owned()).await;
        let said = refused.expect_err("refused").to_string();
        assert!(!said.contains("192.0.2.7"), "{said}");
    }
    // An answer to a try given up, and one that isn't an answer.
    let late = call.ada.accept(DirectTry(0), offer.clone()).await;
    assert!(late.is_err());
    assert!(call.ada.accept(TRY, offer).await.is_err());
    // The call goes on.
    call.plays(Way::Relay).await;
    call.end();
}

/// An address of this device leaves it in what `offer` gives back, and that's given to
/// nobody once the try was given up.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_given_up_meanwhile_isnt_handed_out() {
    let call = Call::new().await;
    let offer = call.ada.offer(TRY, "bob");
    let (offered, ()) = tokio::join!(offer, async { call.ada.close() });
    assert!(offered.is_err());
    call.end();
}

/// One channel is agreed on, for the beats. Whoever opens another could fill this
/// device's memory with it.
#[tokio::test(flavor = "multi_thread")]
async fn a_channel_nobody_asked_for_ends_the_connection() {
    let mut call = Call::connected().await;
    let hers = call.ada.lock().current.as_ref().unwrap().path.clone();
    let _more = (hers.peer())
        .create_data_channel("more", DataChannelInit::default())
        .unwrap();
    over(&mut call.bob_news).await;
    drop(hers);
    call.end();
}

/// The same through the channel there is: a beat is one byte.
#[tokio::test(flavor = "multi_thread")]
async fn anything_but_a_beat_ends_the_connection() {
    let mut call = Call::connected().await;
    let hers = call.ada.lock().current.as_ref().unwrap().path.clone();
    hers.say(&[b'+'; 16_000]);
    over(&mut call.bob_news).await;
    drop(hers);
    call.end();
}

/// While the room connects again nobody can be begun with, so whatever they send then is
/// refused: that mustn't cost the connection that works.
#[tokio::test(flavor = "multi_thread")]
async fn a_try_that_is_refused_leaves_the_connection_there_is() {
    let mut call = Call::connected().await;
    call.goes_direct().await;
    call.bob.reconnecting();
    let another = DirectTry(2);
    let refused = call.bob.answer(another, "ada", "anything".into()).await;
    assert!(refused.is_err());
    assert!(call.bob.offer(another, "ada").await.is_err());
    call.goes_direct().await;
    while let Ok(news) = call.bob_news.try_recv() {
        let over = matches!(news, CallEvent::Direct(_, DirectNews::Over));
        assert!(!over, "it goes on");
    }
    call.end();
}

/// An answer that names a codec nobody offered would have us send it: uncompressed sound,
/// also while muted.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_with_a_codec_nobody_offered_is_refused() {
    let call = Call::new().await;
    for codec in ["L16/48000/2", "PCMU/8000"] {
        let offer = call.ada.offer(TRY, "bob").await.unwrap();
        let answer = call.bob.answer(TRY, "ada", offer).await.unwrap();
        let answer = answer.lines().filter_map(|line| {
            let (name, value) = line.split_once(':').unwrap_or((line, ""));
            match name {
                "a=rtpmap" if value.contains("opus") => Some(format!("a=rtpmap:96 {codec}")),
                "a=rtpmap" | "a=fmtp" | "a=rtcp-fb" => None,
                _ if line.starts_with("m=audio") => Some("m=audio 9 UDP/TLS/RTP/SAVPF 96".into()),
                _ => Some(line.to_owned()),
            }
        });
        let answer: String = answer.map(|line| line + "\r\n").collect();
        assert!(call.ada.accept(TRY, answer).await.is_err(), "{codec}");
    }
    call.end();
}

/// The network between the two doesn't wait for this computer's other work.
#[tokio::test]
async fn the_wire_carries_while_the_runtime_stands_still() {
    let wire = Wire::default();
    let device = |end| {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(T)).unwrap();
        let port = socket.local_addr().unwrap().port();
        let said = format!("a=candidate:1 1 udp 1 127.0.0.1 {port} typ host");
        let words: Vec<String> = (wire.plug(end, &said).split(' ').map(str::to_owned)).collect();
        (socket, words[5].parse::<u16>().unwrap())
    };
    let ((ada, _to_ada), (bob, to_bob)) = (device(0), device(1));
    // Nothing is awaited from here on, so nothing else runs on this runtime.
    ada.send_to(b"hello", ("127.0.0.1", to_bob)).unwrap();
    let mut heard = [0; 5];
    bob.recv(&mut heard).unwrap();
    assert_eq!(&heard, b"hello");
}

/// The app says nobody hears you then, which has to be true.
#[tokio::test(flavor = "multi_thread")]
async fn while_your_microphone_is_out_of_the_room_you_arent_heard_directly() {
    let call = Call::connected().await;
    call.goes_direct().await;
    // Out of the room there's nothing on the media server's way either. Were it still there,
    // bob would hear that one after 150 ms.
    call.ada_track.mute();
    call.ada.in_the_room(false);
    assert!(!call.sends_directly());
    call.is_silent().await;
    // Unmuting doesn't change that.
    call.ada.send(false);
    call.ada.send(true);
    assert!(!call.sends_directly());
    call.is_silent().await;
    call.ada_track.unmute();
    call.ada.in_the_room(true);
    call.goes_direct().await;
    call.end();
}

/// The room's events may still come in as the call ends.
#[tokio::test(flavor = "multi_thread")]
async fn once_the_call_is_over_nothing_begins_any_more() {
    let call = Call::connected().await;
    call.ada.stop();
    call.ada.may_speak(true);
    call.ada.in_the_room(true);
    call.ada.send(true);
    assert!(!call.ada.sends());
    assert!(call.ada.offer(DirectTry(2), "bob").await.is_err());
    call.end();
}

/// Whoever was removed, or left, gets nothing more of you, not even for the moment a
/// connection that ends is kept.
#[tokio::test(flavor = "multi_thread")]
async fn who_left_or_was_blocked_gets_no_more_of_your_voice() {
    let left = |ada: &Direct| ada.left("bob");
    let blocked = |ada: &Direct| ada.cut(Some("bob"));
    let anyone = |ada: &Direct| ada.cut(None);
    let ways: [fn(&Direct); 3] = [left, blocked, anyone];
    // Closed just before, or not.
    for (over, closed) in ways.into_iter().flat_map(|w| [(w, false), (w, true)]) {
        let call = Call::connected().await;
        let path = call.ada.lock().current.as_ref().unwrap().path.clone();
        assert!(path.ours().is_enabled());
        if closed {
            call.ada.close();
        }
        call.ada.cut(Some("someone else"));
        assert!(path.ours().is_enabled());
        over(&call.ada);
        assert!(call.ada.lock().current.is_none());
        assert!(!path.ours().is_enabled(), "closed before: {closed}");
        call.ada.send(true);
        assert!(!path.ours().is_enabled(), "closed before: {closed}");
        drop(path);
        call.end();
    }
}

static CHAINS_SET: AtomicU8 = AtomicU8::new(0);

/// A track gets processing of its own as the connection takes its description, and that
/// goes for the microphone as a whole: it's set right then, and not once all addresses
/// are found, which can take two seconds.
#[tokio::test(flavor = "multi_thread")]
async fn the_noise_settings_hold_from_the_start_of_a_try() {
    let microphone = NativeAudioSource::new(AudioSourceOptions::default(), SAMPLE_RATE, 1, 100);
    let (mut beside, _news) = beside(&microphone);
    beside.set_chain = Some(|_, _| {
        CHAINS_SET.fetch_add(1, Ordering::SeqCst);
    });
    let ada = Direct::new(beside);
    ada.joined("bob");
    ada.set_chain(Chain {
        webrtc_noise_suppression: false,
        webrtc_gain_control: false,
        ml: false,
    });
    ada.offer(TRY, "bob").await.unwrap();
    let set = CHAINS_SET.load(Ordering::SeqCst);
    assert_eq!(set, 3, "as it's made, described, and done");
    ada.stop();
}
