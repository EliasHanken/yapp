//! Invites. Accounts are by invite (no open signup): instance admins create codes that
//! create up to `max_uses` accounts before they expire, and can join them to a
//! workspace. Workspace owners and admins create links that only let existing accounts
//! join their workspace (`creates_accounts` false). A workspace owner may also make a
//! sign-up link, which creates accounts, while the operator allows it
//! (`--workspace-sign-up`, beta slice 4) and an instance admin has allowed that workspace
//! (`yapp-server admin allow-sign-up`). Codes are random 256-bit tokens stored only as
//! SHA-256 hashes, like session tokens (ADR-0006).
//!
//! An invite carries the instance's authority or a workspace's (`issued_as`). A
//! workspace's is checked whenever the invite is used ([`authorized!`]): a sign-up link
//! works only while its maker is still the owner and the operator and an instance admin
//! still allow it, and a join link only while its maker is still owner or admin.

use crate::apps::outbox;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, DisplayName, InviteId, NewPassword, Power, UserId, Username, WorkspaceId,
};
use yapp_protocol::http::{AuditAction, InviteDto, UserDto};

use crate::auth::{self, SessionMeta, SessionRow};
use crate::authz;
use crate::error::AppError;
use crate::looks;
use crate::moderation::{self, BanLock};
use crate::profiles::user_dto;
use crate::sign_up_ceiling::SignUpCeilings;
use crate::standing;

use yapp_protocol::invite::CODE_PREFIX;
use yapp_protocol::look::LookDto;

pub const DEFAULT_MAX_USES: u32 = 1;
pub const MAX_MAX_USES: u32 = 100;
pub const DEFAULT_HOURS: u32 = 7 * 24;
pub const MAX_HOURS: u32 = 30 * 24;

/// The most accounts a server takes unless whoever runs it says otherwise.
pub const MOST_ACCOUNTS: u32 = 500;

/// SQL predicate: the invite `i` can still be used.
macro_rules! usable {
    () => {
        "i.revoked_at IS NULL AND i.expires_at > now() AND i.uses < i.max_uses"
    };
}

/// SQL predicate: the invite `i` still carries authority. `$2` is whether the operator
/// allows workspace sign-up links now. The one place this rule lives: registering and
/// joining both use it. A workspace's sign-up link needs the operator's setting, an
/// instance admin's leave for that workspace (anyone may make a workspace and own it), and
/// its maker still owner; a join link needs its maker to still have
/// [`Power::ManageInvites`](yapp_domain::Power::ManageInvites). A lockdown of its
/// workspace pauses every invite to it (beta slice 5b): nothing is revoked, so lifting it
/// restores them, and lists of invites still show them.
macro_rules! authorized {
    () => {
        concat!(
            "(i.issued_as = 'instance' OR ((NOT i.creates_accounts OR ($2 \
           AND EXISTS (SELECT 1 FROM workspaces w \
           WHERE w.id = i.workspace_id AND w.sign_up_allowed))) \
           AND EXISTS (SELECT 1 FROM memberships m \
           WHERE m.workspace_id = i.workspace_id AND m.user_id = i.created_by \
           AND (m.role = 'owner' OR (NOT i.creates_accounts AND ",
            $crate::standing::holds!("m", "'invite_people'"),
            "))))) \
         AND NOT EXISTS (SELECT 1 FROM workspace_lockdowns wl \
           WHERE wl.workspace_id = i.workspace_id)"
        )
    };
}

/// SQL: where someone who uses invite `i` lands now, if anywhere: its landing channel,
/// while that's still a public channel of its workspace.
macro_rules! landing_now {
    () => {
        "(SELECT c.id FROM channels c WHERE c.id = i.landing_channel_id \
           AND c.workspace_id = i.workspace_id AND c.kind = 'public')"
    };
}

/// The columns of an [`InviteRow`]; a macro so queries stay `&'static str` literals.
macro_rules! select_invite {
    () => {
        "SELECT i.id, i.workspace_id, w.name, i.max_uses, i.uses, i.creates_accounts, \
         i.created_at, i.expires_at, u.id, u.username, u.display_name, u.avatar_id, \
         i.landing_channel_id, i.issued_as = 'instance' \
         FROM invites i LEFT JOIN workspaces w ON w.id = i.workspace_id \
         LEFT JOIN users u ON u.id = i.created_by"
    };
}

type InviteRow = (
    Uuid,
    Option<Uuid>,
    Option<String>,
    i32,
    i32,
    bool,
    OffsetDateTime,
    OffsetDateTime,
    Option<Uuid>,
    Option<String>,
    Option<String>,
    Option<Uuid>,
    Option<Uuid>,
    bool,
);

fn dto(r: InviteRow) -> InviteDto {
    InviteDto {
        id: InviteId::from_uuid(r.0),
        workspace_id: r.1.map(WorkspaceId::from_uuid),
        workspace_name: r.2,
        max_uses: r.3.max(0) as u32,
        uses: r.4.max(0) as u32,
        creates_accounts: r.5,
        created_at: r.6,
        expires_at: r.7,
        created_by: match (r.8, r.9, r.10) {
            // Instance admins make invites: always a person.
            (Some(id), Some(username), Some(name)) => {
                Some(user_dto(id, username, name, r.11, false))
            }
            _ => None,
        },
        landing_channel_id: r.12.map(ChannelId::from_uuid),
    }
}

/// Whose authority an invite carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssuedAs {
    /// Instance admins' and the operator's invites.
    Instance,
    /// A workspace's owner's or admin's link: checked against their role at each use.
    Workspace,
}

impl IssuedAs {
    fn as_str(self) -> &'static str {
        match self {
            IssuedAs::Instance => "instance",
            IssuedAs::Workspace => "workspace",
        }
    }
}

/// What an invite is for; omitted limits take the defaults.
pub struct NewInvite {
    /// The workspace people who use it join.
    pub workspace: Option<WorkspaceId>,
    /// Whether it creates accounts (instance invites, workspace sign-up links) or only
    /// lets existing accounts join (workspace join links).
    pub creates_accounts: bool,
    pub issued_as: IssuedAs,
    /// The channel people who use it open first: a public channel of `workspace`.
    pub landing: Option<ChannelId>,
    pub max_uses: Option<u32>,
    pub expires_in_hours: Option<u32>,
}

/// Links a workspace may have made that still work, at once (the refusal says how many).
const MAX_WORKSPACE_LINKS: i64 = 100;

/// Create an invite; returns the code (shown once) and its listing.
pub async fn create(
    pool: &PgPool,
    created_by: Option<UserId>,
    req: &NewInvite,
) -> Result<(String, InviteDto), AppError> {
    let workspace_issued = req.issued_as == IssuedAs::Workspace;
    if (workspace_issued || req.landing.is_some()) && req.workspace.is_none()
        || !req.creates_accounts && !workspace_issued
    {
        return Err(AppError::Internal(anyhow::anyhow!(
            "a workspace link or a landing channel needs a workspace; a join link is a workspace's"
        )));
    }
    let max_uses = req.max_uses.unwrap_or(DEFAULT_MAX_USES);
    if !(1..=MAX_MAX_USES).contains(&max_uses) {
        return Err(AppError::InvalidRequest(format!(
            "max_uses must be 1 to {MAX_MAX_USES}"
        )));
    }
    let hours = req.expires_in_hours.unwrap_or(DEFAULT_HOURS);
    if !(1..=MAX_HOURS).contains(&hours) {
        return Err(AppError::InvalidRequest(format!(
            "expires_in_hours must be 1 to {MAX_HOURS}"
        )));
    }
    let mut tx = pool.begin().await?;
    if let Some(ws) = req.workspace {
        // Locked, so two at once can't both be the last link there's room for.
        sqlx::query("SELECT 1 FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
            .bind(ws.as_uuid())
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;
        if workspace_issued {
            const USABLE: &str = concat!(
                "SELECT count(*) FROM invites i WHERE i.workspace_id = $1 \
                 AND i.issued_as = 'workspace' AND ",
                usable!()
            );
            let links: i64 = sqlx::query_scalar(USABLE)
                .bind(ws.as_uuid())
                .fetch_one(&mut *tx)
                .await?;
            if links >= MAX_WORKSPACE_LINKS {
                return Err(AppError::Conflict(
                    "this workspace has 100 invite links already; revoke one first",
                ));
            }
        }
        if let Some(landing) = req.landing {
            let public: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM channels \
                 WHERE id = $1 AND workspace_id = $2 AND kind = 'public')",
            )
            .bind(landing.as_uuid())
            .bind(ws.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
            if !public {
                return Err(AppError::InvalidRequest(
                    "the landing channel must be a public channel of the workspace".into(),
                ));
            }
        }
    }
    let code = auth::random_token(CODE_PREFIX)?;
    let id = InviteId::new();
    sqlx::query(
        "INSERT INTO invites \
         (id, token_hash, workspace_id, created_by, max_uses, expires_at, creates_accounts, \
          issued_as, landing_channel_id) \
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(hours => $6), $7, $8, $9)",
    )
    .bind(id.as_uuid())
    .bind(auth::token_hash(&code))
    .bind(req.workspace.map(|w| w.as_uuid()))
    .bind(created_by.map(|u| u.as_uuid()))
    .bind(max_uses as i32)
    .bind(hours as i32)
    .bind(req.creates_accounts)
    .bind(req.issued_as.as_str())
    .bind(req.landing.map(|c| c.as_uuid()))
    .execute(&mut *tx)
    .await?;
    if let (Some(ws), Some(by)) = (req.workspace, created_by) {
        moderation::record(&mut tx, ws, by, AuditAction::InviteCreated, None, "").await?;
    }
    tx.commit().await?;
    const SQL: &str = concat!(select_invite!(), " WHERE i.id = $1");
    let row: InviteRow = sqlx::query_as(SQL)
        .bind(id.as_uuid())
        .fetch_one(pool)
        .await?;
    Ok((code, dto(row)))
}

/// Invites that can still create accounts, newest first.
pub async fn list_usable(pool: &PgPool) -> Result<Vec<InviteDto>, AppError> {
    const SQL: &str = concat!(
        select_invite!(),
        " WHERE i.creates_accounts AND ",
        usable!(),
        " ORDER BY i.created_at DESC"
    );
    let rows: Vec<InviteRow> = sqlx::query_as(SQL).fetch_all(pool).await?;
    Ok(rows.into_iter().map(dto).collect())
}

/// Usable invites into `workspace` (of either kind), newest first, as `reader` may see them:
/// who made one of the instance's runs the server, so that's said only to them and to those
/// who run it too. Whoever may revoke it still goes by who made it ([`revoke_in_workspace`]).
pub async fn list_for_workspace(
    pool: &PgPool,
    workspace: WorkspaceId,
    reader: UserId,
) -> Result<Vec<InviteDto>, AppError> {
    let runs_the_server = is_instance_admin(pool, reader).await?;
    const SQL: &str = concat!(
        select_invite!(),
        " WHERE i.workspace_id = $1 AND ",
        usable!(),
        " ORDER BY i.created_at DESC"
    );
    let rows: Vec<InviteRow> = sqlx::query_as(SQL)
        .bind(workspace.as_uuid())
        .fetch_all(pool)
        .await?;
    let shown = |row: InviteRow| {
        let told = runs_the_server || !row.13;
        let invite = dto(row);
        InviteDto {
            created_by: (invite.created_by).filter(|maker| told || maker.id == reader),
            ..invite
        }
    };
    Ok(rows.into_iter().map(shown).collect())
}

/// Revoke any invite, as someone who administers the server.
pub async fn revoke(pool: &PgPool, id: InviteId) -> Result<(), AppError> {
    let revoked =
        sqlx::query("UPDATE invites SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
            .bind(id.as_uuid())
            .execute(pool)
            .await?
            .rows_affected();
    match revoked {
        0 => Err(AppError::NotFound),
        _ => Ok(()),
    }
}

/// Revoke the invite `id` into `workspace` as `actor`, who may invite there: one they made,
/// or one of someone below them. Its audit log records it.
pub async fn revoke_in_workspace(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    id: InviteId,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    // Before reading where they stand: a role given meanwhile counts.
    moderation::lock_bans(&mut tx, workspace, BanLock::Change).await?;
    let standing = standing::ensure_may(&mut tx, actor, workspace, Power::ManageInvites).await?;
    let made_by: Option<Option<Uuid>> = sqlx::query_scalar(
        "UPDATE invites SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL \
         AND workspace_id = $2 RETURNING created_by",
    )
    .bind(id.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let made_by = made_by.ok_or(AppError::NotFound)?.map(UserId::from_uuid);
    if !standing::may_undo(&mut tx, workspace, (actor, &standing), made_by).await? {
        return Err(AppError::Forbidden);
    }
    let action = AuditAction::InviteRevoked;
    moderation::record(&mut tx, workspace, actor, action, made_by, "").await?;
    tx.commit().await?;
    Ok(())
}

/// What the invite page may say about a usable invite.
pub struct Preview {
    /// The workspace it joins, if any.
    pub workspace_name: Option<String>,
    /// It makes accounts (else it's a join link for existing accounts).
    pub creates_accounts: bool,
    /// That workspace's icon, for the app only.
    pub look: Option<LookDto>,
}

#[derive(sqlx::FromRow)]
struct PreviewRow {
    id: Option<Uuid>,
    name: Option<String>,
    creates_accounts: bool,
    #[sqlx(flatten)]
    look: looks::Stored,
}

/// What the invite page shows for `code`, if it's usable now by the same rule as signing
/// up and joining; `None` for every unusable code alike. Never uses it.
pub async fn preview(
    pool: &PgPool,
    code: &str,
    sign_up_allowed: bool,
) -> Result<Option<Preview>, AppError> {
    if !code.starts_with(CODE_PREFIX) {
        return Ok(None);
    }
    const FIND: &str = concat!(
        "SELECT w.id, w.name, i.creates_accounts, ",
        looks::look_columns!("k"),
        "FROM invites i \
         LEFT JOIN workspaces w ON w.id = i.workspace_id \
         LEFT JOIN workspace_looks k ON k.workspace_id = w.id AND NOT k.is_last \
         WHERE i.token_hash = $1 AND ",
        usable!(),
        " AND ",
        authorized!()
    );
    let found: Option<PreviewRow> = sqlx::query_as(FIND)
        .bind(auth::token_hash(code))
        .bind(sign_up_allowed)
        .fetch_optional(pool)
        .await?;
    Ok(found.map(|row| Preview {
        look: (row.id).map(|id| row.look.icon_only(WorkspaceId::from_uuid(id))),
        workspace_name: row.name,
        creates_accounts: row.creates_accounts,
    }))
}

/// The lock that sign-ups take in turn, so that two at once can't both get the last place.
const SIGN_UPS_IN_TURN: i64 = 1247;

/// Refuse if the server has `most` accounts already (0 is no limit). Those somebody can sign
/// in to count: no bots, which agents are too, and no deleted accounts once they're emptied.
/// One still waiting to be deleted counts, as signing in keeps it.
async fn ensure_room(conn: &mut PgConnection, most: u32) -> Result<(), AppError> {
    if most == 0 {
        return Ok(());
    }
    let full: bool = sqlx::query_scalar(
        "SELECT count(*) >= $1 FROM users WHERE kind = 'person' AND deleted_at IS NULL",
    )
    .bind(i64::from(most))
    .fetch_one(conn)
    .await?;
    if full {
        tracing::warn!(
            most,
            "refused a sign-up: the server is full (--max-accounts)"
        );
        return Err(AppError::ServerFull);
    }
    Ok(())
}

/// A validated registration.
pub struct Registration<'a> {
    pub invite: &'a str,
    pub username: Username,
    pub display_name: DisplayName,
    pub password: NewPassword,
}

/// A new account, signed in.
pub struct Registered {
    pub token: String,
    pub session: SessionRow,
    pub user: UserDto,
    /// The workspace the invite put them in, if it named one.
    pub workspace: Option<WorkspaceId>,
    /// Where to open first, if the invite names a channel that's still there and public.
    pub landing: Option<ChannelId>,
    /// The account's recovery codes, waiting to be confirmed; none unless asked for.
    pub recovery_codes: Option<crate::recovery::NewCodes>,
}

/// Create an account with an invite and sign it in. The invite use, the account, its
/// workspace membership and its session commit together: a taken username leaves the
/// invite unused. Every unusable code gets the same `InvalidInvite`, including a
/// workspace sign-up link while `sign_up_allowed` is off, its workspace isn't allowed, or
/// its maker isn't owner. A workspace's link must also find a place under `ceilings`,
/// held only once the link is found usable and kept only if the account is made. A server
/// with `most_accounts` already makes no more, and only a usable code is told so. With
/// `recovery_codes`, the account's codes are made in the same transaction.
pub async fn register(
    pool: &PgPool,
    r: Registration<'_>,
    meta: SessionMeta<'_>,
    sign_up_allowed: bool,
    ceilings: &SignUpCeilings,
    most_accounts: u32,
    recovery_codes: bool,
) -> Result<Registered, AppError> {
    let hash = auth::token_hash(r.invite);
    // Cheap check first, so a bad code costs no password hashing and holds no place.
    const USABLE: &str = concat!(
        "SELECT i.issued_as = 'workspace', i.workspace_id FROM invites i \
         WHERE i.token_hash = $1 AND i.creates_accounts AND ",
        usable!(),
        " AND ",
        authorized!()
    );
    let found: Option<(bool, Option<Uuid>)> = sqlx::query_as(USABLE)
        .bind(&hash)
        .bind(sign_up_allowed)
        .fetch_optional(pool)
        .await?;
    let places = match found {
        None => return Err(AppError::InvalidInvite),
        // The operator's own invites count against no ceiling.
        Some((false, _)) => None,
        Some((true, workspace)) => {
            let workspace = workspace.map(WorkspaceId::from_uuid).ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!("a workspace's invite without one"))
            })?;
            let held = ceilings
                .hold(workspace)
                .map_err(|r| AppError::RateLimited {
                    retry_after_s: r.0,
                    limit: None,
                })?;
            Some(held)
        }
    };
    ensure_room(&mut *pool.acquire().await?, most_accounts).await?;
    let password = r.password.as_str().to_owned();
    let phc = crate::password_slots::run(move || auth::hash_password(&password)).await??;

    let mut tx = pool.begin().await?;
    if most_accounts > 0 {
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(SIGN_UPS_IN_TURN)
            .execute(&mut *tx)
            .await?;
        // Again, now that nobody else can take the place looked at.
        ensure_room(&mut tx, most_accounts).await?;
    }
    const CLAIM: &str = concat!(
        "UPDATE invites i SET uses = i.uses + 1 WHERE i.token_hash = $1 \
         AND i.creates_accounts AND ",
        usable!(),
        " AND ",
        authorized!(),
        " RETURNING i.workspace_id, ",
        landing_now!()
    );
    let Some((workspace, landing)): Option<(Option<Uuid>, Option<Uuid>)> = sqlx::query_as(CLAIM)
        .bind(&hash)
        .bind(sign_up_allowed)
        .fetch_optional(&mut *tx)
        .await?
    else {
        return Err(AppError::InvalidInvite);
    };
    // A deleted account's username is held a while: nobody may pose as who left.
    if crate::account::deletion::username_held(&mut tx, r.username.as_str()).await? {
        return Err(AppError::UsernameTaken); // rolls back the invite use
    }
    let id = UserId::new();
    let inserted = sqlx::query(
        "INSERT INTO users (id, username, display_name, password_hash) VALUES ($1, $2, $3, $4) \
         ON CONFLICT ((lower(username))) DO NOTHING",
    )
    .bind(id.as_uuid())
    .bind(r.username.as_str())
    .bind(r.display_name.as_str())
    .bind(&phc)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::UsernameTaken); // rolls back the invite use
    }
    if let Some(ws) = workspace {
        add_member(&mut tx, ws, id).await?;
        outbox::member_joined(&mut tx, WorkspaceId::from_uuid(ws), id).await?;
    }
    let (token, session) = auth::insert_session(&mut *tx, id, meta).await?;
    let recovery_codes = match recovery_codes {
        true => Some(crate::recovery::make_pending(&mut tx, id).await?),
        false => None,
    };
    tx.commit().await?;
    if let Some(places) = places {
        places.keep();
    }
    let user = UserDto {
        id,
        username: r.username.as_str().to_owned(),
        display_name: r.display_name.as_str().to_owned(),
        avatar: None,
        bot: false,
    };
    Ok(Registered {
        token,
        session,
        user,
        workspace: workspace.map(WorkspaceId::from_uuid),
        landing: landing.map(ChannelId::from_uuid),
        recovery_codes,
    })
}

/// Make `user` a member of `workspace`, whose welcome page then waits for them if something is
/// written there. False if they were one.
async fn add_member(
    conn: &mut PgConnection,
    workspace: Uuid,
    user: UserId,
) -> Result<bool, AppError> {
    const ADD: &str = concat!(
        "INSERT INTO memberships (workspace_id, user_id, role, welcome_waits) \
         SELECT w.id, $2, 'member', ",
        crate::welcome::has_words!("w"),
        " FROM workspaces w WHERE w.id = $1 ON CONFLICT DO NOTHING"
    );
    let added = sqlx::query(ADD)
        .bind(workspace)
        .bind(user.as_uuid())
        .execute(conn)
        .await?;
    Ok(added.rows_affected() == 1)
}

/// A workspace joined with an invite.
pub struct Joined {
    pub workspace: WorkspaceId,
    /// They weren't in it before.
    pub newly: bool,
    /// Where to open first, if the invite names a channel that's still there and public.
    pub landing: Option<ChannelId>,
}

/// Join the workspace an invite leads to, with an existing account. Joining one you are
/// already in uses nothing up. Every unusable code gets the same `InvalidInvite`.
pub async fn join(
    pool: &PgPool,
    user: UserId,
    code: &str,
    sign_up_allowed: bool,
) -> Result<Joined, AppError> {
    let hash = auth::token_hash(code);
    let mut tx = pool.begin().await?;
    // Its workspace before the link, as ending links takes them: what's found below holds
    // until this commits.
    let into: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT workspace_id FROM invites WHERE token_hash = $1")
            .bind(&hash)
            .fetch_optional(&mut *tx)
            .await?;
    let into = into.flatten().ok_or(AppError::InvalidInvite)?;
    moderation::lock_bans(&mut tx, WorkspaceId::from_uuid(into), BanLock::Check).await?;
    const FIND: &str = concat!(
        "SELECT i.id, i.workspace_id, ",
        landing_now!(),
        " FROM invites i WHERE i.token_hash = $1 \
         AND i.workspace_id IS NOT NULL AND ",
        usable!(),
        // A workspace's link works only while its maker may still make it, checked here
        // rather than trusting revocation on demotion (which a concurrent link creation
        // could slip past). Instance admins' invites carry the instance's authority.
        " AND ",
        authorized!(),
        " FOR UPDATE OF i"
    );
    let Some((invite, workspace, landing)): Option<(Uuid, Uuid, Option<Uuid>)> =
        sqlx::query_as(FIND)
            .bind(&hash)
            .bind(sign_up_allowed)
            .fetch_optional(&mut *tx)
            .await?
    else {
        return Err(AppError::InvalidInvite);
    };
    if moderation::is_banned(&mut tx, workspace, user).await? {
        // Like any other unusable code: a link doesn't say who is kept out.
        return Err(AppError::InvalidInvite);
    }
    let joined = add_member(&mut tx, workspace, user).await?;
    if joined {
        sqlx::query("UPDATE invites SET uses = uses + 1 WHERE id = $1")
            .bind(invite)
            .execute(&mut *tx)
            .await?;
        outbox::member_joined(&mut tx, WorkspaceId::from_uuid(workspace), user).await?;
    }
    // Someone may keep them out of it, from when they were here before.
    let landing = match landing.map(ChannelId::from_uuid) {
        Some(channel) => (authz::can_read(&mut tx, user, channel).await?).then_some(channel),
        None => None,
    };
    tx.commit().await?;
    Ok(Joined {
        workspace: WorkspaceId::from_uuid(workspace),
        newly: joined,
        landing,
    })
}

/// Grant or remove instance administration (operator CLI). False if no such user.
pub async fn set_instance_admin(
    pool: &PgPool,
    username: &Username,
    admin: bool,
) -> Result<bool, AppError> {
    let done = sqlx::query("UPDATE users SET instance_admin = $2 WHERE lower(username) = $1")
        .bind(username.as_str())
        .bind(admin)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// A workspace as the operator CLI names it back.
#[derive(Debug)]
pub struct OperatorWorkspace {
    pub id: WorkspaceId,
    pub name: String,
    /// The owner's username.
    pub owner: Option<String>,
}

/// The workspace the operator means by `given`: its id, or a name only one workspace has
/// (anyone may make a workspace with any name). Err says why not, listing the ids to
/// choose from when the name is shared.
pub async fn workspace_for_operator(
    pool: &PgPool,
    given: &str,
) -> Result<OperatorWorkspace, String> {
    let by_id = Uuid::parse_str(given).ok();
    let found: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
        "SELECT w.id, w.name, (SELECT u.username FROM memberships m \
           JOIN users u ON u.id = m.user_id \
           WHERE m.workspace_id = w.id AND m.role = 'owner' LIMIT 1) \
         FROM workspaces w WHERE w.id = $1 OR ($1 IS NULL AND w.name = $2) \
         ORDER BY w.created_at",
    )
    .bind(by_id)
    .bind(given)
    .fetch_all(pool)
    .await
    .map_err(|e| format!("couldn't look up workspaces: {e}"))?;
    match <[_; 1]>::try_from(found) {
        Ok([(id, name, owner)]) => Ok(OperatorWorkspace {
            id: WorkspaceId::from_uuid(id),
            name,
            owner,
        }),
        Err(found) if found.is_empty() => Err(format!("no workspace {given:?}")),
        Err(found) => Err(format!(
            "{} workspaces are named {given:?}; give one's id:\n{}",
            found.len(),
            found
                .iter()
                .map(|(id, _, owner)| format!(
                    "  {id}  owned by {}",
                    owner.as_deref().unwrap_or("nobody")
                ))
                .collect::<Vec<_>>()
                .join("\n")
        )),
    }
}

/// Let `workspace`'s owner make sign-up links, or stop letting them (operator CLI). False
/// if there's no such workspace.
pub async fn set_sign_up_allowed(
    pool: &PgPool,
    workspace: WorkspaceId,
    allowed: bool,
) -> Result<bool, AppError> {
    let done = sqlx::query("UPDATE workspaces SET sign_up_allowed = $2 WHERE id = $1")
        .bind(workspace.as_uuid())
        .bind(allowed)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Whether `workspace` may make sign-up links, as an instance admin set it.
pub async fn sign_up_allowed(pool: &PgPool, workspace: WorkspaceId) -> Result<bool, AppError> {
    let allowed: Option<bool> =
        sqlx::query_scalar("SELECT sign_up_allowed FROM workspaces WHERE id = $1")
            .bind(workspace.as_uuid())
            .fetch_optional(pool)
            .await?;
    Ok(allowed.unwrap_or(false))
}

/// May `user` administer this instance (invites)?
pub async fn is_instance_admin(pool: &PgPool, user: UserId) -> Result<bool, AppError> {
    let admin: Option<bool> = sqlx::query_scalar("SELECT instance_admin FROM users WHERE id = $1")
        .bind(user.as_uuid())
        .fetch_optional(pool)
        .await?;
    Ok(admin.unwrap_or(false))
}
