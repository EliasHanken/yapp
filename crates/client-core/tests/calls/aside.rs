//! Talking aside, the app's side (docs/plans/2026-12-22-side-talk.md, slice 2): what its
//! engine is told, and when, against our real server. That nobody else gets the sound is
//! the engine's to see to (`crates/media-livekit`, `call/aside_tests.rs`).

use std::collections::BTreeSet;

use yapp_client_core::call::{AsideError, AsideWay, TalkingAside};
use yapp_domain::UserId;
use yapp_protocol::aside::AsideDto;
use yapp_protocol::version::{FEATURES, VOICE_ASIDE};
use yapp_server::app::Config;

use super::*;

/// Someone in the call, and their engine.
struct Side {
    app: ClientHandle,
    engine: Arc<FakeEngine>,
    id: UserId,
    proxy: FaultProxy,
}

impl Side {
    async fn of(env: &Env, name: &str, id: UserId, speaks: bool) -> Side {
        let engine = Arc::new(FakeEngine::default());
        let proxy = FaultProxy::start(env.addr).await;
        let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
        let named = |feature: &&str| speaks || *feature != VOICE_ASIDE;
        let config = ClientConfig {
            call_engine: Some(engine.clone()),
            features: FEATURES.iter().copied().filter(named).collect(),
            ..env.config(origin, name)
        };
        let app = signed_in(config, name).await;
        Side {
            app,
            engine,
            id,
            proxy,
        }
    }

    /// What the engine of the latest call was told last.
    fn told(&self) -> Aside {
        let calls = self.engine.calls.lock().unwrap();
        let last = calls.last().and_then(|call| call.asides.last());
        last.cloned().unwrap_or_default()
    }

    fn times_told(&self) -> usize {
        let calls = self.engine.calls.lock().unwrap();
        calls.iter().map(|call| call.asides.len()).sum()
    }

    async fn comes_to(&self, told: Aside) {
        let same = eventually(T, || async { self.told() == told }).await;
        assert!(same, "told {:?}, not {told:?}", self.told());
    }

    /// Plays the talking aside of exactly `whose`.
    async fn hears(&self, whose: &[&Side]) {
        let whose: HashSet<String> = whose.iter().map(|one| one.id.to_string()).collect();
        let now = || {
            let calls = self.engine.calls.lock().unwrap();
            let last = calls.last().and_then(|call| call.hears_aside.last());
            last.cloned().unwrap_or_default()
        };
        let same = eventually(T, || async { now() == whose }).await;
        assert!(same, "plays {:?}, not {whose:?}", now());
    }

    fn says(&self, way: AsideWay) {
        let call = self.engine.placed() - 1;
        self.engine.report(call, CallEvent::Aside(way));
    }

    /// The latest call may have let the room hear you.
    fn was_open(&self) -> bool {
        let calls = self.engine.calls.lock().unwrap();
        calls.last().is_some_and(|call| call.was_open)
    }

    fn looks_for_unheard(&self) -> bool {
        let calls = self.engine.calls.lock().unwrap();
        calls.last().is_some_and(|call| call.looks_for_unheard)
    }

    async fn is_open(&self) {
        let open = eventually(T, || async { self.was_open() }).await;
        assert!(open, "the room never hears you again");
    }

    /// The call is lost, and `meanwhile` is done while another is connecting.
    async fn loses_the_call(&self, meanwhile: impl FnOnce(&ClientHandle)) {
        let (placed, tried) = (self.engine.placed(), self.engine.attempts());
        self.engine.hold.store(true, Ordering::SeqCst);
        self.engine
            .report(placed - 1, CallEvent::Ended(CallEnd::Lost));
        let connecting = || async { self.engine.attempts() > tried };
        assert!(eventually(T, connecting).await, "connecting again");
        meanwhile(&self.app);
        self.engine.release();
        let again = || async { self.engine.placed() > placed };
        assert!(eventually(T, again).await, "connected again");
    }

    async fn shows(&self, is: impl Fn(&Option<TalkingAside>) -> bool) {
        let shown = eventually(T, || async { is(&self.app.talking_aside()) }).await;
        assert!(shown, "shows {:?}", self.app.talking_aside());
    }
}

/// Alice, bob and carol in a room; alice is you.
struct Three {
    alice: Side,
    bob: Side,
    carol: Side,
    room: ChannelId,
    media: Arc<FakeMediaServer>,
    env: Env,
}

impl Three {
    async fn new(pool: PgPool) -> Three {
        let (env, media) = env_with_media(pool).await;
        sqlx::query(
            "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')",
        )
        .bind(env.s.ws_a.as_uuid())
        .bind(env.s.carol.as_uuid())
        .execute(&env.pool)
        .await
        .unwrap();
        let alice = Side::of(&env, "alice", env.s.alice, true).await;
        let bob = Side::of(&env, "bob", env.s.bob, true).await;
        let carol = Side::of(&env, "carol", env.s.carol, true).await;
        let room = voice_channel(&env, &alice.app).await;
        for one in [&alice, &bob, &carol] {
            one.app.join_voice(room).await.unwrap();
            assert!(state_becomes(&one.app, CallState::Connected).await);
        }
        let three = Three {
            alice,
            bob,
            carol,
            room,
            media,
            env,
        };
        for one in three.all() {
            let all = || async { one.app.voice_in(room).len() == 3 };
            assert!(eventually(T, all).await);
        }
        three
    }

    fn all(&self) -> [&Side; 3] {
        [&self.alice, &self.bob, &self.carol]
    }

    /// What alice's engine is to be told.
    fn aside(&self, to: &[&Side], held: bool, may_talk: bool) -> Aside {
        let names = |of: &[&Side]| of.iter().map(|one| one.id.to_string()).collect();
        Aside {
            to: names(to),
            everyone: names(&[&self.bob, &self.carol]),
            held,
            may_talk,
        }
    }

    /// What carol sees of alice: whoever isn't meant sees it too.
    fn seen(&self) -> Option<AsideDto> {
        let seats = self.carol.app.voice_in(self.room);
        let alice = seats.iter().find(|seat| seat.user_id == self.alice.id);
        alice.and_then(|seat| seat.aside)
    }

    async fn shows(&self, to: &[&Side], talking: bool) {
        let to: BTreeSet<UserId> = to.iter().map(|one| one.id).collect();
        let same = |seen: Option<AsideDto>| match seen {
            Some(aside) => {
                aside.to.people().collect::<BTreeSet<_>>() == to && aside.talking == talking
            }
            None => to.is_empty() && !talking,
        };
        let shown = eventually(T, || async { same(self.seen()) }).await;
        assert!(shown, "seen {:?}", self.seen());
    }

    async fn stops(&mut self) {
        self.env.stop_server().await;
        support::gone_offline(&[&self.alice.app, &self.bob.app, &self.carol.app]).await;
    }

    async fn starts(&mut self) {
        let config = Config {
            media: Some(self.media.clone()),
            voice_reclaim: Duration::from_secs(10),
            ..support::server_config()
        };
        self.env.start_server_with(config).await;
        for one in self.all() {
            one.proxy.set_accepting(true);
        }
        support::back_online(&[&self.alice.app, &self.bob.app, &self.carol.app]).await;
    }
}

fn sorted<const N: usize>(mut to: [UserId; N]) -> Vec<UserId> {
    to.sort();
    to.to_vec()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whom_you_choose_the_engine_learns_and_they_alone_play_it(pool: PgPool) {
    let t = Three::new(pool).await;
    assert!(t.alice.app.server_has_asides());
    assert_eq!(t.alice.times_told(), 0, "nothing in a call without");
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
    t.bob.hears(&[&t.alice]).await;
    t.shows(&[&t.bob], false).await;
    t.carol.hears(&[]).await;

    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    t.shows(&[&t.bob], true).await;
    t.alice.says(AsideWay::Open);
    let to = vec![t.bob.id];
    t.alice
        .shows(|now| {
            now.as_ref().is_some_and(|now| {
                now.to == to && now.held && now.way == AsideWay::Open && now.refused.is_none()
            })
        })
        .await;
    t.alice.app.hold_aside(false);
    t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
    t.shows(&[&t.bob], false).await;

    // In place of him.
    t.alice.app.talk_aside_to(&[t.carol.id]).await.unwrap();
    t.alice.comes_to(t.aside(&[&t.carol], false, true)).await;
    t.bob.hears(&[]).await;
    t.carol.hears(&[&t.alice]).await;

    t.alice.app.end_aside();
    t.alice.comes_to(t.aside(&[], false, false)).await;
    t.carol.hears(&[]).await;
    t.shows(&[], false).await;
    t.alice.shows(Option::is_none).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nothing_goes_to_anyone_before_the_server_agreed(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.proxy.set_holding_downstream(true);
    let (app, bob) = (t.alice.app.clone(), t.bob.id);
    let asking = tokio::spawn(async move { app.talk_aside_to(&[bob]).await });
    t.shows(&[&t.bob], false).await;
    // The key, too early, goes to nobody: you believe it's for bob alone.
    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[], true, false)).await;
    let nobody = |now: &TalkingAside| now.held && now.to.is_empty();
    t.alice.shows(|now| now.as_ref().is_some_and(nobody)).await;
    tokio::time::sleep(ms(300)).await;
    assert_eq!(t.alice.told(), t.aside(&[], true, false));
    t.alice.proxy.set_holding_downstream(false);
    asking.await.unwrap().unwrap();
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
}

/// The key goes down before the server says no.
/// The driver may be busy: what you say as the key goes down isn't to wait for it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_room_is_shut_out_the_moment_the_key_goes_down(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.hold_aside(true);
    assert_eq!(t.alice.times_told(), 0, "you chose nobody");
    t.alice.app.hold_aside(false);
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
    // Nothing else runs between these two.
    t.alice.app.hold_aside(true);
    assert!(t.alice.told().held);
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    // Up again before the driver looked: the room hears you all the same.
    for _ in 0..20 {
        t.alice.app.hold_aside(false);
        t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
        t.alice.app.hold_aside(true);
        assert!(t.alice.told().held);
        t.alice.app.hold_aside(false);
        t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
        tokio::time::sleep(ms(5)).await;
        assert!(!t.alice.told().held);
        t.alice.app.hold_aside(true);
    }
    t.alice.app.hold_aside(false);
    t.alice.app.end_aside();
    t.alice.shows(|yours| yours.is_none()).await;
    let told = t.alice.times_told();
    t.alice.app.hold_aside(true);
    assert_eq!(t.alice.times_told(), told, "nobody is chosen any more");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_no_with_the_key_down_doesnt_open_you_to_the_room(pool: PgPool) {
    let t = Three::new(pool).await;
    t.bob.app.set_reachable_aside(false).await.unwrap();
    t.alice.proxy.set_holding_downstream(true);
    let (app, bob) = (t.alice.app.clone(), t.bob.id);
    let asking = tokio::spawn(async move { app.talk_aside_to(&[bob]).await });
    // Asked by then.
    tokio::time::sleep(ms(200)).await;
    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[], true, false)).await;
    t.alice.proxy.set_holding_downstream(false);
    assert!(asking.await.unwrap().is_err());
    tokio::time::sleep(ms(200)).await;
    assert_eq!(
        t.alice.told(),
        t.aside(&[], true, false),
        "until you let go"
    );
    t.alice.app.hold_aside(false);
    t.alice.comes_to(t.aside(&[], false, false)).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_you_take_off_hears_no_more_before_the_server_answered(pool: PgPool) {
    let t = Three::new(pool).await;
    let both = [t.bob.id, t.carol.id];
    t.alice.app.talk_aside_to(&both).await.unwrap();
    t.alice.app.hold_aside(true);
    t.alice
        .comes_to(t.aside(&[&t.bob, &t.carol], true, true))
        .await;
    t.shows(&[&t.bob, &t.carol], true).await;
    t.alice.proxy.set_holding_downstream(true);
    let (app, carol) = (t.alice.app.clone(), t.carol.id);
    let asking = tokio::spawn(async move { app.talk_aside_to(&[carol]).await });
    t.alice.comes_to(t.aside(&[&t.carol], true, true)).await;
    assert!(!asking.is_finished(), "nothing was answered yet");
    t.alice.proxy.set_holding_downstream(false);
    asking.await.unwrap().unwrap();
    t.alice.comes_to(t.aside(&[&t.carol], true, true)).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_cant_be_reached_is_named_and_whom_you_had_chosen_stands(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.talk_aside_to(&[t.carol.id]).await.unwrap();
    t.alice.comes_to(t.aside(&[&t.carol], false, true)).await;
    assert!(t.bob.app.reachable_aside().await.unwrap());
    t.bob.app.set_reachable_aside(false).await.unwrap();
    assert!(!t.bob.app.reachable_aside().await.unwrap());
    let before = t.alice.times_told();
    let both = [t.bob.id, t.carol.id];
    match t.alice.app.talk_aside_to(&both).await {
        Err(AsideError::Unreachable { who, message }) => {
            assert_eq!(who, Some(t.bob.id), "to go on without him");
            assert_eq!(message, "Bob can't be reached aside.");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(t.alice.times_told(), before);
    assert_eq!(t.alice.told(), t.aside(&[&t.carol], false, true));
    // Not in the call: nobody to name.
    t.bob.app.leave_voice().await.unwrap();
    let gone = || async { t.alice.app.voice_in(t.room).len() == 2 };
    assert!(eventually(T, gone).await);
    let refused = t.alice.app.talk_aside_to(&both).await;
    let nobody = |e: &AsideError| matches!(e, AsideError::Unreachable { who: None, .. });
    assert!(refused.as_ref().is_err_and(nobody), "{refused:?}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_cant_be_reached_any_more_goes_and_the_room_still_hears_nothing(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice
        .app
        .talk_aside_to(&[t.bob.id, t.carol.id])
        .await
        .unwrap();
    t.alice.app.hold_aside(true);
    t.alice
        .comes_to(t.aside(&[&t.bob, &t.carol], true, true))
        .await;
    let both = sorted([t.bob.id, t.carol.id]);
    t.alice
        .shows(|now| now.as_ref().is_some_and(|now| now.to == both))
        .await;
    t.bob.app.set_reachable_aside(false).await.unwrap();
    t.alice.comes_to(t.aside(&[&t.carol], true, true)).await;
    t.bob.hears(&[]).await;
    t.carol.app.set_reachable_aside(false).await.unwrap();
    // Nobody is left, and the key is still down: not the room, then.
    t.alice.comes_to(t.aside(&[], true, false)).await;
    let nobody = |now: &TalkingAside| now.to.is_empty() && now.held && now.way == AsideWay::Off;
    t.alice.shows(|now| now.as_ref().is_some_and(nobody)).await;
    t.alice.app.hold_aside(false);
    t.alice.comes_to(t.aside(&[], false, false)).await;
    t.alice.shows(Option::is_none).await;
    // And holding it again means nothing.
    let before = t.alice.times_told();
    t.alice.app.hold_aside(true);
    tokio::time::sleep(ms(200)).await;
    assert_eq!(t.alice.times_told(), before);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn refused_as_you_talk_nobody_hears_you_until_you_let_go(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    t.alice.app.set_self_deaf(true).await.unwrap();
    let deaf = || async {
        let seats = t.carol.app.voice_in(t.room);
        seats
            .iter()
            .any(|seat| seat.user_id == t.alice.id && seat.self_deaf)
    };
    assert!(eventually(T, deaf).await);
    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[&t.bob], true, false)).await;
    let why = "You're deafened: undeafen to talk aside.";
    t.alice
        .shows(|now| {
            now.as_ref()
                .is_some_and(|now| now.refused.as_deref() == Some(why))
        })
        .await;
    t.shows(&[&t.bob], false).await;
    t.alice.app.hold_aside(false);
    t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
    t.alice.app.set_self_deaf(false).await.unwrap();
    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    t.shows(&[&t.bob], true).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_lost_connection_stops_it_and_it_goes_on_once_the_server_agreed_again(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    // The server knows by then: lost on the way, it isn't said again before the next press.
    t.shows(&[&t.bob], true).await;
    t.alice.proxy.set_accepting(false);
    t.alice.proxy.cut_all().await;
    t.alice.comes_to(t.aside(&[&t.bob], true, false)).await;
    let waits = |now: &TalkingAside| now.held && now.way == AsideWay::GettingReady;
    t.alice.shows(|now| now.as_ref().is_some_and(waits)).await;
    t.alice.proxy.set_accepting(true);
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    t.shows(&[&t.bob], true).await;
    // Let go of offline, it's told once back.
    t.alice.proxy.set_accepting(false);
    t.alice.proxy.cut_all().await;
    t.alice.comes_to(t.aside(&[&t.bob], true, false)).await;
    t.alice.app.hold_aside(false);
    t.alice.comes_to(t.aside(&[&t.bob], false, false)).await;
    t.alice.proxy.set_accepting(true);
    t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
    t.shows(&[&t.bob], false).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_restarted_is_asked_again_and_its_no_ends_it(pool: PgPool) {
    let mut t = Three::new(pool).await;
    t.alice
        .app
        .talk_aside_to(&[t.bob.id, t.carol.id])
        .await
        .unwrap();
    t.alice
        .comes_to(t.aside(&[&t.bob, &t.carol], false, true))
        .await;
    t.stops().await;
    t.starts().await;
    t.alice
        .comes_to(t.aside(&[&t.bob, &t.carol], false, true))
        .await;
    t.bob.hears(&[&t.alice]).await;
    // Once more, and bob has turned it off since.
    t.stops().await;
    sqlx::query("UPDATE users SET aside_reachable = false WHERE id = $1")
        .bind(t.bob.id.as_uuid())
        .execute(&t.env.pool)
        .await
        .unwrap();
    t.starts().await;
    t.alice.comes_to(t.aside(&[&t.carol], false, true)).await;
    t.stops().await;
    sqlx::query("UPDATE users SET aside_reachable = false")
        .execute(&t.env.pool)
        .await
        .unwrap();
    t.starts().await;
    t.alice.comes_to(t.aside(&[], false, false)).await;
    t.alice.shows(Option::is_none).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn it_ends_with_the_call(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    t.alice.app.leave_voice().await.unwrap();
    t.alice.shows(Option::is_none).await;
    let refused = t.alice.app.talk_aside_to(&[t.bob.id]).await;
    assert_eq!(refused, Err(AsideError::NotInCall));
    // The key is still down as you come back: that word isn't for the room either.
    t.alice.app.join_voice(t.room).await.unwrap();
    t.alice.comes_to(t.aside(&[], true, false)).await;
    let to_nobody = |now: &TalkingAside| now.held && now.to.is_empty();
    t.alice
        .shows(|now| now.as_ref().is_some_and(to_nobody))
        .await;
    assert!(!t.alice.was_open());
    t.alice.app.hold_aside(false);
    t.alice.comes_to(t.aside(&[], false, false)).await;
    t.alice.shows(Option::is_none).await;
}

/// The call is connected anew by itself, and the room hears nothing in its first moment.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_connected_anew_with_the_key_down_isnt_open_to_the_room(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    t.alice.app.hold_aside(true);
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    t.alice.loses_the_call(|_| {}).await;
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    tokio::time::sleep(ms(300)).await;
    assert!(!t.alice.was_open(), "the key was down all along");
    // Pressed and let go of while connecting, too.
    t.alice.app.hold_aside(false);
    t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
    t.alice.loses_the_call(|app| app.hold_aside(true)).await;
    t.alice.comes_to(t.aside(&[&t.bob], true, true)).await;
    tokio::time::sleep(ms(300)).await;
    assert!(!t.alice.was_open(), "it was down before it was connected");
    t.alice.loses_the_call(|app| app.hold_aside(false)).await;
    t.alice.comes_to(t.aside(&[&t.bob], false, true)).await;
    t.alice.is_open().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_talks_aside_to_others_doesnt_show_as_speaking(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    let speaks = || {
        for one in [&t.bob, &t.carol] {
            let heard = HeardSpeaker {
                identity: t.alice.id.to_string(),
                level: 0.5,
            };
            one.engine.report(0, CallEvent::Speakers(vec![heard]));
        }
    };
    speaks();
    let shown = || async { t.carol.app.is_speaking(t.alice.id) };
    assert!(eventually(T, shown).await, "to the room");
    t.alice.app.hold_aside(true);
    t.shows(&[&t.bob], true).await;
    speaks();
    let to_bob = || async { t.bob.app.is_speaking(t.alice.id) };
    assert!(eventually(T, to_bob).await);
    let hidden = || async { !t.carol.app.is_speaking(t.alice.id) };
    assert!(eventually(T, hidden).await, "not to carol");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whom_you_cant_hear_is_named(pool: PgPool) {
    let t = Three::new(pool).await;
    let looks = || async { t.alice.looks_for_unheard() };
    assert!(eventually(T, looks).await, "its call was told to look");
    let mut events = t.alice.app.events();
    let who = vec![t.bob.id.to_string(), "a-bot-not-ours".into()];
    t.alice.engine.report(0, CallEvent::Unheard(who));
    told(&mut events, ClientEvent::AsideChanged).await;
    assert_eq!(t.alice.app.unheard(), [t.bob.id]);
    t.alice.engine.report(0, CallEvent::Unheard(Vec::new()));
    told(&mut events, ClientEvent::AsideChanged).await;
    assert!(t.alice.app.unheard().is_empty());
}

/// Alice's voice is kept from carol meanwhile: nothing of it comes, and nothing is wrong.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_talks_aside_without_you_isnt_cut_off(pool: PgPool) {
    let t = Three::new(pool).await;
    t.alice.app.talk_aside_to(&[t.bob.id]).await.unwrap();
    t.alice.app.hold_aside(true);
    t.shows(&[&t.bob], true).await;
    let mut sample = relayed(40, t.alice.id, None);
    sample.people[0].voice = Some(7);
    let mut a_second = async || {
        sample.arrived = Some(sample.arrived.unwrap_or(0) + 1);
        *t.carol.engine.stats.now.lock().unwrap() = sample.clone();
        let samples = || t.carol.engine.stats.samples.load(Ordering::SeqCst);
        let before = samples();
        assert!(eventually(T, || async { samples() > before }).await);
        delay_for(&t.carol.app, t.alice.id).is_some_and(|alice| alice.cut_off)
    };
    for _ in 0..6 {
        assert!(!a_second().await);
    }
    t.alice.app.hold_aside(false);
    t.shows(&[&t.bob], false).await;
    assert!(!a_second().await, "her voice takes a moment to come back");
    let mut gone = false;
    for _ in 0..8 {
        gone = gone || a_second().await;
    }
    assert!(gone, "it never does");
}

/// An app from before side talk.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_app_that_doesnt_speak_it_has_nothing_of_it(pool: PgPool) {
    let (env, _) = env_with_media(pool).await;
    let alice = Side::of(&env, "alice", env.s.alice, false).await;
    let room = voice_channel(&env, &alice.app).await;
    alice.app.join_voice(room).await.unwrap();
    assert!(state_becomes(&alice.app, CallState::Connected).await);
    assert!(!alice.app.server_has_asides());
    let refused = alice.app.talk_aside_to(&[env.s.bob]).await;
    assert!(
        matches!(refused, Err(AsideError::Refused(_))),
        "{refused:?}"
    );
    alice.app.hold_aside(true);
    tokio::time::sleep(ms(200)).await;
    assert_eq!(alice.times_told(), 0);
    assert!(!alice.looks_for_unheard());
    alice.loses_the_call(|_| {}).await;
    alice.is_open().await;
}
