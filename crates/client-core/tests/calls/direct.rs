//! Going direct and back (fast voice slice 7b): two apps in a one-to-one call, against our
//! real server, each with a fake engine. What the two say to each other passes through the
//! server; what each engine is asked is what these look at, above all when this device's
//! addresses (an engine's offer or answer) may go out. Each order of events on its own is
//! `call/direct/course/tests.rs`.

use yapp_client_core::call::{DirectNews, DirectTry};
use yapp_domain::{DirectConnections, UserId};

use super::*;

/// What an engine was asked of direct connections. A text it gave out says which call and
/// try it was for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Offer(DirectTry, String),
    Answer(DirectTry, String, String),
    Accept(DirectTry, String),
    Listen(DirectTry, bool),
    Close,
}

pub struct FakeDirect {
    calls: Arc<Mutex<Vec<Placed>>>,
    index: usize,
    slow: Arc<AtomicBool>,
}

impl FakeDirect {
    pub fn of(call: &FakeCall) -> FakeDirect {
        FakeDirect {
            calls: call.calls.clone(),
            index: call.index,
            slow: call.slow_direct.clone(),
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
}

/// Someone in the call, and their engine.
struct Side {
    app: ClientHandle,
    engine: Arc<FakeEngine>,
    id: UserId,
    proxy: FaultProxy,
}

impl Side {
    async fn of(env: &Env, name: &str, id: UserId) -> Side {
        let engine = Arc::new(FakeEngine::default());
        let proxy = FaultProxy::start(env.addr).await;
        let origin = Url::parse(&format!("http://{}", proxy.addr())).unwrap();
        let app = device_via(env, origin, name, name, &engine).await;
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
    env: Env,
}

const FIRST: DirectTry = DirectTry(1);
const SECOND: DirectTry = DirectTry(2);

impl Two {
    async fn new(pool: PgPool) -> Two {
        let (env, _) = env_with_media(pool).await;
        let alice = Side::of(&env, "alice", env.s.alice).await;
        let bob = Side::of(&env, "bob", env.s.bob).await;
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

    /// How many signals the one who makes the offers sent, those the server refused included.
    fn sent_by_low(&self) -> usize {
        let signals = yapp_protocol::http::RateLimitKind::CallSignals;
        self.env.state.counted(signals, self.low.id)
    }

    /// Both hear each other directly.
    async fn directly(&self) {
        self.join(0).await;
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
    let never = DirectConnections::Never;
    two.high.app.set_direct_connections(never).await.unwrap();
    two.high.closes(0).await;
    two.high.slow(false);
    two.low.closes(0).await;
    tokio::time::sleep(ms(300)).await;
    let accepted = |a: &Asked| matches!(a, Asked::Accept(..));
    assert!(!two.low.asked(0).iter().any(accepted), "no answer came");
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
    sqlx::query("UPDATE users SET direct_connections = 'never' WHERE id = $1")
        .bind(two.low.id.as_uuid())
        .execute(&two.env.pool)
        .await
        .unwrap();
    let before = two.low.asked(0);
    two.low.says(0, FIRST, DirectNews::Over);
    tokio::time::sleep(ms(6_500)).await;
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
    let answered = [Asked::Answer(
        FIRST,
        two.low.id.to_string(),
        "offer 1/2".into(),
    )];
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
    two.high.app.remove_friend(two.low.id).await.unwrap();
    two.high.closes(0).await;
    // "Friends only" on the other side: the server withdraws it from both.
    two.low.closes(0).await;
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
