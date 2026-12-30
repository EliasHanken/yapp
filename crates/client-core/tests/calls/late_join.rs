//! A join that failed ("couldn't join") may still have got the seat: the server's answer was
//! lost, and its word on the seat is late. Nothing opens by itself then, and the seat is given
//! back. Whatever you press meanwhile still counts.
//!
//! Here an answer is lost with its connection, once the server has done what was asked. An app
//! that gives up after a moment would do too, but on a slow computer it also gives up on what
//! should work.

use super::*;

/// Something is on its way for this long.
const ON_ITS_WAY: Duration = Duration::from_millis(250);

struct Late {
    env: Env,
    /// Between alice's app and the server.
    way: FaultProxy,
    engine: Arc<FakeEngine>,
    alice: ClientHandle,
    bob: ClientHandle,
    lounge: ChannelId,
    studio: ChannelId,
}

async fn late(pool: PgPool) -> Late {
    let (env, _) = env_with_media(pool).await;
    let way = FaultProxy::start(env.addr).await;
    let origin = Url::parse(&format!("http://{}", way.addr())).unwrap();
    let engine = Arc::new(FakeEngine::default());
    let config = ClientConfig {
        call_engine: Some(engine.clone()),
        ..env.config(origin, "laptop")
    };
    let alice = ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap();
    let bob = env.client("bob").await;
    support::back_online(&[&alice, &bob]).await;
    let lounge = voice_channel(&env, &alice).await;
    let studio = voice_channel_called(&env, &alice, "studio").await;
    Late {
        env,
        way,
        engine,
        alice,
        bob,
        lounge,
        studio,
    }
}

/// How the app asks to join `room`, up to what comes after the path.
fn join_request(room: ChannelId) -> String {
    format!("PUT /v1/channels/{room}/voice ")
}

impl Late {
    /// Where the server has alice.
    fn seat(&self) -> Option<ChannelId> {
        self.env.hub.voice_channel_of(self.alice.user().id)
    }

    /// The server's words to alice's app wait from here on.
    fn hold(&self) {
        self.way.set_holding_downstream(true);
    }

    fn release(&self) {
        self.way.set_holding_downstream(false);
    }

    /// alice presses Join on the lounge, gets the seat, and is told that it failed. The word on
    /// the seat waits.
    async fn couldnt_join(&self) {
        self.hold();
        self.couldnt_join_in(self.lounge).await;
    }

    /// [`Self::couldnt_join`] in `room`, with what waits already waiting.
    async fn couldnt_join_in(&self, room: ChannelId) {
        let joined = join_soon(&self.alice, room);
        self.lose_the_held_answer(&join_request(room)).await;
        assert_eq!(self.seat(), Some(room), "it did get there");
        let joined = joined.await.unwrap();
        assert!(matches!(joined, Err(ClientError::Network(_))), "{joined:?}");
    }

    /// The answer to `request` won't come, whether the server has one yet or not, and the app
    /// knows.
    async fn lose_the_answer(&self, request: &str) {
        let cut = || self.way.cut_unanswered(request);
        assert!(eventually(T, cut).await, "never asked: {request}");
    }

    /// [`Self::lose_the_answer`], once the server has done it and answered, with that held back.
    async fn lose_the_held_answer(&self, request: &str) {
        let held = || self.way.holds_answer(request);
        assert!(eventually(T, held).await, "never answered: {request}");
        self.lose_the_answer(request).await;
    }

    /// alice joins `room`, which works. If not: whether the server was asked, and how long ago.
    async fn joins(&self, room: ChannelId) {
        let join = join_request(room);
        let (before, from) = (self.way.asked_for(&join), std::time::Instant::now());
        if let Err(e) = self.alice.join_voice(room).await {
            let asked = self.way.asked_for(&join) - before;
            let (took, seat) = (from.elapsed(), self.seat());
            panic!("{e:?} after {took:?}, asked {asked} times, her seat: {seat:?}");
        }
    }

    /// alice's app has the server's word that she's in `room`.
    async fn hears_of_the_seat(&self, room: ChannelId) {
        let here = || async { self.alice.voice_here() == Some(room) };
        assert!(eventually(T, here).await, "no word on the seat");
    }

    /// Nobody has alice in the lounge any more, and her app opened nothing.
    async fn given_back(&self) {
        let out = || async {
            self.seat().is_none() && seen_by(&self.bob, &self.alice, self.lounge).is_none()
        };
        assert!(eventually(T, out).await, "the others still see her there");
        a_while().await;
        assert_eq!(self.seat(), None);
        assert_eq!(self.alice.voice_here(), None);
        assert_eq!(self.alice.call_state(), CallState::Idle);
        assert_eq!(self.calls(), 0, "a call began by itself");
    }

    /// alice is in `room`, heard, and that lasts.
    async fn stays_in(&self, room: ChannelId) {
        assert!(state_becomes(&self.alice, CallState::Connected).await);
        a_while().await;
        assert_eq!(self.seat(), Some(room));
        assert_eq!(self.alice.voice_here(), Some(room));
        assert_eq!(self.alice.call_state(), CallState::Connected);
        assert!(self.alice.mic_open());
    }

    fn calls(&self) -> usize {
        self.engine.calls.lock().unwrap().len()
    }
}

/// Long enough for what's going to happen, a call beginning or ending above all.
async fn a_while() {
    tokio::time::sleep(Duration::from_secs(1)).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_seat_given_after_couldnt_join_opens_nothing(pool: PgPool) {
    let l = late(pool).await;
    l.couldnt_join().await;
    l.release();
    l.given_back().await;

    l.joins(l.lounge).await;
    l.stays_in(l.lounge).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn nor_when_the_connection_was_cut_and_made_again(pool: PgPool) {
    let l = late(pool).await;
    l.couldnt_join().await;
    l.way.set_accepting(false);
    l.way.cut_all().await;
    support::gone_offline(&[&l.alice]).await;
    l.release();
    l.way.set_accepting(true);
    support::back_online(&[&l.alice]).await;
    l.given_back().await;

    l.joins(l.lounge).await;
    l.stays_in(l.lounge).await;
}

/// The others shouldn't go on seeing alice there because the first try didn't get through.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_seat_is_given_back_until_the_server_has_it(pool: PgPool) {
    let l = late(pool).await;
    l.couldnt_join().await;
    // The gateway goes on; no request gets through.
    l.way.set_accepting(false);
    l.release();
    a_while().await;
    l.way.set_accepting(true);
    l.given_back().await;
}

/// The seat's word was there before the app gave up, only the answer wasn't: alice is in,
/// and isn't told otherwise.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_seat_that_came_in_time_counts_without_the_answer(pool: PgPool) {
    let l = late(pool).await;
    let held = slow_after_the_seat(&l).await;
    let joining = join_soon(&l.alice, l.lounge);
    l.hears_of_the_seat(l.lounge).await;
    l.lose_the_answer(&join_request(l.lounge)).await;
    let joined = joining.await.unwrap();
    assert_eq!(l.seat(), Some(l.lounge));
    held.commit().await.unwrap();
    joined.unwrap();
    l.stays_in(l.lounge).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn and_joined_muted_it_stays_muted(pool: PgPool) {
    let l = late(pool).await;
    let held = slow_after_the_seat(&l).await;
    let lost = async {
        l.hears_of_the_seat(l.lounge).await;
        l.lose_the_answer(&join_request(l.lounge)).await;
    };
    let (joined, ()) = tokio::join!(l.alice.join_voice_muted(l.lounge), lost);
    held.commit().await.unwrap();
    joined.unwrap();
    assert!(state_becomes(&l.alice, CallState::Connected).await);
    a_while().await;
    assert!(never_sent(&l.engine));
    assert!(l.alice.voice_choice().self_mute);
    assert_eq!(seen_by(&l.bob, &l.alice, l.lounge), Some((true, false)));
}

/// The database is slow once the seat is taken, until this ends.
async fn slow_after_the_seat(l: &Late) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut held = l.env.pool.begin().await.unwrap();
    sqlx::raw_sql("LOCK TABLE voice_mutes IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    held
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_again_before_the_late_word_counts(pool: PgPool) {
    let l = late(pool).await;
    l.couldnt_join().await;
    let again = join_soon(&l.alice, l.lounge);
    tokio::time::sleep(ON_ITS_WAY).await;
    l.release();
    again.await.unwrap().unwrap();
    l.stays_in(l.lounge).await;
    assert_eq!(l.calls(), 1);
}

/// The late word is in, and the seat about to be given back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_again_right_after_the_late_word_counts(pool: PgPool) {
    let l = late(pool).await;
    for wait in [0, 20, 100, 240, 260, 300, 400] {
        l.couldnt_join().await;
        l.release();
        tokio::time::sleep(Duration::from_millis(wait)).await;
        l.joins(l.lounge).await;
        l.stays_in(l.lounge).await;
        l.alice.leave_voice().await.unwrap();
        let out = || async { l.seat().is_none() && l.alice.call_state() == CallState::Idle };
        assert!(eventually(T, out).await);
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_elsewhere_counts(pool: PgPool) {
    let l = late(pool).await;
    let dm = l.alice.open_direct(&[l.bob.user().id]).await.unwrap();
    a_while().await;
    for (n, room) in [l.studio, dm].into_iter().enumerate() {
        l.couldnt_join().await;
        let elsewhere = join_soon(&l.alice, room);
        tokio::time::sleep(ON_ITS_WAY).await;
        l.release();
        elsewhere.await.unwrap().unwrap();
        l.stays_in(room).await;
        assert_eq!(l.calls(), n + 1, "nothing in the lounge");
        l.alice.leave_voice().await.unwrap();
    }
}

/// Twice in a row, in two rooms: neither opens by itself.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_failed_joins_open_nothing(pool: PgPool) {
    let l = late(pool).await;
    l.couldnt_join().await;
    l.couldnt_join_in(l.studio).await;
    l.release();
    l.given_back().await;
}

/// Leaving while a join is on its way, from another room: out of both.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn leaving_one_room_on_the_way_to_another_is_leaving_both(pool: PgPool) {
    let l = late(pool).await;
    l.joins(l.studio).await;
    l.stays_in(l.studio).await;
    l.hold();
    let joining = join_soon(&l.alice, l.lounge);
    let there = || async { l.seat() == Some(l.lounge) };
    assert!(eventually(T, there).await);
    let lost = async {
        l.lose_the_held_answer(&join_request(l.lounge)).await;
        l.lose_the_held_answer("DELETE /v1/voice ").await;
    };
    // She leaves first: it waits its turn behind the join.
    let (leaving, ()) = tokio::join!(l.alice.leave_voice(), lost);
    assert!(leaving.is_err() && joining.await.unwrap().is_err());
    l.release();
    let out = || async { l.seat().is_none() };
    assert!(eventually(T, out).await);
    a_while().await;
    assert_eq!(l.alice.voice_here(), None);
    assert_eq!(l.calls(), 1, "only the one in the studio");
}

/// In a call already, the server has moved alice on, so she can't stay: she's where she
/// asked to be, but nobody there hears her before she opens her microphone.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn from_another_call_a_late_seat_is_muted(pool: PgPool) {
    let l = late(pool).await;
    l.joins(l.studio).await;
    l.stays_in(l.studio).await;
    l.couldnt_join().await;
    assert_eq!(l.alice.voice_here(), Some(l.studio));
    l.release();
    let there = || async { l.alice.voice_here() == Some(l.lounge) };
    assert!(eventually(T, there).await);
    assert!(state_becomes(&l.alice, CallState::Connected).await);
    a_while().await;
    assert_eq!(l.seat(), Some(l.lounge));
    assert!(!l.alice.mic_open());
    let calls = l.engine.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].controls.iter().all(|c| !c.send));
}

/// Muted after she couldn't join: that's her choice, whatever the late seat says.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_mute_pressed_after_couldnt_join_stays(pool: PgPool) {
    let l = late(pool).await;
    l.couldnt_join().await;
    l.alice.set_self_mute(true).await.unwrap();
    l.release();
    l.given_back().await;
    assert!(l.alice.voice_choice().self_mute);

    l.joins(l.lounge).await;
    assert!(state_becomes(&l.alice, CallState::Connected).await);
    assert!(never_sent(&l.engine));
}

/// alice's phone is in the lounge; the laptop's join never got to the server.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failed_join_leaves_your_other_device_alone(pool: PgPool) {
    let l = late(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let phone = device(&l.env, "alice", "phone", &engine).await;
    phone.join_voice(l.lounge).await.unwrap();
    assert!(state_becomes(&phone, CallState::Connected).await);
    l.way.set_accepting(false);
    l.way.cut_all().await;
    assert!(l.alice.join_voice(l.lounge).await.is_err());
    l.way.set_accepting(true);
    support::back_online(&[&l.alice]).await;
    a_while().await;
    assert_eq!(phone.call_state(), CallState::Connected);
    assert_eq!(l.seat(), Some(l.lounge));
    assert_eq!(l.calls(), 0);
}

/// The laptop couldn't join, so alice sat down there with her phone: it's the phone's seat
/// by the time the laptop hears of its own.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_late_seat_your_other_device_took_since_stays_with_it(pool: PgPool) {
    let l = late(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let phone = device(&l.env, "alice", "phone", &engine).await;
    l.couldnt_join().await;
    phone.join_voice(l.lounge).await.unwrap();
    assert!(state_becomes(&phone, CallState::Connected).await);
    l.release();
    a_while().await;
    assert_eq!(phone.call_state(), CallState::Connected);
    assert_eq!(phone.voice_here(), Some(l.lounge));
    assert_eq!(l.seat(), Some(l.lounge));
    assert_eq!(l.alice.voice_here(), None);
    assert_eq!(l.calls(), 0);
}

/// The laptop couldn't join, and gave its seat back. alice sits down with her phone: the
/// laptop still mutes her there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failed_join_still_lets_you_mute_your_other_device(pool: PgPool) {
    let l = late(pool).await;
    let engine = Arc::new(FakeEngine::default());
    let phone = device(&l.env, "alice", "phone", &engine).await;
    l.couldnt_join().await;
    l.release();
    l.given_back().await;
    phone.join_voice(l.lounge).await.unwrap();
    assert!(state_becomes(&phone, CallState::Connected).await);
    let shown = || async { l.alice.my_voice_channel() == Some(l.lounge) };
    assert!(eventually(T, shown).await);
    l.alice.set_self_mute(true).await.unwrap();
    let muted = || async { seen_by(&l.bob, &l.alice, l.lounge) == Some((true, false)) };
    assert!(eventually(T, muted).await, "her phone is still heard");
    assert!(eventually(T, || async { !phone.mic_open() }).await);
    assert_eq!(l.calls(), 0);
}

/// The late seat's word comes while she's on her way to the studio, which fails too: nobody
/// goes on seeing her in the lounge.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_late_seat_is_given_back_when_the_next_join_fails_too(pool: PgPool) {
    let l = late(pool).await;
    l.couldnt_join().await;
    let mut held = l.env.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE channels IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let on_her_way = async {
        tokio::time::sleep(ON_ITS_WAY).await;
        l.release();
        tokio::time::sleep(ON_ITS_WAY).await;
        l.lose_the_answer(&join_request(l.studio)).await;
    };
    let (joined, ()) = tokio::join!(l.alice.join_voice(l.studio), on_her_way);
    assert!(joined.is_err());
    held.commit().await.unwrap();
    l.given_back().await;
}

/// Joining the room you're in again, to try the microphone again: you were in, and stay in.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_failed_join_of_your_own_room_keeps_you_there(pool: PgPool) {
    let l = late(pool).await;
    l.joins(l.lounge).await;
    l.stays_in(l.lounge).await;
    l.couldnt_join().await;
    l.release();
    l.stays_in(l.lounge).await;
}

/// alice goes on with the call on her phone: the laptop still mutes her there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_taken_over_by_your_phone_can_be_muted_from_the_laptop(pool: PgPool) {
    let l = late(pool).await;
    let phone = device(&l.env, "alice", "phone", &Arc::default()).await;
    l.joins(l.lounge).await;
    l.stays_in(l.lounge).await;
    phone.join_voice(l.lounge).await.unwrap();
    assert!(state_becomes(&phone, CallState::Connected).await);
    let over_there = || async { l.alice.voice_here().is_none() };
    assert!(eventually(T, over_there).await);
    a_while().await;
    assert_eq!(l.alice.my_voice_channel(), Some(l.lounge));
    l.alice.set_self_mute(true).await.unwrap();
    let muted = || async { seen_by(&l.bob, &l.alice, l.lounge) == Some((true, false)) };
    assert!(eventually(T, muted).await, "her phone is still heard");
    assert!(!phone.mic_open());
}
