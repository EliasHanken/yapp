//! Who can see and use a channel, per role, in the app's core (`channel.access.v1`,
//! docs/plans/2026-12-22-roles-and-permissions.md, slice 7), against the real server: a role
//! opens a private channel and takes it away again at once, and what only some may do is
//! known before it's tried.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, ChannelUse, Level, Role, RoleIcon, RoleId, Standing,
    Switches,
};
use yapp_protocol::channel_access::{LimitedTo, SetChannelAccessRequest};
use yapp_protocol::roles::CreateRoleRequest;

const SOON: Duration = Duration::from_secs(10);

async fn online(c: &ClientHandle) {
    let on = eventually(SOON, || async { c.connection() == ConnectionState::Online });
    assert!(on.await);
}

fn lists(c: &ClientHandle, channel: ChannelId) -> bool {
    let all = c.workspaces().unwrap();
    all.iter()
        .any(|w| w.channels.iter().any(|ch| ch.id == channel))
}

/// Whether `c`'s list has `channel` as a private one.
fn lists_as_private(c: &ClientHandle, channel: ChannelId) -> bool {
    let all = c.workspaces().unwrap();
    let mut channels = all.iter().flat_map(|w| &w.channels);
    channels.any(|ch| ch.id == channel && ch.kind == ChannelKind::Private)
}

fn holds(c: &ClientHandle, channel: ChannelId, text: &str) -> bool {
    let Ok(view) = c.open_channel(channel) else {
        return false;
    };
    let rows = view.rows(0..view.len()).unwrap();
    rows.iter().any(|m| m.body == text)
}

async fn a_role(env: &Env, alice: &ClientHandle, name: &str) -> RoleId {
    let role = CreateRoleRequest {
        name: name.into(),
        icon: RoleIcon::Smile,
        colour: None,
        mentionable: false,
        switches: Vec::new(),
    };
    alice.create_role(env.s.ws_a, &role).await.unwrap().id
}

fn everyone_but(from: i32, what: ChannelUse, roles: &[RoleId]) -> SetChannelAccessRequest {
    SetChannelAccessRequest {
        from,
        everyone: true,
        roles: Vec::new(),
        add: Vec::new(),
        limits: vec![LimitedTo {
            what,
            roles: roles.to_vec(),
        }],
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_role_opens_a_private_channel_and_takes_it_from_the_device_again(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (ws, here) = (env.s.ws_a, env.s.a_general);
    assert!(alice.server_has_channel_access());
    let raid = a_role(&env, &alice, "Raid team").await;
    alice.send_message(here, "zebra").await.unwrap();
    assert!(eventually(SOON, || async { holds(&bob, here, "zebra") }).await);

    let now = alice.channel_access(here).await.unwrap();
    assert!(now.everyone && now.limits.is_empty());
    let closed = SetChannelAccessRequest {
        everyone: false,
        roles: vec![raid],
        limits: Vec::new(),
        ..everyone_but(now.version, ChannelUse::Post, &[])
    };
    let after = alice.set_channel_access(here, &closed).await.unwrap();
    assert_eq!((after.everyone, &after.roles[..]), (false, &[raid][..]));
    assert!(eventually(SOON, || async { !lists(&bob, here) }).await);
    assert!(!holds(&bob, here, "zebra"), "nor on his device");
    // What it was made on no longer holds.
    let stale = alice.set_channel_access(here, &closed).await;
    assert!(matches!(stale, Err(ClientError::Refused(_))), "{stale:?}");
    let asks = bob.channel_access(here).await;
    assert!(matches!(asks, Err(ClientError::NotFound)), "{asks:?}");

    alice
        .set_role_held(ws, env.s.bob, raid, true)
        .await
        .unwrap();
    assert!(eventually(SOON, || async { lists(&bob, here) }).await);
    assert_eq!(bob.access_in(here).opened_by[0].name, "Raid team");
    alice.send_message(here, "for the team").await.unwrap();
    assert!(eventually(SOON, || async { holds(&bob, here, "for the team") }).await);
    alice
        .set_role_held(ws, env.s.bob, raid, false)
        .await
        .unwrap();
    assert!(eventually(SOON, || async { !lists(&bob, here) }).await);
    assert!(!holds(&bob, here, "for the team"));
    assert_eq!(bob.connection(), ConnectionState::Online);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_only_some_may_do_is_known_before_its_tried(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (ws, here) = (env.s.ws_a, env.s.a_general);
    let news = a_role(&env, &alice, "Announcers").await;
    assert!(bob.may_use(here, ChannelUse::Post));
    bob.send_message(here, "his own").await.unwrap();
    assert!(eventually(SOON, || async { holds(&alice, here, "his own") }).await);
    let from = alice.channel_access(here).await.unwrap().version;
    let only_news = everyone_but(from, ChannelUse::Post, &[news]);
    alice.set_channel_access(here, &only_news).await.unwrap();

    let held = || async { !bob.may_use(here, ChannelUse::Post) };
    assert!(eventually(SOON, held).await);
    assert!(!bob.may_use(here, ChannelUse::Commands), "it needs posting");
    assert!(alice.may_use(here, ChannelUse::Post), "no limit holds her");
    assert!(lists(&bob, here), "he still reads it");
    assert!(alice.may_post(here) && !bob.may_post(here));
    // And if his app asks all the same, as for an edit begun before, he's told why.
    let view = bob.open_channel(here).unwrap();
    let rows = view.rows(0..view.len()).unwrap();
    let his = rows.iter().find(|m| m.body == "his own").unwrap().id;
    let refused = bob.edit_message(here, his.unwrap(), "changed").await;
    let Err(ClientError::Refused(why)) = &refused else {
        panic!("{refused:?}")
    };
    assert_eq!(why, "Only some roles may post here.");
    alice
        .set_role_held(ws, env.s.bob, news, true)
        .await
        .unwrap();
    let may = || async { bob.may_use(here, ChannelUse::Post) };
    assert!(eventually(SOON, may).await);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_room_only_some_join_isnt_asked_for(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (public, voice) = (ChannelKind::Public, ChannelMedium::Voice);
    let created = alice.create_channel(env.s.ws_a, "stage", public, voice);
    let room = created.await.unwrap();
    assert!(eventually(SOON, || async { lists(&bob, room) }).await);
    let from = alice.channel_access(room).await.unwrap().version;
    let nobody = everyone_but(from, ChannelUse::Join, &[]);
    alice.set_channel_access(room, &nobody).await.unwrap();
    let held = || async { !bob.may_use(room, ChannelUse::Join) };
    assert!(eventually(SOON, held).await);
    assert!(!bob.may_use(room, ChannelUse::Speak));
    let refused = bob.join_voice(room).await;
    let Err(ClientError::Refused(why)) = &refused else {
        panic!("{refused:?}")
    };
    assert_eq!(why, "Only some roles may join here.");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn trying_out_a_role_shows_what_it_opens_and_its_limits(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let (ws, here) = (env.s.ws_a, env.s.a_general);
    let raid = a_role(&env, &alice, "Raid team").await;
    let from = alice.channel_access(here).await.unwrap().version;
    let access = SetChannelAccessRequest {
        everyone: false,
        roles: vec![raid],
        ..everyone_but(from, ChannelUse::Post, &[])
    };
    alice.set_channel_access(here, &access).await.unwrap();
    // Both: the client knows the roles a moment before its list says the channel is private.
    let told = || async { !alice.access_in(here).is_open() && lists_as_private(&alice, here) };
    assert!(eventually(SOON, told).await);
    assert!(alice.may_use(here, ChannelUse::Post));

    let member = Standing::said(Role::Member, Level::Member, Switches::NONE);
    alice.try_out(ws, member, Vec::new());
    assert!(!lists(&alice, here));
    alice.try_out(ws, member, vec![raid]);
    assert!(lists(&alice, here), "the role opens it");
    assert!(!alice.may_use(here, ChannelUse::Post), "to read");
    alice.try_out(ws, Standing::built_in(Role::Admin), vec![raid]);
    assert!(alice.may_use(here, ChannelUse::Post));
    alice.stop_trying_out();
    assert!(lists(&alice, here) && alice.may_use(here, ChannelUse::Post));
}
