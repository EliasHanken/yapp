//! Custom roles in the app's core (`roles.v1`,
//! docs/plans/2026-12-22-roles-and-permissions.md), against the real server: making and
//! giving one, and the app of whoever gets it knowing at once what it may do.

#[path = "support/mod.rs"]
mod support;

use std::time::Duration;

use sqlx::PgPool;
use support::{Env, eventually};
use yapp_client_core::{ClientError, ClientHandle, ConnectionState};
use yapp_domain::{
    Level, Power, ProfileColour, Role, RoleIcon, Standing, Switch, UserId, WorkspaceId,
};
use yapp_protocol::roles::{BuiltInRole, CreateRoleRequest, EditRoleRequest, RolesWentResponse};

const T: Duration = Duration::from_secs(5);

async fn online(c: &ClientHandle) {
    let there = || async { c.connection() == ConnectionState::Online };
    assert!(eventually(Duration::from_secs(10), there).await);
}

fn standing(c: &ClientHandle, ws: WorkspaceId) -> Standing {
    let all = c.workspaces().unwrap();
    all.into_iter().find(|w| w.id == ws).unwrap().standing
}

async fn comes_to_may(c: &ClientHandle, ws: WorkspaceId, power: Power, may: bool) {
    let told = eventually(T, || async { standing(c, ws).may(power) == may });
    assert!(told.await, "{power:?} should be {may}");
}

fn helper() -> CreateRoleRequest {
    CreateRoleRequest {
        name: "Helper".into(),
        icon: RoleIcon::Smile,
        colour: Some(ProfileColour::Teal),
        mentionable: true,
        switches: vec![Switch::TimeOut],
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_is_given_a_role_can_do_what_it_says_at_once(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    assert!(alice.server_has_roles() && bob.server_has_roles());
    assert_eq!(standing(&bob, ws).level(), Level::Member);

    let role = alice.create_role(ws, &helper()).await.unwrap();
    alice
        .set_role_held(ws, env.s.bob, role.id, true)
        .await
        .unwrap();
    comes_to_may(&bob, ws, Power::TimeOut, true).await;
    assert_eq!(standing(&bob, ws).level(), Level::Staff);
    let members = alice.members(ws).await.unwrap();
    let held = members.iter().find(|m| m.user.id == env.s.bob).unwrap();
    assert_eq!(held.roles, [role.id]);
    assert_eq!(held.stands_at(), Level::Staff);

    let change = EditRoleRequest {
        switches: Some(vec![Switch::MovePeople]),
        colour: Some(None),
        ..Default::default()
    };
    alice.edit_role(ws, role.id, &change).await.unwrap();
    comes_to_may(&bob, ws, Power::TimeOut, false).await;
    comes_to_may(&bob, ws, Power::MovePeople, true).await;
    assert_eq!(standing(&bob, ws).level(), Level::Member);
    let powers = bob.voice_powers(ws, Some(Level::Member));
    assert!(powers.move_to && !powers.mute, "in voice too: {powers:?}");
    let roles = bob.roles(ws).await.unwrap();
    let seen = roles.iter().find(|r| r.id == role.id).unwrap();
    assert_eq!((seen.colour, &seen.switches), (None, &None), "not staff");

    alice
        .set_role_held(ws, env.s.bob, role.id, false)
        .await
        .unwrap();
    comes_to_may(&bob, ws, Power::MovePeople, false).await;
    alice.delete_role(ws, role.id).await.unwrap();
    let left = alice.roles(ws).await.unwrap();
    assert!(left.iter().all(|r| r.built_in.is_some()), "{left:?}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_the_server_refuses_is_said_in_words_about_roles(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    alice.create_role(ws, &helper()).await.unwrap();
    let again = alice.create_role(ws, &helper()).await.unwrap_err();
    let ClientError::Refused(why) = again else {
        panic!("{again:?}")
    };
    assert!(why.starts_with("Another role here has that name"), "{why}");
    let not_bobs = bob.create_role(ws, &helper()).await;
    assert!(matches!(not_bobs, Err(ClientError::Forbidden)));
}

/// "Everyone may move people" is a switch of Everyone where there are roles.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_everyone_may_do_reaches_everyone(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let ws = env.s.ws_a;
    let roles = alice.roles(ws).await.unwrap();
    let everyone = |r: &&yapp_protocol::roles::RoleDto| r.built_in == Some(BuiltInRole::Everyone);
    let everyone = roles.iter().find(everyone).unwrap().id;
    let change = EditRoleRequest {
        switches: Some(vec![Switch::MovePeople, Switch::InvitePeople]),
        ..Default::default()
    };
    alice.edit_role(ws, everyone, &change).await.unwrap();
    comes_to_may(&bob, ws, Power::ManageInvites, true).await;
    assert!(bob.voice_powers(ws, Some(Level::Member)).move_to);
    assert_eq!(standing(&bob, ws).level(), Level::Member);
}

/// The app says which roles went along with a change, so whoever made it can give one back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn roles_that_go_along_are_told_to_who_changed_it(pool: PgPool) {
    let env = Env::new(pool).await;
    let (alice, bob) = (env.client("alice").await, env.client("bob").await);
    online(&alice).await;
    online(&bob).await;
    let (ws, bobs) = (env.s.ws_a, env.s.bob);
    let role = alice.create_role(ws, &helper()).await.unwrap();
    let given = alice.set_role_held(ws, bobs, role.id, true).await.unwrap();
    assert_eq!(given, RolesWentResponse::default());
    let raised = alice.set_role(ws, bobs, Role::Moderator).await.unwrap();
    assert!(raised.is_empty(), "{raised:?}");

    let lowered = alice.set_role(ws, bobs, Role::Member).await.unwrap();
    let names: Vec<_> = lowered.iter().map(|r| (r.id, r.name.as_str())).collect();
    assert_eq!(names, [(role.id, "Helper")]);
    comes_to_may(&bob, ws, Power::TimeOut, false).await;

    alice.set_role_held(ws, bobs, role.id, true).await.unwrap();
    comes_to_may(&bob, ws, Power::TimeOut, true).await;
}

/// Saved from an older view of a role, a change is refused in words that say what to do.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_change_on_an_older_role_is_refused_in_words(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    online(&alice).await;
    let ws = env.s.ws_a;
    let role = alice.create_role(ws, &helper()).await.unwrap();
    let to = |name: &str| EditRoleRequest {
        from: Some(role.version),
        name: Some(name.into()),
        ..Default::default()
    };
    alice.edit_role(ws, role.id, &to("Host")).await.unwrap();
    let late = alice.edit_role(ws, role.id, &to("Guard")).await;
    let Err(ClientError::Refused(why)) = late else {
        panic!("{late:?}")
    };
    assert!(why.starts_with("Someone else changed this role"), "{why}");
}

/// The few people in a call are asked for by themselves, in as many requests as it takes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_few_members_are_asked_for_by_themselves(pool: PgPool) {
    let env = Env::new(pool).await;
    let alice = env.client("alice").await;
    let mut asked: Vec<UserId> = (0..130).map(|_| UserId::new()).collect();
    asked.push(env.s.bob);
    let found = alice.members_among(env.s.ws_a, &asked).await.unwrap();
    let ids: Vec<UserId> = found.iter().map(|m| m.user.id).collect();
    assert_eq!(ids, [env.s.bob]);
    assert_eq!(alice.members_among(env.s.ws_a, &[]).await.unwrap(), []);
}

#[tokio::test]
async fn a_server_without_roles_is_asked_nothing_about_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.sqlite3");
    let client = ClientHandle::open_offline(&path, UserId::new())
        .await
        .unwrap();
    let asked = client.roles(WorkspaceId::new()).await;
    assert!(
        matches!(asked, Err(ClientError::ServerOutdated)),
        "{asked:?}"
    );
}
