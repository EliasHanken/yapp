//! Reactions from the client (M1.5 slice 1): at once on your device, live elsewhere,
//! yours marked on all your devices, kept in the cache.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, PW, eventually};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState};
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

    /// What's on the message there, first added first.
    async fn on_the_server(&self) -> Vec<String> {
        let all = "SELECT emoji FROM message_reactions WHERE message_id = $1 ORDER BY created_at";
        let all = sqlx::query_scalar(all).bind(self.m.as_uuid());
        all.fetch_all(&self.env.pool).await.unwrap()
    }

    /// How often the message changed there.
    async fn rev(&self) -> i64 {
        let rev = "SELECT rev FROM messages WHERE id = $1";
        let rev = sqlx::query_scalar(rev).bind(self.m.as_uuid());
        rev.fetch_one(&self.env.pool).await.unwrap()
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

/// Two emoji on one message: both show on the click, and the second goes once the first is
/// answered, so the server has them in the order of the clicks.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_reactions_go_in_the_order_of_the_clicks(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, ch, yes, film) = (&two.alice, two.ch, emoji("🍕"), emoji("🎬"));
    two.proxy.hold_answers(Some(REACTIONS));
    let first = alice.react(ch, two.m, &yes, true);
    let second = alice.react(ch, two.m, &film, true);
    let both = || [&yes, &film].map(|e| on(alice, ch, e));
    assert_eq!(both(), [Some((1, true)); 2], "on the clicks");
    let meanwhile = async {
        two.answered().await;
        assert_eq!(two.on_the_server().await, ["🍕"], "one at a time");
        assert_eq!(both(), [Some((1, true)); 2]);
        two.proxy.hold_answers(None);
    };
    let (first, second, ()) = tokio::join!(first, second, meanwhile);
    first.unwrap();
    second.unwrap();
    assert_eq!(both(), [Some((1, true)); 2], "both answered");
    assert_eq!(two.on_the_server().await, ["🍕", "🎬"]);
}

/// #1249: your last word on each thing waits, in the order you said them, and after a restart
/// too.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_a_connection_reactions_wait_and_arrive_in_order_after_a_restart(pool: PgPool) {
    let two = Two::new(pool).await;
    let (ch, m, none) = (two.ch, two.m, Vec::<String>::new());
    two.alice.react(ch, m, &emoji("🐀"), true).await.unwrap();
    support::cut_off(&two.proxy, &two.alice).await;
    let clicks = [
        ("🍿", true),
        ("🎬", true),
        ("🐀", false),
        ("🍕", true),
        ("🦊", true),
        ("🦊", false),
        // Off and on again: it's the last of them now.
        ("🎬", false),
        ("🎬", true),
    ];
    for (which, to) in clicks {
        two.alice.react(ch, m, &emoji(which), to).await.unwrap();
        let shown = to.then_some((1, true));
        assert_eq!(on(&two.alice, ch, &emoji(which)), shown, "{which}");
    }
    assert_eq!(two.alice.changes_waiting().unwrap(), 5);
    let shown = ["🍿", "🍕", "🎬"];
    let here = |c: &ClientHandle| reactions(c, ch).into_iter().map(|(e, ..)| e);
    assert_eq!(here(&two.alice).collect::<Vec<_>>(), shown);

    two.alice.clone().shutdown().await;
    let origin = url::Url::parse(&format!("http://{}", two.proxy.addr())).unwrap();
    let again = ClientHandle::restore(two.env.config(origin, "alice")).await;
    let again = again.unwrap().expect("still signed in");
    assert_eq!(here(&again).collect::<Vec<_>>(), shown, "after a restart");
    let waits = |c: &ClientHandle| {
        let row = c.open_channel(ch).unwrap().rows(0..1).unwrap().remove(0);
        let which = row.reactions_wait.into_iter();
        which.map(|(e, _)| e.to_string()).collect::<Vec<_>>()
    };
    assert_eq!(waits(&again), ["🍿", "🐀", "🍕", "🦊", "🎬"]);
    assert_eq!(two.on_the_server().await, ["🐀"], "nothing has arrived");

    two.proxy.set_accepting(true);
    support::back_online(&[&again]).await;
    let all = || async { again.changes_waiting().unwrap() == 0 };
    assert!(eventually(T, all).await);
    assert_eq!(two.on_the_server().await, shown, "in order");
    assert_eq!(here(&again).collect::<Vec<_>>(), shown);
    assert_eq!(waits(&again), none);
    let seen = || async { here(&two.bob).collect::<Vec<_>>() == shown };
    assert!(eventually(T, seen).await, "and others have them");
}

/// The server took it and its answer was lost: it's asked again, and nothing happens twice.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reaction_whose_answer_was_lost_counts_once(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, ch, yes) = (&two.alice, two.ch, emoji("🍕"));
    two.proxy.hold_answers(Some(REACTIONS));
    let reacts = alice.react(ch, two.m, &yes, true);
    let lost = async {
        two.answered().await;
        support::cut_off(&two.proxy, alice).await;
    };
    let (kept, ()) = tokio::join!(reacts, lost);
    kept.unwrap();
    assert_eq!(alice.changes_waiting().unwrap(), 1, "as far as she knows");
    assert_eq!(on(alice, ch, &yes), Some((1, true)));
    let rev = two.rev().await;
    let asked = two.proxy.asked_for(REACTIONS);

    two.proxy.hold_answers(None);
    two.proxy.set_accepting(true);
    support::back_online(&[alice]).await;
    let all = || async { alice.changes_waiting().unwrap() == 0 };
    assert!(eventually(T, all).await);
    assert!(two.proxy.asked_for(REACTIONS) > asked, "asked again");
    assert_eq!(two.on_the_server().await, ["🍕"]);
    assert_eq!(two.rev().await, rev, "nothing changed for anybody");
    assert_eq!(on(alice, ch, &yes), Some((1, true)));
}

/// It's refused when it arrives: it goes back, and since nobody waits for an answer any more,
/// the app is told.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_refused_after_it_waited_goes_back_and_says_why(pool: PgPool) {
    let two = Two::new(pool).await;
    let (alice, ch, yes) = (&two.alice, two.ch, emoji("🍕"));
    support::cut_off(&two.proxy, alice).await;
    alice.react(ch, two.m, &yes, true).await.unwrap();
    let full: Vec<String> = ('🐀'..).take(20).map(String::from).collect();
    let add = "INSERT INTO message_reactions (message_id, user_id, emoji) \
               SELECT $1, $2, unnest($3::text[])";
    let add = sqlx::query(add).bind(two.m.as_uuid());
    let add = add.bind(env_user(&two.env)).bind(&full);
    add.execute(&two.env.pool).await.unwrap();
    let mut events = alice.events();
    two.proxy.set_accepting(true);
    let refused = async {
        loop {
            if let Ok(ClientEvent::ReactionRefused { emoji, on, why, .. }) = events.recv().await {
                return (emoji, on, why);
            }
        }
    };
    let refused = tokio::time::timeout(support::BACK_ONLINE, refused).await;
    let (which, added, why) = refused.expect("told");
    assert_eq!((which, added), (yes.clone(), true));
    assert!(why.contains("at most 20"), "{why}");
    assert_eq!(on(alice, ch, &yes), None, "it went back");
    assert_eq!(alice.changes_waiting().unwrap(), 0);
}

/// What you may no longer do when it arrives doesn't happen, and doesn't hold up the rest.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_in_a_channel_you_lost_meanwhile_is_gone_with_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let (alice, bob) = (
        env.client("alice").await,
        env.client_via(&proxy, "bob").await,
    );
    online(&alice).await;
    online(&bob).await;
    let (private, general) = (env.s.a_private, env.s.a_general);
    (alice.add_channel_member(private, env.s.bob).await).unwrap();
    for ch in [private, general] {
        let knows = || async { bob.open_channel(ch).is_ok() };
        assert!(eventually(T, knows).await);
        alice.send_message(ch, "pizza?").await.unwrap();
        assert!(eventually(T, || async { last_id(&bob, ch).is_some() }).await);
    }
    let yes = emoji("🍕");
    support::cut_off(&proxy, &bob).await;
    for ch in [private, general] {
        let m = last_id(&bob, ch).unwrap();
        bob.react(ch, m, &yes, true).await.unwrap();
        assert_eq!(on(&bob, ch, &yes), Some((1, true)));
    }
    (alice.remove_channel_member(private, env.s.bob).await).unwrap();

    proxy.set_accepting(true);
    support::back_online(&[&bob]).await;
    let all = || async { bob.changes_waiting().unwrap() == 0 };
    assert!(eventually(T, all).await);
    let arrived = || async { on(&alice, general, &yes) == Some((1, false)) };
    assert!(eventually(T, arrived).await, "where he still may");
    let on_server = "SELECT count(*) FROM message_reactions";
    let on_server: i64 = (sqlx::query_scalar(on_server).fetch_one(&env.pool).await).unwrap();
    assert_eq!(on_server, 1, "and nowhere else");
    let gone = || async { last_id(&bob, private).is_none() };
    assert!(eventually(T, gone).await);
}

/// Closed before the answer: the next start still shows it, and asks again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn closing_the_app_meanwhile_loses_nothing(pool: PgPool) {
    let two = Two::new(pool).await;
    let (ch, m, yes) = (two.ch, two.m, emoji("🍕"));
    two.proxy.hold_requests(Some(REACTIONS));
    let (alice, what) = (two.alice.clone(), yes.clone());
    let reacts = tokio::spawn(async move { alice.react(ch, m, &what, true).await });
    let kept = || async { two.alice.changes_waiting().unwrap() == 1 };
    assert!(eventually(T, kept).await);
    two.alice.clone().shutdown().await;
    reacts.await.unwrap().unwrap();
    two.proxy.cut_all().await;
    two.proxy.hold_requests(None);
    assert!(two.on_the_server().await.is_empty());

    let origin = url::Url::parse(&format!("http://{}", two.proxy.addr())).unwrap();
    let again = ClientHandle::restore(two.env.config(origin, "alice")).await;
    let again = again.unwrap().expect("still signed in");
    assert_eq!(on(&again, ch, &yes), Some((1, true)));
    support::back_online(&[&again]).await;
    let all = || async { again.changes_waiting().unwrap() == 0 };
    assert!(eventually(T, all).await);
    assert_eq!(two.on_the_server().await, ["🍕"]);
    assert_eq!(on(&again, ch, &yes), Some((1, true)));
}
