//! Showing something else in a share that is on ([`ClientHandle::switch_share`]): it never
//! ends for those who watch.

use super::*;

const SCREEN: ShareTarget = ShareTarget::Screen(1);

/// Alice and bob in a call. Alice shares [`WINDOW`], and bob watches.
struct Watched {
    env: Env,
    on_alice: Arc<FakeEngine>,
    on_bob: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
}

async fn watched(pool: PgPool) -> Watched {
    let env = env(pool).await;
    let (on_alice, on_bob): (Arc<FakeEngine>, Arc<FakeEngine>) = Default::default();
    *on_alice.sound_of.lock().unwrap() = Some(SoundOf::App(Some("Films".into())));
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    assert!(shows(&bob, lounge, env.s.alice, Some(ShareKind::Window)).await);
    bob.watch_share(env.s.alice);
    let receives = || async { on_bob.watches(0, env.s.alice) };
    assert!(eventually(T, receives).await);
    Watched {
        env,
        on_alice,
        on_bob,
        alice,
        bob,
        lounge,
    }
}

/// The engine's word that it shows `target` now.
fn now_shows(target: ShareTarget, started: ShareStarted) -> CallEvent {
    CallEvent::ShareSwitched(ShareSlot::First, target, started)
}

impl Watched {
    /// Alice comes to be about to show `target`, or nothing else.
    async fn is_switching(&self, to: Option<ShareTarget>) -> bool {
        let is = || async { self.alice.switching_share(ShareSlot::First) == to };
        eventually(T, is).await
    }

    fn bob_receives(&self) -> bool {
        self.on_bob.watches(0, self.env.s.alice)
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_switch_keeps_the_share_and_those_who_watch(pool: PgPool) {
    let w = watched(pool).await;
    let hers = w.env.s.alice;
    let began = since(&w.bob, w.lounge, hers).expect("on");
    w.alice.send_share_sound(true, 0);
    let asked = || async { w.on_alice.sounds() == [true] };
    assert!(eventually(T, asked).await);
    w.on_alice
        .report(0, CallEvent::ShareSound(ShareSoundState::On));
    let sound = |state: Option<ShareSoundState>| {
        let alice = &w.alice;
        let is = move || {
            let state = state.clone();
            async move { alice.your_share_sound().map(|s| s.state) == state }
        };
        eventually(T, is)
    };
    assert!(sound(Some(ShareSoundState::On)).await);

    let switching = tokio::spawn(w.alice.switch_share(ShareSlot::First, SCREEN));
    assert!(w.is_switching(Some(SCREEN)).await);
    assert_eq!(
        w.alice.screen_share(),
        ScreenShare::On(WINDOW),
        "until the new one is there"
    );
    // What the old one says meanwhile is of the old one.
    let shows_us = CallEvent::ShareShowsThisApp(ShareSlot::First, true);
    w.on_alice.report(0, shows_us);
    let started = ShareStarted {
        leaves_app_out: true,
        sound: Some(SoundOf::Computer),
        ..ShareStarted::default()
    };
    w.on_alice.report(0, now_shows(SCREEN, started));
    assert_eq!(switching.await.unwrap(), Ok(()));
    assert_eq!(w.alice.screen_share(), ScreenShare::On(SCREEN));
    assert_eq!(w.alice.switching_share(ShareSlot::First), None);
    assert_eq!(
        w.alice.app_in_share(ShareSlot::First),
        Some(AppInShare::LeftOut),
        "decided anew"
    );
    let sound = w.alice.your_share_sound().expect("the screen's");
    assert_eq!(sound.of, SoundOf::Computer);
    assert_eq!(
        sound.state,
        ShareSoundState::Off,
        "never goes along by itself"
    );

    assert!(shows(&w.bob, w.lounge, hers, Some(ShareKind::Screen)).await);
    assert_eq!(since(&w.bob, w.lounge, hers), Some(began), "the same share");
    assert!(w.bob_receives());
    assert_eq!(
        w.bob.watched_shares(),
        std::collections::HashSet::from([hers.into()])
    );
    w.on_alice.with(0, |c| {
        assert_eq!(c.stops, 0);
        assert_eq!(c.shared, [WINDOW]);
        assert_eq!(c.switched, [(ShareSlot::First, SCREEN, true)]);
    });
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_switch_that_comes_to_nothing_leaves_what_you_share(pool: PgPool) {
    let w = watched(pool).await;
    w.on_alice.cancel_shares.store(true, Ordering::SeqCst);
    let picker = ShareTarget::SystemPicker;
    let cancelled = w.alice.switch_share(ShareSlot::First, picker).await;
    assert_eq!(cancelled, Err(ShareError::Cancelled));
    w.on_alice.cancel_shares.store(false, Ordering::SeqCst);
    w.on_alice.refuse_shares.store(true, Ordering::SeqCst);
    let refused = w.alice.switch_share(ShareSlot::First, SCREEN).await;
    assert!(
        matches!(&refused, Err(ShareError::Failed(why)) if why.contains("gone")),
        "{refused:?}"
    );
    assert_eq!(w.alice.screen_share(), ScreenShare::On(WINDOW));
    assert_eq!(w.alice.switching_share(ShareSlot::First), None);
    assert!(w.bob_receives());
    w.on_alice.with(0, |c| assert_eq!(c.stops, 0));

    // It showed after all, a moment after it was given up: that's what is said.
    w.on_alice
        .report(0, now_shows(SCREEN, ShareStarted::default()));
    let on = || async { w.alice.screen_share() == ScreenShare::On(SCREEN) };
    assert!(eventually(T, on).await);
}

/// The window may close while you pick another. Sharing that one would then be a start.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_switch_never_starts_a_share(pool: PgPool) {
    let w = watched(pool).await;
    w.on_alice.report(
        0,
        CallEvent::ShareEnded(ShareSlot::First, CaptureEnd::SourceClosed),
    );
    let ended = ScreenShare::Stopped(ShareStop::SourceClosed);
    assert!(eventually(T, || async { w.alice.screen_share() == ended }).await);
    let late = w.alice.switch_share(ShareSlot::First, SCREEN).await;
    assert_eq!(late, Err(ShareError::Stopped));
    w.on_alice
        .report(0, now_shows(SCREEN, ShareStarted::default()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(w.alice.screen_share(), ended);
    w.on_alice.with(0, |c| {
        assert_eq!(c.shared, [WINDOW]);
        assert!(c.switched.is_empty());
    });
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn stopping_while_you_switch_stops_it_all(pool: PgPool) {
    let w = watched(pool).await;
    let switching = tokio::spawn(w.alice.switch_share(ShareSlot::First, SCREEN));
    assert!(w.is_switching(Some(SCREEN)).await);
    let another = w.alice.start_share(ShareSlot::Second, SCREEN).await;
    assert_eq!(another, Err(ShareError::Busy), "one at a time");
    w.alice.stop_screen_share().await;
    assert_eq!(switching.await.unwrap(), Err(ShareError::Stopped));
    assert_eq!(w.alice.screen_share(), ScreenShare::Stopped(ShareStop::You));
    assert_eq!(w.alice.switching_share(ShareSlot::First), None);
    w.on_alice.with(0, |c| assert_eq!(c.stops, 1));
    assert!(shows(&w.bob, w.lounge, w.env.s.alice, None).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn each_of_two_shares_is_switched_alone(pool: PgPool) {
    let w = watched(pool).await;
    let (second, other) = (ShareSlot::Second, ShareTarget::Window(8));
    w.alice.start_share(second, SCREEN).await.unwrap();
    let switching = tokio::spawn(w.alice.switch_share(second, other));
    let is = || async { w.alice.switching_share(second) == Some(other) };
    assert!(eventually(T, is).await);
    assert_eq!(w.alice.switching_share(ShareSlot::First), None);
    let news = CallEvent::ShareSwitched(second, other, ShareStarted::default());
    w.on_alice.report(0, news);
    assert_eq!(switching.await.unwrap(), Ok(()));
    assert_eq!(w.alice.your_share(second), ScreenShare::On(other));
    assert_eq!(w.alice.screen_share(), ScreenShare::On(WINDOW));
    w.on_alice
        .with(0, |c| assert_eq!((c.stops, c.second_stops), (0, 0)));
}

/// Films' sound was turned on just as the whole screen took its place: the computer's stays off.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn turning_on_the_sound_of_the_one_before_does_nothing(pool: PgPool) {
    let w = watched(pool).await;
    let first = ShareSlot::First;
    let seen = w.alice.share_switches(first);
    let switching = tokio::spawn(w.alice.switch_share(first, SCREEN));
    assert!(w.is_switching(Some(SCREEN)).await);
    let started = ShareStarted {
        sound: Some(SoundOf::Computer),
        ..ShareStarted::default()
    };
    w.on_alice.report(0, now_shows(SCREEN, started));
    assert_eq!(switching.await.unwrap(), Ok(()));
    w.alice.send_share_sound(true, seen);
    w.alice.send_share_sound(false, seen);
    let asked = || async { !w.on_alice.sounds().is_empty() };
    assert!(eventually(T, asked).await);
    assert_eq!(w.on_alice.sounds(), [false], "only off always counts");
    w.alice
        .send_share_sound(true, w.alice.share_switches(first));
    let asked = || async { w.on_alice.sounds() == [false, true] };
    assert!(eventually(T, asked).await);
}
