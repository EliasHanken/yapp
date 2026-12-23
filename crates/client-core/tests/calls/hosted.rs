//! Hosting voice (`voice.host.v1`, T84), the app's side with a real server: what naming
//! the feature promises. Someone moved is told who moved them, from where and to where,
//! before their microphone opens in the new room; they can be in a call without one; and
//! it opens again, when they say so, once they may speak.

use yapp_client_core::MOVED_PAUSE;
use yapp_domain::Level;
use yapp_protocol::voice_host::{HeldBackBy, MoveOutcome};

use super::*;

/// Longer than an open microphone waits, once it may open.
const LONGER: Duration = MOVED_PAUSE.saturating_add(Duration::from_millis(500));

/// bob in the lounge with an open microphone, on a device behind a proxy, and alice, who
/// may move him, watching.
struct Hosted {
    env: Env,
    proxy: FaultProxy,
    engine: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
    studio: ChannelId,
}

async fn hosted(pool: PgPool) -> Hosted {
    let (env, _) = env_with_media(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let alice = env.client("alice").await;
    let online = || async { alice.connection() == ConnectionState::Online };
    assert!(eventually(T, online).await);
    let bob = device_via(&env, origin, "bob", "bob", &engine).await;
    let lounge = voice_channel(&env, &alice).await;
    let room = (env.s.ws_a, "studio", ChannelKind::Public);
    let studio = alice
        .create_channel(room.0, room.1, room.2, ChannelMedium::Voice)
        .await
        .unwrap();
    bob.join_voice(lounge).await.unwrap();
    assert!(state_becomes(&bob, CallState::Connected).await);
    let h = Hosted {
        env,
        proxy,
        engine,
        alice,
        bob,
        lounge,
        studio,
    };
    assert!(h.comes_to_send(0).await, "open to begin with");
    h
}

impl Hosted {
    /// Whether bob's call number `i` ever sent from the microphone.
    fn sent(&self, i: usize) -> bool {
        let calls = self.engine.calls.lock().unwrap();
        calls[i].controls.iter().any(|c| c.send)
    }

    async fn comes_to_send(&self, i: usize) -> bool {
        let sends = || async { self.engine.call(i).is_some_and(|(_, c, _)| c.send) };
        eventually(T, sends).await
    }

    /// Whether bob's call number `i` hasn't sent, and doesn't for longer than the pause.
    async fn stays_closed(&self, i: usize) -> bool {
        tokio::time::sleep(LONGER).await;
        !self.sent(i)
    }

    /// alice moves bob, and his app has the call in the new room.
    async fn move_bob(&self, from: ChannelId, to: ChannelId) {
        let calls = self.engine.placed();
        let moved = self.alice.move_in_voice(self.bob.user().id, from, to).await;
        assert_eq!(moved.unwrap(), MoveOutcome::Moved);
        let there = || async {
            self.engine.placed() > calls
                && self.bob.voice_here() == Some(to)
                && self.bob.call_state() == CallState::Connected
        };
        assert!(eventually(T, there).await, "{}", self.bob.voice_debug());
    }

    /// bob's app shows him he was moved, which goes on in the background as it does there.
    fn tell_bob(&self) -> tokio::task::JoinHandle<()> {
        let bob = self.bob.clone();
        let moved = bob.moved_to_say().expect("something to say");
        tokio::spawn(async move { bob.moved_said(moved).await })
    }

    /// What alice sees of bob: whether he's muted in `room`.
    async fn alice_sees_him_muted(&self, room: ChannelId) -> bool {
        let muted =
            || async { seen_by(&self.alice, &self.bob, room).is_some_and(|(muted, _)| muted) };
        eventually(BACK_ONLINE, muted).await
    }

    async fn over(mut self) {
        self.env.stop_server().await;
    }
}

/// The promise: nothing is sent in the new room before the app has said who moved him,
/// from where and to where, and for a second after.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_moved_is_told_before_their_microphone_opens(pool: PgPool) {
    let h = hosted(pool).await;
    h.move_bob(h.lounge, h.studio).await;
    let moved = h.bob.moved_to_say().expect("the app is told");
    assert_eq!(
        (moved.by, moved.from, moved.to),
        (h.alice.user().id, h.lounge, h.studio)
    );
    assert!(h.engine.call(0).unwrap().2, "out of the lounge");
    assert!(h.stays_closed(1).await, "however long the app takes");

    let told = tokio::time::Instant::now();
    let saying = h.tell_bob();
    while told.elapsed() < MOVED_PAUSE - Duration::from_millis(100) {
        assert!(!h.sent(1), "{:?} after it was said", told.elapsed());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    saying.await.unwrap();
    assert!(h.comes_to_send(1).await, "then it opens by itself");
    assert_eq!(h.engine.placed(), 2, "one call in each room");
    assert_eq!(h.bob.moved_you(), Some(moved), "and the way back is there");
    h.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_muted_is_moved_muted(pool: PgPool) {
    let h = hosted(pool).await;
    h.bob.set_self_mute(true).await.unwrap();
    h.move_bob(h.lounge, h.studio).await;
    h.tell_bob().await.unwrap();
    assert!(h.stays_closed(1).await);
    assert!(h.alice_sees_him_muted(h.studio).await);
    h.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn muting_or_leaving_in_that_second_opens_nothing(pool: PgPool) {
    let h = hosted(pool).await;
    h.move_bob(h.lounge, h.studio).await;
    let saying = h.tell_bob();
    h.bob.set_self_mute(true).await.unwrap();
    saying.await.unwrap();
    assert!(h.stays_closed(1).await, "muted");

    h.bob.set_self_mute(false).await.unwrap();
    assert!(h.comes_to_send(1).await, "a press opens it");
    h.move_bob(h.studio, h.lounge).await;
    let saying = h.tell_bob();
    h.bob.leave_voice().await.unwrap();
    saying.await.unwrap();
    assert!(h.stays_closed(2).await, "left");
    assert_eq!(h.bob.call_state(), CallState::Idle);
    h.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_move_in_that_second_is_said_first_too(pool: PgPool) {
    let h = hosted(pool).await;
    h.move_bob(h.lounge, h.studio).await;
    let first = h.tell_bob();
    h.move_bob(h.studio, h.lounge).await;
    first.await.unwrap();
    assert!(
        h.stays_closed(2).await,
        "the first one's second doesn't count"
    );
    assert!(!h.sent(1));
    h.tell_bob().await.unwrap();
    assert!(h.comes_to_send(2).await);
    h.over().await;
}

/// A connection lost, or a window closed, before the microphone opened: muted, for the
/// others to see, until he presses.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_connection_lost_in_that_second_leaves_you_muted(pool: PgPool) {
    let h = hosted(pool).await;
    h.move_bob(h.lounge, h.studio).await;
    let saying = h.tell_bob();
    h.proxy.set_accepting(false);
    h.proxy.cut_all().await;
    let offline = || async { h.bob.connection() != ConnectionState::Online };
    assert!(eventually(T, offline).await);
    saying.await.unwrap();
    h.proxy.set_accepting(true);
    assert!(h.alice_sees_him_muted(h.studio).await, "told once back");
    tokio::time::sleep(LONGER).await;
    let calls = h.engine.placed();
    assert!((1..calls).all(|i| !h.sent(i)), "nothing opened");
    assert!(h.bob.voice_choice().self_mute);
    h.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_window_closed_in_that_second_leaves_you_muted(pool: PgPool) {
    let h = hosted(pool).await;
    h.move_bob(h.lounge, h.studio).await;
    let saying = h.tell_bob();
    h.bob.moved_unseen().await;
    saying.await.unwrap();
    assert!(h.stays_closed(1).await);
    assert!(h.alice_sees_him_muted(h.studio).await);
    h.bob.set_self_mute(false).await.unwrap();
    assert!(h.comes_to_send(1).await, "a press opens it");
    h.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn going_back_in_that_second_is_heard_only_there(pool: PgPool) {
    let h = hosted(pool).await;
    h.move_bob(h.lounge, h.studio).await;
    let from = h.bob.moved_you().unwrap().from;
    let saying = h.tell_bob();
    h.bob.join_voice(from).await.unwrap();
    assert!(h.comes_to_send(2).await, "back where he was, as he was");
    saying.await.unwrap();
    assert!(!h.sent(1), "the studio never heard him");
    assert_eq!(h.bob.voice_here(), Some(h.lounge));
    assert_eq!(h.bob.moved_you(), None);
    h.over().await;
}

/// Nor does the studio if he doesn't get there: he's muted until he presses.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn going_back_that_fails_in_that_second_leaves_you_muted(pool: PgPool) {
    let h = hosted(pool).await;
    h.move_bob(h.lounge, h.studio).await;
    let saying = h.tell_bob();
    let said = || async { h.bob.moved_to_say().is_none() };
    assert!(eventually(T, said).await);
    let gone = h.bob.join_voice(ChannelId::new()).await;
    assert!(matches!(gone, Err(ClientError::NotFound)), "{gone:?}");
    saying.await.unwrap();
    assert!(h.stays_closed(1).await);
    assert!(h.alice_sees_him_muted(h.studio).await);
    h.bob.set_self_mute(false).await.unwrap();
    assert!(h.comes_to_send(1).await, "a press opens it");
    h.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_disconnected_is_told_by_whom(pool: PgPool) {
    let h = hosted(pool).await;
    let mut events = h.bob.events();
    let bob = h.bob.user().id;
    h.alice.disconnect_from_voice(bob, h.lounge).await.unwrap();
    let by = h.alice.user().id;
    let channel_id = h.lounge;
    told(
        &mut events,
        ClientEvent::VoiceDisconnected { by, channel_id },
    )
    .await;
    assert!(state_becomes(&h.bob, CallState::Idle).await);
    let again = h.alice.disconnect_from_voice(bob, h.lounge).await;
    assert!(matches!(again, Err(ClientError::NotFound)), "{again:?}");
    h.over().await;
}

/// In a call without a microphone, and back with one when he presses: nothing opens by
/// itself.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn someone_muted_for_everyone_knows_why_and_unmutes_once_they_may(pool: PgPool) {
    let h = hosted(pool).await;
    let (ws, bob) = (h.env.s.ws_a, h.bob.user().id);
    h.alice.mute_in_voice(ws, bob, 15).await.unwrap();
    let held = || async {
        h.bob
            .microphone_held_back()
            .is_some_and(|w| w.until.is_some())
    };
    assert!(eventually(T, held).await);
    assert_eq!(h.bob.microphone_held_back().unwrap().by, HeldBackBy::Mute);
    let closed = || async { h.engine.call(0).is_some_and(|(_, c, _)| !c.send) };
    assert!(eventually(T, closed).await);
    let staff = || async { h.alice.voice_in(h.lounge).iter().any(|s| s.muted_by_staff) };
    assert!(eventually(T, staff).await, "the others see why");
    let _ = h.bob.set_self_mute(false).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(closed().await, "unmuting doesn't work");
    assert_eq!(h.bob.call_state(), CallState::Connected, "he hears on");

    h.alice.unmute_in_voice(ws, bob).await.unwrap();
    let free = || async { h.bob.microphone_held_back().is_none() };
    assert!(eventually(T, free).await);
    tokio::time::sleep(LONGER).await;
    assert!(closed().await, "nothing opens by itself");
    h.bob.set_self_mute(false).await.unwrap();
    assert!(h.comes_to_send(0).await, "in the call he was in");
    assert_eq!(h.engine.placed(), 1);
    h.over().await;
}

/// Muted by a moderator while he was deafened: hearing again is only that, and nothing
/// says his unmuting failed.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn undeafening_while_muted_for_everyone_tells_of_no_failed_unmute(pool: PgPool) {
    let h = hosted(pool).await;
    h.bob.set_self_deaf(true).await.unwrap();
    let (ws, bob) = (h.env.s.ws_a, h.bob.user().id);
    h.alice.mute_in_voice(ws, bob, 15).await.unwrap();
    let held = || async { h.bob.microphone_held_back().is_some() };
    assert!(eventually(T, held).await);
    h.bob.set_self_deaf(false).await.unwrap();
    // As long as an echo is waited for, and a bit.
    tokio::time::sleep(Duration::from_millis(5500)).await;
    let debug = h.bob.voice_debug();
    assert_eq!(h.bob.voice_louder_not_told(), None, "{debug}");
    let choice = h.bob.voice_choice();
    assert!(choice.self_mute && !choice.self_deaf, "{debug}");
    h.over().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn members_move_people_once_everyone_may(pool: PgPool) {
    let h = hosted(pool).await;
    let ws = h.env.s.ws_a;
    let bobs = || h.bob.voice_powers(ws, Some(Level::Member));
    assert!(!h.bob.everyone_moves(ws));
    assert!(!bobs().move_to);
    h.alice.set_everyone_moves(ws, true).await.unwrap();
    assert!(h.alice.everyone_moves(ws), "known at once");
    let may = || async { h.bob.everyone_moves(ws) && bobs().move_to };
    assert!(eventually(T, may).await);
    assert!(!bobs().mute, "and only that");
    h.over().await;
}
