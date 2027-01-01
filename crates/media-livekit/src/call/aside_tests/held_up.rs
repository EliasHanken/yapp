//! On a busy computer what you say waits before it's encoded, long after it went through the
//! gate. Whatever waits there when the tracks change places, or those you chose do, reaches
//! only whom it was for.

use livekit::webrtc::rtp_sender::{EncoderHold, RtpSender};
use yapp_client_core::call::{DirectNews, DirectTry};

use super::*;

/// Longer than the room waits to hear you again, and than it takes to let someone in.
const HELD_UP: Duration = Duration::from_millis(500);

/// From here on nothing handed to `track` is encoded, until it's released.
///
/// Whoever asks libwebrtc for something meanwhile waits, and a thread with them. With four
/// threads all of them may wait, the one that would release it too: then it goes on only when
/// the hold ends by itself, after 20 seconds. So tests where much is asked meanwhile have 16.
async fn hold_up(track: &LocalAudioTrack) -> EncoderHold {
    let (_, sender) = track.rtc_sender().expect("it's published");
    hold_up_sender(&sender).await
}

async fn hold_up_sender(sender: &RtpSender) -> EncoderHold {
    let hold = sender.hold_encoder();
    while !hold.has_caught() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    hold
}

/// Every call in a program has the same libwebrtc, and it waits with the encoder that's held
/// up: the tests here would hold up all the others.
#[test]
fn what_waits_for_the_encoder_goes_only_to_whom_it_was_for() {
    if livekit().is_none() {
        return;
    }
    let here = module_path!().split_once("::").expect("in the crate").1;
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--test-threads=1", &format!("{here}::")])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    eprintln!("{said}{}", String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success());
    assert!(!said.contains("running 0 tests"));
}

impl Scene {
    /// How much `who` heard of what was for nobody.
    fn meant_for_nobody(&self, who: &str) -> usize {
        let heard = self.heard(who).0.lock().unwrap();
        let words = heard.iter().filter(|(_, tone)| *tone != TO_ALL);
        let said = words.filter_map(|(at, tone)| self.said.word(*tone, *at));
        said.filter(|(_, whom)| whom.is_empty()).count()
    }

    fn second_track(&self) -> LocalAudioTrack {
        let mine = self.you.call.room.local_participant().track_publications();
        let ours = mine.into_values().find(asides::is_ours);
        match ours.and_then(|publication| publication.track()) {
            Some(LocalTrack::Audio(track)) => track,
            _ => panic!("there's no second track"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_aside_never_waits_to_go_to_the_room() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    for _ in 0..3 {
        let down = scene.hold().await;
        assert!(scene.heard("Bo").comes(down, true).await.is_some());
        let usual = hold_up(&scene.you.call.microphone.track()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let up = scene.let_go().await;
        tokio::time::sleep_until((up + AGAIN + HELD_UP).into()).await;
        usual.release();
        tokio::time::sleep(ON_ITS_WAY).await;
        scene.no_leaks();
        for (who, heard) in scene.all() {
            assert!(heard.comes(up + AGAIN, false).await.is_some(), "{who}");
        }
    }
    scene.ends().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn whoever_is_let_in_gets_nothing_that_still_waited_for_those_before() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let t0 = Instant::now();
    for lets_go in [false, true] {
        scene.choose(&["Bo"]).await;
        eprintln!("STEP 1 {:?}", t0.elapsed());
        scene.is(AsideWay::Ready).await;
        eprintln!("STEP 2 {:?}", t0.elapsed());
        let down = scene.hold().await;
        eprintln!("STEP 3 {:?}", t0.elapsed());
        assert!(scene.heard("Bo").comes(down, true).await.is_some());
        eprintln!("STEP 4 {:?}", t0.elapsed());
        let theirs = hold_up(&scene.second_track()).await;
        eprintln!("STEP 5 {:?}", t0.elapsed());
        tokio::time::sleep(Duration::from_millis(200)).await;
        eprintln!("STEP 6 {:?}", t0.elapsed());
        if lets_go {
            scene.let_go().await;
        }
        scene.choose(&["Bo", "Cem"]).await;
        eprintln!("STEP 7 {:?}", t0.elapsed());
        tokio::time::sleep(HELD_UP * 2).await;
        eprintln!("STEP 8 {:?}", t0.elapsed());
        theirs.release();
        eprintln!("STEP 9 {:?}", t0.elapsed());
        tokio::time::sleep(ON_ITS_WAY).await;
        eprintln!("STEP 10 {:?}", t0.elapsed());
        scene.no_leaks();
        eprintln!("STEP 11 {:?}", t0.elapsed());
        if !scene.wish.held {
            scene.hold().await;
        }
        let since = Instant::now();
        eprintln!("STEP 12 {:?}", t0.elapsed());
        assert!(scene.heard("Cem").comes(since, true).await.is_some());
        eprintln!("STEP 13 {:?}", t0.elapsed());
        scene.let_go().await;
        eprintln!("STEP 14 {:?}", t0.elapsed());
        tokio::time::sleep(ON_ITS_WAY).await;
        eprintln!("STEP 15 {:?}", t0.elapsed());
        scene.no_leaks();
        eprintln!("STEP 16 {:?}", t0.elapsed());
    }
    scene.ends().await;
}

/// The room's encoder doesn't come to it for longer than anybody waits. What it holds up is the
/// change alone: the app, and what you say to all, go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn while_it_isnt_sure_that_the_room_gets_nothing_nobody_does() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    let usual = hold_up(&scene.you.call.microphone.track()).await;
    let down = scene.hold().await;
    scene.is(AsideWay::Failed).await;
    assert!(down.elapsed() >= Duration::from_secs(1));
    tokio::time::sleep(ON_ITS_WAY).await;
    for (who, heard) in scene.all() {
        assert_eq!(heard.words(down), 0, "{who}");
    }
    // The app's thread, with the key and the mute.
    let asked = Instant::now();
    let up = scene.let_go().await;
    for send in [false, true] {
        scene.you.call.microphone.send(send);
        scene.you.call.direct.send(send);
    }
    assert!(
        asked.elapsed() < AGAIN + Duration::from_millis(100),
        "the app waits"
    );
    tokio::time::sleep(HELD_UP).await;
    usual.release();
    let since = Instant::now();
    for (who, heard) in scene.all() {
        assert!(heard.comes(since, false).await.is_some(), "{who} again");
        assert_eq!(heard.words(down), 0, "{who}");
    }
    eprintln!("the room again after {:?}", up.elapsed());
    scene.is(AsideWay::Ready).await;
    let down = scene.hold().await;
    assert!(scene.heard("Bo").comes(down, true).await.is_some());
    scene.let_go().await;
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.no_leaks();
    scene.ends().await;
}

/// Pressed and let go before the room's sender is stopped, again and again.
#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn however_fast_the_key_goes_down_and_up_each_word_goes_where_it_was_meant_to() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    for round in 0..12 {
        let usual = hold_up(&scene.you.call.microphone.track()).await;
        scene.hold().await;
        tokio::time::sleep(Duration::from_millis(round * 5)).await;
        scene.let_go().await;
        usual.release();
        if round % 2 == 0 {
            scene.choose(&["Cem"]).await;
            scene.choose(&["Bo"]).await;
        }
    }
    let up = Instant::now();
    for (who, heard) in scene.all() {
        assert!(heard.comes(up + AGAIN, false).await.is_some(), "{who}");
    }
    tokio::time::sleep(ON_ITS_WAY).await;
    scene.no_leaks();
    scene.ends().await;
}

/// What you do right after letting go, while the change isn't through yet.
#[derive(Debug, Clone, Copy)]
enum After {
    Nothing,
    Mute,
    /// The other key, for the room, goes down and up.
    PushToTalk,
    ChooseAnother,
    /// The same key again, and up.
    HoldAgain,
}

/// Those you chose get at most what you said while you held the key.
#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_after_letting_go_isnt_kept_for_those_you_chose() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let (nobody, mut most) = (BTreeSet::new(), 0);
    for after in [
        After::Nothing,
        After::Mute,
        After::PushToTalk,
        After::ChooseAnother,
        After::HoldAgain,
    ] {
        scene.choose(&["Bo"]).await;
        scene.is(AsideWay::Ready).await;
        let microphone = scene.you.call.microphone.0.clone();
        if matches!(after, After::PushToTalk) {
            microphone.send(false);
        }
        let usual = hold_up(&scene.you.call.microphone.track()).await;
        let down = scene.hold().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        for again in [false, true] {
            if again && !matches!(after, After::HoldAgain) {
                break;
            }
            if again {
                scene.hold().await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            scene.said.pause().await;
            scene.wish.held = false;
            scene.tell();
            tokio::time::sleep(A_PIECE).await;
            scene.said.is_for(&nobody);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        match after {
            After::Nothing | After::HoldAgain => {}
            After::Mute => microphone.send(false),
            After::PushToTalk => {
                microphone.send(true);
                tokio::time::sleep(Duration::from_millis(50)).await;
                microphone.send(false);
            }
            After::ChooseAnother => {
                scene.wish.to = BTreeSet::from([scene.listeners[1].name.clone()]);
                scene.tell();
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
        scene.said.is_for_all();
        tokio::time::sleep(A_PIECE).await;
        usual.release();
        tokio::time::sleep(ON_ITS_WAY).await;
        microphone.send(true);
        let since = Instant::now();
        for (who, heard) in scene.all() {
            assert!(heard.comes(since, false).await.is_some(), "{who} again");
        }
        scene.choose(&[]).await;
        scene.is(AsideWay::Off).await;
        let kept = scene.heard("Bo").words(down);
        let late = scene.meant_for_nobody("Bo");
        eprintln!("{after:?}: Bo heard {kept} pieces, {late} of them said after letting go");
        most = most.max(late);
    }
    assert_eq!(most, 0, "said after letting go");
    scene.no_leaks();
    scene.ends().await;
}

/// The thread that captures stands still with a piece in its hand, until after the room would
/// hear you again: the piece goes to whoever sends by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn a_piece_that_stands_still_on_its_way_doesnt_go_to_the_room_either() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    for _ in 0..3 {
        let down = scene.hold().await;
        assert!(scene.heard("Bo").comes(down, true).await.is_some());
        let gate = scene.you.call.microphone.gate();
        let pieces = gate.pieces();
        gate.stand_still(HELD_UP * 2);
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(gate.pieces() - pieces <= 4, "it stands still");
        let up = scene.let_go().await;
        for (who, heard) in scene.all() {
            let again = heard.comes(up + HELD_UP * 2, false).await;
            assert!(again.is_some(), "{who} again");
        }
        tokio::time::sleep(ON_ITS_WAY).await;
        scene.no_leaks();
    }
    scene.ends().await;
}

/// The room's sender is another after that, which nobody has stopped yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn nor_does_it_after_a_reconnect_in_the_middle() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    for how in [
        SimulateScenario::SignalReconnect,
        SimulateScenario::FullReconnect,
    ] {
        scene.hold().await;
        scene.is(AsideWay::Open).await;
        let room = scene.you.call.room.clone();
        room.simulate_scenario(how).await.unwrap();
        scene.is(AsideWay::GettingReady).await;
        scene.is(AsideWay::Open).await;
        let since = Instant::now();
        assert!(scene.heard("Bo").comes(since, true).await.is_some());
        let usual = hold_up(&scene.you.call.microphone.track()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let up = scene.let_go().await;
        tokio::time::sleep_until((up + AGAIN + HELD_UP).into()).await;
        usual.release();
        for (who, heard) in scene.all() {
            let again = heard.comes(up + AGAIN, false).await;
            assert!(again.is_some(), "{who} again, {how:?}");
        }
        tokio::time::sleep(ON_ITS_WAY).await;
        scene.no_leaks();
        scene.is(AsideWay::Ready).await;
    }
    scene.ends().await;
}

/// Cem gets your voice directly too, and takes all that comes.
struct Directly {
    sender: RtpSender,
    to: String,
    heard: Heard,
    ear: JoinHandle<()>,
}

impl Directly {
    async fn begins(scene: &mut Scene) -> Directly {
        const TRY: DirectTry = DirectTry(7);
        let me = name(&scene.you);
        let cem = &mut scene.listeners[1];
        let (mine, theirs) = (&scene.you.call.direct, cem.placed.call.direct.clone());
        let offer = mine.offer(TRY, &cem.name).await.unwrap();
        let answer = theirs.answer(TRY, &me, offer).await.unwrap();
        let (_, voice) = theirs.ends();
        let heard = Heard::default();
        let hears = heard.clone();
        let hear: crate::headless::Hear =
            Arc::new(move |_: &str, samples: &[i16]| hears.hears(samples));
        let ear = crate::headless::listen(voice, "you".into(), hear);
        mine.accept(TRY, answer).await.unwrap();
        let works = |event| match event {
            CallEvent::Direct(TRY, DirectNews::Works) => Some(()),
            _ => None,
        };
        cem.placed.hears(works).await;
        Directly {
            sender: mine.ends().0,
            to: cem.name.clone(),
            heard,
            ear,
        }
    }

    fn overhears_nothing(&self, scene: &Scene) {
        scene.not_overheard("Cem directly", &self.to, &self.heard);
        scene.no_leaks();
    }
}

impl Drop for Directly {
    fn drop(&mut self) {
        self.ear.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_aside_never_waits_to_go_directly_either() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let directly = Directly::begins(&mut scene).await;
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    assert!(directly.heard.comes(Instant::now(), false).await.is_some());
    for _ in 0..3 {
        let down = scene.hold().await;
        assert!(scene.heard("Bo").comes(down, true).await.is_some());
        let hold = hold_up_sender(&directly.sender).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let up = scene.let_go().await;
        tokio::time::sleep_until((up + AGAIN + HELD_UP).into()).await;
        hold.release();
        let again = directly.heard.comes(up + AGAIN, false).await;
        assert!(again.is_some(), "again");
        tokio::time::sleep(ON_ITS_WAY).await;
        directly.overhears_nothing(&scene);
    }
    scene.ends().await;
}

/// The direct connection begins while you talk aside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn nor_to_one_that_begins_only_then() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    for _ in 0..3 {
        let down = scene.hold().await;
        assert!(scene.heard("Bo").comes(down, true).await.is_some());
        let directly = Directly::begins(&mut scene).await;
        let active = directly.sender.parameters().encodings[0].active;
        let hold = hold_up_sender(&directly.sender).await;
        tokio::time::sleep(HELD_UP).await;
        let up = scene.let_go().await;
        tokio::time::sleep_until((up + AGAIN + HELD_UP).into()).await;
        hold.release();
        let again = directly.heard.comes(up + AGAIN, false).await;
        tokio::time::sleep(ON_ITS_WAY).await;
        let words = directly.heard.words(down);
        eprintln!(
            "handed it from the start: {active}, heard {words} pieces of it, then you: {again:?}"
        );
        directly.overhears_nothing(&scene);
        assert!(!active && again.is_some());
    }
    scene.ends().await;
}

/// The room's connection is made anew meanwhile. Their app sees you leave then, which ends the
/// direct one, and you begin another.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn nor_while_the_room_is_connecting_again() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    scene.choose(&["Bo"]).await;
    scene.is(AsideWay::Ready).await;
    for holds_before in [true, false] {
        let directly = Directly::begins(&mut scene).await;
        let since = Instant::now();
        assert!(directly.heard.comes(since, false).await.is_some());
        if holds_before {
            let down = scene.hold().await;
            assert!(scene.heard("Bo").comes(down, true).await.is_some());
        }
        let microphone = scene.you.call.microphone.track();
        let before = microphone.rtc_sender_number();
        let room = scene.you.call.room.clone();
        let again = tokio::spawn(async move {
            let how = SimulateScenario::FullReconnect;
            room.simulate_scenario(how).await.unwrap();
        });
        // Too short a moment to be sure to see.
        let gone = async {
            while microphone.rtc_sender_number() == before {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        tokio::time::timeout(T, gone).await.expect("it's made anew");
        if !holds_before {
            scene.hold().await;
            scene.is(AsideWay::Open).await;
            let since = Instant::now();
            assert!(scene.heard("Bo").comes(since, true).await.is_some());
        }
        scene.let_go().await;
        again.await.unwrap();
        scene.is(AsideWay::Ready).await;
        let anew = Directly::begins(&mut scene).await;
        let since = Instant::now();
        for (who, heard) in scene.all().into_iter().chain([("directly", &anew.heard)]) {
            assert!(heard.comes(since, false).await.is_some(), "{who} again");
        }
        tokio::time::sleep(ON_ITS_WAY).await;
        for one in [directly, anew] {
            one.overhears_nothing(&scene);
        }
    }
    scene.ends().await;
}

/// What you say while the room isn't to hear you, and the encoder is behind as it is again.
struct Unheard {
    scene: Scene,
    usual: EncoderHold,
}

impl Unheard {
    /// The room isn't to hear you from now on, and you say something that's for nobody.
    async fn says(scene: Scene) -> Unheard {
        scene.said.is_for(&BTreeSet::new());
        tokio::time::sleep(Duration::from_millis(100)).await;
        let usual = hold_up(&scene.you.call.microphone.track()).await;
        // The last of it just before the room is to hear you again.
        tokio::time::sleep(Duration::from_millis(200)).await;
        scene.said.pause().await;
        scene.said.is_for_all();
        Unheard { scene, usual }
    }

    /// The room is to hear you since just now.
    async fn isnt_heard_after(self) -> Scene {
        let since = Instant::now();
        tokio::time::sleep(AGAIN + HELD_UP).await;
        self.usual.release();
        for (who, heard) in self.scene.all() {
            assert!(heard.comes(since, false).await.is_some(), "{who} again");
        }
        tokio::time::sleep(ON_ITS_WAY).await;
        self.scene.no_leaks();
        self.scene
    }
}

/// As with push to talk, between one press and the next.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_while_muted_never_goes_out_when_you_unmute() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    for _ in 0..3 {
        scene.said.pause().await;
        scene.mute(true);
        let unheard = Unheard::says(scene).await;
        unheard.scene.mute(false);
        scene = unheard.isnt_heard_after().await;
    }
    scene.ends().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_while_you_may_not_speak_never_goes_out_once_you_may() {
    let Some(scene) = Scene::begins(None).await else {
        return;
    };
    scene.said.pause().await;
    let usual = hold_up(&scene.you.call.microphone.track()).await;
    scene.you.may_send(&[]).await;
    let gone = |you: &Placed| you.sids(TrackSource::Microphone).is_empty();
    scene.you.wait(gone).await;
    scene.said.is_for(&BTreeSet::new());
    tokio::time::sleep(Duration::from_millis(300)).await;
    scene.said.pause().await;
    scene.said.is_for_all();
    scene.you.may_send(&[MediaSource::Microphone]).await;
    Unheard { scene, usual }
        .isnt_heard_after()
        .await
        .ends()
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_to_a_bot_here_never_goes_out_after() {
    let Some(scene) = Scene::begins(None).await else {
        return;
    };
    scene.said.pause().await;
    let kept = scene.you.call.own_voice().unwrap().withhold();
    let listens = kept.listen().expect("your voice");
    let unheard = Unheard::says(scene).await;
    drop((listens, kept));
    unheard.isnt_heard_after().await.ends().await;
}

/// Nor directly, and not in a connection that comes up or comes back while you ask.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_to_a_bot_here_never_goes_directly_either() {
    let Some(mut scene) = Scene::begins(None).await else {
        return;
    };
    let mut before = None;
    for _ in 0..3 {
        scene.said.pause().await;
        let kept = scene.you.call.own_voice().unwrap().withhold();
        let listens = kept.listen().expect("your voice");
        scene.said.is_for(&BTreeSet::new());
        tokio::time::sleep(Duration::from_millis(200)).await;
        let directly = Directly::begins(&mut scene).await;
        let hold = hold_up_sender(&directly.sender).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        scene.said.pause().await;
        scene.said.is_for_all();
        drop((listens, kept));
        let since = Instant::now();
        tokio::time::sleep(AGAIN + HELD_UP).await;
        hold.release();
        assert!(directly.heard.comes(since, false).await.is_some(), "again");
        tokio::time::sleep(ON_ITS_WAY).await;
        for one in before.iter().chain([&directly]) {
            one.overhears_nothing(&scene);
        }
        before = Some(directly);
    }
    scene.ends().await;
}

/// A room beside the big one is a call of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 16)]
#[ignore = "run by what_waits_for_the_encoder_goes_only_to_whom_it_was_for"]
async fn what_you_say_in_a_side_room_never_goes_to_the_big_one() {
    let _turn = turn().await;
    let (side, big, said) = (ChannelId::new(), ChannelId::new(), Said::default());
    let Some(there) = Listener::joins(side, "Bo").await else {
        return;
    };
    let here = Listener::joins(big, "Cem").await.unwrap();
    let you = placed_in(side, speaking(&said)).await.unwrap();
    said.is_for(&BTreeSet::from([there.name.clone()]));
    let since = Instant::now();
    assert!(there.heard.comes(since, true).await.is_some());
    let hold = hold_up(&you.call.microphone.track()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let leaves = tokio::spawn(Box::new(you.call).hang_up());
    said.pause().await;
    said.is_for_all();
    tokio::spawn(async move {
        tokio::time::sleep(HELD_UP).await;
        hold.release();
    });
    let you = placed_in(big, speaking(&said)).await.unwrap();
    leaves.await.unwrap();
    assert!(here.heard.comes(since, false).await.is_some());
    tokio::time::sleep(ON_ITS_WAY).await;
    assert_eq!(here.heard.words(since), 0);
    for one in [there, here] {
        one.hangs_up().await;
    }
    Box::new(you.call).hang_up().await;
}
