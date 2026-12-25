//! Talking aside from the app's side to people's ears: the same client the app has, YAPP's
//! server, and a real LiveKit. Those you chose hear it and nobody else does, after a lost
//! connection, a restart of the server and in the next call too. What the engine does with
//! packets on its own is in `src/call/aside_tests.rs`.
//!
//! Nothing here touches a microphone: alice says a tone to everyone, and another one, new
//! each time, whenever she talks aside. 10 ms of one of those with anyone she didn't choose
//! is a leak.
//!
//! Skipped unless a LiveKit is running; see tests/calls.rs's header. The tests here run one
//! at a time: each test's server takes out everyone in the LiveKit who has no seat with it.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::f64::consts::TAU;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sqlx::PgPool;
use support::{Stack, eventually, livekit};
use yapp_client_core::ClientHandle;
use yapp_client_core::call::{AsideWay, CallState};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, UserId};
use yapp_media_livekit::{SAMPLE_RATE, Say};
use yapp_server::media::{MediaBackend, Occupant};

static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What alice says to all.
const TO_ALL: usize = 0;

/// The tone of what she says, by its number: whole periods in 10 ms, so one piece tells
/// them apart.
fn hz(word: usize) -> f64 {
    match word {
        TO_ALL => 400.0,
        n => 800.0 + 300.0 * n as f64,
    }
}

/// More than any test here says.
const WORDS: usize = 12;

/// The room hears her again this long after she lets go.
const AGAIN: Duration = Duration::from_millis(300);

/// Longer than what was said takes to arrive and play out.
const ON_ITS_WAY: Duration = Duration::from_millis(700);

/// Which tone these 10 ms hold. A word wins a mixed piece: any of it is too much.
fn tone_in(samples: &[i16]) -> Option<usize> {
    let n = samples.len() as f64;
    let power = samples.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / n;
    // Fainter than this is nobody.
    if power.sqrt() < 100.0 {
        return None;
    }
    let share = |hz: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, s) in samples.iter().enumerate() {
            let at = TAU * hz * i as f64 / f64::from(SAMPLE_RATE);
            re += f64::from(*s) * at.cos();
            im += f64::from(*s) * at.sin();
        }
        2.0 * (re * re + im * im) / (n * n * power)
    };
    let words = (1..=WORDS).map(|word| (word, share(hz(word))));
    let (word, most) = words.max_by(|a, b| a.1.total_cmp(&b.1))?;
    match (most > 0.25, share(hz(TO_ALL)) > 0.5) {
        (true, _) => Some(word),
        (false, true) => Some(TO_ALL),
        (false, false) => None,
    }
}

/// Someone in the call, and what they heard of alice, 10 ms at a time.
struct Side {
    name: &'static str,
    id: UserId,
    app: ClientHandle,
    heard: Arc<Mutex<Vec<(Instant, usize)>>>,
}

impl Side {
    async fn of(stack: &Stack, name: &'static str, say: Say) -> Side {
        let id = stack.member(name).await;
        let heard: Arc<Mutex<Vec<_>>> = Arc::default();
        let (all, alice) = (heard.clone(), stack.s.alice.to_string());
        let hear = Arc::new(move |who: &str, samples: &[i16]| {
            if who == alice
                && let Some(tone) = tone_in(samples)
            {
                all.lock().unwrap().push((Instant::now(), tone));
            }
        });
        let app = stack.sign_in_aside(name, say, hear).await;
        Side {
            name,
            id,
            app,
            heard,
        }
    }

    fn count(&self, word: usize, since: Instant) -> usize {
        let heard = self.heard.lock().unwrap();
        heard
            .iter()
            .filter(|(at, w)| *w == word && *at > since)
            .count()
    }

    async fn hears(&self, word: usize, since: Instant, when: &str) {
        // More than a stray piece.
        let there = eventually(|| async { self.count(word, since) > 5 }).await;
        assert!(there, "{when}: {} doesn't hear {word}", self.name);
    }
}

/// alice talks; bob, cora and eve listen.
struct Call {
    stack: Stack,
    alice: Side,
    bob: Side,
    cora: Side,
    eve: Side,
    room: ChannelId,
    says: Arc<AtomicUsize>,
    words: usize,
    /// When the key last went down or came up.
    turned: Instant,
}

impl Call {
    async fn begins(pool: PgPool, lk: &support::LiveKitEnv) -> Call {
        let stack = Stack::start(pool, lk).await;
        let says = Arc::new(AtomicUsize::new(TO_ALL));
        let now = says.clone();
        let voice: Say = Arc::new(move |n, frame| {
            let hz = hz(now.load(Ordering::SeqCst));
            let start = n * frame.len() as u64;
            for (i, sample) in frame.iter_mut().enumerate() {
                let t = (start + i as u64) as f64 / f64::from(SAMPLE_RATE);
                *sample = ((TAU * hz * t).sin() * 8_000.0) as i16;
            }
        });
        let nothing: Say = Arc::new(|_, frame| frame.fill(0));
        let alice = Side::of(&stack, "alice", voice).await;
        let bob = Side::of(&stack, "bob", nothing.clone()).await;
        let cora = Side::of(&stack, "cora", nothing.clone()).await;
        let eve = Side::of(&stack, "eve", nothing).await;
        let mut call = Call {
            room: ChannelId::new(),
            stack,
            alice,
            bob,
            cora,
            eve,
            says,
            words: 0,
            turned: Instant::now(),
        };
        call.meets_in("lounge").await;
        call
    }

    fn all(&self) -> [&Side; 4] {
        [&self.alice, &self.bob, &self.cora, &self.eve]
    }

    /// Everyone is in a new room called `name`, and hears alice there.
    async fn meets_in(&mut self, name: &str) {
        let ws = self.stack.s.ws_a;
        let (kind, medium) = (ChannelKind::Public, ChannelMedium::Voice);
        let made = self.alice.app.create_channel(ws, name, kind, medium).await;
        self.room = made.unwrap();
        for one in self.all() {
            let joins = || async { one.app.join_voice(self.room).await.is_ok() };
            assert!(eventually(joins).await, "{} joins", one.name);
        }
        self.everyone_is_there().await;
        self.the_room_hears_alice(name).await;
    }

    async fn everyone_is_there(&self) {
        let there = |one: &Side| {
            one.app.call_state() == CallState::Connected && one.app.voice_in(self.room).len() == 4
        };
        let all = || async { self.all().into_iter().all(there) };
        assert!(eventually(all).await, "everyone's call is up");
    }

    async fn the_room_hears_alice(&self, when: &str) {
        let since = Instant::now();
        for one in [&self.bob, &self.cora, &self.eve] {
            one.hears(TO_ALL, since, when).await;
        }
    }

    async fn chooses(&self, whom: &[&Side]) {
        let to: Vec<UserId> = whom.iter().map(|one| one.id).collect();
        self.alice.app.talk_aside_to(&to).await.unwrap();
        self.is_ready().await;
    }

    async fn is_ready(&self) {
        let ready = || async {
            let yours = self.alice.app.talking_aside();
            yours.is_some_and(|yours| matches!(yours.way, AsideWay::Ready | AsideWay::Open))
        };
        let shown = || self.alice.app.talking_aside();
        assert!(eventually(ready).await, "never ready: {:?}", shown());
    }

    /// The key goes down, and what alice says from that moment on is another word.
    fn holds(&mut self) -> usize {
        self.words += 1;
        self.turned = Instant::now();
        self.alice.app.hold_aside(true);
        self.says.store(self.words, Ordering::SeqCst);
        self.words
    }

    /// The key comes up as she ends; she talks to all again once the room may hear it.
    async fn lets_go(&mut self) {
        self.turned = Instant::now();
        self.alice.app.hold_aside(false);
        tokio::time::sleep(AGAIN).await;
        self.says.store(TO_ALL, Ordering::SeqCst);
    }

    /// `whom` hear `word`, and the others none of it once all of it has arrived.
    async fn only(&self, whom: &[&Side], word: usize, since: Instant, when: &str) {
        for one in whom {
            one.hears(word, since, when).await;
        }
        tokio::time::sleep(ON_ITS_WAY).await;
        self.nobody_but(whom, word, when);
    }

    fn nobody_but(&self, whom: &[&Side], word: usize, when: &str) {
        for one in [&self.bob, &self.cora, &self.eve] {
            let meant = whom.iter().any(|w| w.id == one.id);
            let heard = one.heard.lock().unwrap();
            let pieces = heard.iter().filter(|(_, w)| *w == word).count();
            let first = heard.iter().find(|(_, w)| *w == word);
            let first = first.map(|(at, _)| at.saturating_duration_since(self.turned));
            assert!(
                meant || pieces == 0,
                "{when}: {} heard {pieces} of {word}, the first {first:?} after the key last \
                 went down or up",
                one.name
            );
        }
    }

    async fn ends(self) {
        for one in self.all() {
            let _ = one.app.leave_voice().await;
            one.app.clone().shutdown().await;
        }
        self.stack.shutdown(Vec::new()).await;
    }
}

/// Holds the key, with `$whom` chosen, for a moment: they alone hear it, and the room
/// hears alice again after.
macro_rules! aside {
    ($call:ident, [$($whom:ident),*], $when:expr) => {{
        let (since, when) = (Instant::now(), $when);
        let word = $call.holds();
        $call.only(&[$(&$call.$whom),*], word, since, when).await;
        $call.lets_go().await;
        $call.the_room_hears_alice(when).await;
        $call.nobody_but(&[$(&$call.$whom),*], word, &format!("{when}, let go"));
    }};
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn those_you_chose_hear_you_and_nobody_else_does(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let mut call = Call::begins(pool, &lk).await;
    call.chooses(&[&call.bob]).await;
    aside!(call, [bob], "one");
    aside!(call, [bob], "again");
    call.chooses(&[&call.bob, &call.cora]).await;
    aside!(call, [bob, cora], "two");

    // Bob is taken off as she goes on talking: from what she says next he gets nothing.
    let since = Instant::now();
    let first = call.holds();
    call.only(&[&call.bob, &call.cora], first, since, "both")
        .await;
    let (app, cora) = (call.alice.app.clone(), call.cora.id);
    let asked = tokio::spawn(async move { app.talk_aside_to(&[cora]).await });
    let bob = call.bob.id;
    let off = || async {
        let yours = call.alice.app.talking_aside();
        yours.is_some_and(|yours| !yours.to.contains(&bob))
    };
    assert!(eventually(off).await);
    let since = Instant::now();
    let next = call.holds();
    asked.await.unwrap().unwrap();
    call.only(&[&call.cora], next, since, "without bob").await;
    call.lets_go().await;
    call.the_room_hears_alice("after that").await;

    // Muted, the key still works, and she's muted after.
    call.alice.app.set_self_mute(true).await.unwrap();
    tokio::time::sleep(ON_ITS_WAY).await;
    let since = Instant::now();
    let word = call.holds();
    call.only(&[&call.cora], word, since, "muted").await;
    call.lets_go().await;
    tokio::time::sleep(ON_ITS_WAY).await;
    let after = Instant::now();
    tokio::time::sleep(ON_ITS_WAY).await;
    for one in [&call.bob, &call.cora, &call.eve] {
        assert_eq!(one.count(TO_ALL, after), 0, "{}: she's muted", one.name);
    }
    call.alice.app.set_self_mute(false).await.unwrap();

    // Whoever doesn't want it any more is out at once.
    call.cora.app.set_reachable_aside(false).await.unwrap();
    let nobody = || async { call.alice.app.talking_aside().is_none() };
    assert!(eventually(nobody).await);
    assert!(call.alice.app.talk_aside_to(&[cora]).await.is_err());
    call.the_room_hears_alice("done").await;
    call.ends().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn after_a_lost_connection_or_a_restart_it_is_as_before(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let mut call = Call::begins(pool, &lk).await;
    call.chooses(&[&call.bob]).await;
    aside!(call, [bob], "before");

    // Each of them is dropped, with the key down.
    for who in ["alice", "bob", "eve"] {
        let since = Instant::now();
        let word = call.holds();
        call.only(&[&call.bob], word, since, who).await;
        let dropped = call.all().into_iter().find(|one| one.name == who).unwrap();
        let there = Occupant::of(dropped.id, call.room);
        call.stack.media.evict(&there).await.unwrap();
        let gone = || async { dropped.app.call_state() != CallState::Connected };
        assert!(eventually(gone).await, "{who} is dropped");
        call.everyone_is_there().await;
        let back = Instant::now();
        call.only(&[&call.bob], word, back, who).await;
        call.lets_go().await;
        call.the_room_hears_alice(who).await;
        call.nobody_but(&[&call.bob], word, who);
        aside!(call, [bob], who);
    }

    // The server restarts, with the key down.
    let since = Instant::now();
    let word = call.holds();
    call.only(&[&call.bob], word, since, "restart").await;
    call.stack.stop_server().await;
    let offline = || async { !call.alice.app.voice_known() };
    assert!(eventually(offline).await);
    call.stack.start_server().await;
    call.everyone_is_there().await;
    call.is_ready().await;
    let back = Instant::now();
    call.only(&[&call.bob], word, back, "restarted").await;
    call.lets_go().await;
    call.the_room_hears_alice("restarted").await;
    aside!(call, [bob], "after the restart");
    call.ends().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn in_the_next_call_you_choose_again_and_only_they_hear_you(pool: PgPool) {
    let Some(lk) = livekit() else { return };
    let _one = ONE_AT_A_TIME.lock().await;
    let mut call = Call::begins(pool, &lk).await;
    call.chooses(&[&call.bob]).await;
    aside!(call, [bob], "the first call");
    for one in call.all() {
        one.app.leave_voice().await.unwrap();
    }
    call.meets_in("den").await;
    assert!(call.alice.app.talking_aside().is_none(), "nobody is chosen");
    // With nobody chosen the key means nothing, and the room hears her.
    call.alice.app.hold_aside(true);
    call.the_room_hears_alice("nobody chosen").await;
    call.alice.app.hold_aside(false);
    call.chooses(&[&call.eve]).await;
    aside!(call, [eve], "the next call");

    // Straight into another room with the key down: nobody there hears the word.
    let since = Instant::now();
    let word = call.holds();
    call.only(&[&call.eve], word, since, "still down").await;
    let ws = call.stack.s.ws_a;
    let (kind, medium) = (ChannelKind::Public, ChannelMedium::Voice);
    let made = call
        .alice
        .app
        .create_channel(ws, "attic", kind, medium)
        .await;
    call.room = made.unwrap();
    for one in [&call.bob, &call.cora, &call.eve, &call.alice] {
        let joins = || async { one.app.join_voice(call.room).await.is_ok() };
        assert!(eventually(joins).await);
    }
    call.everyone_is_there().await;
    tokio::time::sleep(ON_ITS_WAY * 2).await;
    call.nobody_but(&[&call.eve], word, "moved");
    let moved = Instant::now();
    tokio::time::sleep(ON_ITS_WAY).await;
    assert_eq!(call.eve.count(word, moved), 0, "it ended with the room");
    call.lets_go().await;
    call.the_room_hears_alice("moved").await;
    call.ends().await;
}
