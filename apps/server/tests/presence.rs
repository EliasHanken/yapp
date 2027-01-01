//! Presence (M1 slice 7b): people who share a workspace or conversation see each other's
//! status; the choice is stored, being connected is not.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use support::Ctx;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use yapp_domain::{Presence, Status, UserId};
use yapp_protocol::gateway::{ClientFrame, Hello, PresenceEntry, Ready, ServerFrame};

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const QUIET: Duration = Duration::from_millis(300);
const WAIT: Duration = Duration::from_secs(2);

/// Connect as `token`'s user asking for `features`; returns the socket and `ready`.
async fn connect(c: &Ctx, token: &str, features: &[&str]) -> (Ws, Ready) {
    let url = format!("ws://{}/v1/gateway", c.srv.addr);
    let mut ws = tokio_tungstenite::connect_async(url).await.unwrap().0;
    let hello = ClientFrame::Hello(Hello {
        protocol: 1,
        token: token.into(),
        features: features.iter().map(|f| (*f).to_owned()).collect(),
        resume: Default::default(),
        revisions: Default::default(),
    });
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    match next_frame(&mut ws, WAIT).await {
        Some(ServerFrame::Ready(r)) => (ws, r),
        other => panic!("expected ready, got {other:?}"),
    }
}

/// Connect with presence, and return the snapshot that follows `ready`.
async fn join(c: &Ctx, token: &str) -> (Ws, Ready, Vec<PresenceEntry>) {
    let (mut ws, ready) = connect(c, token, &["resume.v1", "presence.v1"]).await;
    match next_frame(&mut ws, WAIT).await {
        Some(ServerFrame::PresenceSnapshot { statuses }) => (ws, ready, statuses),
        other => panic!("expected presence.snapshot, got {other:?}"),
    }
}

async fn next_frame(ws: &mut Ws, wait: Duration) -> Option<ServerFrame> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => return ServerFrame::decode(&t).unwrap(),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            _ => return None,
        }
    }
}

async fn expect_status(ws: &mut Ws, user: UserId, status: Status) {
    match next_frame(ws, WAIT).await {
        Some(ServerFrame::PresenceUpdated(e)) => assert_eq!((e.user_id, e.status), (user, status)),
        other => panic!("expected presence.updated {status:?}, got {other:?}"),
    }
}

async fn expect_quiet(ws: &mut Ws, why: &str) {
    let frame = next_frame(ws, QUIET).await;
    assert!(frame.is_none(), "{why}: got {frame:?}");
}

async fn set_presence(c: &Ctx, token: &str, presence: &str) -> StatusCode {
    c.http
        .put(c.url("/v1/account/presence"))
        .bearer_auth(token)
        .json(&json!({ "presence": presence }))
        .send()
        .await
        .unwrap()
        .status()
}

async fn set_idle(c: &Ctx, token: &str, idle: bool) -> StatusCode {
    c.http
        .put(c.url("/v1/account/activity"))
        .bearer_auth(token)
        .json(&json!({ "idle": idle }))
        .send()
        .await
        .unwrap()
        .status()
}

#[sqlx::test(migrations = "./migrations")]
async fn people_who_share_something_see_you_come_and_go(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (alice, bob) = (c.s.alice, c.s.bob);
    let (bob_token, carol_token) = (c.login("bob").await, c.login("carol").await);
    let (mut colleague, _, before) = join(&c, &bob_token).await;
    assert!(before.is_empty(), "no one else is connected yet");
    let (mut stranger, _, _) = join(&c, &carol_token).await;
    expect_quiet(&mut colleague, "carol shares nothing with bob").await;

    let (own, ready, statuses) = join(&c, &c.login("alice").await).await;
    assert_eq!(ready.presence, Presence::Online);
    assert_eq!(
        statuses,
        vec![PresenceEntry {
            user_id: bob,
            status: Status::Online,
            status_text: None,
        }],
        "alice sees bob, not carol"
    );
    expect_status(&mut colleague, alice, Status::Online).await;
    expect_quiet(&mut stranger, "carol shares nothing with alice").await;

    drop(own);
    expect_status(&mut colleague, alice, Status::Offline).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_second_device_changes_nothing_for_others(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.s.alice;
    let (mut colleague, _, _) = join(&c, &c.login("bob").await).await;
    let token = c.login("alice").await;
    let (laptop, _, _) = join(&c, &token).await;
    expect_status(&mut colleague, alice, Status::Online).await;
    let (desktop, _, _) = join(&c, &token).await;
    expect_quiet(&mut colleague, "already online").await;
    drop(laptop);
    expect_quiet(&mut colleague, "still online on another device").await;
    drop(desktop);
    expect_status(&mut colleague, alice, Status::Offline).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_chosen_status_is_shown_stored_and_invisible_looks_offline(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.s.alice;
    let (mut colleague, _, _) = join(&c, &c.login("bob").await).await;
    let token = c.login("alice").await;
    let (mut own, _, _) = join(&c, &token).await;
    expect_status(&mut colleague, alice, Status::Online).await;

    assert_eq!(
        set_presence(&c, &token, "do_not_disturb").await,
        StatusCode::NO_CONTENT
    );
    expect_status(&mut colleague, alice, Status::DoNotDisturb).await;
    match next_frame(&mut own, WAIT).await {
        Some(ServerFrame::PresenceSet { presence, .. }) => {
            assert_eq!(presence, Presence::DoNotDisturb)
        }
        other => panic!("expected presence.set, got {other:?}"),
    }

    assert_eq!(
        set_presence(&c, &token, "invisible").await,
        StatusCode::NO_CONTENT
    );
    expect_status(&mut colleague, alice, Status::Offline).await;
    drop(own);
    expect_quiet(&mut colleague, "already shown offline").await;

    let (_back, ready, _) = join(&c, &token).await;
    assert_eq!(ready.presence, Presence::Invisible, "the choice is stored");
    expect_quiet(&mut colleague, "invisible stays offline when connecting").await;

    assert_eq!(
        set_presence(&c, &token, "away").await,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn clients_that_did_not_ask_get_no_presence_frames(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let (mut old_client, _) = connect(&c, &c.login("bob").await, &["resume.v1"]).await;
    expect_quiet(&mut old_client, "no snapshot without presence.v1").await;
    let (_alice, _, _) = join(&c, &c.login("alice").await).await;
    expect_quiet(&mut old_client, "no updates without presence.v1").await;
}

/// A connection of `user`'s that asked for presence and nothing else, for the hub alone.
pub(crate) fn registration(
    conn: yapp_server::hub::ConnId,
    user: UserId,
    tx: tokio::sync::mpsc::Sender<yapp_server::hub::EncodedFrame>,
    kill: yapp_server::hub::KillSwitch,
) -> yapp_server::hub::Registration {
    yapp_server::hub::Registration {
        conn,
        user,
        session: yapp_domain::SessionId::new(),
        channels: vec![],
        channels_as_of: std::time::Instant::now(),
        tx,
        kill,
        chosen: Presence::Online.into(),
        presence_rev: 0,
        blocks: Default::default(),
        wants_presence: true,
        wants_voice: false,
        wants_typing: false,
        wants_directory: false,
        wants_calls: false,
        wants_threads: false,
        wants_thread_follows: false,
        wants_forums: false,
        wants_moderation: false,
        wants_reminders: false,
        wants_account: false,
        wants_profile_extras: false,
        wants_dm_requests: false,
        wants_voice_pings: false,
        wants_friends: false,
        wants_direct_calls: false,
        wants_inbox: false,
        wants_voice_host: false,
        wants_soundboard: false,
        wants_thrown: false,
        wants_terminals: false,
        wants_company: false,
        wants_asides: false,
        wants_passkeys: false,
        wants_events: false,
        wants_panels: false,
        wants_later: false,
        wants_games_together: false,
        wants_live_lines: false,
        wants_youtube_cards: false,
    }
}

/// A device that read the stored status before a newer choice was made must not bring
/// the old one back (it would show an invisible person as online).
#[test]
fn an_older_status_never_replaces_a_newer_one() {
    use yapp_server::hub::{Hub, KillSwitch, Registration, Watchers};
    let hub = Hub::new(4);
    let (alice, bob) = (UserId::new(), UserId::new());
    let register = |user, presence: Presence, presence_rev| {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        hub.register(Registration {
            chosen: presence.into(),
            presence_rev,
            ..registration(hub.next_conn_id(), user, tx, KillSwitch::new())
        });
        rx
    };
    let _bob = register(bob, Presence::Online, 0);
    let _laptop = register(alice, Presence::Invisible, 2);
    let _phone = register(alice, Presence::Online, 1);
    hub.announce_presence(alice, &Watchers::now(vec![bob]));
    assert!(
        hub.statuses(bob, &Watchers::now(vec![alice]), false)
            .is_empty(),
        "still invisible"
    );

    hub.set_presence(alice, Presence::Online.into(), 1);
    hub.announce_presence(alice, &Watchers::now(vec![bob]));
    assert!(
        hub.statuses(bob, &Watchers::now(vec![alice]), false)
            .is_empty(),
        "an older choice is ignored"
    );

    hub.set_presence(alice, Presence::Idle.into(), 3);
    hub.announce_presence(alice, &Watchers::now(vec![bob]));
    assert_eq!(
        hub.statuses(bob, &Watchers::now(vec![alice]), false),
        vec![PresenceEntry {
            user_id: alice,
            status: Status::Idle,
            status_text: None,
        }]
    );
}

/// Everyone connects at once after a restart, and hears of all the others before the server
/// has begun to empty their queues.
#[test]
fn many_arriving_at_once_dont_fill_the_queue_of_someone_still_connecting() {
    use yapp_server::hub::{Hub, KillSwitch, Watchers};
    let hub = Hub::new(4);
    let join = |user: UserId| {
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        let (conn, kill) = (hub.next_conn_id(), KillSwitch::new());
        hub.register(registration(conn, user, tx, kill.clone()));
        (conn, kill, rx)
    };
    let bob = UserId::new();
    let (conn, kill, mut told) = join(bob);
    let others: Vec<UserId> = (0..20).map(|_| UserId::new()).collect();
    let _held: Vec<_> = others.iter().map(|user| join(*user)).collect();
    for user in &others {
        hub.announce_presence(*user, &Watchers::now(vec![bob]));
    }
    assert!(
        !kill.is_killed(),
        "bob isn't too slow: nobody read for him yet"
    );
    assert!(
        told.try_recv().is_err(),
        "and nothing waits before his list"
    );

    // The last of them came to share something with bob after his list was read. The first
    // was made invisible meanwhile.
    hub.set_presence(others[0], Presence::Invisible.into(), 1);
    hub.announce_presence(others[0], &Watchers::now(vec![bob]));
    let read = Watchers::now(others[..19].to_vec());
    let seen: std::collections::HashSet<UserId> = hub
        .snapshot(conn, bob, &read, false)
        .into_iter()
        .map(|e| e.user_id)
        .collect();
    assert_eq!(seen, others[1..].iter().copied().collect());

    hub.set_presence(others[1], Presence::DoNotDisturb.into(), 1);
    hub.announce_presence(others[1], &Watchers::now(vec![bob]));
    let frame = ServerFrame::decode(&told.try_recv().unwrap()).unwrap();
    assert!(
        matches!(frame, Some(ServerFrame::PresenceUpdated(e))
            if (e.user_id, e.status) == (others[1], Status::DoNotDisturb)),
        "what changes afterwards comes as it happens"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_device_left_alone_shows_idle_until_used_again(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.s.alice;
    let (mut colleague, _, _) = join(&c, &c.login("bob").await).await;
    let token = c.login("alice").await;
    let (_own, _, _) = join(&c, &token).await;
    expect_status(&mut colleague, alice, Status::Online).await;
    assert_eq!(set_idle(&c, &token, true).await, StatusCode::NO_CONTENT);
    expect_status(&mut colleague, alice, Status::Idle).await;
    assert_eq!(set_idle(&c, &token, true).await, StatusCode::NO_CONTENT);
    expect_quiet(&mut colleague, "already idle").await;
    assert_eq!(set_idle(&c, &token, false).await, StatusCode::NO_CONTENT);
    expect_status(&mut colleague, alice, Status::Online).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn idle_only_when_every_device_is(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.s.alice;
    let (mut colleague, _, _) = join(&c, &c.login("bob").await).await;
    let (laptop_token, phone_token) = (c.login("alice").await, c.login("alice").await);
    let (laptop, _, _) = join(&c, &laptop_token).await;
    let (_phone, _, _) = join(&c, &phone_token).await;
    expect_status(&mut colleague, alice, Status::Online).await;
    set_idle(&c, &laptop_token, true).await;
    expect_quiet(&mut colleague, "the phone is still in use").await;
    set_idle(&c, &phone_token, true).await;
    expect_status(&mut colleague, alice, Status::Idle).await;
    set_idle(&c, &phone_token, false).await;
    expect_status(&mut colleague, alice, Status::Online).await;
    drop(laptop);
    expect_quiet(&mut colleague, "the phone is in use").await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_chosen_status_wins_over_idle(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.s.alice;
    let (mut colleague, _, _) = join(&c, &c.login("bob").await).await;
    let token = c.login("alice").await;
    let (_own, _, _) = join(&c, &token).await;
    expect_status(&mut colleague, alice, Status::Online).await;
    set_presence(&c, &token, "do_not_disturb").await;
    expect_status(&mut colleague, alice, Status::DoNotDisturb).await;
    set_idle(&c, &token, true).await;
    expect_quiet(&mut colleague, "do not disturb stays").await;
    set_presence(&c, &token, "invisible").await;
    expect_status(&mut colleague, alice, Status::Offline).await;
    set_presence(&c, &token, "online").await;
    expect_status(&mut colleague, alice, Status::Idle).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn a_reconnecting_device_starts_out_active(pool: PgPool) {
    let c = Ctx::new(pool).await;
    let alice = c.s.alice;
    let (mut colleague, _, _) = join(&c, &c.login("bob").await).await;
    let token = c.login("alice").await;
    assert_eq!(set_idle(&c, &token, true).await, StatusCode::NO_CONTENT);
    let (own, _, _) = join(&c, &token).await;
    expect_status(&mut colleague, alice, Status::Online).await;
    set_idle(&c, &token, true).await;
    expect_status(&mut colleague, alice, Status::Idle).await;
    drop(own);
    expect_status(&mut colleague, alice, Status::Offline).await;
    let (_back, _, _) = join(&c, &token).await;
    expect_status(&mut colleague, alice, Status::Online).await;
}
