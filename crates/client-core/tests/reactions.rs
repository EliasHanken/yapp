//! Reactions from the client (M1.5 slice 1): at once on your device, live elsewhere,
//! yours marked on all your devices, kept in the cache.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use yapp_client_core::{ClientHandle, ConnectionState};
use yapp_domain::{ChannelId, MessageId, ReactionEmoji};

const T: Duration = support::PATIENCE;

async fn online(c: &ClientHandle) {
    assert!(eventually(T, || async { c.connection() == ConnectionState::Online }).await);
}

/// (emoji, count, me) on the channel's last message.
fn reactions(c: &ClientHandle, ch: ChannelId) -> Vec<(String, u32, bool)> {
    let Ok(v) = c.open_channel(ch) else {
        return Vec::new();
    };
    if v.is_empty() {
        return Vec::new();
    }
    let last = v.rows(v.len() - 1..v.len()).unwrap().pop().unwrap();
    last.reactions
        .iter()
        .map(|r| (r.emoji.to_string(), r.count, r.me))
        .collect()
}

fn last_id(c: &ClientHandle, ch: ChannelId) -> Option<MessageId> {
    let v = c.open_channel(ch).ok()?;
    let n = v.len();
    (n > 0).then(|| v.rows(n - 1..n).unwrap()[0].id).flatten()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reaction_shows_at_once_here_live_elsewhere_and_marked_on_your_other_device(
    pool: PgPool,
) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    let alice_laptop =
        ClientHandle::login(env.config(env.origin(), "alice-laptop"), "alice", PW, None)
            .await
            .unwrap();
    for c in [&alice, &bob, &alice_laptop] {
        online(c).await;
    }
    let ch = env.s.a_general;
    bob.send_message(ch, "pizza?").await.unwrap();
    let id = || async { last_id(&alice, ch).is_some() && last_id(&alice_laptop, ch).is_some() };
    assert!(eventually(T, id).await);
    let m = last_id(&alice, ch).unwrap();
    let yes = ReactionEmoji::parse("🍕").unwrap();

    alice.react(ch, m, &yes, true).await.unwrap();
    let pizza = |me| vec![("🍕".to_string(), 1, me)];
    assert_eq!(reactions(&alice, ch), pizza(true), "at once");
    assert!(eventually(T, || async { reactions(&bob, ch) == pizza(false) }).await);
    assert!(
        eventually(T, || async { reactions(&alice_laptop, ch) == pizza(true) }).await,
        "your other device marks it yours"
    );

    alice.react(ch, m, &yes, false).await.unwrap();
    assert!(reactions(&alice, ch).is_empty());
    assert!(eventually(T, || async { reactions(&bob, ch).is_empty() }).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn reactions_missed_while_offline_arrive_on_reconnecting(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let alice = env.client_via(&proxy, "alice").await;
    let bob = env.client("bob").await;
    online(&alice).await;
    online(&bob).await;
    let ch = env.s.a_general;
    alice.send_message(ch, "movie night").await.unwrap();
    // bob can see it before alice's own copy has its server id (the broadcast can beat
    // the answer to her send), so wait for both.
    let id = || async { last_id(&bob, ch).is_some() && last_id(&alice, ch).is_some() };
    assert!(eventually(T, id).await);
    let m = last_id(&alice, ch).unwrap();
    bob.react(ch, m, &ReactionEmoji::parse("🎬").unwrap(), true)
        .await
        .unwrap();
    assert!(eventually(T, || async { !reactions(&alice, ch).is_empty() }).await);

    // alice's device goes away; bob adds another meanwhile, and she comes back.
    support::cut_off(&proxy, &alice).await;
    bob.react(ch, m, &ReactionEmoji::parse("🍿").unwrap(), true)
        .await
        .unwrap();
    proxy.set_accepting(true);
    support::back_online(&[&alice]).await;
    let both = vec![("🎬".to_string(), 1, false), ("🍿".to_string(), 1, false)];
    assert!(
        eventually(T, || async { reactions(&alice, ch) == both }).await,
        "{:?}",
        reactions(&alice, ch)
    );
}

/// How `emoji` stands on the channel's last message here: how many, and whether you're one.
fn on(c: &ClientHandle, ch: ChannelId, emoji: &ReactionEmoji) -> Option<(u32, bool)> {
    let all = reactions(c, ch).into_iter();
    all.filter(|(e, ..)| *e == emoji.to_string())
        .map(|(_, count, me)| (count, me))
        .next()
}

fn emoji(text: &str) -> ReactionEmoji {
    ReactionEmoji::parse(text).unwrap()
}

/// What only requests about reactions have in them.
const REACTIONS: &str = "/reactions/";

/// Alice, through a proxy that can hold back what the server says, and Bob. Both see a
/// message of his.
struct Two {
    env: Env,
    proxy: FaultProxy,
    alice: ClientHandle,
    bob: ClientHandle,
    ch: ChannelId,
    m: MessageId,
}

impl Two {
    async fn new(pool: PgPool) -> Two {
        let env = Env::new(pool).await;
        let proxy = FaultProxy::start(env.addr).await;
        let alice = env.client_via(&proxy, "alice").await;
        let bob = env.client("bob").await;
        online(&alice).await;
        online(&bob).await;
        let ch = env.s.a_general;
        bob.send_message(ch, "pizza?").await.unwrap();
        let id = || async { last_id(&bob, ch).is_some() && last_id(&alice, ch).is_some() };
        assert!(eventually(T, id).await);
        let m = last_id(&alice, ch).unwrap();
        Two {
            env,
            proxy,
            alice,
            bob,
            ch,
            m,
        }
    }

    /// The server has answered Alice, and that's held back.
    async fn answered(&self) {
        let held = || self.proxy.holds_answer(REACTIONS);
        assert!(eventually(T, held).await, "the server answered");
    }

    /// Bob reacts with something else, and Alice has heard: so she has heard all before it.
    async fn alice_has_heard(&self, news: &str) {
        let news = emoji(news);
        self.bob.react(self.ch, self.m, &news, true).await.unwrap();
        let heard = || async { on(&self.alice, self.ch, &news) == Some((1, false)) };
        assert!(eventually(T, heard).await);
    }
}

/// #840: on the click, and counted once, whether the live news of it comes before the answer
/// or after.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reaction_shows_on_the_click_and_counts_once_whichever_news_is_first(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, ch, yes) = (&two.alice, two.ch, emoji("🍕"));

    two.proxy.hold_answers(Some(REACTIONS));
    let reacts = alice.react(ch, two.m, &yes, true);
    assert_eq!(on(alice, ch, &yes), Some((1, true)), "on the click");
    let news_first = async {
        two.answered().await;
        two.alice_has_heard("🎬").await;
        assert_eq!(on(alice, ch, &yes), Some((1, true)), "its news is here");
        two.proxy.hold_answers(None);
    };
    let (done, ()) = tokio::join!(reacts, news_first);
    done.unwrap();
    assert_eq!(on(alice, ch, &yes), Some((1, true)), "and its answer");

    two.proxy.hold_gateway(true);
    let takes_back = alice.react(ch, two.m, &yes, false);
    assert_eq!(on(alice, ch, &yes), None, "on the click");
    takes_back.await.unwrap();
    assert_eq!(on(alice, ch, &yes), None, "its answer is here");
    two.proxy.hold_gateway(false);
    two.alice_has_heard("🍿").await;
    assert_eq!(on(alice, ch, &yes), None, "and its news");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_refused_reaction_goes_back_and_leaves_what_others_did_meanwhile(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, bob, ch, yes) = (&two.alice, &two.bob, two.ch, emoji("🍕"));
    // As many as a message can have, so one more is refused.
    let full: Vec<String> = ('🐀'..).take(20).map(String::from).collect();
    let add = "INSERT INTO message_reactions (message_id, user_id, emoji) \
               SELECT $1, $2, unnest($3::text[])";
    let add = sqlx::query(add).bind(two.m.as_uuid());
    let add = add.bind(env_user(&two.env)).bind(&full);
    add.execute(&two.env.pool).await.unwrap();

    two.proxy.hold_answers(Some(REACTIONS));
    let reacts = alice.react(ch, two.m, &yes, true);
    assert_eq!(on(alice, ch, &yes), Some((1, true)), "on the click");
    let (gone, stays) = (emoji(&full[0]), emoji(&full[1]));
    let meanwhile = async {
        two.answered().await;
        bob.react(ch, two.m, &gone, false).await.unwrap();
        let heard = || async { on(alice, ch, &stays) == Some((1, false)) };
        assert!(eventually(T, heard).await);
        assert_eq!(on(alice, ch, &yes), Some((1, true)), "still on its way");
        two.proxy.hold_answers(None);
    };
    let (refused, ()) = tokio::join!(reacts, meanwhile);
    let why = refused.unwrap_err().to_string();
    assert!(why.contains("at most 20"), "{why}");
    assert_eq!(on(alice, ch, &yes), None, "it went back");
    assert_eq!(on(alice, ch, &gone), None, "what Bob did stays");
    assert_eq!(reactions(alice, ch).len(), 19);
}

fn env_user(env: &Env) -> sqlx::types::Uuid {
    env.s.bob.as_uuid()
}

/// On, off and on again before the first is answered: it's on all the while and at the end,
/// here and for others.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn quick_clicks_end_as_the_last_one_without_a_flicker(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, ch, yes) = (&two.alice, two.ch, emoji("🍕"));
    for last in [true, false] {
        two.proxy.hold_answers(Some(REACTIONS));
        let click = |to| alice.react(ch, two.m, &yes, to);
        let (first, second, third) = (click(last), click(!last), click(last));
        let shown = last.then_some((1, true));
        assert_eq!(on(alice, ch, &yes), shown, "as the last click");
        let mut events = alice.events();
        let mut seen = Vec::new();
        let watch = async {
            while events.recv().await.is_ok() {
                seen.push(on(alice, ch, &yes));
            }
        };
        let release = async {
            two.answered().await;
            two.proxy.hold_answers(None);
        };
        let clicks = async { tokio::join!(first, second, third, release) };
        tokio::select! {
            () = watch => unreachable!("it listens on"),
            (a, b, c, ()) = clicks => {
                a.unwrap();
                b.unwrap();
                c.unwrap();
            }
        }
        assert!(seen.iter().all(|s| *s == shown), "{seen:?}");
        assert_eq!(on(alice, ch, &yes), shown);
        let others = last.then_some((1, false));
        assert!(eventually(T, || async { on(&two.bob, ch, &yes) == others }).await);
    }
}

/// Two emoji on one message, the first answered last: its answer is older, and takes nothing
/// away.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn answers_in_another_order_leave_both_reactions(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, ch, yes, film) = (&two.alice, two.ch, emoji("🍕"), emoji("🎬"));
    two.proxy.hold_gateway(true);
    let pizza: String = yes.as_str().bytes().map(|b| format!("%{b:02X}")).collect();
    two.proxy.hold_answers(Some(&pizza));
    let first = alice.react(ch, two.m, &yes, true);
    let second = async {
        two.answered().await;
        alice.react(ch, two.m, &film, true).await.unwrap();
        let both = [&yes, &film].map(|e| on(alice, ch, e));
        assert_eq!(both, [Some((1, true)); 2], "the second is answered");
        two.proxy.hold_answers(None);
    };
    let (first, ()) = tokio::join!(first, second);
    first.unwrap();
    let both = || [&yes, &film].map(|e| on(alice, ch, e));
    assert_eq!(both(), [Some((1, true)); 2], "and the first");
    two.proxy.hold_gateway(false);
    two.alice_has_heard("🍿").await;
    assert_eq!(both(), [Some((1, true)); 2], "and their news is here");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn offline_a_reaction_isnt_shown_and_says_why(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, ch, yes) = (&two.alice, two.ch, emoji("🍕"));
    support::cut_off(&two.proxy, alice).await;
    let reacts = alice.react(ch, two.m, &yes, true);
    assert_eq!(on(alice, ch, &yes), None, "nothing that looks saved");
    reacts.await.unwrap_err();
    assert_eq!(on(alice, ch, &yes), None);
}

/// Closed before the answer: the next start has what the server last said, and then what it
/// says.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn closing_the_app_meanwhile_leaves_nothing_half_done(pool: PgPool) {
    let two = Two::new(pool).await;
    let (ch, m, yes) = (two.ch, two.m, emoji("🍕"));
    two.proxy.hold_answers(Some(REACTIONS));
    two.proxy.hold_gateway(true);
    let (alice, what) = (two.alice.clone(), yes.clone());
    let reacts = tokio::spawn(async move { alice.react(ch, m, &what, true).await });
    two.answered().await;
    assert_eq!(on(&two.alice, ch, &yes), Some((1, true)), "shown");
    two.proxy.set_accepting(false);
    two.proxy.cut_all().await;
    two.alice.clone().shutdown().await;
    reacts.await.unwrap().unwrap_err();

    let origin = url::Url::parse(&format!("http://{}", two.proxy.addr())).unwrap();
    let again = ClientHandle::restore(two.env.config(origin, "alice")).await;
    let again = again.unwrap().expect("still signed in");
    assert_eq!(on(&again, ch, &yes), None, "only the server's word is kept");
    two.proxy.hold_answers(None);
    two.proxy.hold_gateway(false);
    two.proxy.set_accepting(true);
    support::back_online(&[&again]).await;
    let there = || async { on(&again, ch, &yes) == Some((1, true)) };
    assert!(eventually(T, there).await, "the server had taken it");
}
