//! A bot that answers (#1079): the server makes an app with one command for someone who has no
//! manifest, and a program on their computer answers it.
//!
//! - **It gets what's written to its command and nothing else.** It has the scope `commands`, and
//!   `messages:write` if they said that its answers may be for everyone. It can't read the chat.
//! - **It's its maker's alone at first.** Nobody else finds its command
//!   ([`super::super::commands`]), sees it among the apps ([`super::super::directory`]) or the
//!   members, or gets an answer of it, and it can't write in a channel by itself. Whoever manages
//!   apps sees that it's there, by its name, in their list and in the audit log.
//! - **Then they let everyone use it** ([`open`]), which is in the audit log. There's no way back:
//!   it can be switched off or removed.
//! - **It answers while its maker may have it here** ([`may_have`]), asked at every use, again
//!   before a use that waited is sent, and at whatever the bot says ([`ensure_had`]).

use std::time::Instant;

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{ChannelId, InstallationId, Power, UserId, WorkspaceId, command_name};
use yapp_protocol::http::AuditAction;
use yapp_protocol::making::{MadeBotDto, MadeBotResponse, MakeBotRequest};

use super::{code_for, ensure_made_by, let_in, manifest, put_in, turn, was_let_in};
use crate::account::Proven;
use crate::app::AppState;
use crate::apps::bot::BotPrincipal;
use crate::apps::developers::Developer;
use crate::apps::installs::{self, Arrival};
use crate::apps::outbox;
use crate::apps::panels::Whose;
use crate::apps::registry::{self, Origin};
use crate::error::AppError;
use crate::{moderation, standing};

/// What an id ends with if the bot's name has no letters for one.
const NAMELESS: &str = "bot";

/// Whether `maker` may still have the bots they made in `workspace`: what making one there takes.
/// It locks nothing.
pub(in crate::apps) async fn may_have(
    conn: &mut PgConnection,
    maker: UserId,
    workspace: WorkspaceId,
) -> Result<bool, AppError> {
    let asked = async {
        if Developer::read(conn, maker, false).await?.barred {
            return Err(AppError::Forbidden);
        }
        standing::ensure_may(conn, maker, workspace, Power::ManageApps).await
    };
    match asked.await {
        Ok(_) => Ok(true),
        Err(e @ AppError::Internal(_)) => Err(e),
        Err(_) => Ok(false),
    }
}

/// `bot` may still say something: any may but one the server made with a command, whose maker may
/// no longer have it where it is.
pub(in crate::apps) async fn ensure_had(
    conn: &mut PgConnection,
    bot: &BotPrincipal,
) -> Result<(), AppError> {
    if !bot.made || !bot.scopes.contains(&Scope::Commands) {
        return Ok(());
    }
    match bot.maker {
        Some(maker) if may_have(conn, maker, bot.workspace).await? => Ok(()),
        _ => Err(AppError::Forbidden),
    }
}

/// Whether the use `id` of a command may still go to its bot, as [`ensure_had`] has it.
pub(in crate::apps) async fn may_be_asked(pool: &PgPool, id: Uuid) -> anyhow::Result<bool> {
    let mut conn = pool.acquire().await?;
    let made: Option<(Option<Uuid>, Uuid)> = sqlx::query_as(
        "SELECT a.developer_id, i.workspace_id FROM app_interactions x \
         JOIN app_installations i ON i.id = x.installation_id JOIN apps a ON a.id = i.app_id \
         WHERE x.id = $1 AND x.scope = 'commands' AND a.made AND NOT a.agent",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    match made {
        None => Ok(true),
        Some((None, _)) => Ok(false),
        Some((Some(maker), workspace)) => {
            let (maker, workspace) = (UserId::from_uuid(maker), WorkspaceId::from_uuid(workspace));
            Ok(may_have(&mut conn, maker, workspace).await?)
        }
    }
}

/// `POST /v1/channels/{id}/bots/make`: a bot that whoever is `proven` alone can use, in
/// `channel` and wherever
/// else it reads, and a code that links a computer to it. All of it, or nothing.
pub(super) async fn make(
    state: &AppState,
    proven: &Proven,
    channel: ChannelId,
    req: &MakeBotRequest,
) -> Result<MadeBotResponse, AppError> {
    let actor = proven.user();
    let config = &state.config;
    // The hub won't let what's gained below undo a loss of access after this.
    let as_of = Instant::now();
    let mut tx = state.pool.begin().await?;
    let (workspace, maker) = turn(&mut tx, config, proven, channel).await?;
    let name = manifest::name(&req.name, &maker, &config.official_bots)?;
    let command = match &req.command {
        Some(command) => command.clone(),
        None => command_name(&name).ok_or_else(|| {
            AppError::InvalidRequest("command: say what people type, such as `plants`".to_owned())
        })?,
    };
    if !yapp_app_manifest::is_name(&command) {
        return Err(AppError::InvalidRequest(
            "command: 1 to 32 small letters, digits, `-` and `_`".to_owned(),
        ));
    }
    registry::ensure_room(&mut tx, &maker).await?;

    let ids = manifest::ids(&name, NAMELESS, &maker, &config.official_bots);
    let write = |id: &str| manifest::write_bot(id, &name, &command, req.writes);
    let arrival = Arrival {
        installed: AuditAction::AppInstalled,
        trying: true,
    };
    let made = (Origin::Made, arrival);
    let (app, installation, bot) =
        put_in(&mut tx, config, &maker, workspace, (ids, write), made).await?;
    let let_in = let_in(&mut tx, actor, channel, bot).await?;
    let link = code_for(&mut tx, &config.two_factor_key, &maker, installation).await?;
    tx.commit().await?;
    tracing::info!(%app, developer = %actor, "bot made");

    state.members_changed(workspace);
    if let_in {
        was_let_in(state, channel, bot, as_of).await;
    }
    Ok(MadeBotResponse {
        installation_id: installation,
        command,
        link,
    })
}

/// `GET /v1/installations/{id}/bot`: how a made bot is, for its maker. `NotFound` for anyone else,
/// and for an app without a command.
pub(super) async fn look(
    state: &AppState,
    actor: UserId,
    installation: InstallationId,
) -> Result<MadeBotDto, AppError> {
    #[derive(FromRow)]
    struct Bot {
        trying: bool,
        heard_at: Option<OffsetDateTime>,
        manifest: String,
    }
    let mut conn = state.pool.acquire().await?;
    ensure_made_by(&mut conn, actor, installation).await?;
    let bot: Option<Bot> = sqlx::query_as(
        "SELECT i.trying, i.heard_at, v.manifest FROM app_installations i \
         JOIN app_versions v ON v.id = i.version_id WHERE i.id = $1",
    )
    .bind(installation.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let bot = bot.ok_or(AppError::NotFound)?;
    let manifest = registry::shown(&bot.manifest)?;
    let command = manifest.commands().first().ok_or(AppError::NotFound)?;
    Ok(MadeBotDto {
        command: command.name.clone(),
        trying: bot.trying,
        heard_at: bot.heard_at,
    })
}

/// `POST /v1/installations/{id}/open`: from now on everyone in the workspace can use the bot, where
/// they may use commands. Its maker alone says so, while they may have it. Said again, it changes
/// nothing.
pub(super) async fn open(
    state: &AppState,
    actor: UserId,
    installation: InstallationId,
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    ensure_made_by(&mut tx, actor, installation).await?;
    // The maker, then the installation, as where a code is made and used.
    if Developer::lock(&mut tx, actor).await?.barred {
        return Err(AppError::Forbidden);
    }
    let row = installs::managed(&mut tx, actor, installation).await?;
    if !row.trying {
        return Ok(());
    }
    if !row.live {
        return Err(AppError::Conflict(
            "this bot is switched off: switch it on first, then let everyone use it",
        ));
    }
    sqlx::query("UPDATE app_installations SET trying = false WHERE id = $1")
        .bind(installation.as_uuid())
        .execute(&mut *tx)
        .await?;
    let workspace = WorkspaceId::from_uuid(row.workspace_id);
    let bot = UserId::from_uuid(row.bot_id);
    outbox::member_joined(&mut tx, workspace, bot).await?;
    let (did, name) = (AuditAction::AppEnabled, row.audit_name());
    moderation::record(&mut tx, workspace, actor, did, Some(bot), &name).await?;
    tx.commit().await?;
    tracing::info!(%installation, "a made bot is for everyone now");
    state.events_queued();
    state.members_changed(workspace);
    super::super::changed(state, Whose::Installation(installation)).await;
    Ok(())
}
