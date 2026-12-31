//! Which apps someone may use in a channel (M3 slice 5): those installed in its
//! workspace, enabled, not switched off, approved for `commands`, and whose bot can
//! read the channel (by the unchanged rule in [`crate::authz`]). Their commands come
//! from the version the workspace approved.
//!
//! A bot the server made for somebody ([`super::making`]) has two rules more, asked each time:
//! its maker may still have it here ([`super::making::bots::may_have`]), and while it's being
//! tried nobody but them can use it. To anyone else it's as if it weren't there.

use std::collections::HashMap;

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_app_manifest::Manifest;
use yapp_domain::{AppId, ChannelId, ChannelUse, ChannelUses, InstallationId, UserId, WorkspaceId};
use yapp_protocol::http::UserDto;
use yapp_protocol::interactions::{CommandDto, CommandOptionDto};

use crate::apps::live::known_to;
use crate::apps::making::bots;
use crate::apps::outbox::Interacted;
use crate::apps::registry;
use crate::authz::{self, readable_predicate};
use crate::error::AppError;
use crate::profiles::user_dto;

/// An installation people may interact with in a channel, and its bot.
#[derive(FromRow)]
struct Row {
    installation: Uuid,
    app: Uuid,
    workspace: Uuid,
    manifest: String,
    bot_id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
    trying: bool,
    /// The server made it, and not for an agent.
    made: bool,
    maker: Option<Uuid>,
}

/// An installation reachable from a channel.
pub struct Reachable {
    pub to: Interacted,
    pub bot: UserDto,
    /// Its approved version's manifest.
    pub manifest: Manifest,
    /// Its maker is trying it: what it says is for them alone.
    pub trying: bool,
}

/// Installations in channel `$1`'s workspace that may get interactions there through
/// `$2`, the scope they need (`commands` or `widgets`), from the person `$3`.
macro_rules! reachable {
    () => {
        concat!(
            "SELECT i.id AS installation, i.app_id AS app, i.workspace_id AS workspace, \
             v.manifest, u.id AS bot_id, u.username, u.display_name, u.avatar_id, \
             i.trying, a.made AND NOT a.agent AS made, a.developer_id AS maker \
             FROM channels c JOIN app_installations i ON i.workspace_id = c.workspace_id \
             JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
             JOIN users u ON u.id = i.bot_id \
             WHERE c.id = $1 AND ",
            crate::apps::live::installation_live!(),
            " AND $2 = ANY(v.scopes) AND ",
            known_to!("i.bot_id", "$3"),
            " AND ",
            readable_predicate!("i.bot_id")
        )
    };
}

const IN_CHANNEL: &str = concat!(reachable!(), " ORDER BY lower(u.display_name), i.id");
const ONE: &str = concat!(reachable!(), " AND i.id = $4");

impl Row {
    fn into_reachable(self) -> Result<Reachable, AppError> {
        let manifest = registry::shown(&self.manifest)?;
        Ok(Reachable {
            to: Interacted {
                installation: InstallationId::from_uuid(self.installation),
                app: AppId::from_uuid(self.app),
                workspace: WorkspaceId::from_uuid(self.workspace),
            },
            bot: user_dto(
                self.bot_id,
                self.username,
                self.display_name,
                self.avatar_id,
                true,
            ),
            manifest,
            trying: self.trying,
        })
    }
}

/// Those of `rows` whose maker may still have them, where the server made them for somebody and
/// it's about what they answer.
async fn still_had(
    conn: &mut PgConnection,
    scope: yapp_app_manifest::Scope,
    rows: Vec<Row>,
) -> Result<Vec<Row>, AppError> {
    if scope != yapp_app_manifest::Scope::Commands {
        return Ok(rows);
    }
    let mut asked = HashMap::new();
    let mut had = Vec::with_capacity(rows.len());
    for row in rows {
        let may = match (row.made, row.maker) {
            (false, _) => true,
            (true, None) => false,
            (true, Some(maker)) => match asked.get(&maker) {
                Some(may) => *may,
                None => {
                    let workspace = WorkspaceId::from_uuid(row.workspace);
                    let may = bots::may_have(conn, UserId::from_uuid(maker), workspace).await?;
                    asked.insert(maker, may);
                    may
                }
            },
        };
        if may {
            had.push(row);
        }
    }
    Ok(had)
}

/// Every installation that may get interactions from `person` in `channel` by `scope`.
pub async fn reachable(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
    scope: yapp_app_manifest::Scope,
) -> Result<Vec<Reachable>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(IN_CHANNEL)
        .bind(channel.as_uuid())
        .bind(scope.as_str())
        .bind(person.as_uuid())
        .fetch_all(&mut *conn)
        .await?;
    let rows = still_had(conn, scope, rows).await?;
    Ok(registry::readable(rows, Row::into_reachable))
}

/// `installation`, if it may get interactions from `person` in `channel` by `scope`.
pub async fn reachable_one(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
    scope: yapp_app_manifest::Scope,
    installation: InstallationId,
) -> Result<Option<Reachable>, AppError> {
    let row: Option<Row> = sqlx::query_as(ONE)
        .bind(channel.as_uuid())
        .bind(scope.as_str())
        .bind(person.as_uuid())
        .bind(installation.as_uuid())
        .fetch_optional(&mut *conn)
        .await?;
    let row = still_had(conn, scope, row.into_iter().collect())
        .await?
        .pop();
    row.map(Row::into_reachable).transpose()
}

/// Those of `reachable` whose bot may post in `channel`: where it can't answer, its commands
/// aren't offered.
pub async fn that_may_answer(
    conn: &mut PgConnection,
    channel: ChannelId,
    reachable: Vec<Reachable>,
) -> Result<Vec<Reachable>, AppError> {
    let bots: Vec<_> = reachable.iter().map(|r| (r.bot.id, channel)).collect();
    let uses = authz::uses_of_each(conn, &bots).await?;
    let may_post = |uses: &Option<ChannelUses>| uses.is_some_and(|u| u.has(ChannelUse::Post));
    let each = reachable.into_iter().zip(uses);
    Ok(each.filter(|(_, u)| may_post(u)).map(|(r, _)| r).collect())
}

/// The commands people may use in `channel`, by bot name then as each app lists them.
pub fn commands_of(reachable: &[Reachable]) -> Vec<CommandDto> {
    reachable
        .iter()
        .flat_map(|r| {
            r.manifest.commands().iter().map(|c| CommandDto {
                installation_id: r.to.installation,
                name: c.name.clone(),
                description: c.description.clone(),
                usage: c.usage_or_derived(),
                options: c.options.iter().map(option_dto).collect(),
                bot: r.bot.clone(),
            })
        })
        .collect()
}

/// An option as clients see it.
pub fn option_dto(o: &yapp_app_manifest::CommandOption) -> CommandOptionDto {
    CommandOptionDto {
        name: o.name.clone(),
        kind: o.kind.into(),
        required: o.required,
        hint: o.hint.clone(),
        choices: o.choices.clone(),
    }
}
