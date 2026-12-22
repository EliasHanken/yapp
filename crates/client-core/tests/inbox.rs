//! Activity in the app's core (`inbox.v1`, docs/plans/2026-12-22-activity-inbox.md),
//! against the real server: one list from every source with nothing missing or twice,
//! the same on two devices, and finishing or putting back while offline.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{BACK_ONLINE, Env, PW, back_online, cut_off, eventually, server_config};
use time::OffsetDateTime;
use yapp_client_core::cache::DeliveryState;
use yapp_client_core::{
    ClientConfig, ClientEvent, ClientHandle, InboxAbout, InboxKey, InboxPlaceKind, SendOptions,
};
use yapp_domain::{ChannelId, ClientMessageId, DmFrom, MessageId};
use yapp_protocol::inbox::InboxKind;
use yapp_protocol::reports::ReportReason;
use yapp_server::app::Config;

const T: Duration = Duration::from_secs(15);

async fn sent(c: &ClientHandle, key: ClientMessageId) -> MessageId {
    let id = || {
        let m = c.sent_message(key).unwrap()?;
        (m.state == DeliveryState::Sent).then_some(m.id?)
    };
    assert!(eventually(T, || async { id().is_some() }).await, "sent");
    id().unwrap()
}

async fn say(c: &ClientHandle, ch: ChannelId, text: &str) -> MessageId {
    sent(c, c.send_message(ch, text).await.unwrap()).await
}

async fn answer(c: &ClientHandle, ch: ChannelId, to: MessageId, text: &str) -> MessageId {
    sent(c, c.send_reply(ch, to, text, Vec::new()).await.unwrap()).await
}

async fn in_thread(c: &ClientHandle, ch: ChannelId, root: MessageId, text: &str) -> MessageId {
    sent(c, c.send_in_thread(ch, root, text, None).await.unwrap()).await
}

/// Another device of alice's.
async fn laptop(env: &Env) -> ClientHandle {
    let config = env.config(env.origin(), "alice-laptop");
    ClientHandle::login(config, "alice", PW, None)
        .await
        .unwrap()
}

fn messages(ids: &[MessageId]) -> Vec<InboxKey> {
    ids.iter().map(|id| InboxKey::Message(*id)).collect()
}

fn sorted(mut keys: Vec<InboxKey>) -> Vec<InboxKey> {
    keys.sort();
    keys
}

/// `c`'s groups: new, seen, also new, in a fixed order.
fn groups(c: &ClientHandle) -> [Vec<InboxKey>; 3] {
    let inbox = c.inbox();
    [&inbox.new, &inbox.seen, &inbox.also_new]
        .map(|rows| sorted(rows.iter().map(|r| r.key()).collect()))
}

/// Wait until `c` shows exactly these.
async fn shows(c: &ClientHandle, new: &[InboxKey], seen: &[InboxKey], also_new: &[InboxKey]) {
    let expected = [new, seen, also_new].map(|keys| sorted(keys.to_vec()));
    let as_expected = || async { groups(c) == expected };
    if !eventually(T, as_expected).await {
        assert_eq!(groups(c), expected);
    }
}

fn quick() -> Config {
    Config {
        scheduled_every: Duration::from_millis(50),
        ..server_config()
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn every_source_is_in_one_list_once(pool: PgPool) {
    let mut env = Env::with_config(pool, quick()).await;
    let ch = env.s.a_general;
    let (alice, bob, carol) = (
        env.client("alice").await,
        env.client("bob").await,
        env.client("carol").await,
    );
    back_online(&[&alice, &bob, &carol]).await;
    assert!(alice.server_has_inbox());
    assert!(alice.inbox().is_empty());

    // From the server: a mention and a reply. Plain talk and her own words aren't.
    say(&bob, ch, "just talking").await;
    let hers = say(&alice, ch, "the plan, @alice").await;
    let mention = say(&bob, ch, "@alice can you pick the cover?").await;
    let reply = answer(&bob, ch, hers, "looks good").await;
    shows(&alice, &messages(&[mention, reply]), &[], &[]).await;
    let inbox = alice.inbox();
    let row = inbox.row(InboxKey::Message(mention)).unwrap();
    let InboxAbout::Message(item) = &row.about else {
        panic!("{row:?}")
    };
    assert_eq!(item.kind, InboxKind::Mention);
    let InboxPlaceKind::Channel {
        name,
        workspace_name,
        ..
    } = &row.place.as_ref().unwrap().kind
    else {
        panic!("{row:?}")
    };
    assert_eq!(
        (name.as_str(), workspace_name.as_str()),
        ("general", "Workspace A")
    );

    // Threads: hers counts, one she follows doesn't, and a mention in it has its own row.
    let theirs = say(&bob, ch, "Release plan").await;
    in_thread(&bob, ch, hers, "a question").await;
    alice.set_thread_following(ch, theirs, true).await.unwrap();
    in_thread(&bob, ch, theirs, "step one").await;
    let named = in_thread(&bob, ch, theirs, "@alice step two?").await;

    // A one-to-one conversation is one row, whatever it says.
    let dm = bob.open_direct(&[env.s.alice]).await.unwrap();
    say(&bob, dm, "hi").await;
    say(&bob, dm, "@alice there?").await;

    // Requests.
    alice.set_dm_from(DmFrom::Requests).await.unwrap();
    carol.send_friend_request("alice").await.unwrap();
    yapp_server::testing::add_member(&env.pool, env.s.ws_a, env.s.carol, "member").await;
    let asked = carol.open_direct(&[env.s.alice]).await.unwrap();
    say(&carol, asked, "a stranger's words").await;

    // Two reminders come due: on the mention, which stays one row, and on plain talk.
    let plain = say(&bob, ch, "the invoice").await;
    let soon = OffsetDateTime::now_utc() + time::Duration::milliseconds(300);
    alice.remind_me(ch, mention, soon, false).await.unwrap();
    alice.remind_me(ch, plain, soon, false).await.unwrap();

    // A report in the workspace she owns.
    carol
        .report_message(ch, mention, ReportReason::Spam, "test")
        .await
        .unwrap();

    let mut new = messages(&[mention, reply, named, plain]);
    new.extend([
        InboxKey::Thread(hers),
        InboxKey::Conversation(dm),
        InboxKey::FriendRequest(env.s.carol),
        InboxKey::MessageRequest(asked),
        InboxKey::Reports(env.s.ws_a),
    ]);
    shows(&alice, &new, &[], &[InboxKey::Thread(theirs)]).await;
    let inbox = alice.inbox();
    assert_eq!(inbox.number(), 9);
    let count = |key| match &inbox.row(key).unwrap().about {
        InboxAbout::Thread { replies, .. } => *replies,
        InboxAbout::Conversation { unread, .. } => *unread,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        count(InboxKey::Thread(theirs)),
        1,
        "the mention isn't told of twice"
    );
    assert_eq!(count(InboxKey::Conversation(dm)), 2);
    let InboxAbout::Reminder { item: Some(_), .. } =
        &inbox.row(InboxKey::Message(mention)).unwrap().about
    else {
        panic!("one row for the reminder and the mention")
    };

    // Each finishes in its own way, and is gone on another device too, but for the
    // reports, which only this one hides.
    let laptop = laptop(&env).await;
    shows(&laptop, &new, &[], &[InboxKey::Thread(theirs)]).await;
    let requests = [
        InboxKey::FriendRequest(env.s.carol),
        InboxKey::MessageRequest(asked),
    ];
    for key in requests {
        assert!(
            alice.finish_inbox_row(key).await.is_err(),
            "answered, not done"
        );
    }
    for key in new.iter().chain(&[InboxKey::Thread(theirs)]) {
        if !requests.contains(key) {
            alice.finish_inbox_row(*key).await.unwrap();
        }
    }
    shows(&alice, &requests, &[], &[]).await;
    let mut there = requests.to_vec();
    there.push(InboxKey::Reports(env.s.ws_a));
    shows(&laptop, &there, &[], &[]).await;
    // A new report brings the row back.
    carol
        .report_message(ch, plain, ReportReason::Spam, "again")
        .await
        .unwrap();
    shows(&alice, &there, &[], &[]).await;
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_same_item_does_the_same_on_two_devices(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let ch = env.s.a_general;
    let (desk, bob) = (env.client("alice").await, env.client("bob").await);
    let laptop = laptop(&env).await;
    back_online(&[&desk, &laptop, &bob]).await;
    let (a, b) = (
        say(&bob, ch, "@alice one").await,
        say(&bob, ch, "@alice two").await,
    );
    let both = messages(&[a, b]);
    shows(&desk, &both, &[], &[]).await;
    shows(&laptop, &both, &[], &[]).await;

    let mut events = laptop.events();
    desk.mark_read(ch).await.unwrap();
    shows(&desk, &[], &both, &[]).await;
    shows(&laptop, &[], &both, &[]).await;
    assert_eq!(laptop.inbox().number(), 0);
    let mut told = false;
    while let Ok(event) = events.try_recv() {
        told |= matches!(event, ClientEvent::InboxChanged);
    }
    assert!(told, "the app is told");

    desk.set_inbox_done(&[a], true).await.unwrap();
    assert_eq!(groups(&desk)[1], messages(&[b]), "at once here");
    shows(&laptop, &[], &messages(&[b]), &[]).await;
    laptop.set_inbox_done(&[a], false).await.unwrap();
    assert_eq!(
        groups(&laptop)[1],
        sorted(both.clone()),
        "it's held still, to put back"
    );
    shows(&desk, &[], &both, &[]).await;

    // Answering finishes on both: here before the server says so.
    desk.send_reply(ch, b, "on it", Vec::new()).await.unwrap();
    shows(&laptop, &[], &messages(&[a]), &[]).await;
    shows(&desk, &[], &messages(&[a]), &[]).await;
    // An edit shows, and a delete takes it away.
    bob.edit_message(ch, a, "@alice one, please").await.unwrap();
    let says = |c: &ClientHandle| match &c.inbox().row(InboxKey::Message(a)).unwrap().about {
        InboxAbout::Message(item) => item.message.body.clone(),
        other => panic!("{other:?}"),
    };
    assert!(eventually(T, || async { says(&laptop) == "@alice one, please" }).await);
    bob.delete_message(ch, a).await.unwrap();
    shows(&desk, &[], &[], &[]).await;
    shows(&laptop, &[], &[], &[]).await;
    env.stop_server().await;
}

/// Alice's desk behind `proxy`, as it was when closed.
fn desk_config(env: &Env, proxy: &FaultProxy) -> ClientConfig {
    let origin = format!("http://{}", proxy.addr()).parse().unwrap();
    env.config(origin, "alice")
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_you_finish_offline_settles_when_you_are_back(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let ch = env.s.a_general;
    let proxy = FaultProxy::start(env.addr).await;
    let desk = env.client_via(&proxy, "alice").await;
    let (laptop, bob) = (laptop(&env).await, env.client("bob").await);
    back_online(&[&desk, &laptop, &bob]).await;
    let mut ids = Vec::new();
    for n in 0..5 {
        ids.push(say(&bob, ch, &format!("@alice {n}")).await);
    }
    let [done, back, both_ways, answered, late] = ids[..] else {
        panic!()
    };
    shows(&desk, &messages(&ids), &[], &[]).await;
    laptop.set_inbox_done(&[back], true).await.unwrap();
    let open = messages(&[done, both_ways, answered, late]);
    shows(&desk, &open, &[], &[]).await;
    shows(&laptop, &open, &[], &[]).await;

    cut_off(&proxy, &desk).await;
    desk.set_inbox_done(&[done, both_ways], true).await.unwrap();
    desk.set_inbox_done(&[back], false).await.unwrap();
    desk.send_reply(ch, answered, "on it", Vec::new())
        .await
        .unwrap();
    let here = messages(&[back, late]);
    shows(&desk, &here, &[], &[]).await;
    // Meanwhile the laptop says the opposite: done and put back again, and the reverse.
    laptop.set_inbox_done(&[both_ways], true).await.unwrap();
    laptop.set_inbox_done(&[both_ways], false).await.unwrap();
    laptop.set_inbox_done(&[late], true).await.unwrap();
    shows(&laptop, &messages(&[done, both_ways, answered]), &[], &[]).await;
    assert!(eventually(T, || async { laptop.inbox_changes_waiting().unwrap() == 0 }).await);

    // The desk is closed and opened again, still offline: as it was left, at once.
    desk.shutdown().await;
    let desk = ClientHandle::restore(desk_config(&env, &proxy))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(groups(&desk), [sorted(here), Vec::new(), Vec::new()]);
    assert_eq!(desk.inbox_changes_waiting().unwrap(), 3);

    // Back: what waited is sent, so the last to reach the server holds, on both.
    proxy.set_accepting(true);
    back_online(&[&desk]).await;
    let settled = || async { desk.inbox_changes_waiting().unwrap() == 0 };
    assert!(eventually(BACK_ONLINE, settled).await);
    // The answer reads the channel up to itself, for her on every device.
    for c in [&desk, &laptop] {
        let all = || async {
            let [new, seen, _] = groups(c);
            sorted([new, seen].concat()) == messages(&[back])
        };
        assert!(eventually(T, all).await, "{:?}", groups(c));
    }
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_reply_queued_offline_finishes_only_what_you_had_read_of_its_thread(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let ch = env.s.a_general;
    let proxy = FaultProxy::start(env.addr).await;
    let desk = env.client_via(&proxy, "alice").await;
    let bob = env.client("bob").await;
    back_online(&[&desk, &bob]).await;
    let root = say(&bob, ch, "Release plan").await;
    let read = in_thread(&bob, ch, root, "@alice step one?").await;
    shows(&desk, &messages(&[read]), &[], &[]).await;
    desk.refresh_thread(ch, root).await.unwrap();
    cut_off(&proxy, &desk).await;
    let options = SendOptions {
        thread_root: Some(root),
        ..SendOptions::default()
    };
    let key = desk
        .send_with(ch, "yes", Vec::new(), options)
        .await
        .unwrap()
        .message;
    shows(&desk, &[], &[], &[]).await;
    let late = in_thread(&bob, ch, root, "@alice and step two?").await;
    proxy.set_accepting(true);
    back_online(&[&desk]).await;
    sent(&desk, key).await;
    shows(&desk, &messages(&[late]), &[], &[]).await;
    env.stop_server().await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn blocking_someone_takes_their_items_away_until_you_unblock_them(pool: PgPool) {
    let mut env = Env::new(pool).await;
    let secret = env.s.a_private;
    yapp_server::testing::add_channel_member(&env.pool, secret, env.s.bob).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    back_online(&[&alice, &bob]).await;
    let open = say(&bob, env.s.a_general, "@alice hello").await;
    let hidden = say(&bob, secret, "@alice psst").await;
    shows(&alice, &messages(&[open, hidden]), &[], &[]).await;
    alice.block(env.s.bob).await.unwrap();
    shows(&alice, &[], &[], &[]).await;
    alice.unblock(env.s.bob).await.unwrap();
    shows(&alice, &messages(&[open, hidden]), &[], &[]).await;
    env.stop_server().await;
}
