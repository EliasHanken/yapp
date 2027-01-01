//! Two shares of one person at once (`share.second.v1`): each is on, watched and stopped
//! without the other.

use super::*;
use yapp_protocol::version::{SHARE_SECOND, app_features};

const SCREEN: ShareTarget = ShareTarget::Screen(1);

/// Alice and bob in a call, each with an engine, and what alice shares as bob sees it.
struct Two {
    env: Env,
    on_alice: Arc<FakeEngine>,
    on_bob: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
}

async fn in_a_call(pool: PgPool) -> Two {
    let env = env(pool).await;
    let (on_alice, on_bob) = (Arc::default(), Arc::default());
    let alice = device(&env, env.origin(), "alice", "alice", &on_alice).await;
    let bob = device(&env, env.origin(), "bob", "bob", &on_bob).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    join(&bob, lounge).await;
    Two {
        env,
        on_alice,
        on_bob,
        alice,
        bob,
        lounge,
    }
}

impl Two {
    fn hers(&self, slot: ShareSlot) -> ShareId {
        ShareId::new(self.env.s.alice, slot)
    }

    /// Bob comes to see alice share these, the first and the second.
    async fn bob_sees(&self, want: [Option<ShareKind>; 2]) -> bool {
        let seen = || {
            let seats = self.bob.voice_in(self.lounge);
            let hers = seats.into_iter().find(|s| s.user_id == self.env.s.alice)?;
            Some(ShareSlot::BOTH.map(|slot| hers.share(slot).and_then(|share| share.kind)))
        };
        eventually(T, || async { seen() == Some(want) }).await
    }

    /// Alice comes to read whether bob watches her first, and her second.
    async fn names_bob(&self, want: [bool; 2]) -> bool {
        let want = want.map(|on| Some(on.then_some(self.env.s.bob).into_iter().collect()));
        let said = || ShareSlot::BOTH.map(|slot| self.alice.share_watchers(self.hers(slot)));
        eventually(T, || async { said() == want }).await
    }

    async fn bob_receives(&self, want: [bool; 2]) -> bool {
        let receives = || ShareSlot::BOTH.map(|slot| self.on_bob.watches(0, self.hers(slot)));
        eventually(T, || async { receives() == want }).await
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_share_starts_and_stops_without_the_first(pool: PgPool) {
    let two = in_a_call(pool).await;
    let (window, screen) = (Some(ShareKind::Window), Some(ShareKind::Screen));
    assert!(two.alice.may_share_two());
    two.alice.share_screen(WINDOW).await.unwrap();
    (two.alice.start_share(ShareSlot::Second, SCREEN))
        .await
        .unwrap();
    assert!(two.bob_sees([window, screen]).await);
    two.on_alice.with(0, |c| {
        assert_eq!(
            (&c.shared[..], &c.seconds[..]),
            (&[WINDOW][..], &[SCREEN][..])
        );
        assert_eq!(
            (c.stops, c.second_stops),
            (0, 0),
            "neither took the other's place"
        );
    });

    // The first alone, as an older app has it: the second stays the second.
    two.alice.stop_screen_share().await;
    assert!(two.bob_sees([None, screen]).await);
    assert_eq!(
        two.alice.your_share(ShareSlot::Second),
        ScreenShare::On(SCREEN)
    );
    two.alice.share_screen(WINDOW).await.unwrap();
    assert!(two.bob_sees([window, screen]).await);

    // The second's window closes.
    let gone = CallEvent::ShareEnded(ShareSlot::Second, CaptureEnd::SourceClosed);
    two.on_alice.report(0, gone);
    assert!(two.bob_sees([window, None]).await);
    assert_eq!(two.alice.screen_share(), ScreenShare::On(WINDOW));
    let stopped = ScreenShare::Stopped(ShareStop::SourceClosed);
    assert_eq!(two.alice.your_share(ShareSlot::Second), stopped);
    let stops = two.on_alice.with(0, |c| (c.stops, c.second_stops));
    assert_eq!(stops, (1, 1));

    // Both go with the call.
    (two.alice.start_share(ShareSlot::Second, SCREEN))
        .await
        .unwrap();
    assert!(two.bob_sees([window, screen]).await);
    two.alice.leave_voice().await.unwrap();
    let left = || async {
        ShareSlot::BOTH.map(|slot| two.alice.your_share(slot))
            == [(); 2].map(|()| ScreenShare::Stopped(ShareStop::Left))
    };
    assert!(eventually(T, left).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_one_share_shows_isnt_shared_in_the_other_too(pool: PgPool) {
    let two = in_a_call(pool).await;
    let (first, second) = (ShareSlot::First, ShareSlot::Second);
    let already = Err(ShareError::AlreadyShared);
    two.alice.share_screen(SCREEN).await.unwrap();
    assert_eq!(two.alice.start_share(second, SCREEN).await, already);
    two.on_alice
        .with(0, |c| assert!(c.seconds.is_empty(), "never captured"));

    two.alice.start_share(second, WINDOW).await.unwrap();
    assert_eq!(two.alice.switch_share(second, SCREEN).await, already);
    assert_eq!(two.alice.switch_share(first, WINDOW).await, already);
    let on = ShareSlot::BOTH.map(|slot| two.alice.your_share(slot));
    assert_eq!(on, [SCREEN, WINDOW].map(ScreenShare::On), "both go on");

    // Once the first is over, the second may show it.
    two.alice.stop_screen_share().await;
    two.alice.stop_share(second).await;
    two.alice.start_share(second, SCREEN).await.unwrap();
}

/// It doesn't say what was picked, so picking in it twice is no reason to refuse.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_systems_picker_can_be_used_for_both(pool: PgPool) {
    let two = in_a_call(pool).await;
    for slot in ShareSlot::BOTH {
        let picked = two.alice.start_share(slot, ShareTarget::SystemPicker).await;
        assert_eq!(picked, Ok(()), "{slot:?}");
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_app_in_only_the_second_share_counts_as_seen(pool: PgPool) {
    let two = in_a_call(pool).await;
    two.alice.share_screen(SCREEN).await.unwrap();
    assert_eq!(two.alice.app_in_your_shares(), Some(AppInShare::LeftOut));
    two.alice.set_hides_app_in_shares(false);
    two.on_alice.shares_show_us.store(true, Ordering::SeqCst);
    (two.alice
        .start_share(ShareSlot::Second, ShareTarget::Screen(2)))
    .await
    .unwrap();
    let of = ShareSlot::BOTH.map(|slot| two.alice.app_in_share(slot));
    assert_eq!(of, [Some(AppInShare::LeftOut), Some(AppInShare::Seen)]);
    assert_eq!(two.alice.app_in_your_shares(), Some(AppInShare::Seen));
    two.alice.stop_share(ShareSlot::Second).await;
    assert_eq!(two.alice.app_in_your_shares(), Some(AppInShare::LeftOut));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn watching_one_of_two_shares_fetches_and_names_you_for_that_one_only(pool: PgPool) {
    let two = in_a_call(pool).await;
    let (first, second) = (two.hers(ShareSlot::First), two.hers(ShareSlot::Second));
    two.alice.share_screen(WINDOW).await.unwrap();
    (two.alice.start_share(ShareSlot::Second, SCREEN))
        .await
        .unwrap();
    assert!((two.bob_sees([Some(ShareKind::Window), Some(ShareKind::Screen)])).await);

    two.bob.watch_share(second);
    assert!(two.bob_receives([false, true]).await);
    assert!(two.names_bob([false, true]).await, "she reads which one");
    let volumes = two.on_bob.with(0, |c| c.volumes.len());
    assert_eq!(
        volumes, 0,
        "the sound is the first's, which he hasn't opened"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!two.on_bob.watches(0, first), "nor later");

    two.bob.watch_share(first);
    assert!(two.bob_receives([true, true]).await && two.names_bob([true, true]).await);
    two.bob.unwatch_share(second);
    assert!(two.bob_receives([true, false]).await && two.names_bob([true, false]).await);

    // The first ends: the second isn't opened in its place.
    two.alice.stop_screen_share().await;
    assert!(two.bob_receives([false, false]).await);
    assert!(two.bob.watched_shares().is_empty());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn both_shares_go_on_as_the_same_when_the_connection_was_lost(pool: PgPool) {
    let env = env(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let via = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, via, "alice", "alice", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;
    alice.share_screen(WINDOW).await.unwrap();
    alice.start_share(ShareSlot::Second, SCREEN).await.unwrap();
    let on = || {
        let seats = alice.voice_in(lounge);
        let seat = seats.into_iter().find(|s| s.user_id == env.s.alice)?;
        Some((seat.sharing?, seat.second_share?))
    };
    assert!(eventually(T, || async { on().is_some() }).await);

    cut_off(&proxy, &alice).await;
    proxy.set_accepting(true);
    back_online(&[&alice]).await;
    assert!(
        eventually(T, || async { on().is_some() }).await,
        "told again"
    );
    engine.with(0, |c| assert_eq!((c.stops, c.second_stops), (0, 0)));
}

/// It couldn't tell anyone of the second: so nothing is captured.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_from_before_the_second_share_takes_one(pool: PgPool) {
    let env = env(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let mut features = app_features();
    features.retain(|feature| *feature != SHARE_SECOND);
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        features,
        ..env.config(env.origin(), "alice")
    };
    let alice = ClientHandle::login(config, "alice", support::PW, None)
        .await
        .unwrap();
    back_online(&[&alice]).await;
    let lounge = voice_channel(&env, &alice).await;
    join(&alice, lounge).await;

    alice.share_screen(WINDOW).await.unwrap();
    assert!(!alice.may_share_two());
    let refused = alice.start_share(ShareSlot::Second, SCREEN).await;
    assert_eq!(refused, Err(ShareError::OneOnly));
    engine.with(0, |c| assert!(c.seconds.is_empty(), "never captured"));
    assert_eq!(
        alice.screen_share(),
        ScreenShare::On(WINDOW),
        "that goes on"
    );
}
