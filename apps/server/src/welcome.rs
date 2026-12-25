//! Templates and the welcome page (beta slice 6, docs/plans/2026-12-18-beta-slice6.md).
//!
//! - A workspace made from a template gets its channels, topics, voice rooms, slow mode,
//!   starter rules and suggested channels in the transaction that makes it
//!   ([`apply_template`]).
//! - Each workspace has a description, rules and up to five suggested channels. Only
//!   those who may `ManageSettings` (owners and admins) change them, audited. A change
//!   to the rules is a new version.
//! - Each suggested channel may say what to do there first, and is ticked for whoever wrote
//!   there. Someone new is told once that the page waits for them ([`has_words`]).
//! - Everyone else agrees to the current version before acting in the workspace:
//!   [`crate::peace::Gate`] refuses them until then, on every send path. Agreeing names the
//!   version read, so nobody is recorded as agreeing to rules they never saw.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, Description, MAX_SUGGESTED_CHANNELS, Power, Rules, Template, ToDo, UserId,
    WorkspaceId,
};
use yapp_protocol::http::AuditAction;
use yapp_protocol::welcome::{
    AcceptRulesRequest, SetWelcomeRequest, SuggestedChannelDto, WelcomeDto,
};

use crate::app::AppState;
use crate::auth::AuthedSession;
use crate::authz;
use crate::error::AppError;
use crate::finish::to_the_end;
use crate::http::{json_error, parse_id};
use crate::peace::Gate;
use crate::standing::{self, Standing};
use crate::workspaces::role_of;

/// Whether someone wrote something on the welcome page of the workspace called `$w` in the
/// query. Channels a template suggests are there without anyone having done a thing, and one
/// that's private now isn't shown.
macro_rules! has_words {
    ($w:literal) => {
        concat!(
            "(",
            $w,
            ".description <> '' OR ",
            $w,
            ".rules <> '' OR EXISTS (SELECT 1 FROM welcome_channels wc \
             JOIN channels told ON told.id = wc.channel_id WHERE wc.workspace_id = ",
            $w,
            ".id AND told.kind = 'public' AND wc.to_do <> ''))"
        )
    };
}
pub(crate) use has_words;

/// Whether someone with `role`, who agreed to version `accepted`, must still agree to
/// the workspace's rules (`rules_version`, 0 when it has none): the gate's own answer.
pub fn rules_pending(who: &yapp_domain::Standing, rules_version: u32, accepted: u32) -> bool {
    Gate {
        standing: Some(*who),
        rules_version,
        rules_accepted: accepted,
        ..Gate::default()
    }
    .rules_pending()
}

/// Make `template`'s contents in the new workspace `workspace`, owned by `owner`, in its
/// creating transaction. Channels are made in the template's order: one transaction has
/// one `now()`, and the workspace list sorts by when channels were made, so each is a
/// millisecond after the one before.
pub(crate) async fn apply_template(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    owner: UserId,
    template: &Template,
) -> Result<(), AppError> {
    let mut position: i16 = 0;
    for (n, ch) in (0_i32..).zip(template.channels) {
        let id = ChannelId::new();
        sqlx::query(
            "INSERT INTO channels (id, workspace_id, name, kind, medium, topic, slow_mode_s, \
             created_at) \
             VALUES ($1, $2, $3, 'public', $4, $5, $6, now() + make_interval(secs => $7))",
        )
        .bind(id.as_uuid())
        .bind(workspace.as_uuid())
        .bind(ch.name)
        .bind(ch.medium.as_str())
        .bind(ch.topic)
        .bind(i32::try_from(ch.slow_mode_s).unwrap_or(0))
        .bind(f64::from(n) / 1000.0)
        .execute(&mut *tx)
        .await?;
        if ch.suggested {
            sqlx::query(
                "INSERT INTO welcome_channels (channel_id, workspace_id, position) \
                 VALUES ($1, $2, $3)",
            )
            .bind(id.as_uuid())
            .bind(workspace.as_uuid())
            .bind(position)
            .execute(&mut *tx)
            .await?;
            position += 1;
        }
    }
    crate::roles::make_built_in(&mut *tx, workspace, template.everyone).await?;
    if !template.tone.is_default() {
        sqlx::query("UPDATE workspaces SET tone = $2 WHERE id = $1")
            .bind(workspace.as_uuid())
            .bind(template.tone.as_str())
            .execute(&mut *tx)
            .await?;
    }
    if template.soundboard {
        sqlx::query("UPDATE workspaces SET soundboard = true WHERE id = $1")
            .bind(workspace.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    if !template.rules.is_empty() {
        // Stored as parsed, so saving them unchanged later isn't a new version.
        let rules = Rules::parse(template.rules)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("a template's rules: {e}")))?;
        sqlx::query(
            "UPDATE workspaces SET rules = $2, rules_version = 1, rules_changed_at = now() \
             WHERE id = $1",
        )
        .bind(workspace.as_uuid())
        .bind(rules.as_str())
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE memberships SET rules_accepted_version = 1 \
             WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(workspace.as_uuid())
        .bind(owner.as_uuid())
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

#[derive(sqlx::FromRow)]
struct WelcomeRow {
    description: String,
    rules: String,
    rules_version: i32,
    rules_changed_at: Option<OffsetDateTime>,
}

/// `workspace`'s welcome page as `viewer` sees it; `NotFound` outside it.
pub async fn welcome(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<WelcomeDto, AppError> {
    let mut conn = pool.acquire().await?;
    let standing = Standing::of(&mut conn, viewer, workspace).await?;
    let row: WelcomeRow = sqlx::query_as(
        "SELECT description, rules, rules_version, rules_changed_at FROM workspaces \
         WHERE id = $1",
    )
    .bind(workspace.as_uuid())
    .fetch_one(&mut *conn)
    .await?;
    let accepted: i32 = sqlx::query_scalar(
        "SELECT rules_accepted_version FROM memberships WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace.as_uuid())
    .bind(viewer.as_uuid())
    .fetch_one(&mut *conn)
    .await?;
    // Only public channels: one made private since it was suggested isn't shown. Nor is
    // one someone keeps them out of.
    let suggested: Vec<(Uuid, String, String, String, bool)> = sqlx::query_as(concat!(
        "SELECT c.id, c.name, c.topic, wc.to_do, \
         EXISTS (SELECT 1 FROM messages m WHERE m.channel_id = c.id AND m.author_id = $2 \
             AND m.deleted_at IS NULL) FROM welcome_channels wc \
         JOIN channels c ON c.id = wc.channel_id \
         WHERE wc.workspace_id = $1 AND c.workspace_id = $1 AND c.kind = 'public' AND ",
        authz::readable_predicate!("$2"),
        " ORDER BY wc.position",
    ))
    .bind(workspace.as_uuid())
    .bind(viewer.as_uuid())
    .fetch_all(&mut *conn)
    .await?;
    let version = u32::try_from(row.rules_version).unwrap_or(0);
    let accepted = u32::try_from(accepted).unwrap_or(0);
    let in_force = if row.rules.is_empty() { 0 } else { version };
    Ok(WelcomeDto {
        must_accept: rules_pending(standing.who(), in_force, accepted),
        description: row.description,
        rules: row.rules,
        rules_version: version,
        rules_changed_at: row.rules_changed_at,
        accepted_version: accepted,
        suggested: suggested
            .into_iter()
            .map(|(id, name, topic, to_do, done)| SuggestedChannelDto {
                channel_id: ChannelId::from_uuid(id),
                name,
                topic,
                to_do,
                done,
            })
            .collect(),
    })
}

/// What saving a welcome page changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    /// The rules' new version, if they changed.
    pub new_rules_version: Option<u32>,
    /// Everyone in the workspace: told when the rules changed.
    pub members: Vec<UserId>,
}

/// Replace `workspace`'s welcome page, as `actor`.
pub async fn set_welcome(
    pool: &PgPool,
    actor: UserId,
    workspace: WorkspaceId,
    req: &SetWelcomeRequest,
) -> Result<Saved, AppError> {
    let description = Description::parse(&req.description)
        .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let rules = Rules::parse(&req.rules).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let new_to_do = (req.to_do.as_ref())
        .map(|all| to_do_in(all, &req.suggested))
        .transpose()?;
    let mut tx = pool.begin().await?;
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageSettings).await?;
    check_suggestions(&mut tx, workspace, &req.suggested).await?;
    // One save at a time per workspace, so versions go up by one.
    let (old_rules, old_version): (String, i32) = sqlx::query_as(
        "SELECT rules, rules_version FROM workspaces WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(workspace.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    let new_version = (old_rules != rules.as_str()).then_some(old_version + 1);
    sqlx::query(
        "UPDATE workspaces SET description = $2, rules = $3, \
         rules_version = coalesce($4, rules_version), \
         rules_changed_at = CASE WHEN $4 IS NULL THEN rules_changed_at ELSE now() END \
         WHERE id = $1",
    )
    .bind(workspace.as_uuid())
    .bind(description.as_str())
    .bind(rules.as_str())
    .bind(new_version)
    .execute(&mut *tx)
    .await?;
    if let Some(version) = new_version {
        // The one who wrote them has read them.
        sqlx::query(
            "UPDATE memberships SET rules_accepted_version = $3 \
             WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(workspace.as_uuid())
        .bind(actor.as_uuid())
        .bind(version)
        .execute(&mut *tx)
        .await?;
    }
    let was: Vec<(Uuid, String)> = sqlx::query_as(
        "DELETE FROM welcome_channels WHERE workspace_id = $1 RETURNING channel_id, to_do",
    )
    .bind(workspace.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    // An app from before this doesn't say: what was written stays.
    let to_do = new_to_do.unwrap_or_else(|| was.into_iter().collect());
    for (position, channel) in (0_i16..).zip(&req.suggested) {
        sqlx::query(
            "INSERT INTO welcome_channels (channel_id, workspace_id, position, to_do) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(channel.as_uuid())
        .bind(workspace.as_uuid())
        .bind(position)
        .bind(to_do.get(&channel.as_uuid()).map_or("", String::as_str))
        .execute(&mut *tx)
        .await?;
    }
    let detail = match new_version {
        Some(v) if rules.is_empty() => format!("rules removed (version {v})"),
        Some(v) => format!("rules version {v}"),
        None => "description and suggested channels".to_owned(),
    };
    crate::moderation::record(
        &mut tx,
        workspace,
        actor,
        AuditAction::WelcomeChanged,
        None,
        &detail,
    )
    .await?;
    let members: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM memberships WHERE workspace_id = $1")
            .bind(workspace.as_uuid())
            .fetch_all(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(Saved {
        new_rules_version: new_version.and_then(|v| u32::try_from(v).ok()),
        members: members.into_iter().map(UserId::from_uuid).collect(),
    })
}

/// What to do in each of the `suggested` channels, checked.
fn to_do_in(
    all: &BTreeMap<ChannelId, String>,
    suggested: &[ChannelId],
) -> Result<HashMap<Uuid, String>, AppError> {
    let one = |(channel, line): (&ChannelId, &String)| {
        if !suggested.contains(channel) {
            return Err(AppError::InvalidRequest(
                "say what to do only in a suggested channel".into(),
            ));
        }
        let line = ToDo::parse(line).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        Ok((channel.as_uuid(), line.as_str().to_owned()))
    };
    all.iter().map(one).collect()
}

/// At most [`MAX_SUGGESTED_CHANNELS`] different public channels of `workspace`.
async fn check_suggestions(
    tx: &mut PgConnection,
    workspace: WorkspaceId,
    suggested: &[ChannelId],
) -> Result<(), AppError> {
    if suggested.len() > MAX_SUGGESTED_CHANNELS {
        return Err(AppError::InvalidRequest(format!(
            "a welcome page suggests at most {MAX_SUGGESTED_CHANNELS} channels"
        )));
    }
    let ids: Vec<Uuid> = suggested.iter().map(|c| c.as_uuid()).collect();
    let public: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT id) FROM channels \
         WHERE id = ANY($1) AND workspace_id = $2 AND kind = 'public'",
    )
    .bind(&ids)
    .bind(workspace.as_uuid())
    .fetch_one(&mut *tx)
    .await?;
    if usize::try_from(public).ok() != Some(ids.len()) {
        return Err(AppError::InvalidRequest(
            "suggest each public channel of this workspace once".into(),
        ));
    }
    Ok(())
}

/// Record that `user` agreed to version `version` of `workspace`'s rules: `Conflict`
/// unless it's the current one, `NotFound` outside the workspace. The welcome page doesn't
/// wait for them any more: an app that can't say it was seen showed it with the rules.
pub async fn accept_rules(
    pool: &PgPool,
    user: UserId,
    workspace: WorkspaceId,
    version: u32,
) -> Result<(), AppError> {
    let mut tx = pool.begin().await?;
    if role_of(&mut tx, user, workspace).await?.is_none() {
        return Err(AppError::NotFound);
    }
    let current: i32 =
        sqlx::query_scalar("SELECT rules_version FROM workspaces WHERE id = $1 FOR SHARE")
            .bind(workspace.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
    if i64::from(current) != i64::from(version) {
        return Err(AppError::Conflict(
            "the rules changed while you read them: read them again",
        ));
    }
    sqlx::query(
        "UPDATE memberships SET rules_accepted_version = $3, welcome_waits = false \
         WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .bind(current)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// `user` saw `workspace`'s welcome page. False if it wasn't waiting for them.
pub async fn seen(pool: &PgPool, user: UserId, workspace: WorkspaceId) -> Result<bool, AppError> {
    let mut conn = pool.acquire().await?;
    if role_of(&mut conn, user, workspace).await?.is_none() {
        return Err(AppError::NotFound);
    }
    let seen = sqlx::query(
        "UPDATE memberships SET welcome_waits = false \
         WHERE workspace_id = $1 AND user_id = $2 AND welcome_waits",
    )
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .execute(&mut *conn)
    .await?;
    Ok(seen.rows_affected() == 1)
}

/// `POST /v1/workspaces/{id}/welcome/seen`.
pub async fn post_seen(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    to_the_end(async move {
        let me = session.user.id;
        if seen(&state.pool, me, workspace).await? {
            // It doesn't open on your other devices any more.
            state.directory_changed(&[me]);
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `GET /v1/workspaces/{id}/welcome`.
pub async fn get_welcome(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
) -> Result<Json<WelcomeDto>, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    Ok(Json(
        welcome(&state.pool, session.user.id, workspace).await?,
    ))
}

/// `PUT /v1/workspaces/{id}/welcome`.
pub async fn put_welcome(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<SetWelcomeRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let saved = set_welcome(&state.pool, session.user.id, workspace, &req).await?;
        if saved.new_rules_version.is_some() {
            // Whether rules wait for them is in the workspace list.
            state.directory_changed(&saved.members);
            // In a call they only listen until they agree, or speak again if there are no
            // rules any more. Nobody plays with others there until they agree.
            state.recheck_seats(&saved.members).await;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `POST /v1/workspaces/{id}/welcome/accept`.
pub async fn post_accept(
    State(state): State<AppState>,
    session: AuthedSession,
    Path(workspace): Path<String>,
    body: Result<Json<AcceptRulesRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let workspace = parse_id::<WorkspaceId>(&workspace)?;
    let Json(req) = body.map_err(json_error)?;
    to_the_end(async move {
        let me = session.user.id;
        accept_rules(&state.pool, me, workspace, req.rules_version).await?;
        // Your other devices stop asking, and in a call you may speak now.
        state.directory_changed(&[me]);
        crate::voice::give_back(&state, &[me]).await;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}
