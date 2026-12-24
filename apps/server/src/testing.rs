//! Test-support seeding. Compiled only with the `testing` feature.

use sqlx::PgPool;
use yapp_domain::{ChannelId, UserId, WorkspaceId};

/// Fixed seed used by integration tests.
///
/// - `alice`, `bob`: members of `ws_a`; `alice` owns it.
/// - `a_general`: public channel in `ws_a`; `a_private`: private, only `alice`.
/// - `carol`: member of `ws_b` only; `b_general`: public channel in `ws_b`.
#[derive(Debug, Clone, Copy)]
pub struct Seeded {
    pub alice: UserId,
    pub bob: UserId,
    pub carol: UserId,
    pub ws_a: WorkspaceId,
    pub ws_b: WorkspaceId,
    pub a_general: ChannelId,
    pub a_private: ChannelId,
    pub b_general: ChannelId,
}

use crate::seed;

/// Leaves the database of `pool` with nothing in it. A test with `migrations = false` isn't
/// given an empty one everywhere: on CI new databases start out migrated
/// (tests/new_databases.rs).
pub async fn empty_database(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::raw_sql("DROP SCHEMA public CASCADE; CREATE SCHEMA public")
        .execute(pool)
        .await
        .map(drop)
}

/// The most connections a server under test opens: as many as sqlx's pool for a test.
const SERVER_CONNECTIONS: u32 = 5;

/// A pool for a server under test: its own connections to the database of `pool`, the
/// pool `#[sqlx::test]` gave the test.
///
/// sqlx's pools for tests all draw on one budget of 20 connections for the whole test
/// binary. A test's pool takes up to 5 of them, one more whenever all it has are busy
/// (often two for a single task querying in a row: a connection is pinged after use
/// before it's free again), and gives none back until the test's database has been
/// deleted, which takes one from the budget too. A server takes all 5 at once: its
/// periodic jobs alone are a dozen, each with a first pass at start-up, and two look for
/// work every second. So from four tests at a time nothing was left to set a test up or
/// clean one up, each waited 30 s for the budget's timeout, and tests finished in
/// 30-second waves (2026-12-21). Having the periodic jobs take turns was tried and didn't
/// help: a server still opened 5 connections as it started, and one file's tests still
/// took a minute at four at a time. With a pool of its own a server takes nothing from
/// the budget, however many tests run at once.
///
/// It closes when `pool` does, which the harness sees to before it deletes the database
/// (Postgres deletes none that has connections open). Call it inside a Tokio runtime.
pub fn server_pool(pool: &PgPool) -> PgPool {
    server_pool_of(pool, SERVER_CONNECTIONS)
}

/// [`server_pool`] with `connections` at most, for a test about a server that is short
/// of them.
pub fn server_pool_of(pool: &PgPool, connections: u32) -> PgPool {
    let own = sqlx::postgres::PgPoolOptions::new()
        .max_connections(connections)
        .connect_lazy_with((*pool.connect_options()).clone());
    let (theirs, ours) = (pool.clone(), own.clone());
    // Detached on purpose: it ends when the test's pool closes, at the test's end.
    tokio::spawn(async move {
        theirs.close_event().await;
        ours.close().await;
    });
    own
}

/// Insert a user with the given password hash (use `"!"` for an unusable password).
pub async fn insert_user(pool: &PgPool, username: &str, password_hash: &str) -> UserId {
    seed::insert_user(pool, username, &capitalize(username), password_hash)
        .await
        .expect("insert user")
}

pub async fn insert_workspace(pool: &PgPool, name: &str) -> WorkspaceId {
    seed::insert_workspace(pool, name)
        .await
        .expect("insert workspace")
}

pub async fn add_member(pool: &PgPool, ws: WorkspaceId, user: UserId, role: &str) {
    seed::add_member(pool, ws, user, role)
        .await
        .expect("insert membership");
}

pub async fn insert_channel(pool: &PgPool, ws: WorkspaceId, name: &str, kind: &str) -> ChannelId {
    seed::insert_channel(pool, ws, name, kind)
        .await
        .expect("insert channel")
}

pub async fn add_channel_member(pool: &PgPool, channel: ChannelId, user: UserId) {
    seed::add_channel_member(pool, channel, user)
        .await
        .expect("insert channel member");
}

pub async fn seed_basic(pool: &PgPool) -> Seeded {
    seed_basic_with_hash(pool, "!").await
}

/// As [`seed_basic`], with every user's password hash set to `password_hash`.
pub async fn seed_basic_with_hash(pool: &PgPool, password_hash: &str) -> Seeded {
    let alice = insert_user(pool, "alice", password_hash).await;
    let bob = insert_user(pool, "bob", password_hash).await;
    let carol = insert_user(pool, "carol", password_hash).await;
    let ws_a = insert_workspace(pool, "Workspace A").await;
    let ws_b = insert_workspace(pool, "Workspace B").await;
    add_member(pool, ws_a, alice, "owner").await;
    add_member(pool, ws_a, bob, "member").await;
    add_member(pool, ws_b, carol, "owner").await;
    let a_general = insert_channel(pool, ws_a, "general", "public").await;
    let a_private = insert_channel(pool, ws_a, "private", "private").await;
    add_channel_member(pool, a_private, alice).await;
    let b_general = insert_channel(pool, ws_b, "general", "public").await;
    Seeded {
        alice,
        bob,
        carol,
        ws_a,
        ws_b,
        a_general,
        a_private,
        b_general,
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Take `user`'s turn to have a picture looked at, until what this returns is dropped.
pub async fn hold_picture_turn(user: UserId) -> std::sync::mpsc::Sender<()> {
    let (finish, may_finish) = std::sync::mpsc::channel::<()>();
    let (started, has_started) = tokio::sync::oneshot::channel();
    tokio::spawn(crate::picture_turns::run(user, move || {
        let _ = started.send(());
        let _ = may_finish.recv();
    }));
    let _ = has_started.await;
    finish
}
