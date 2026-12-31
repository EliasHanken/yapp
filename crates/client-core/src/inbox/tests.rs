//! Activity without the real server: one that has none, one that refuses, and how much
//! one change costs. The real one is in tests/inbox.rs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod doc_mentions;

use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use yapp_domain::{ChannelId, ChannelKind, MessageId, Role, UserId, WorkspaceId};
use yapp_protocol::http::{
    ChannelDto, DirectDto, MessageDto, ThreadStateDto, UserDto, WorkspaceDto,
};
use yapp_protocol::inbox::{InboxItemDto, SetInboxDoneRequest};

use super::testing::{FakeServer, item, listing, message, reply, seq, user};
use super::*;
use crate::ConnectionState;

struct Fx {
    client: ClientHandle,
    channel: ChannelId,
    bob: UserDto,
    _dir: tempfile::TempDir,
}

fn channel(workspace: WorkspaceId, name: &str) -> ChannelDto {
    serde_json::from_value(serde_json::json!({
        "id": ChannelId::new(), "workspace_id": workspace, "name": name,
        "kind": ChannelKind::Public, "latest_seq": 0,
    }))
    .unwrap()
}

fn workspace(name: &str, channels: usize) -> WorkspaceDto {
    let id = WorkspaceId::new();
    let channels: Vec<ChannelDto> = (0..channels)
        .map(|n| channel(id, &format!("c{n}")))
        .collect();
    serde_json::from_value(serde_json::json!({
        "id": id, "name": name, "role": Role::Member, "channels": channels,
    }))
    .unwrap()
}

/// A client of `server` that holds `workspaces` and no tasks but Activity's own.
async fn fixture(
    server: &FakeServer,
    workspaces: Vec<WorkspaceDto>,
    directs: Vec<DirectDto>,
) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    let client = ClientHandle::without_tasks(&path, UserId::new(), server.origin.clone()).unwrap();
    let channel = workspaces[0].channels[0].id;
    (client.shared.cache)
        .upsert_directory(workspaces, directs)
        .await
        .unwrap();
    Fx {
        client,
        channel,
        bob: user("bob"),
        _dir: dir,
    }
}

/// Connect `c` to a server that has Activity if `has`, with its task running.
fn connect(c: &ClientHandle, has: bool) {
    connected(&c.shared, has);
    c.shared.state.send_replace(ConnectionState::Online);
    tokio::spawn(run(c.shared.clone()));
}

async fn eventually(check: impl Fn() -> bool) -> bool {
    for _ in 0..400 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

fn new_ids(c: &ClientHandle) -> Vec<MessageId> {
    (c.inbox().new.iter())
        .filter_map(|r| match r.key() {
            InboxKey::Message(id) => Some(id),
            _ => None,
        })
        .collect()
}

const DONE: &str = "PUT /v1/inbox/done";
const LIST: &str = "GET /v1/inbox";

#[tokio::test]
async fn a_server_without_activity_is_asked_nothing_and_whats_held_goes() {
    let server = FakeServer::start(|_| (404, "{}".into())).await;
    let f = fixture(&server, vec![workspace("Acme", 1)], Vec::new()).await;
    let (c, sh) = (&f.client, &f.client.shared);
    // It had Activity when last heard from.
    sh.inbox.on.store(true, Ordering::Relaxed);
    let held = item(message(f.channel, &f.bob, 1));
    let id = held.message.id;
    (sh.cache.replace_inbox(vec![held], Default::default(), 0))
        .await
        .unwrap();
    c.set_inbox_done(&[MessageId::new()], true).await.unwrap();
    assert_eq!(new_ids(c), [id]);

    connect(c, false);
    assert!(!c.server_has_inbox());
    assert!(c.inbox().is_empty(), "nothing to show");
    let empty = || sh.cache.inbox_states().unwrap().is_empty();
    assert!(eventually(empty).await, "nor to keep");
    assert_eq!(c.inbox_changes_waiting().unwrap(), 0);
    assert!(matches!(
        c.set_inbox_done(&[id], true).await,
        Err(ClientError::ServerOutdated)
    ));
    assert!(matches!(
        c.finish_inbox_row(InboxKey::Message(id)).await,
        Err(ClientError::ServerOutdated)
    ));
    assert!(matches!(
        c.refresh_inbox().await,
        Err(ClientError::ServerOutdated)
    ));
    // Not even if it says something changed.
    sh.inbox.want_read();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(server.asked(), []);
}

#[tokio::test]
async fn a_queued_reply_says_how_far_the_thread_was_read_only_to_a_server_that_takes_it() {
    for has in [true, false] {
        let server = FakeServer::start(|asked| match asked.what.starts_with(LIST) {
            true => (200, listing(&[])),
            false => (400, "{}".into()),
        })
        .await;
        let f = fixture(&server, vec![workspace("Acme", 1)], Vec::new()).await;
        let sh = &f.client.shared;
        let root = message(f.channel, &f.bob, 1);
        let replies = [
            reply(f.channel, &f.bob, root.id, 1),
            reply(f.channel, &f.bob, root.id, 2),
        ];
        let (root, late) = (root.clone(), reply(f.channel, &f.bob, root.id, 3));
        let root_id = root.id;
        sh.cache
            .apply_messages([vec![root], replies.to_vec()].concat())
            .await
            .unwrap();
        // Queued offline; then another reply comes before it's sent.
        f.client
            .send_in_thread(f.channel, root_id, "on it", None)
            .await
            .unwrap();
        sh.cache.apply_messages(vec![late]).await.unwrap();

        connected(sh, has);
        sh.state.send_replace(ConnectionState::Online);
        tokio::spawn(crate::engine::outbox_loop(sh.clone()));
        let post = format!("POST /v1/channels/{}/messages", f.channel);
        assert!(eventually(|| !server.bodies(&post).is_empty()).await);
        let body: serde_json::Value = serde_json::from_str(&server.bodies(&post)[0]).unwrap();
        let expected = has.then(|| serde_json::json!(2));
        assert_eq!(
            body.get("thread_read_seq"),
            expected.as_ref(),
            "has it: {has}"
        );
        // What goes at once says how far it's read now.
        let now = sh.thread_read_seq(Some(root_id)).unwrap();
        assert_eq!(now, has.then(|| seq(3)));
        assert_eq!(sh.thread_read_seq(None).unwrap(), None);
    }
}

#[tokio::test]
async fn what_the_server_refuses_goes_back_to_how_it_has_it() {
    let bob = user("bob");
    let ws = workspace("Acme", 1);
    let held = item(message(ws.channels[0].id, &bob, 1));
    let id = held.message.id;
    let list = listing(&[held]);
    let server = FakeServer::start(move |asked| match asked.what.starts_with(LIST) {
        true => (200, list.clone()),
        false => (400, "{}".into()),
    })
    .await;
    let f = fixture(&server, vec![ws], Vec::new()).await;
    let c = &f.client;
    connect(c, true);
    assert!(eventually(|| new_ids(c) == [id]).await);
    let mut events = c.events();
    c.set_inbox_done(&[id], true).await.unwrap();
    assert!(new_ids(c).is_empty(), "done at once here");
    assert!(
        eventually(|| new_ids(c) == [id]).await,
        "and back once refused"
    );
    assert_eq!(c.inbox_changes_waiting().unwrap(), 0);
    tokio::time::sleep(SECOND_SEND).await;
    assert_eq!(server.bodies(DONE).len(), 1, "not asked again");
    let mut refused = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ClientEvent::InboxChangeRefused { rows, done } = event {
            refused.push((rows, done));
        }
    }
    let row = InboxKey::Message(id);
    assert_eq!(refused, [(vec![row], true)], "the app can say so");
}

/// Past when a second request would go.
const SECOND_SEND: Duration = Duration::from_millis(2500);

#[tokio::test]
async fn a_change_the_server_had_no_time_for_waits_and_goes_again() {
    let bob = user("bob");
    let ws = workspace("Acme", 1);
    let held = item(message(ws.channels[0].id, &bob, 1));
    let id = held.message.id;
    let list = listing(&[held]);
    let puts = AtomicUsize::new(0);
    let server = FakeServer::start(move |asked| {
        if asked.what.starts_with(LIST) {
            // Once it took the change, the item isn't listed.
            return match puts.load(Ordering::SeqCst) {
                3.. => (200, listing(&[])),
                _ => (200, list.clone()),
            };
        }
        match puts.fetch_add(1, Ordering::SeqCst) {
            0 => (503, "{}".into()),
            1 => (
                429,
                r#"{"code":"rate_limited","message":"","retry_after_s":1}"#.into(),
            ),
            _ => (204, String::new()),
        }
    })
    .await;
    let f = fixture(&server, vec![ws], Vec::new()).await;
    let c = &f.client;
    connect(c, true);
    assert!(eventually(|| new_ids(c) == [id]).await);
    c.set_inbox_done(&[id], true).await.unwrap();
    assert!(eventually(|| c.inbox_changes_waiting().unwrap() == 0).await);
    assert_eq!(server.bodies(DONE).len(), 3);
    assert!(new_ids(c).is_empty(), "done all along");
}

#[tokio::test]
async fn many_changes_go_together_a_hundred_at_a_time() {
    let server = FakeServer::start(|asked| match asked.what.starts_with(LIST) {
        true => (200, listing(&[])),
        false => (204, String::new()),
    })
    .await;
    let f = fixture(&server, vec![workspace("Acme", 1)], Vec::new()).await;
    let c = &f.client;
    c.shared.inbox.on.store(true, Ordering::Relaxed);
    let ids: Vec<MessageId> = (0..150).map(|_| MessageId::new()).collect();
    for id in &ids {
        c.set_inbox_done(&[*id], true).await.unwrap();
    }
    connect(c, true);
    assert!(eventually(|| c.inbox_changes_waiting().unwrap() == 0).await);
    let sent: Vec<SetInboxDoneRequest> = (server.bodies(DONE).iter())
        .map(|b| serde_json::from_str(b).unwrap())
        .collect();
    assert_eq!(sent.len(), 2);
    let all: Vec<MessageId> = sent.iter().flat_map(|r| r.message_ids.clone()).collect();
    assert_eq!(all, ids, "each once, in the order finished");
    assert!(sent.iter().all(|r| r.message_ids.len() <= 100 && r.done));
}

#[tokio::test]
async fn a_burst_of_news_reads_the_list_at_most_once_a_second() {
    let server = FakeServer::start(|_| (200, listing(&[]))).await;
    let f = fixture(&server, vec![workspace("Acme", 1)], Vec::new()).await;
    let began = std::time::Instant::now();
    connect(&f.client, true);
    assert!(eventually(|| server.bodies(LIST).len() == 1).await);
    for _ in 0..50 {
        f.client.shared.inbox.want_read();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // On a slow machine the burst itself can last seconds, and be read once in each.
    let during = began.elapsed().as_secs() as usize + 1;
    assert!(
        eventually(|| server.bodies(LIST).len() >= 2).await,
        "read again for the news"
    );
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let reads = server.bodies(LIST).len();
    assert!(reads <= during + 1, "{reads} reads, {during} in the burst");
}

/// Follow the thread under `root`, with one reply of bob's to read.
async fn follow(f: &Fx, root: &MessageDto) {
    let state = ThreadStateDto {
        channel_id: f.channel,
        root_id: root.id,
        following: true,
        read_seq: seq(0),
    };
    let sh = &f.client.shared;
    let all = vec![root.clone(), reply(f.channel, &f.bob, root.id, 1)];
    sh.cache.apply_messages(all).await.unwrap();
    sh.cache.apply_thread_state(state).await.unwrap();
}

#[tokio::test]
async fn a_thread_shows_its_message_as_it_is_now() {
    let server = FakeServer::start(|_| (404, "{}".into())).await;
    let f = fixture(&server, vec![workspace("Acme", 1)], Vec::new()).await;
    let sh = &f.client.shared;
    sh.inbox.on.store(true, Ordering::Relaxed);
    let root = message(f.channel, &f.bob, 1);
    follow(&f, &root).await;
    sh.look_at_inbox(Look::everything());
    let words = || match &lock(&sh.inbox.shown).also_new[0].about {
        InboxAbout::Thread { about, .. } => about.as_ref().map(|m| m.body.clone()),
        other => panic!("{other:?}"),
    };
    let mut changed = root.clone();
    for (rev, body, deleted) in [(1, "edited", false), (2, "", true)] {
        (changed.rev, changed.body, changed.deleted) = (rev, body.into(), deleted);
        sh.cache
            .apply_messages(vec![changed.clone()])
            .await
            .unwrap();
        let mut look = Look::default();
        look.note(&ClientEvent::MessagesChanged {
            channel_id: f.channel,
        });
        sh.look_at_inbox(look);
        assert_eq!(words().as_deref(), Some(body));
    }
}

/// It's in the conversation too, where it's unread still.
#[tokio::test]
async fn a_reply_read_in_its_thread_counts_no_more_in_a_conversation() {
    let server = FakeServer::start(|_| (404, "{}".into())).await;
    let home = vec![workspace("Acme", 1)];
    let f = fixture(&server, home.clone(), Vec::new()).await;
    let sh = &f.client.shared;
    sh.inbox.on.store(true, Ordering::Relaxed);
    let mine = UserDto {
        id: sh.user.id,
        ..user("me")
    };
    let there = ChannelId::new();
    let direct = serde_json::from_value(serde_json::json!({
        "id": there, "members": [mine, f.bob], "latest_seq": 0,
    }))
    .unwrap();
    (sh.cache.upsert_directory(home, vec![direct]))
        .await
        .unwrap();
    let root = message(there, &mine, 1);
    let told = MessageDto {
        seq: Some(seq(2)),
        ..reply(there, &f.bob, root.id, 1)
    };
    sh.cache
        .apply_messages(vec![root.clone(), told])
        .await
        .unwrap();
    sh.look_at_inbox(Look::everything());
    let number = || lock(&sh.inbox.shown).number();
    assert_eq!(number(), 1);
    (sh.cache.mark_thread_read_to_newest(root.id))
        .await
        .unwrap();
    let mut look = Look::default();
    look.note(&ClientEvent::ThreadFollowsChanged);
    sh.look_at_inbox(look);
    assert_eq!(number(), 0);
    assert_eq!(
        sh.cache.unread(there, sh.user.id).unwrap(),
        1,
        "unread still"
    );
}

#[tokio::test]
async fn a_reminder_follows_its_message() {
    let reminded = message(ChannelId::new(), &user("bob"), 1);
    let list = serde_json::json!({ "reminders": [{
        "message": reminded, "remind_at": "2026-12-22T08:00:00Z",
        "due_since": "2026-12-22T08:00:00Z",
    }]});
    let list = list.to_string();
    let lists = FakeServer::start(move |_| (200, list.clone())).await;
    let g = fixture(&lists, vec![workspace("Acme", 1)], Vec::new()).await;
    let c = &g.client;
    c.shared.refresh_reminders().await.unwrap();
    assert_eq!(c.reminders().len(), 1);
    let mut events = c.events();
    let mut changed = reminded.clone();
    (changed.rev, changed.body) = (2, "edited".into());
    c.shared.reminded_message_changed(&changed);
    assert_eq!(c.reminders()[0].message.body, "edited");
    c.shared.reminded_message_changed(&reminded);
    assert_eq!(c.reminders()[0].message.body, "edited", "an older copy");
    (changed.rev, changed.deleted) = (3, true);
    c.shared.reminded_message_changed(&changed);
    assert!(c.reminders().is_empty());
    let mut gone = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let ClientEvent::RemindersChanged { cleared, .. } = event {
            gone.extend(cleared);
        }
    }
    assert_eq!(gone, [reminded.id], "its notification goes too");
}

/// An older server says nothing of a workspace without reports when the app connects.
#[tokio::test]
async fn a_new_report_shows_after_the_hidden_one_was_closed_while_away() {
    let server = FakeServer::start(|_| (404, "{}".into())).await;
    let ws = workspace("Acme", 1);
    let id = ws.id;
    let f = fixture(&server, vec![ws], Vec::new()).await;
    let (c, sh) = (&f.client, &f.client.shared);
    sh.inbox.on.store(true, Ordering::Relaxed);
    let row = InboxKey::Reports(id);
    let shown = || {
        sh.look_at_inbox(Look::reports());
        c.inbox().row(row).is_some()
    };
    crate::reports::changed(sh, id, 1);
    assert!(shown());
    let undo = c.finish_inbox_row(row).await.unwrap();
    assert!(!shown());
    c.undo_inbox_done(undo.unwrap()).await.unwrap();
    assert!(shown(), "put back");
    c.finish_inbox_row(row).await.unwrap();
    assert!(!shown());
    // Connected again, it's still waiting: still hidden.
    crate::reports::reconnected(sh);
    crate::reports::changed(sh, id, 1);
    crate::reports::all_told(sh);
    assert!(!shown());
    // And again, but closed meanwhile; then another comes.
    crate::reports::reconnected(sh);
    crate::reports::all_told(sh);
    assert!(!shown());
    crate::reports::changed(sh, id, 1);
    assert!(shown());
}

#[tokio::test]
async fn a_list_that_couldnt_be_fetched_is_fetched_again() {
    let asked = AtomicUsize::new(0);
    let server = FakeServer::start(move |_| match asked.fetch_add(1, Ordering::SeqCst) {
        0 | 1 => (503, "{}".into()),
        _ => (200, r#"{"users":[]}"#.into()),
    })
    .await;
    let f = fixture(&server, vec![workspace("Acme", 1)], Vec::new()).await;
    let sh = &f.client.shared;
    let fetch =
        || {
            crate::fetching::fetch_until_held(sh, "blocks", |sh| async move {
                sh.refresh_blocks().await
            });
        };
    sh.state.send_replace(ConnectionState::Online);
    fetch();
    assert!(eventually(|| server.asked().len() == 3).await);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(server.asked().len(), 3, "held, so not again");
}

#[tokio::test]
async fn whats_read_offline_in_a_thread_is_told_with_the_next_list() {
    let bob = user("bob");
    let ws = workspace("Acme", 1);
    let channel = ws.channels[0].id;
    let root = message(channel, &bob, 1);
    let listed = serde_json::json!({ "threads": [{ "root": root, "read_seq": 0 }] });
    let listed = listed.to_string();
    let server = FakeServer::start(move |asked| match asked.what.starts_with("PUT") {
        true => (204, String::new()),
        false => (200, listed.clone()),
    })
    .await;
    let f = fixture(&server, vec![ws], Vec::new()).await;
    let sh = &f.client.shared;
    follow(&f, &root).await;
    f.client.read_thread(channel, root.id).await.unwrap();
    assert_eq!(server.asked(), [], "not connected to one that takes it");
    sh.refresh_followed().await.unwrap();
    let put = format!("PUT /v1/channels/{channel}/threads/{}/read", root.id);
    assert_eq!(server.bodies(&put), [r#"{"seq":1}"#]);
    assert_eq!(f.client.thread_unread(root.id).unwrap(), 0);
}

#[tokio::test]
async fn whats_put_back_goes_once_the_answer_before_it_was_refused() {
    let bob = user("bob");
    let ws = workspace("Acme", 1);
    let channel = ws.channels[0].id;
    let held = item(message(channel, &bob, 1));
    let id = held.message.id;
    let list = listing(std::slice::from_ref(&held));
    let server = FakeServer::start(move |asked| match asked.what.as_str() {
        a if a.starts_with(LIST) => (200, list.clone()),
        a if a.starts_with(DONE) => (204, String::new()),
        _ => (400, "{}".into()),
    })
    .await;
    let f = fixture(&server, vec![ws], Vec::new()).await;
    let c = &f.client;
    was_listed(c, held).await;
    c.send_reply(channel, id, "on it", Vec::new())
        .await
        .unwrap();
    c.set_inbox_done(&[id], false).await.unwrap();
    connect(c, true);
    // Long enough for the task to have found nothing to send and gone to sleep.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.bodies(DONE).len(), 0, "the answer goes first");
    tokio::spawn(crate::engine::outbox_loop(c.shared.clone()));
    assert!(eventually(|| c.inbox_changes_waiting().unwrap() == 0).await);
    assert_eq!(server.bodies(DONE).len(), 1);
    assert_eq!(new_ids(c), [id]);
}

/// `c` last heard from a server with Activity, which listed `held`.
async fn was_listed(c: &ClientHandle, held: InboxItemDto) {
    c.shared.inbox.on.store(true, Ordering::Relaxed);
    (c.shared.cache)
        .replace_inbox(vec![held], Default::default(), 0)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_render_is_told_when_the_list_is_there() {
    let server = FakeServer::start(|_| (404, "{}".into())).await;
    let mut f = fixture(&server, vec![workspace("Acme", 1)], Vec::new()).await;
    // As the app's own handle, whose tasks put it together.
    Arc::get_mut(&mut f.client.shared).unwrap().offline = false;
    let (c, sh) = (&f.client, &f.client.shared);
    sh.inbox.on.store(true, Ordering::Relaxed);
    let mut events = c.events();
    assert_eq!(c.inbox_if_ready(), None);
    sh.look_at_inbox(Look::everything());
    assert!(matches!(events.try_recv(), Ok(ClientEvent::InboxChanged)));
    assert!(c.inbox_if_ready().unwrap().is_empty());
}

/// 500 open items over 50 workspaces of 20 channels, with 200 one-to-one conversations
/// and 100 followed threads: one change reads one item again, not the list.
/// `--nocapture` prints how long each takes.
#[tokio::test]
async fn one_change_reads_only_what_changed() {
    let server = FakeServer::start(|_| (404, "{}".into())).await;
    let workspaces: Vec<WorkspaceDto> = (0..50).map(|n| workspace(&format!("w{n}"), 20)).collect();
    let channels: Vec<ChannelId> = (workspaces.iter())
        .flat_map(|w| w.channels.iter().map(|c| c.id))
        .collect();
    let people: Vec<UserDto> = (0..200).map(|n| user(&format!("p{n}"))).collect();
    let directs: Vec<DirectDto> = (people.iter())
        .map(|p| {
            serde_json::from_value(serde_json::json!({
                "id": ChannelId::new(), "members": [p], "latest_seq": 0,
            }))
            .unwrap()
        })
        .collect();
    let conversations: Vec<ChannelId> = directs.iter().map(|d| d.id).collect();
    let f = fixture(&server, workspaces, directs).await;
    let sh = &f.client.shared;
    sh.inbox.on.store(true, Ordering::Relaxed);
    let items: Vec<_> = (0..500)
        .map(|n| item(message(channels[n % channels.len()], &f.bob, n as i64 + 1)))
        .collect();
    let unread = (conversations.iter().zip(&people)).map(|(c, p)| message(*c, p, 1));
    sh.cache.apply_messages(unread.collect()).await.unwrap();
    let mut roots = Vec::new();
    for n in 0..100 {
        let channel = channels[n * 7];
        let root = message(channel, &f.bob, 1000);
        let state = ThreadStateDto {
            channel_id: channel,
            root_id: root.id,
            following: true,
            read_seq: seq(0),
        };
        let replies = (1..=5).map(|n| reply(channel, &f.bob, root.id, n));
        let all = std::iter::once(root.clone()).chain(replies).collect();
        sh.cache.apply_messages(all).await.unwrap();
        sh.cache.apply_thread_state(state).await.unwrap();
        roots.push((channel, root.id));
    }
    (sh.cache.replace_inbox(items.clone(), Default::default(), 0))
        .await
        .unwrap();

    let timed = |what: &str, look: Look| {
        let began = std::time::Instant::now();
        let before = sh.inbox.board().items_read;
        sh.look_at_inbox(look);
        let read = sh.inbox.board().items_read - before;
        println!("{what}: {:?}, {read} items read", began.elapsed());
        read
    };
    assert_eq!(timed("all of it", Look::everything()), 500);
    let shown = sh.inbox.show(Inbox::default());
    assert!(shown);
    sh.look_at_inbox(Look::default());
    assert_eq!(lock(&sh.inbox.shown).number(), 700);
    assert_eq!(lock(&sh.inbox.shown).also_new.len(), 100);

    let done = items[7].message.id;
    sh.cache.change_inbox(vec![done], true).await.unwrap();
    assert_eq!(timed("one done", Look::items()), 0);
    assert_eq!(lock(&sh.inbox.shown).number(), 699);

    let mut listed = items.clone();
    listed.push(item(message(channels[0], &f.bob, 501)));
    let began = std::time::Instant::now();
    let replaced =
        (sh.cache).replace_inbox(listed, Default::default(), sh.cache.inbox_stamp().unwrap());
    assert!(replaced.await.unwrap().changed);
    println!("storing a list with one more: {:?}", began.elapsed());
    assert_eq!(timed("one more", Look::items()), 1);
    assert_eq!(lock(&sh.inbox.shown).number(), 700);

    let one = message(conversations[3], &people[3], 2);
    sh.cache.apply_messages(vec![one]).await.unwrap();
    let mut look = Look::default();
    look.note(&ClientEvent::MessagesChanged {
        channel_id: conversations[3],
    });
    assert_eq!(timed("a message in a conversation", look), 0);
    let mut look = Look::default();
    look.note(&ClientEvent::ReadChanged {
        channel_id: channels[0],
        marked_unread: false,
    });
    assert_eq!(timed("a channel read", look), 0);
    let (channel_id, root_id) = roots[0];
    let late = reply(channel_id, &f.bob, root_id, 6);
    sh.cache.apply_messages(vec![late]).await.unwrap();
    let mut look = Look::default();
    look.note(&ClientEvent::ThreadChanged {
        channel_id,
        root: root_id,
    });
    assert_eq!(timed("a reply in a thread", look), 0);
}
