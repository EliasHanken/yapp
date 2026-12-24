//! The server has a device connect afresh, as when its person joins a workspace: nobody
//! notices, unless that fails. And whoever is in a workspace sees who comes and goes.
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::proxy::FaultProxy;
use support::{Env, back_online, eventually};
use tokio::sync::broadcast::Receiver;
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState, WorkspaceInvite};
use yapp_domain::{ChannelId, Status, UserId};

const T: Duration = Duration::from_secs(5);

/// Wait for the connection to be renewed; it never says it's anything but online.
async fn renewed(events: &mut Receiver<ClientEvent>) {
    let wait = async {
        loop {
            match events.recv().await.unwrap() {
                ClientEvent::Renewed => return,
                ClientEvent::Connection(state) => panic!("it shows: {state:?}"),
                _ => {}
            }
        }
    };
    tokio::time::timeout(T, wait).await.expect("renewed");
}

/// What `events` said of the connection until now.
fn told(events: &mut Receiver<ClientEvent>) -> Vec<ConnectionState> {
    let all = std::iter::from_fn(|| events.try_recv().ok());
    all.filter_map(|e| match e {
        ClientEvent::Connection(state) => Some(state),
        _ => None,
    })
    .collect()
}

fn people(at_most: u32) -> WorkspaceInvite {
    WorkspaceInvite::join_link(at_most, 1)
}

/// Whether `c` hears of a change and then finds `who` in `channel`, or not.
async fn hears_who_is_there(
    c: &ClientHandle,
    events: &mut Receiver<ClientEvent>,
    channel: ChannelId,
    who: UserId,
    there: bool,
) {
    let wait = async {
        loop {
            if let ClientEvent::ChannelsChanged = events.recv().await.unwrap() {
                let now = c.channel_members(channel).await.unwrap();
                if now.iter().any(|u| u.id == who) == there {
                    return;
                }
            }
        }
    };
    let heard = tokio::time::timeout(T, wait).await;
    assert!(heard.is_ok(), "told that {who} is there: {there}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn joining_a_workspace_is_no_outage(pool: PgPool) {
    let env = Env::new(pool).await;
    let (carol, bob) = (env.client("carol").await, env.client("bob").await);
    let alice = env.client("alice").await;
    back_online(&[&alice, &bob, &carol]).await;
    let general = env.s.a_general;
    alice.typing(general).await.unwrap();
    assert!(eventually(T, || async { bob.typing_in(general) == [env.s.alice] }).await);
    let link = carol.create_workspace_invite(env.s.ws_b, &people(1)).await;

    let mut events = bob.events();
    bob.join_workspace(&link.unwrap().link).await.unwrap();
    renewed(&mut events).await;
    assert_eq!(bob.typing_in(general), [env.s.alice], "still typing");
    assert_eq!(bob.connection(), ConnectionState::Online);

    // And the new workspace talks.
    carol.send_message(env.s.b_general, "hi Bob").await.unwrap();
    let shown = || async { bob.open_channel(env.s.b_general).unwrap().len() == 1 };
    assert!(eventually(T, shown).await);
    assert_eq!(told(&mut events), []);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn making_a_workspace_is_no_outage(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    back_online(&[&alice]).await;
    let mut events = alice.events();
    let ws = alice.create_workspace("Board Games").await.unwrap();
    let mine = alice.workspaces().unwrap();
    let general = mine.iter().find(|w| w.id == ws).unwrap().channels[0].id;
    alice.send_message(general, "first").await.unwrap();
    let shown = || async { alice.open_channel(general).unwrap().len() == 1 };
    assert!(eventually(T, shown).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(told(&mut events), []);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_new_connection_that_cant_be_made_is_an_outage(pool: PgPool) {
    let env = Env::new(pool).await;
    let proxy = FaultProxy::start(env.addr).await;
    let bob = env.client_via(&proxy, "bob").await;
    back_online(&[&bob]).await;
    let mut events = bob.events();
    proxy.set_accepting(false);
    env.hub.access_changed(&[env.s.bob]);
    // Requests go over connections that are open already: those end too.
    let gone = || async {
        proxy.cut_all().await;
        matches!(bob.connection(), ConnectionState::Offline { .. })
    };
    assert!(eventually(T, gone).await);
    proxy.set_accepting(true);
    back_online(&[&bob]).await;
    assert!(matches!(
        told(&mut events)[0],
        ConnectionState::Offline { .. }
    ));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_keeps_asking_is_made_to_wait(pool: PgPool) {
    let env = Env::new(pool).await;
    let bob = env.client("bob").await;
    back_online(&[&bob]).await;
    let mut events = bob.events();
    let ask = || env.hub.access_changed(&[env.s.bob]);
    for _ in 0..3 {
        ask();
        renewed(&mut events).await;
    }
    ask();
    let gone = |s: &ConnectionState| matches!(s, ConnectionState::Offline { .. });
    let mut said = Vec::new();
    let waits = async {
        while !said.iter().any(gone) {
            said.extend(told(&mut events));
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(T, waits).await.expect("it waits");
    back_online(&[&bob]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn everyone_there_sees_who_comes_and_goes(pool: PgPool) {
    let env = Env::new(pool).await;
    let (carol, bob) = (env.client("carol").await, env.client("bob").await);
    back_online(&[&bob, &carol]).await;
    let (ws, general, bobs) = (env.s.ws_b, env.s.b_general, env.s.bob);
    let link = carol.create_workspace_invite(ws, &people(3)).await.unwrap();
    let mut events = carol.events();

    bob.join_workspace(&link.link).await.unwrap();
    hears_who_is_there(&carol, &mut events, general, bobs, true).await;
    let here = || async { carol.status_of(bobs) == Status::Online };
    assert!(eventually(T, here).await, "and that Bob is online");

    bob.remove_member(ws, bobs).await.unwrap();
    hears_who_is_there(&carol, &mut events, general, bobs, false).await;

    bob.join_workspace(&link.link).await.unwrap();
    hears_who_is_there(&carol, &mut events, general, bobs, true).await;
    carol.remove_member(ws, bobs).await.unwrap();
    hears_who_is_there(&carol, &mut events, general, bobs, false).await;
    let lost = || async { bob.workspaces().unwrap().iter().all(|w| w.id != ws) };
    assert!(eventually(T, lost).await);
}
