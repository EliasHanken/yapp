//! The server restarts under a call (`voice.reclaim.v1`, ADR-0013), the app's side with a
//! real server: the call goes on without a gap, as muted as it was, and if it can't, the
//! app is told, and nothing opens the microphone but a press.

use yapp_client_core::{AloneBecause, AloneTimes};
use yapp_server::app::Config;

use super::*;

/// alice and bob in the lounge, and a server that can restart.
struct Night {
    env: Env,
    media: Arc<FakeMediaServer>,
    engine: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
}

async fn night(pool: PgPool) -> Night {
    night_waiting(pool, Duration::from_secs(10)).await
}

/// bob's app waits `patience` for an answer.
async fn night_waiting(pool: PgPool, patience: Duration) -> Night {
    let (env, media) = env_with_media(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &Arc::default()).await;
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        request_timeout: patience,
        ..env.config(env.origin(), "bob")
    };
    let bob = ClientHandle::login(config, "bob", PW, None).await.unwrap();
    support::back_online(&[&bob]).await;
    let lounge = voice_channel(&env, &alice).await;
    for c in [&alice, &bob] {
        c.join_voice(lounge).await.unwrap();
        assert!(state_becomes(c, CallState::Connected).await);
    }
    Night {
        env,
        media,
        engine,
        alice,
        bob,
        lounge,
    }
}

impl Night {
    async fn stops(&mut self) {
        self.env.stop_server().await;
        // Both: what she still shows from before isn't taken for what comes after.
        support::gone_offline(&[&self.alice, &self.bob]).await;
    }

    /// The server starts again, with seats to take back for `moment`.
    async fn starts(&mut self, moment: Duration) {
        let config = Config {
            media: Some(self.media.clone()),
            voice_reclaim: moment,
            ..support::server_config()
        };
        self.env.start_server_with(config).await;
    }

    /// The server restarts, and bob's app asks for his seat, which isn't answered while the
    /// media server is `slow`. alice only looks on: nobody else asks.
    async fn comes_back_to_a_slow_answer(&mut self) {
        self.alice.leave_voice().await.unwrap();
        self.stops().await;
        self.media.slow.store(true, Ordering::SeqCst);
        self.starts(Duration::from_secs(60)).await;
        support::back_online(&[&self.alice]).await;
        // For him, and for the server, which looks by itself too, one look at a time.
        let asked = || async { self.media.waiting.load(Ordering::SeqCst) >= 2 };
        assert!(eventually(BACK_ONLINE, asked).await);
        let bob = self.bob.user().id;
        assert_eq!(self.env.hub.voice_channel_of(bob), None, "not given yet");
    }

    /// Whether the media server still has bob in the room. The server takes him out only as a
    /// seat of his ends, as he may be there: out, he had one.
    fn never_seated(&self) -> bool {
        let who = Occupant::of(self.bob.user().id, self.lounge);
        self.media.present.lock().unwrap().contains(&who)
    }

    /// bob is out for the server, for alice and here, and stays so.
    async fn bob_stays_out(&self) {
        let bob = self.bob.user().id;
        for _ in 0..20 {
            assert_eq!(self.env.hub.voice_channel_of(bob), None);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(seen_by(&self.alice, &self.bob, self.lounge).is_none());
        assert_eq!((self.bob.voice_here(), self.engine.placed()), (None, 1));
    }

    /// bob has his seat again, for the server too.
    async fn bob_is_back(&self) -> bool {
        let back = || async {
            self.bob.voice_known() && self.env.hub.voice_channel_of(self.bob.user().id).is_some()
        };
        eventually(BACK_ONLINE, back).await
    }

    /// The server starts, and bob is muted throughout, for others too, until he unmutes.
    async fn comes_back_muted(&mut self) {
        self.starts(Duration::from_secs(60)).await;
        assert!(self.bob_is_back().await, "{}", self.bob.voice_debug());
        assert!(self.never_stopped() && !self.bob.mic_open());
        let muted =
            || async { seen_by(&self.alice, &self.bob, self.lounge).is_some_and(|(m, _)| m) };
        assert!(eventually(BACK_ONLINE, muted).await);
        assert_eq!(self.engine.call(0).unwrap().1, MUTED);
        self.bob.set_self_mute(false).await.unwrap();
        // The server's older word, that he's back and muted, may still be on its way.
        let open = || async { self.bob.mic_open() };
        assert!(eventually(T, open).await, "a fresh press");
    }

    /// Only one call was ever placed, and it's still up.
    fn never_stopped(&self) -> bool {
        self.engine.placed() == 1 && !self.engine.call(0).unwrap().2
    }

    /// Whether bob is told that the call was lost.
    async fn told_it_is_over(&self, events: &mut Events) -> bool {
        let told = async {
            while let Ok(event) = events.recv().await {
                if let ClientEvent::CallLostToRestart { channel_id } = event {
                    return channel_id == self.lounge;
                }
            }
            false
        };
        tokio::time::timeout(BACK_ONLINE, told)
            .await
            .unwrap_or(false)
    }

    /// bob is out, and stays out until he joins.
    async fn over_until_he_joins(&self) {
        assert_eq!(self.bob.voice_here(), None);
        assert_eq!(self.bob.my_voice_channel(), None);
        let calls = self.engine.placed();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(self.engine.placed(), calls, "nothing opens by itself");
        let hung_up = || async { self.engine.call(calls - 1).unwrap().2 };
        assert!(eventually(T, hung_up).await);
        self.bob.join_voice(self.lounge).await.unwrap();
        let again = || async { self.engine.placed() == calls + 1 };
        assert!(eventually(T, again).await);
    }

    async fn over(mut self) {
        self.env.stop_server().await;
    }
}

type Events = tokio::sync::broadcast::Receiver<ClientEvent>;

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_goes_on_through_a_restart_without_a_gap(pool: PgPool) {
    let mut n = night(pool).await;
    n.stops().await;
    assert_eq!(n.bob.my_voice_channel(), Some(n.lounge));
    n.starts(Duration::from_secs(60)).await;
    assert!(n.bob_is_back().await, "{}", n.bob.voice_debug());
    assert!(n.never_stopped());
    assert!(n.bob.mic_open(), "as open as it was");
    let controls = n.engine.calls.lock().unwrap()[0].controls.clone();
    assert_eq!(controls, [OPEN], "all along");
    let both = || async { n.alice.voice_in(n.lounge).len() == 2 };
    assert!(eventually(BACK_ONLINE, both).await, "and alice sees him");
    n.over().await;
}

/// Back first, alice isn't alone: bob may still be on his way. Once he can't be any more,
/// she is, and her time alone runs from then.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_is_back_first_isnt_alone_yet(pool: PgPool) {
    let (mut env, media) = env_with_media(pool).await;
    let config = ClientConfig {
        call_engine: Some(Arc::new(FakeEngine::default())),
        alone: AloneTimes {
            others_left: Duration::from_secs(1),
            told_for: Duration::from_millis(500),
            ..AloneTimes::default()
        },
        ..env.config(env.origin(), "alice")
    };
    let alice = ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap();
    support::back_online(&[&alice]).await;
    let bob = device(&env, "bob", "bob", &Arc::default()).await;
    let lounge = voice_channel(&env, &alice).await;
    for c in [&bob, &alice] {
        c.join_voice(lounge).await.unwrap();
        assert!(state_becomes(c, CallState::Connected).await);
    }
    let both = || async { alice.voice_in(lounge).len() == 2 };
    assert!(eventually(T, both).await);

    env.stop_server().await;
    let away = || async { alice.connection() != ConnectionState::Online };
    assert!(eventually(T, away).await);
    bob.shutdown().await;
    env.start_server_with(Config {
        media: Some(media.clone()),
        voice_reclaim: Duration::from_secs(20),
        ..support::server_config()
    })
    .await;
    let back = || async { alice.voice_known() && env.hub.voice_channel_of(env.s.alice).is_some() };
    assert!(
        eventually(BACK_ONLINE, back).await,
        "{}",
        alice.voice_debug()
    );
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(alice.voice_here(), Some(lounge));
    assert!(alice.others_coming_back());
    assert_eq!(alice.leaving_alone(), None, "nor told that she leaves");

    let left = || async { alice.voice_here().is_none() };
    assert!(eventually(Duration::from_secs(40), left).await);
    let because = alice.left_alone().map(|left| left.because);
    assert_eq!(because, Some(AloneBecause::OthersLeft));
    env.stop_server().await;
}

/// The media server restarted too: his call finds its way back there by itself, a little
/// later than the app finds the server, which can't give him his seat until then.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_still_on_its_way_back_is_waited_for(pool: PgPool) {
    let mut n = night(pool).await;
    let mut events = n.bob.events();
    n.stops().await;
    let in_their_rooms = std::mem::take(&mut *n.media.present.lock().unwrap());
    n.engine.report(0, CallEvent::Reconnecting);
    n.starts(Duration::from_secs(60)).await;
    let online = || async { n.bob.connection() == ConnectionState::Online };
    assert!(eventually(BACK_ONLINE, online).await);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(n.env.hub.voice_channel_of(n.bob.user().id), None);
    assert_eq!(n.bob.voice_here(), Some(n.lounge), "he isn't out");
    *n.media.present.lock().unwrap() = in_their_rooms;
    n.engine.report(0, CallEvent::Reconnected);
    assert!(n.bob_is_back().await, "{}", n.bob.voice_debug());
    assert!(n.never_stopped() && n.bob.mic_open());
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, ClientEvent::CallLostToRestart { .. }));
    }
    n.over().await;
}

/// Trying out a role lets nothing be pressed, but the call is real and goes on: the app
/// asks for its seat by itself.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_goes_on_through_a_restart_while_trying_out_a_role(pool: PgPool) {
    let mut n = night(pool).await;
    let mut events = n.bob.events();
    let member = yapp_domain::Standing::built_in(yapp_domain::Role::Member);
    n.bob.try_out(n.env.s.ws_a, member, Vec::new());
    n.stops().await;
    n.starts(Duration::from_secs(60)).await;
    assert!(n.bob_is_back().await, "{}", n.bob.voice_debug());
    assert!(n.bob.is_trying_out() && n.never_stopped() && n.bob.mic_open());
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, ClientEvent::CallLostToRestart { .. }));
    }
    n.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muted_while_the_server_was_away_stays_muted(pool: PgPool) {
    let mut n = night(pool).await;
    n.stops().await;
    n.bob.set_self_mute(true).await.unwrap();
    n.comes_back_muted().await;
    n.over().await;
}

/// Unmuting while nobody can be told isn't kept for when the server is back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn unmuting_while_the_server_was_away_takes_another_press(pool: PgPool) {
    let mut n = night(pool).await;
    n.bob.set_self_mute(true).await.unwrap();
    n.stops().await;
    let _ = n.bob.set_self_mute(false).await;
    assert!(!n.bob.mic_open(), "others see bob muted");
    n.comes_back_muted().await;
    n.over().await;
}

/// He comes back when the moment is over, his call still up.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn too_late_the_app_says_the_call_is_over(pool: PgPool) {
    let mut n = night(pool).await;
    let mut events = n.bob.events();
    n.stops().await;
    n.starts(Duration::ZERO).await;
    assert!(n.told_it_is_over(&mut events).await);
    n.over_until_he_joins().await;
    n.over().await;
}

/// The call itself stopped while the server was away: there's nothing to go on with, and
/// joining again takes a press, though the moment isn't over.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_that_stopped_meanwhile_isnt_picked_up_again(pool: PgPool) {
    let mut n = night(pool).await;
    let mut events = n.bob.events();
    n.stops().await;
    n.engine.report(0, CallEvent::Ended(CallEnd::Lost));
    let gone = || async { n.bob.call_state() == CallState::Reconnecting };
    assert!(eventually(T, gone).await);
    n.starts(Duration::from_secs(60)).await;
    assert!(n.told_it_is_over(&mut events).await);
    n.over_until_he_joins().await;
    n.over().await;
}

/// Leaving while the server is away is leaving: it isn't undone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_who_left_meanwhile_isnt_brought_back(pool: PgPool) {
    let mut n = night(pool).await;
    n.stops().await;
    let _ = n.bob.leave_voice().await;
    n.starts(Duration::from_secs(60)).await;
    let online = || async { n.bob.voice_known() };
    assert!(eventually(BACK_ONLINE, online).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let bob = n.bob.user().id;
    assert_eq!(n.env.hub.voice_channel_of(bob), None);
    assert_eq!((n.bob.voice_here(), n.engine.placed()), (None, 1));
    n.over().await;
}

/// He leaves while his seat is still asked for, and it's given to him after that: he isn't
/// left sitting there for the others, with nobody in the call.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_seat_that_comes_after_he_left_is_given_up(pool: PgPool) {
    let mut n = night(pool).await;
    n.comes_back_to_a_slow_answer().await;
    let leaving = async {
        // The leave waits in turn behind the seat.
        let answered = async {
            let out = || async { n.bob.voice_here().is_none() };
            assert!(eventually(T, out).await);
            n.media.slow.store(false, Ordering::SeqCst);
        };
        tokio::join!(n.bob.leave_voice(), answered).0
    };
    leaving.await.unwrap();
    let given = || async { !n.never_seated() };
    assert!(eventually(T, given).await, "{}", n.bob.voice_debug());
    n.bob_stays_out().await;
    n.over().await;
}

/// He gave up waiting before he left: the answer to that no longer seats him.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_seat_he_gave_up_waiting_for_isnt_given_to_him(pool: PgPool) {
    let mut n = night_waiting(pool, Duration::from_secs(3)).await;
    n.comes_back_to_a_slow_answer().await;
    // Behind the seat asked for, until that runs out of time.
    n.bob.leave_voice().await.unwrap();
    n.media.slow.store(false, Ordering::SeqCst);
    let answered = || async { n.media.waiting.load(Ordering::SeqCst) == 0 };
    assert!(eventually(T, answered).await);
    n.bob_stays_out().await;
    assert!(n.never_seated());
    n.over().await;
}

/// He sat down with his laptop while this device wasn't back yet: the call is there now.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn another_device_that_joined_meanwhile_keeps_the_seat(pool: PgPool) {
    taken_elsewhere(pool, false).await;
}

/// The same, and the media server has ended the call here already.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_replaced_by_another_device_isnt_lost(pool: PgPool) {
    taken_elsewhere(pool, true).await;
}

async fn taken_elsewhere(pool: PgPool, replaced: bool) {
    let (env, media) = env_with_media(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = device(&env, "alice", "alice", &Arc::default()).await;
    let bob = device_via(&env, origin, "bob", "bob", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    bob.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&bob, CallState::Connected).await);
    let mut n = Night {
        env,
        media,
        engine,
        alice,
        bob,
        lounge,
    };
    let mut events = n.bob.events();
    proxy.set_accepting(false);
    n.stops().await;
    n.starts(Duration::from_secs(60)).await;
    let laptop = device(&n.env, "bob", "laptop", &Arc::default()).await;
    laptop.join_voice(lounge).await.unwrap();
    if replaced {
        n.engine.report(0, CallEvent::Ended(CallEnd::Replaced));
    }
    proxy.set_accepting(true);

    let elsewhere = || async { n.bob.voice_known() && n.bob.voice_here().is_none() };
    assert!(eventually(BACK_ONLINE, elsewhere).await);
    let hung_up = || async { n.engine.call(0).unwrap().2 };
    assert!(eventually(T, hung_up).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(laptop.voice_here(), Some(lounge));
    assert_eq!(n.bob.voice_here(), None);
    let mut lost = false;
    while let Ok(event) = events.try_recv() {
        lost |= matches!(event, ClientEvent::CallLostToRestart { .. });
    }
    assert!(!lost, "he took it elsewhere: nothing was lost");
    n.over().await;
}
