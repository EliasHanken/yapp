//! Going direct and back (fast voice slice 7b): two apps in a one-to-one call, against our
//! real server, each with a fake engine. What the two say to each other passes through the
//! server; what each engine is asked is what these look at, above all when this device's
//! addresses (an engine's offer or answer) may go out. Each order of events on its own is
//! `call/direct/course/tests.rs`.

use yapp_client_core::call::{DirectNews, DirectTry};
use yapp_domain::{DirectConnections, UserId};
use yapp_protocol::direct_calls::DirectOffer;
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::version::{CALLS_DIRECT, FEATURES};

use super::*;

mod restart;

/// What an engine was asked of direct connections. A text it gave out says which call and
/// try it was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Offer(DirectTry, String),
    Answer(DirectTry, String, String),
    Accept(DirectTry, String),
    Listen(DirectTry, bool),
    Close,
    Cut(Option<String>),
}

/// While true, a try waits for the other person.
#[derive(Debug, Clone)]
pub struct OnTheirWay(Arc<tokio::sync::watch::Sender<bool>>);

impl Default for OnTheirWay {
    fn default() -> Self {
        OnTheirWay(Arc::new(tokio::sync::watch::Sender::new(false)))
    }
}

pub struct FakeDirect {
    calls: Arc<Mutex<Vec<Placed>>>,
    index: usize,
    slow: Arc<AtomicBool>,
    on_their_way: OnTheirWay,
}

impl FakeDirect {
    pub fn of(call: &FakeCall) -> FakeDirect {
        FakeDirect {
            calls: call.calls.clone(),
            index: call.index,
            slow: call.slow_direct.clone(),
            on_their_way: call.on_their_way.clone(),
        }
    }

    fn asked(&self, asked: Asked) {
        self.calls.lock().unwrap()[self.index].direct.push(asked);
    }

    fn ready<T: Send + 'static>(&self, made: T) -> BoxFuture<'static, Result<T, CallError>> {
        let slow = self.slow.clone();
        Box::pin(async move {
            while slow.load(Ordering::SeqCst) {
                tokio::time::sleep(ms(5)).await;
            }
            Ok(made)
        })
    }
}

impl yapp_client_core::call::DirectWay for FakeDirect {
    fn arrives(&self, _: &str) -> BoxFuture<'static, ()> {
        let mut on_their_way = self.on_their_way.0.subscribe();
        Box::pin(async move {
            let _ = on_their_way.wait_for(|on| !*on).await;
        })
    }

    fn offer(&self, of: DirectTry, who: &str) -> BoxFuture<'static, Result<String, CallError>> {
        self.asked(Asked::Offer(of, who.into()));
        self.ready(format!("offer {}/{}", self.index, of.0))
    }

    fn answer(
        &self,
        of: DirectTry,
        who: &str,
        offer: String,
    ) -> BoxFuture<'static, Result<String, CallError>> {
        self.asked(Asked::Answer(of, who.into(), offer));
        self.ready(format!("answer {}/{}", self.index, of.0))
    }

    fn accept(&self, of: DirectTry, answer: String) -> BoxFuture<'static, Result<(), CallError>> {
        self.asked(Asked::Accept(of, answer));
        self.ready(())
    }

    fn listen(&self, of: DirectTry, directly: bool) {
        self.asked(Asked::Listen(of, directly));
    }

    fn close(&self) {
        self.asked(Asked::Close);
    }

    fn cut(&self, who: Option<&str>) {
        self.asked(Asked::Cut(who.map(str::to_owned)));
    }
}

/// Someone in the call, and their engine.
struct Side {
    app: ClientHandle,
    engine: Arc<FakeEngine>,
    id: UserId,
    proxy: FaultProxy,
}

impl Side {
    async fn of(env: &Env, name: &str, id: UserId, features: &[&'static str]) -> Side {
        let engine = Arc::new(FakeEngine::default());
        let proxy = FaultProxy::start(env.addr).await;
        let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
        let config = ClientConfig {
            call_engine: Some(engine.clone()),
            features: features.to_vec(),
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

    /// What the engine was asked of direct connections in call `i`.
    fn asked(&self, i: usize) -> Vec<Asked> {
        let calls = self.engine.calls.lock().unwrap();
        calls.get(i).map(|c| c.direct.clone()).unwrap_or_default()
    }

    async fn comes_to(&self, i: usize, asked: &[Asked]) {
        let same = eventually(T, || async { self.asked(i) == asked }).await;
        assert!(same, "asked {:?}, not {asked:?}", self.asked(i));
    }

    /// The last thing asked is to end it.
    async fn closes(&self, i: usize) {
        let closed = || async { self.asked(i).last() == Some(&Asked::Close) };
        assert!(eventually(T, closed).await, "asked {:?}", self.asked(i));
    }

    fn says(&self, i: usize, of: DirectTry, news: DirectNews) {
        self.engine.report(i, CallEvent::Direct(of, news));
    }

    fn slow(&self, slow: bool) {
        self.engine.slow_direct.store(slow, Ordering::SeqCst);
    }

    fn offers_made(&self, i: usize) -> usize {
        let asked = self.asked(i);
        let offers = asked.iter().filter(|a| matches!(a, Asked::Offer(..)));
        offers.count()
    }
}

/// Alice and bob, who both wrote in their conversation: whoever has the lower id, which
/// makes the offers, and the other.
struct Two {
    /// First, so the apps end before the server does.
    low: Side,
    high: Side,
    room: ChannelId,
    media: Arc<FakeMediaServer>,
    env: Env,
}

const FIRST: DirectTry = DirectTry(1);
const SECOND: DirectTry = DirectTry(2);

impl Two {
    /// Their apps speak direct calls, also while that's switched off in the app we ship.
    async fn new(pool: PgPool) -> Two {
        Two::speaking(pool, FEATURES).await
    }

    async fn speaking(pool: PgPool, features: &[&'static str]) -> Two {
        let (env, media) = env_with_media(pool).await;
        // Whatever the default is.
        sqlx::query("UPDATE users SET direct_connections = 'talk'")
            .execute(&env.pool)
            .await
            .unwrap();
        let alice = Side::of(&env, "alice", env.s.alice, features).await;
        let bob = Side::of(&env, "bob", env.s.bob, features).await;
        let room = alice.app.open_direct(&[bob.id]).await.unwrap();
        let known = || async { bob.app.directs().unwrap().iter().any(|d| d.id == room) };
        assert!(eventually(T, known).await);
        alice.app.send_message(room, "hi bob").await.unwrap();
        bob.app.send_message(room, "hi alice").await.unwrap();
        let wrote = "SELECT count(DISTINCT author_id) = 2 FROM messages WHERE channel_id = $1";
        let both = || async {
            let wrote = sqlx::query_scalar(wrote).bind(room.as_uuid());
            wrote.fetch_one(&env.pool).await.unwrap()
        };
        assert!(eventually(T, both).await, "both wrote");
        let (low, high) = match alice.id < bob.id {
            true => (alice, bob),
            false => (bob, alice),
        };
        Two {
            low,
            high,
            room,
            media,
            env,
        }
    }

    /// Both in the call, on their `i`th.
    async fn join(&self, i: usize) {
        for side in [&self.low, &self.high] {
            side.app.join_voice(self.room).await.unwrap();
            let up = || async { side.engine.placed() == i + 1 };
            assert!(eventually(T, up).await);
        }
    }

    /// How many signals `side` sent, those the server refused included. Joining a call that
    /// is offered a direct connection counts as one.
    fn sent_by(&self, side: &Side) -> usize {
        let signals = yapp_protocol::http::RateLimitKind::CallSignals;
        self.env.state.counted(signals, side.id)
    }

    /// The one who makes the offers joins first, so what is counted are signals.
    fn sent_by_low(&self) -> usize {
        self.sent_by(&self.low)
    }

    /// `side` chooses never, and nobody is told: neither its app nor the server's calls.
    async fn never_unheard(&self, side: &Side) {
        sqlx::query("UPDATE users SET direct_connections = 'never' WHERE id = $1")
            .bind(side.id.as_uuid())
            .execute(&self.env.pool)
            .await
            .unwrap();
    }

    /// Both hear each other directly.
    async fn directly(&self) {
        self.join(0).await;
        self.connect().await;
    }

    /// The first try of the first call works.
    async fn connect(&self) {
        self.low
            .comes_to(
                0,
                &[
                    Asked::Offer(FIRST, self.high.id.to_string()),
                    Asked::Accept(FIRST, "answer 0/1".into()),
                ],
            )
            .await;
        for side in [&self.low, &self.high] {
            side.says(0, FIRST, DirectNews::Works);
            let listens = || async { side.asked(0).last() == Some(&Asked::Listen(FIRST, true)) };
            assert!(eventually(T, listens).await, "{:?}", side.asked(0));
        }
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_who_talk_go_direct_once_both_are_in_the_call(pool: PgPool) {
    let two = Two::new(pool).await;
    two.low.app.join_voice(two.room).await.unwrap();
    assert!(state_becomes(&two.low.app, CallState::Connected).await);
    tokio::time::sleep(ms(300)).await;
    assert_eq!(two.low.asked(0), [], "ringing someone tells them nothing");

    two.high.app.join_voice(two.room).await.unwrap();
    let (low, high) = (two.low.id.to_string(), two.high.id.to_string());
    let offered = [
        Asked::Offer(FIRST, high),
        Asked::Accept(FIRST, "answer 0/1".into()),
    ];
    two.low.comes_to(0, &offered).await;
    let answered = [Asked::Answer(FIRST, low, "offer 0/1".into())];
    two.high.comes_to(0, &answered).await;

    two.high.says(0, FIRST, DirectNews::Works);
    tokio::time::sleep(ms(500)).await;
    assert_eq!(two.high.asked(0), answered, "it has to hold a moment first");
    let listening = [answered[0].clone(), Asked::Listen(FIRST, true)];
    two.high.comes_to(0, &listening).await;

    // The other one leaves: it ends, and with the call it was offered in.
    two.low.app.leave_voice().await.unwrap();
    two.high.closes(0).await;
}

/// An app that doesn't speak it, as while it's switched off: no address is looked for, no
/// connection made and nothing sent, whatever the server and the other person say.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_app_that_doesnt_speak_it_never_goes_direct_whatever_it_is_told(pool: PgPool) {
    let without: Vec<_> = (FEATURES.iter().copied())
        .filter(|f| *f != CALLS_DIRECT)
        .collect();
    let two = Two::speaking(pool, &without).await;
    two.join(0).await;
    let room = two.room;
    for (side, other) in [(&two.low, &two.high), (&two.high, &two.low)] {
        assert!(!side.app.server_has_direct_calls());
        for direct in [DirectOffer::Offered, DirectOffer::StillOffered] {
            let frame = ServerFrame::CallDirect {
                channel_id: room,
                direct,
            };
            side.app.pretend_server_says(frame).await;
            for (id, kind) in [(1, "offer"), (2, "answer")] {
                let signal = format!(r#"{{"v":1,"id":{id},"kind":"{kind}","sdp":"theirs"}}"#);
                let frame = ServerFrame::CallSignal {
                    channel_id: room,
                    from: other.id,
                    signal: signal.into(),
                };
                side.app.pretend_server_says(frame).await;
            }
        }
    }
    // Longer than the wait before another try.
    tokio::time::sleep(ms(6_000)).await;
    for side in [&two.low, &two.high] {
        assert_eq!(side.asked(0), [], "their engine is asked for nothing");
        assert_eq!(two.sent_by(side), 0);
        assert_eq!(side.proxy.asked_for("/signal"), 0);
        assert_eq!(side.proxy.asked_for("direct-settings"), 0);
        let refused = side.app.set_direct_connections(DirectConnections::Never);
        assert!(matches!(refused.await, Err(ClientError::ServerOutdated)));
        assert_eq!(side.app.call_state(), CallState::Connected);
    }
}

/// The one who takes it back ends it on their side at once, though the server never answers.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn never_ends_it_at_once_without_waiting_for_the_server(pool: PgPool) {
    let two = Two::new(pool).await;
    two.directly().await;
    two.high.proxy.set_holding_downstream(true);
    let changing = tokio::spawn({
        let app = two.high.app.clone();
        async move { app.set_direct_connections(DirectConnections::Never).await }
    });
    two.high.closes(0).await;
    assert!(!changing.is_finished(), "the server hasn't answered");
    // The other side is told by the server, and doesn't try again by itself.
    two.low.closes(0).await;
    tokio::time::sleep(ms(5_500)).await;
    assert_eq!(two.low.offers_made(0), 1);
    two.high.proxy.set_holding_downstream(false);
    changing.await.unwrap().unwrap();
    assert_eq!(
        two.high.app.direct_connections().await.unwrap(),
        DirectConnections::Never
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_choice_changed_between_offer_and_answer_keeps_the_answer_here(pool: PgPool) {
    let two = Two::new(pool).await;
    // The offer came, and this device is still looking for its addresses.
    two.high.slow(true);
    two.join(0).await;
    let answering = || async { matches!(two.high.asked(0)[..], [Asked::Answer(..)]) };
    assert!(eventually(T, answering).await);
    assert_eq!(two.sent_by(&two.high), 1, "its join");
    let never = DirectConnections::Never;
    two.high.app.set_direct_connections(never).await.unwrap();
    two.high.closes(0).await;
    two.high.slow(false);
    two.low.closes(0).await;
    tokio::time::sleep(ms(300)).await;
    let accepted = |a: &Asked| matches!(a, Asked::Accept(..));
    assert!(!two.low.asked(0).iter().any(accepted), "no answer came");
    assert_eq!(two.sent_by(&two.high), 1, "and none was sent");
}

/// The server's word is enough: the offer isn't even sent for it to refuse.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn withdrawn_by_the_other_side_the_offer_being_made_isnt_sent(pool: PgPool) {
    let two = Two::new(pool).await;
    two.low.slow(true);
    two.join(0).await;
    let offering = || async { two.low.offers_made(0) == 1 };
    assert!(eventually(T, offering).await);
    let never = DirectConnections::Never;
    two.high.app.set_direct_connections(never).await.unwrap();
    two.low.closes(0).await;
    two.low.slow(false);
    tokio::time::sleep(ms(300)).await;
    assert_eq!(two.sent_by_low(), 0);
}

/// As when it was changed on another device and the server's word of it got lost: this app
/// reads your choice each time, before its engine looks for an address.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn each_try_asks_your_own_choice_first(pool: PgPool) {
    let two = Two::new(pool).await;
    two.directly().await;
    two.never_unheard(&two.low).await;
    let before = two.low.asked(0);
    let choice = "GET /v1/account/direct-settings";
    let read = two.low.proxy.asked_for(choice);
    two.low.says(0, FIRST, DirectNews::Over);
    let again = || async { two.low.proxy.asked_for(choice) == read + 1 };
    assert!(eventually(T * 2, again).await, "it's tried again");
    tokio::time::sleep(ms(500)).await;
    let after = two.low.asked(0);
    let new = &after[before.len()..];
    assert!(
        !new.iter().any(|a| matches!(a, Asked::Offer(..))),
        "{new:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_block_while_connecting_ends_it_before_the_server_answers(pool: PgPool) {
    let two = Two::new(pool).await;
    two.low.slow(true);
    two.join(0).await;
    let offering = || async { two.low.offers_made(0) == 1 };
    assert!(eventually(T, offering).await);
    two.low.proxy.set_holding_downstream(true);
    let blocking = tokio::spawn({
        let (app, them) = (two.low.app.clone(), two.high.id);
        async move { app.block(them).await }
    });
    two.low.closes(0).await;
    let cut = Asked::Cut(Some(two.high.id.to_string()));
    assert!(two.low.asked(0).contains(&cut), "without a wait");
    assert!(!blocking.is_finished(), "the server hasn't answered");
    two.low.slow(false);
    tokio::time::sleep(ms(300)).await;
    assert_eq!(two.sent_by_low(), 0, "the offer never left");
    two.low.proxy.set_holding_downstream(false);
    blocking.await.unwrap().unwrap();
    // The block ended the call for both, as it does any.
    assert!(state_becomes(&two.high.app, CallState::Idle).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_call_that_ends_mid_setup_sends_nothing_and_the_next_starts_afresh(pool: PgPool) {
    let two = Two::new(pool).await;
    two.low.slow(true);
    two.join(0).await;
    let offering = || async { two.low.offers_made(0) == 1 };
    assert!(eventually(T, offering).await);
    two.low.app.leave_voice().await.unwrap();
    assert!(state_becomes(&two.low.app, CallState::Idle).await);
    two.low.slow(false);
    tokio::time::sleep(ms(300)).await;
    assert_eq!(two.sent_by_low(), 0, "the offer never left");

    two.low.app.join_voice(two.room).await.unwrap();
    let offered = [
        Asked::Offer(SECOND, two.high.id.to_string()),
        Asked::Accept(SECOND, "answer 0/1".into()),
    ];
    two.low.comes_to(1, &offered).await;
    let answered = [
        // They left.
        Asked::Cut(Some(two.low.id.to_string())),
        Asked::Answer(FIRST, two.low.id.to_string(), "offer 1/2".into()),
    ];
    two.high.comes_to(0, &answered).await;
}

/// A microphone that was replaced leaves the room for a moment (#422), and the direct
/// connection goes with it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_connection_that_is_over_is_made_again(pool: PgPool) {
    let two = Two::new(pool).await;
    two.directly().await;
    for side in [&two.low, &two.high] {
        side.says(0, FIRST, DirectNews::Over);
    }
    tokio::time::sleep(ms(3_000)).await;
    assert_eq!(two.low.offers_made(0), 1, "not at once");
    let again = Asked::Answer(SECOND, two.low.id.to_string(), "offer 0/2".into());
    let answered = || async { two.high.asked(0).contains(&again) };
    assert!(eventually(T, answered).await, "{:?}", two.high.asked(0));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn ending_a_friendship_ends_it_on_your_side_first(pool: PgPool) {
    let two = Two::new(pool).await;
    let ids = [two.low.id.as_uuid(), two.high.id.as_uuid()];
    sqlx::query("INSERT INTO friendships (user_lo, user_hi) VALUES ($1, $2)")
        .bind(ids[0])
        .bind(ids[1])
        .execute(&two.env.pool)
        .await
        .unwrap();
    let friends = DirectConnections::Friends;
    two.low.app.set_direct_connections(friends).await.unwrap();
    let known = || async {
        let lists = two.low.app.friend_lists();
        lists.friends.iter().any(|f| f.user.id == two.high.id)
    };
    if !known().await {
        // Made behind the server's back: read when the app connects again.
        two.low.proxy.cut_all().await;
        assert!(eventually(BACK_ONLINE, known).await);
    }
    two.directly().await;
    two.high.proxy.set_holding_downstream(true);
    let ending = tokio::spawn({
        let (app, them) = (two.high.app.clone(), two.low.id);
        async move { app.remove_friend(them).await }
    });
    two.high.closes(0).await;
    assert!(!ending.is_finished(), "the server hasn't answered");
    two.high.proxy.set_holding_downstream(false);
    ending.await.unwrap().unwrap();
    // "Friends only" on the other side: the server withdraws it from both.
    two.low.closes(0).await;
}

/// One connects again just as the other joins, and the server asks for each of them whether
/// the call may go direct: it's offered once, and what was begun goes on.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn connecting_again_as_the_other_joins_begins_once(pool: PgPool) {
    let two = Two::new(pool).await;
    two.low.app.join_voice(two.room).await.unwrap();
    assert!(state_becomes(&two.low.app, CallState::Connected).await);
    let session: uuid::Uuid = sqlx::query_scalar("SELECT id FROM sessions WHERE user_id = $1")
        .bind(two.low.id.as_uuid())
        .fetch_one(&two.env.pool)
        .await
        .unwrap();
    let session = yapp_domain::SessionId::from_uuid(session);

    // The other takes their seat, and the rule can't be read for them yet.
    let mut held = two.env.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE friendships IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *held)
        .await
        .unwrap();
    let joining = tokio::spawn({
        let (app, room) = (two.high.app.clone(), two.room);
        async move { app.join_voice(room).await }
    });
    let hub = &two.env.hub;
    let seated = || async { hub.voice_states(&[two.room]).len() == 2 };
    assert!(eventually(T, seated).await);
    // It was read for the one who connected, as the server does then.
    let offered = hub.offer_direct(two.low.id, session, two.room, two.high.id);
    assert_eq!(offered, Some(DirectOffer::Offered));
    hub.tell_direct_again(two.low.id, session);
    let begun = [Asked::Offer(FIRST, two.high.id.to_string())];
    two.low.comes_to(0, &begun).await;
    assert!(!joining.is_finished(), "still asking");
    held.rollback().await.unwrap();
    joining.await.unwrap().unwrap();
    two.connect().await;
}

/// Joining again, a device is offered a direct connection or it has none any more, and
/// the other one is told.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_again_without_an_offer_ends_it_on_both_sides(pool: PgPool) {
    let two = Two::new(pool).await;
    two.directly().await;
    two.never_unheard(&two.high).await;
    two.high.app.join_voice(two.room).await.unwrap();
    two.high.closes(0).await;
    two.low.closes(0).await;
    assert_eq!(two.high.engine.placed(), 1, "the call itself goes on");
}

/// While the other device has no connection the server has nobody to pass a signal to,
/// and says not found, as for everything.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_offer_that_found_nobody_is_made_again(pool: PgPool) {
    let two = Two::new(pool).await;
    two.low.slow(true);
    two.join(0).await;
    let offering = || async { two.low.offers_made(0) == 1 };
    assert!(eventually(T, offering).await);
    two.high.proxy.set_accepting(false);
    two.high.proxy.cut_all().await;
    tokio::time::sleep(ms(500)).await;
    two.low.slow(false);
    let sent = || async { two.sent_by_low() == 1 };
    assert!(eventually(T, sent).await);
    two.low.closes(0).await;
    two.high.proxy.set_accepting(true);
    let answered = |a: &Asked| matches!(a, Asked::Answer(..));
    let made = || async { two.high.asked(0).iter().any(answered) };
    assert!(
        eventually(BACK_ONLINE, made).await,
        "{:?}",
        two.low.asked(0)
    );
}

/// Nobody can be begun with while the room connects again, so their offer waits: taking it
/// would cost the connection that still brings their voice.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_offer_waits_while_the_room_connects_again(pool: PgPool) {
    let two = Two::new(pool).await;
    two.directly().await;
    let before = two.high.asked(0);
    two.high.engine.report(0, CallEvent::Reconnecting);
    assert!(state_becomes(&two.high.app, CallState::Reconnecting).await);
    two.low.says(0, FIRST, DirectNews::Over);
    let again = || async { two.sent_by_low() == 2 };
    assert!(eventually(T * 2, again).await, "it offers anew");
    tokio::time::sleep(ms(500)).await;
    assert_eq!(two.high.asked(0), before, "what there is stays");

    two.high.engine.report(0, CallEvent::Reconnected);
    let answer = Asked::Answer(SECOND, two.low.id.to_string(), "offer 0/2".into());
    let mut taken = before;
    taken.extend([Asked::Close, answer]);
    two.high.comes_to(0, &taken).await;
}

/// Taking an offer has this device knock at theirs, which shows them its address. The
/// other person can take some seconds to be in the room, so your choice is asked after.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_offer_isnt_taken_after_a_never_chosen_while_waiting_for_them(pool: PgPool) {
    let two = Two::new(pool).await;
    let on_their_way = &two.high.engine.on_their_way.0;
    on_their_way.send_replace(true);
    two.join(0).await;
    let waits = || async { on_their_way.receiver_count() == 1 };
    assert!(eventually(T, waits).await, "it waits for them");
    // On another device of theirs.
    two.never_unheard(&two.high).await;
    on_their_way.send_replace(false);
    tokio::time::sleep(ms(1_000)).await;
    let taken = |a: &Asked| matches!(a, Asked::Answer(..));
    assert!(
        !two.high.asked(0).iter().any(taken),
        "{:?}",
        two.high.asked(0)
    );
}

/// The call is real, so it goes direct as ever; what you'd take back is not.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_trying_out_a_role_it_goes_direct_and_nothing_you_press_ends_it(pool: PgPool) {
    use yapp_domain::{Role, Standing};
    let two = Two::new(pool).await;
    two.low.slow(true);
    two.join(0).await;
    for side in [&two.low, &two.high] {
        let member = Standing::built_in(Role::Member);
        side.app.try_out(two.env.s.ws_a, member, Vec::new());
    }
    two.low.slow(false);
    two.connect().await;
    let (app, them) = (&two.low.app, two.high.id);
    let before = two.low.asked(0);
    let never = app.set_direct_connections(DirectConnections::Never);
    assert!(matches!(never.await, Err(ClientError::Refused(_))));
    let ended = app.remove_friend(them).await;
    assert!(matches!(ended, Err(ClientError::Refused(_))));
    let blocked = app.block(them).await;
    assert!(matches!(blocked, Err(ClientError::Refused(_))));
    tokio::time::sleep(ms(500)).await;
    assert_eq!(two.low.asked(0), before, "it goes on");
}

/// Each hears you their own way: they're told how far you are from the server, whichever
/// way you hear them.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn others_are_told_your_round_trip_to_the_server_while_you_hear_directly(pool: PgPool) {
    let env = env_with_pings(pool, ms(100)).await;
    let engines = [(); 2].map(|()| Arc::new(FakeEngine::default()));
    *engines[0].stats.now.lock().unwrap() = MeasuredStats {
        round_trip: Some(ms(2)),
        path: Some(CallPath::Direct { same_network: true }),
        ..relayed(40, env.s.bob, Some(30))
    };
    *engines[1].stats.now.lock().unwrap() = relayed(60, env.s.alice, Some(20));
    let alice = device(&env, "alice", "alice", &engines[0]).await;
    let bob = device(&env, "bob", "bob", &engines[1]).await;
    let lounge = voice_channel(&env, &alice).await;
    alice.join_voice(lounge).await.unwrap();
    bob.join_voice(lounge).await.unwrap();
    // 40 / 2 + 60 / 2 + 20 for bob, who hears alice through the server.
    let delay = |c: &ClientHandle, of| delay_for(c, of).and_then(|p| p.delay);
    let bobs = || async { delay(&bob, env.s.alice) == Some(ms(70)) };
    assert!(eventually(T, bobs).await, "{:?}", bob.voice_delays());
    // 2 / 2 + 30 for alice, who hears him directly.
    let alices = || async { delay(&alice, env.s.bob) == Some(ms(31)) };
    assert!(eventually(T, alices).await, "{:?}", alice.voice_delays());
    let report = alice.call_report();
    assert!(
        report.contains("Path: direct, on the same network"),
        "{report}"
    );
}
