//! The sound of a program that somebody shares without a picture, on a track called
//! [`ONLY_SOUND`]: only who listens to it receives it, one person's at a time, and a screen
//! share neither lets it in nor ends it.

use yapp_client_core::call::{OnlySoundNews, Unheard};

use super::*;

/// What others' apps go by: not to be changed without them.
const ONLY_SOUND: &str = "only-sound";

/// The drawn programs' numbers and tones, as loud as a drawn screen's.
const PLAYER: u64 = 1;
const PLAYS: f64 = 660.0;
const BROWSER: u64 = 2;
const BROWSER_PLAYS: f64 = 880.0;

const SOUND: TrackSource = TrackSource::ScreenshareAudio;
const QUIET: Duration = Duration::from_secs(1);

impl Heard {
    /// As client-core does.
    fn listens_to(&self, who: Option<&str>) {
        self.you.listen(who.map(|who| (who, ShareVolume::FULL)));
    }

    fn listens_to_ada(&self) {
        self.listens_to(Some(&self.ada.identity));
    }

    async fn packets_from(&self, person: &str) -> u64 {
        self.packets_of(|who, _| who == person).await
    }

    async fn packets_named(&self, track: &str) -> u64 {
        self.packets_of(|_, name| name == track).await
    }

    /// Ada's sound on the track of that name, once the call knows of it.
    async fn adas(&self, name: &str) -> RemoteTrackPublication {
        let until = Instant::now() + T;
        loop {
            let all = tracks_of(&self.you.room, &self.ada.identity, SOUND);
            if let Some(sound) = all.into_iter().find(|p| p.name() == name) {
                return sound;
            }
            assert!(Instant::now() < until, "no {name} published");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// An app of ours in the room of `heard`, sharing the sound of the drawn player.
async fn shares_a_program(
    heard: &Heard,
    sources: &[MediaSource],
) -> (LiveKitCall, mpsc::UnboundedReceiver<CallEvent>) {
    let (bo, said) = joins(heard, sources, None).await;
    bo.share_only_sound(PLAYER).await.unwrap();
    (bo, said)
}

fn name_of(call: &LiveKitCall) -> String {
    call.room.local_participant().identity().to_string()
}

/// The names of the sounds `call` has in the room.
fn sounds_sent(call: &LiveKitCall) -> Vec<String> {
    let all = call.room.local_participant().track_publications();
    let sounds = all.values().filter(|p| p.source() == SOUND);
    sounds.map(|p| p.name()).collect()
}

/// Until `call` has the sounds of these names in the room, and no others: a screen's without
/// the id of its share.
async fn comes_to_send(call: &LiveKitCall, names: &[&str]) {
    let until = Instant::now() + T;
    let sent = || {
        sounds_sent(call)
            .into_iter()
            .map(|name| match name.split_once(':') {
                Some((kind, _)) => kind.to_owned(),
                None => name,
            })
    };
    while !sent().eq(names.iter().copied()) {
        let sent = sounds_sent(call);
        assert!(Instant::now() < until, "{sent:?} sent, not {names:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Until the call says `wanted` of the sound shared without a picture.
async fn said_of_it(said: &mut mpsc::UnboundedReceiver<CallEvent>, wanted: OnlySoundNews) {
    let mut heard = Vec::new();
    let until = async {
        while let Some(event) = said.recv().await {
            if let CallEvent::OnlySound(news) = event {
                if news == wanted {
                    return;
                }
                heard.push(news);
            }
        }
    };
    let said = tokio::time::timeout(T, until).await;
    said.unwrap_or_else(|_| panic!("{wanted:?} never said, only {heard:?}"));
}

async fn reconnects(
    call: &LiveKitCall,
    said: &mut mpsc::UnboundedReceiver<CallEvent>,
    how: SimulateScenario,
) {
    call.room.simulate_scenario(how).await.unwrap();
    let back = async { while !matches!(said.recv().await, Some(CallEvent::Reconnected)) {} };
    tokio::time::timeout(T, back).await.expect("back");
}

#[tokio::test(flavor = "multi_thread")]
async fn not_one_packet_comes_until_you_listen() {
    for first in [true, false] {
        let Some(heard) = Heard::in_a_call_with(ONLY_SOUND, first, false).await else {
            return;
        };
        heard.nothing_comes("before anyone pressed Listen").await;
        // A volume alone asks for nothing, nor does listening to somebody else.
        let ada = &heard.ada.identity;
        heard.you.set_share_volume(ada, ShareVolume::FULL);
        heard.listens_to(Some("somebody-else"));
        heard.nothing_comes("pressed for somebody else").await;
        assert!(!heard.sound().unwrap().is_desired(), "not even asked for");
        assert_eq!(heard.packets().await, 0);
        assert!(heard.witness.frames().is_empty(), "it never came");

        for _ in 0..2 {
            heard.listens_to_ada();
            heard.comes_to_hear(SHARE, 100.0).await;
            heard.listens_to(None);
            heard.nothing_comes("no longer listened to").await;
        }
        heard.ends().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_share_doesnt_let_a_programs_sound_in_nor_the_other_way_round() {
    let Some(mut heard) = Heard::in_a_call_with(ONLY_SOUND, true, false).await else {
        return;
    };
    // Their screen has none.
    heard.open();
    heard.nothing_comes("as the share was opened").await;
    assert!(!heard.adas(ONLY_SOUND).await.is_desired());

    // Both at once, as our own app never sends them.
    heard.ada.shares_as("tone", NEXT).await;
    let screens = heard.adas("tone").await;
    heard.comes_to_hear(NEXT, 100.0).await;
    assert_eq!(heard.packets_named(ONLY_SOUND).await, 0);
    assert!(!heard.adas(ONLY_SOUND).await.is_desired());
    heard.close();
    heard.nothing_comes("closed again").await;

    heard.listens_to_ada();
    heard.comes_to_hear(SHARE, 100.0).await;
    let before = heard.packets_named("tone").await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(heard.packets_named("tone").await, before);
    assert!(!screens.is_enabled(), "the screen's stays paused");
    // Closing the share, once more, doesn't end what you listen to.
    heard.open();
    heard.close();
    tokio::time::sleep(ON_ITS_WAY).await;
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn listening_to_bo_stops_ada() {
    let Some(heard) = Heard::in_a_call_with(ONLY_SOUND, true, false).await else {
        return;
    };
    let (bo, _said) = shares_a_program(&heard, &SHARING).await;
    let (ada, who) = (heard.ada.identity.clone(), name_of(&bo));
    for _ in 0..2 {
        heard.listens_to(Some(&ada));
        heard.comes_to_hear(SHARE, 100.0).await;
        heard.listens_to(Some(&who));
        heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;
        tokio::time::sleep(LAST_PACKETS).await;
        let before = heard.packets_from(&ada).await;
        tokio::time::sleep(QUIET).await;
        assert_eq!(heard.packets_from(&ada).await, before, "ada's still come");
        // Hers would drown his.
        heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;
    }
    heard.listens_to(None);
    heard.nothing_comes("listening to nobody").await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_plays_at_your_volume_and_never_while_youre_deafened() {
    let Some(heard) = Heard::in_a_call_with(ONLY_SOUND, true, true).await else {
        return;
    };
    let ada = &heard.ada.identity;
    heard.listens_to_ada();
    heard.nothing_comes("deafened as you joined").await;
    assert!(!heard.sound().unwrap().is_desired(), "not even asked for");
    heard.you.apply(controls(false, false));
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.you.listen(Some((ada, ShareVolume::new(30))));
    heard.comes_to_hear(SHARE, 30.0).await;
    heard.you.listen(Some((ada, ShareVolume::SILENT)));
    heard.nothing_comes("turned all the way down").await;
    heard.listens_to_ada();
    heard.comes_to_hear(SHARE, 100.0).await;

    heard.you.apply(controls(true, false));
    heard.nothing_comes("deafened").await;
    heard.listens_to(None);
    heard.you.apply(controls(false, false));
    heard.nothing_comes("stopped while deafened").await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_is_a_quarter_as_loud_while_someone_you_hear_talks() {
    let Some(mut heard) = Heard::in_a_call_with(ONLY_SOUND, true, false).await else {
        return;
    };
    heard.you.apply(CallControls {
        quieter_shares: true,
        ..controls(false, false)
    });
    heard.listens_to_ada();
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ada.says(TrackSource::Microphone, talking()).await;
    heard.comes_to_hear(SHARE, 25.1).await;
    heard.ada.stops(TrackSource::Microphone).await;
    heard.comes_to_hear(SHARE, 100.0).await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_of_yours_changes_nothing_about_whom_you_listen_to() {
    let Some(mut heard) = Heard::in_a_call_with(ONLY_SOUND, true, false).await else {
        return;
    };
    for how in [
        SimulateScenario::FullReconnect,
        SimulateScenario::SignalReconnect,
    ] {
        heard.reconnects(how).await;
        heard.sees_a_sound().await;
        heard.nothing_comes("nobody's, after a reconnect").await;
    }
    for how in [
        SimulateScenario::FullReconnect,
        SimulateScenario::SignalReconnect,
    ] {
        heard.listens_to_ada();
        heard.comes_to_hear(SHARE, 100.0).await;
        heard.reconnects(how).await;
        heard.comes_to_hear(SHARE, 100.0).await;
        heard.listens_to(None);
        heard.nothing_comes("stopped, after a reconnect").await;
    }
    heard.ends().await;
}

/// The SDK publishes it anew then; it must be the same kind of sound still.
#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_of_the_sharers_brings_it_back_to_who_listens_alone() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares_a_program(&heard, &SHARING).await;
    let who = name_of(&bo);
    for how in [
        SimulateScenario::FullReconnect,
        SimulateScenario::SignalReconnect,
    ] {
        comes_to_send(&bo, &[ONLY_SOUND]).await;
        reconnects(&bo, &mut said, how).await;
        comes_to_send(&bo, &[ONLY_SOUND]).await;
        // Whoever opens a share of his doesn't get it.
        heard.you.set_share_volume(&who, ShareVolume::FULL);
        heard
            .you
            .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
        heard.nothing_comes("unasked, after his reconnect").await;
        heard.you.unwatch(&who, ShareSlot::First);
        heard.listens_to(Some(&who));
        heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;
        heard.listens_to(None);
    }
    bo.stop_only_sound();
    comes_to_send(&bo, &[]).await;
    reconnects(&bo, &mut said, SimulateScenario::FullReconnect).await;
    tokio::time::sleep(QUIET).await;
    comes_to_send(&bo, &[]).await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// Also on one server's word alone, ours or the media server's. Your own mute is about your
/// voice, and doesn't touch it.
#[tokio::test(flavor = "multi_thread")]
async fn a_mute_for_everyone_silences_it_until_its_over_and_your_own_doesnt() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    // The first mute is from before.
    let (bo, mut said) = shares_a_program(&heard, &MUTED).await;
    heard.listens_to(Some(&name_of(&bo)));
    for _ in 0..2 {
        said_of_it(&mut said, OnlySoundNews::Silenced(true)).await;
        heard.shares.stays_quiet(QUIET, "while muted").await;
        comes_to_send(&bo, &[]).await;
        heard.lets_send(&bo, &SHARING).await;
        said_of_it(&mut said, OnlySoundNews::Silenced(false)).await;
        heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;
        heard.lets_send(&bo, &MUTED).await;
    }
    heard.lets_send(&bo, &SHARING).await;
    heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;

    bo.hold_back(true);
    said_of_it(&mut said, OnlySoundNews::Silenced(true)).await;
    heard.shares.stays_quiet(QUIET, "while held back").await;
    bo.hold_back(false);
    said_of_it(&mut said, OnlySoundNews::Silenced(false)).await;
    heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;

    for (send, deafened) in [(true, false), (false, true)] {
        bo.apply(CallControls {
            send,
            ..controls(deafened, false)
        });
        tokio::time::sleep(ON_ITS_WAY).await;
        heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;
    }

    // Stopped while muted, it doesn't come back.
    heard.lets_send(&bo, &MUTED).await;
    said_of_it(&mut said, OnlySoundNews::Silenced(true)).await;
    bo.stop_only_sound();
    heard.lets_send(&bo, &SHARING).await;
    heard.shares.stays_quiet(QUIET, "after it stopped").await;
    comes_to_send(&bo, &[]).await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// One person has one sound. Each reaches only those who asked for that one.
#[tokio::test(flavor = "multi_thread")]
async fn a_screens_sound_and_a_programs_take_each_others_place() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares_a_drawn_screen(&heard, &SHARING).await;
    let who = name_of(&bo);
    heard.you.set_share_volume(&who, ShareVolume::FULL);
    heard
        .you
        .watch(&who, ShareSlot::First, ShareFrames::new(|_| {}));
    for _ in 0..2 {
        said_of_sound(&mut said, ShareSoundState::On).await;
        comes_to_send(&bo, &["screen_audio"]).await;
        heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;

        bo.share_only_sound(PLAYER).await.unwrap();
        said_of_it(&mut said, OnlySoundNews::Silenced(false)).await;
        comes_to_send(&bo, &[ONLY_SOUND]).await;
        heard.nothing_comes("watching, not listening").await;
        heard.listens_to(Some(&who));
        heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;

        // Another program in its place, for whoever listens on.
        bo.share_only_sound(BROWSER).await.unwrap();
        heard.shares.comes_to_hear(BROWSER_PLAYS, DRAWN_AT).await;
        comes_to_send(&bo, &[ONLY_SOUND]).await;

        heard.listens_to(None);
        bo.share_sound(true, 0);
    }
    said_of_sound(&mut said, ShareSoundState::On).await;
    comes_to_send(&bo, &["screen_audio"]).await;
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    assert!(sent_from(&bo, TrackSource::Screenshare), "all along");
    // Stopping what isn't on stops nothing else.
    bo.stop_only_sound();
    tokio::time::sleep(ON_ITS_WAY).await;
    heard.shares.comes_to_hear(DRAWN, DRAWN_AT).await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_screen_share_comes_and_goes_beside_it() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, mut said) = shares_a_program(&heard, &SHARING).await;
    heard.listens_to(Some(&name_of(&bo)));
    heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;
    let goes_on = async |when: &str| {
        tokio::time::sleep(ON_ITS_WAY).await;
        assert_eq!(sounds_sent(&bo), [ONLY_SOUND], "{when}");
        heard.shares.comes_to_hear(PLAYS, DRAWN_AT).await;
    };
    bo.share(ShareSlot::First, ShareTarget::Screen(1), true)
        .await
        .unwrap();
    goes_on("a share began").await;
    // Its sound isn't on.
    bo.share_sound(false, 0);
    goes_on("its sound was turned off").await;
    bo.share(ShareSlot::First, ShareTarget::Screen(2), true)
        .await
        .unwrap();
    goes_on("another took its place").await;
    bo.stop_sharing(ShareSlot::First).await;
    goes_on("it was stopped").await;

    // Lost in a reconnect, it's the share alone that is over.
    bo.share(ShareSlot::First, ShareTarget::Screen(1), true)
        .await
        .unwrap();
    let me = bo.room.local_participant();
    for (sid, publication) in me.track_publications() {
        if publication.source() == TrackSource::Screenshare {
            me.unpublish_track(&sid).await.unwrap();
        }
    }
    let how = SimulateScenario::FullReconnect;
    bo.room.simulate_scenario(how).await.unwrap();
    let ended = async { while !matches!(said.recv().await, Some(CallEvent::ShareEnded(..))) {} };
    tokio::time::timeout(T, ended).await.expect("said");
    comes_to_send(&bo, &[ONLY_SOUND]).await;
    goes_on("it was lost").await;
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_isnt_there_cant_be_shared() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, _said) = joins(&heard, &SHARING, None).await;
    let shared = bo.share_only_sound(99).await;
    assert!(matches!(shared, Err(CallError::Share(_))), "{shared:?}");
    assert!(!sent_from(&bo, SOUND));
    Box::new(bo).hang_up().await;
    heard.ends().await;
}

/// Your side alone: what is captured, and what is said of it.
#[tokio::test(flavor = "multi_thread")]
async fn whoever_shares_a_program_hears_that_it_wont_start_or_that_it_ended() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let room = heard.you.room.clone();
    let (events, mut said) = CallEvents::channel();
    let own = OwnSound::new(events);
    let program = Arc::new(Moody::default());
    let capturing = async |wanted: usize| {
        let until = Instant::now() + T;
        while program.running.load(Ordering::SeqCst) != wanted {
            assert!(Instant::now() < until, "{wanted} should be capturing");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    program.refuses.store(true, Ordering::SeqCst);
    let refused = own.share_program(room.clone(), program.clone()).await;
    assert!(matches!(refused, Err(CallError::Share(why)) if why == "not today"));
    program.refuses.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(said.try_recv().is_err(), "said once, to who waits for it");

    // This call may send its microphone alone: captured, and not sent.
    let shared = own.share_program(room.clone(), program.clone()).await;
    assert!(shared.is_ok(), "{shared:?}");
    capturing(1).await;
    said_of_it(&mut said, OnlySoundNews::Silenced(true)).await;
    let out = program.out.lock().unwrap().clone().unwrap();
    for why in [Some(Unheard::OutputOff), None] {
        out.unheard(why);
        said_of_it(&mut said, OnlySoundNews::Unheard(why)).await;
    }
    out.ended(CaptureEnd::SourceClosed);
    said_of_it(&mut said, OnlySoundNews::Ended(CaptureEnd::SourceClosed)).await;
    capturing(0).await;

    // Called off, or another asked for, while it starts.
    program.slow.store(true, Ordering::SeqCst);
    let stopped = own.share_program(room.clone(), program.clone());
    own.stop_program(room.clone());
    let replaced = own.share_program(room.clone(), program.clone());
    let last = own.share_program(room.clone(), program.clone());
    program.slow.store(false, Ordering::SeqCst);
    assert!(matches!(stopped.await, Err(CallError::ShareCancelled)));
    assert!(matches!(replaced.await, Err(CallError::ShareCancelled)));
    assert!(last.await.is_ok());
    capturing(1).await;

    // The word of one that is over doesn't count, and with the call all is over.
    let late = program.out.lock().unwrap().clone().unwrap();
    own.fall_silent();
    capturing(0).await;
    late.unheard(Some(Unheard::NothingComes));
    late.ended(CaptureEnd::Failed("late".into()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Ok(event) = said.try_recv() {
        assert_eq!(event, CallEvent::OnlySound(OnlySoundNews::Silenced(true)));
    }
    heard.ends().await;
}

/// The screen going off would lock the computer, and that ends what you share.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_screen_stays_on_while_you_share_a_program() {
    let Some(heard) = Heard::in_a_call(true, false).await else {
        return;
    };
    let (bo, _said) = shares_a_program(&heard, &SHARING).await;
    // That it ends with the capture is `crate::awake`'s test: others share here meanwhile.
    assert!(crate::awake::tests::kept_on(
        "sharing a program's sound in a call"
    ));
    Box::new(bo).hang_up().await;
    heard.ends().await;
}
