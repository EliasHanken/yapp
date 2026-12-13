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

/// Insert a user with the given password hash (use `"!"` for an unusable password).
pub async fn insert_user(pool: &PgPool, username: &str, password_hash: &str) -> UserId {
    let id = UserId::new();
    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash) VALUES ($1, $2, $3, $4)",
    )
    .bind(id.as_uuid())
    .bind(username)
    .bind(capitalize(username))
    .bind(password_hash)
    .execute(pool)
    .await
    .expect("insert user");
    id
}

pub async fn insert_workspace(pool: &PgPool, name: &str) -> WorkspaceId {
    let id = WorkspaceId::new();
    sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, $2)")
        .bind(id.as_uuid())
        .bind(name)
        .execute(pool)
        .await
        .expect("insert workspace");
    id
}

pub async fn add_member(pool: &PgPool, ws: WorkspaceId, user: UserId, role: &str) {
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(ws.as_uuid())
        .bind(user.as_uuid())
        .bind(role)
        .execute(pool)
        .await
        .expect("insert membership");
}

pub async fn insert_channel(pool: &PgPool, ws: WorkspaceId, name: &str, kind: &str) -> ChannelId {
    let id = ChannelId::new();
    sqlx::query("INSERT INTO channels (id, workspace_id, name, kind) VALUES ($1, $2, $3, $4)")
        .bind(id.as_uuid())
        .bind(ws.as_uuid())
        .bind(name)
        .bind(kind)
        .execute(pool)
        .await
        .expect("insert channel");
    id
}

pub async fn add_channel_member(pool: &PgPool, channel: ChannelId, user: UserId) {
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(channel.as_uuid())
        .bind(user.as_uuid())
        .execute(pool)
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
