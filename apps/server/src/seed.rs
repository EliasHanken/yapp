//! Development seeding and admin helpers. Never used by a production code path.

use std::io::Write as _;
use std::path::Path;

use sqlx::PgPool;
use yapp_domain::{ChannelId, UserId, Username, WorkspaceId};

use crate::auth;

pub async fn insert_user(
    pool: &PgPool,
    username: &str,
    display_name: &str,
    password_hash: &str,
) -> sqlx::Result<UserId> {
    let id = UserId::new();
    sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash) VALUES ($1, $2, $3, $4)",
    )
    .bind(id.as_uuid())
    .bind(username)
    .bind(display_name)
    .bind(password_hash)
    .execute(pool)
    .await?;
    Ok(id)
}

pub async fn insert_workspace(pool: &PgPool, name: &str) -> sqlx::Result<WorkspaceId> {
    let id = WorkspaceId::new();
    sqlx::query("INSERT INTO workspaces (id, name) VALUES ($1, $2)")
        .bind(id.as_uuid())
        .bind(name)
        .execute(pool)
        .await?;
    let mut conn = pool.acquire().await?;
    crate::roles::make_built_in(&mut conn, id, yapp_domain::Switches::NONE).await?;
    Ok(id)
}

pub async fn add_member(
    pool: &PgPool,
    ws: WorkspaceId,
    user: UserId,
    role: &str,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)")
        .bind(ws.as_uuid())
        .bind(user.as_uuid())
        .bind(role)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn insert_channel(
    pool: &PgPool,
    ws: WorkspaceId,
    name: &str,
    kind: &str,
) -> sqlx::Result<ChannelId> {
    let id = ChannelId::new();
    sqlx::query("INSERT INTO channels (id, workspace_id, name, kind) VALUES ($1, $2, $3, $4)")
        .bind(id.as_uuid())
        .bind(ws.as_uuid())
        .bind(name)
        .bind(kind)
        .execute(pool)
        .await?;
    Ok(id)
}

pub async fn add_channel_member(
    pool: &PgPool,
    channel: ChannelId,
    user: UserId,
) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)")
        .bind(channel.as_uuid())
        .bind(user.as_uuid())
        .execute(pool)
        .await?;
    Ok(())
}

async fn user_exists(pool: &PgPool, username: &str) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE lower(username) = lower($1))")
        .bind(username)
        .fetch_one(pool)
        .await
}

/// Outcome of a seed run.
#[derive(Debug, PartialEq, Eq)]
pub enum SeedOutcome {
    Seeded,
    AlreadySeeded,
}

/// Demo profile: alice (instance admin), bob, carol (password `password-<name>-dev`);
/// "Dev Collective" (alice owner, bob member; #general public, #private alice-only) and
/// "Studio North" (carol). Idempotent.
pub async fn seed_demo(pool: &PgPool) -> anyhow::Result<SeedOutcome> {
    if user_exists(pool, "alice").await? {
        return Ok(SeedOutcome::AlreadySeeded);
    }
    let mut ids = Vec::new();
    for name in ["alice", "bob", "carol"] {
        let hash = auth::hash_password(&format!("password-{name}-dev"))?;
        let display = format!("{}{}", name[..1].to_uppercase(), &name[1..]);
        ids.push(insert_user(pool, name, &display, &hash).await?);
    }
    let (alice, bob, carol) = (ids[0], ids[1], ids[2]);
    sqlx::query("UPDATE users SET instance_admin = true WHERE id = $1")
        .bind(alice.as_uuid())
        .execute(pool)
        .await?;
    let dev = insert_workspace(pool, "Dev Collective").await?;
    add_member(pool, dev, alice, "owner").await?;
    add_member(pool, dev, bob, "member").await?;
    insert_channel(pool, dev, "general", "public").await?;
    insert_channel(pool, dev, "development", "public").await?;
    let private = insert_channel(pool, dev, "private", "private").await?;
    add_channel_member(pool, private, alice).await?;
    let studio = insert_workspace(pool, "Studio North").await?;
    add_member(pool, studio, carol, "owner").await?;
    insert_channel(pool, studio, "general", "public").await?;
    Ok(SeedOutcome::Seeded)
}

/// Load profile: `users` accounts `load00000…` in workspace "Load" with 100 private
/// channels of `users/100` members each (user i in channel i % 100) and one public
/// `hot` channel; `load00000` owns the workspace (the `panel` scenario) and is friends with
/// everyone else (`presence_friends`). Writes one session token per line (user order) to `tokens_out` with mode
/// 0600. The owner has the password `password-load00000-dev`, as installing an app asks for it;
/// the others have none that works. Dev only.
pub async fn seed_load(
    pool: &PgPool,
    users: usize,
    tokens_out: &Path,
) -> anyhow::Result<SeedOutcome> {
    if user_exists(pool, "load00000").await? {
        return Ok(SeedOutcome::AlreadySeeded);
    }
    let ws = insert_workspace(pool, "Load").await?;
    let mut channels = Vec::with_capacity(100);
    for c in 0..100 {
        channels.push(insert_channel(pool, ws, &format!("c{c:03}"), "private").await?);
    }
    insert_channel(pool, ws, "hot", "public").await?;
    let mut tokens = String::new();
    let mut ids = Vec::with_capacity(users);
    for i in 0..users {
        let name = format!("load{i:05}");
        let hash = match i {
            0 => auth::hash_password(&format!("password-{name}-dev"))?,
            _ => "!".to_owned(),
        };
        let id = insert_user(pool, &name, &name, &hash).await?;
        ids.push(id.as_uuid());
        let role = if i == 0 { "owner" } else { "member" };
        add_member(pool, ws, id, role).await?;
        add_channel_member(pool, channels[i % 100], id).await?;
        let (token, _) = auth::create_session(pool, id, Some("seed"))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        tokens.push_str(&token);
        tokens.push('\n');
    }
    if let Some((first, rest)) = ids.split_first() {
        sqlx::query(
            "INSERT INTO friendships (user_lo, user_hi) \
             SELECT least($1, f), greatest($1, f) FROM unnest($2::uuid[]) f",
        )
        .bind(first)
        .bind(rest)
        .execute(pool)
        .await?;
    }
    write_private(tokens_out, tokens.as_bytes())?;
    Ok(SeedOutcome::Seeded)
}

/// Create a user with a password, optionally joining a workspace by name as member.
pub async fn create_user(
    pool: &PgPool,
    username: &Username,
    password: &str,
) -> anyhow::Result<UserId> {
    if password.chars().count() < 8 {
        anyhow::bail!("password must be at least 8 characters");
    }
    if crate::account::deletion::is_tombstone_name(username.as_str()) {
        anyhow::bail!(
            "usernames starting with {} are kept for deleted accounts",
            crate::account::deletion::TOMBSTONE_PREFIX
        );
    }
    let hash = auth::hash_password(password)?;
    Ok(insert_user(pool, username.as_str(), username.as_str(), &hash).await?)
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)
}
