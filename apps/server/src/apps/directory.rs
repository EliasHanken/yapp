//! What every member of a workspace sees of its apps (M3): those at work there, enabled
//! and not switched off, each with its bot, the approved version's name, description
//! and commands, who added it and when, and the scopes it was approved for. Managers
//! see the rest (manifest, delivery, upgrades) in [`super::installs`]; none of it is
//! read here, apart from the manifest's name, description and commands. With them come
//! the bots of YAPP's own apps, those switched off or removed too, for their messages.
//! A bot someone is trying is here for them alone, and one whose maker may not have it here any
//! more has no commands ([`super::making::bots`]).

use sqlx::{FromRow, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{AppId, UserId, WorkspaceId};
use yapp_protocol::apps::{AppCommandDto, WorkspaceAppDto, WorkspaceAppsResponse};

use crate::apps::live::{installation_live, known_to};
use crate::apps::making::bots;
use crate::apps::registry;
use crate::error::AppError;
use crate::profiles::user_dto;
use crate::workspaces;

#[derive(FromRow)]
struct Row {
    app_id: Uuid,
    manifest: String,
    scopes: Vec<String>,
    added_at: OffsetDateTime,
    bot_id: Uuid,
    bot_username: String,
    bot_display_name: String,
    bot_avatar: Option<Uuid>,
    adder_id: Option<Uuid>,
    adder_username: Option<String>,
    adder_display_name: Option<String>,
    adder_avatar: Option<Uuid>,
    adder_bot: Option<bool>,
    official: bool,
    made_by_you: bool,
    /// Who the server made it for, if it isn't an agent.
    maker: Option<Uuid>,
    /// Its commands can be used here.
    answers: bool,
}

const WORKING_APPS: &str = concat!(
    "SELECT a.id AS app_id, v.manifest, v.scopes, i.created_at AS added_at, a.official, \
           coalesce(a.made AND a.developer_id = $2, false) AS made_by_you, \
           CASE WHEN a.made AND NOT a.agent THEN a.developer_id END AS maker, \
           'commands' = ANY(v.scopes) AS answers, \
           b.id AS bot_id, b.username AS bot_username, b.display_name AS bot_display_name, \
           b.avatar_id AS bot_avatar, \
           p.id AS adder_id, p.username AS adder_username, \
           p.display_name AS adder_display_name, p.avatar_id AS adder_avatar, \
           p.kind = 'bot' AS adder_bot \
    FROM app_installations i \
    JOIN apps a ON a.id = i.app_id \
    JOIN app_versions v ON v.id = i.version_id \
    JOIN users b ON b.id = i.bot_id \
    LEFT JOIN users p ON p.id = i.installed_by \
    WHERE i.workspace_id = $1 AND ",
    installation_live!(),
    " AND ",
    known_to!("i.bot_id", "$2"),
    " ORDER BY lower(b.display_name), i.id"
);

/// The most official bots told of: each time one is added again it's another.
const MOST_OFFICIAL_BOTS: i64 = 200;

/// The apps at work in `workspace`, for `viewer`, who must be a member: to anyone else
/// it's `NotFound`, as the workspace's members are.
pub async fn for_members(
    pool: &PgPool,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<WorkspaceAppsResponse, AppError> {
    let mut conn = pool.acquire().await?;
    if workspaces::role_of(&mut conn, viewer, workspace)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound);
    }
    let mut rows: Vec<Row> = sqlx::query_as(WORKING_APPS)
        .bind(workspace.as_uuid())
        .bind(viewer.as_uuid())
        .fetch_all(&mut *conn)
        .await?;
    for row in &mut rows {
        if let Some(maker) = row.maker.filter(|_| row.answers)
            && !bots::may_have(&mut conn, UserId::from_uuid(maker), workspace).await?
        {
            row.answers = false;
        }
    }
    // Ids are made in order, so these are the newest.
    let official: Vec<Uuid> = sqlx::query_scalar(
        "SELECT bot_id FROM official_bots WHERE workspace_id = $1 ORDER BY bot_id DESC LIMIT $2",
    )
    .bind(workspace.as_uuid())
    .bind(MOST_OFFICIAL_BOTS)
    .fetch_all(&mut *conn)
    .await?;
    Ok(WorkspaceAppsResponse {
        apps: registry::readable(rows, Row::into_dto),
        official_bots: official.into_iter().map(UserId::from_uuid).collect(),
    })
}

impl Row {
    fn into_dto(self) -> Result<WorkspaceAppDto, AppError> {
        let manifest = registry::shown(&self.manifest)?;
        // Commands work only when they were approved.
        let commands = match self.answers {
            true => manifest
                .commands()
                .iter()
                .map(|c| AppCommandDto {
                    name: c.name.clone(),
                    description: c.description.clone(),
                    options: c
                        .options
                        .iter()
                        .map(crate::apps::commands::option_dto)
                        .collect(),
                })
                .collect(),
            false => Vec::new(),
        };
        let added_by = match (self.adder_id, self.adder_username, self.adder_display_name) {
            (Some(id), Some(username), Some(display_name)) => Some(user_dto(
                id,
                username,
                display_name,
                self.adder_avatar,
                self.adder_bot.unwrap_or(false),
            )),
            _ => None,
        };
        Ok(WorkspaceAppDto {
            app_id: Some(AppId::from_uuid(self.app_id)),
            bot: user_dto(
                self.bot_id,
                self.bot_username,
                self.bot_display_name,
                self.bot_avatar,
                true,
            ),
            name: manifest.name().to_owned(),
            description: manifest.description().map(str::to_owned),
            added_by,
            added_at: self.added_at,
            commands,
            scopes: self.scopes,
            official: self.official,
            made_by_you: self.made_by_you,
        })
    }
}
