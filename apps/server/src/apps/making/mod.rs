//! Make your own (docs/plans/2026-12-23-app-panels.md, section 7, threat T121): the server makes
//! an app with one panel for someone who has no manifest, and a code links the computer that
//! runs it.
//!
//! A code is a bot's token by another door. So it's made and traded under the rules for a new
//! token ([`installs::may_have_token`]), asked again when it's used, by whoever holds it: then
//! the maker may have lost what they had. It works once, for [`GOOD_FOR`]; there's one for each
//! app; and only a keyed fingerprint of it is kept.
//!
//! A bot that answers its own command is made the same way ([`bots`]).

pub(super) mod bots;
mod code;
pub mod http;
pub(super) mod manifest;

use std::time::{Duration, Instant};

use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::{Manifest, Scope};
use yapp_domain::{
    AppId, ChannelId, GameId, InstallationId, Power, UserId, WorkspaceId, has_hidden_characters,
};
use yapp_protocol::apps::InstallationDto;
use yapp_protocol::http::AuditAction;
use yapp_protocol::making::{
    AppLinkDto, COMPUTER_CHARS, LinkCodeDto, LinkedComputerDto, MadePanelResponse, MadeWhereDto,
    MakePanelRequest, TradeCodeRequest, TradeCodeResponse,
};
use yapp_protocol::panels::{AddPanelRequest, PanelState};

use self::code::Code;
use crate::account::Proven;
use crate::app::{AppState, Config};
use crate::apps::developers::{self, Action, Developer};
use crate::apps::installs::{self, Arrival, Given};
use crate::apps::panels::{self, Whose};
use crate::apps::registry::{self, Origin};
use crate::authz::{self, readable_predicate};
use crate::channel_access::reach::Moved;
use crate::channel_members;
use crate::error::AppError;
use crate::games::programs::games_of;
use crate::standing;
use crate::two_factor::Key;

/// How long a code works.
const GOOD_FOR: Duration = Duration::from_secs(10 * 60);
/// Tries at a free manifest id ([`manifest::ids`]) before giving up.
const ID_ATTEMPTS: usize = 20;

/// `POST /v1/channels/{id}/panels/make`: an app with one panel, which `actor` tries in
/// `channel`, and a code that links a computer to it. All of it, or nothing.
async fn make(
    state: &AppState,
    proven: &Proven,
    channel: ChannelId,
    req: &MakePanelRequest,
) -> Result<MadePanelResponse, AppError> {
    let actor = proven.user();
    let config = &state.config;
    // The hub won't let what's gained below undo a loss of access after this.
    let as_of = Instant::now();
    let mut tx = state.pool.begin().await?;
    let (workspace, maker) = turn(&mut tx, config, proven, channel).await?;
    // People read both, so both follow the rules for an app's name.
    let read = |typed: &str| manifest::name(typed, &maker, &config.official_bots);
    let tab = read(&req.name)?;
    let name = read(req.bot.as_deref().unwrap_or(&req.name))?;
    registry::ensure_room(&mut tx, &maker).await?;

    let ids = manifest::ids(&name, manifest::PANEL, &maker, &config.official_bots);
    let write = |id: &str| manifest::write(id, &name, &tab, req.writes);
    let made = (Origin::Made, Arrival::for_all(AuditAction::AppInstalled));
    let (app, installation, bot) =
        put_in(&mut tx, config, &maker, workspace, (ids, write), made).await?;
    let let_in = let_in(&mut tx, actor, channel, bot).await?;
    let panel = AddPanelRequest {
        installation_id: installation,
        panel_id: manifest::PANEL.to_owned(),
        state: PanelState::Trying,
    };
    let placed = panels::put_in(&mut tx, actor, channel, &panel).await?;
    let link = code_for(&mut tx, &config.two_factor_key, &maker, installation).await?;
    tx.commit().await?;
    tracing::info!(%app, developer = %actor, "app made");

    state.members_changed(workspace);
    if let_in {
        was_let_in(state, channel, bot, as_of).await;
    }
    panels::put(state, placed);
    Ok(MadePanelResponse {
        installation_id: installation,
        panel_id: panel.panel_id,
        link,
    })
}

/// Whoever is `proven` may have the server make an app and put it where `channel` is: they may do
/// both. The workspace, and them, locked.
async fn turn(
    tx: &mut PgConnection,
    config: &Config,
    proven: &Proven,
    channel: ChannelId,
) -> Result<(WorkspaceId, Developer), AppError> {
    let actor = proven.user();
    // The workspace before the person, as wherever someone is moderated.
    let workspace = panels::turn(tx, actor, channel).await?;
    proven.lock(tx, &config.two_factor_key).await?;
    standing::ensure_may(tx, actor, workspace, Power::ManageApps).await?;
    let maker = Developer::lock(tx, actor).await?;
    match maker.may_register(config.app_registration) {
        true => Ok((workspace, maker)),
        false => Err(AppError::Forbidden),
    }
}

/// Let `bot` into `channel` if it can't read there. Whether that was needed.
async fn let_in(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    bot: UserId,
) -> Result<bool, AppError> {
    let needed = !authz::can_read(tx, bot, channel).await?;
    if needed {
        channel_members::add_in(tx, actor, channel, bot).await?;
    }
    Ok(needed)
}

/// Say that [`let_in`] did, once it's stored. Nothing lost after `as_of` comes back by it.
async fn was_let_in(state: &AppState, channel: ChannelId, bot: UserId, as_of: Instant) {
    state.access_grew(&[bot], &[channel], as_of);
    let moved = Moved::in_one(channel, vec![bot], Vec::new());
    moved.for_the_others(state).await;
}

/// Register an app the server makes for `maker`, who is locked and may have one more, and put it
/// in `workspace`. Under the first of `ids` that's free, with the manifest `write` has for it.
pub(super) async fn put_in(
    tx: &mut PgConnection,
    config: &Config,
    maker: &Developer,
    workspace: WorkspaceId,
    (ids, write): (
        impl Iterator<Item = String>,
        impl Fn(&str) -> Result<Manifest, AppError>,
    ),
    (origin, arrival): (Origin, Arrival),
) -> Result<(AppId, InstallationId, UserId), AppError> {
    for id in ids.take(ID_ATTEMPTS) {
        let manifest = write(&id)?;
        let key = &config.two_factor_key;
        // Its webhook secret stays here: a made app is told of things over its connection.
        let app = registry::enroll(&mut *tx, key, maker, &manifest, origin).await?;
        let Some((app, _secret)) = app else {
            continue;
        };
        let latest = installs::latest_version(&mut *tx, app).await?;
        let by = maker.id;
        let (installation, bot) =
            installs::place(tx, by, workspace, app, &latest, &manifest, arrival).await?;
        return Ok((app, installation, bot));
    }
    Err(AppError::AppIdTaken)
}

/// A code for `installation`, in place of the one before. `maker` is locked and may have one.
pub(super) async fn code_for(
    tx: &mut PgConnection,
    key: &Key,
    maker: &Developer,
    installation: InstallationId,
) -> Result<LinkCodeDto, AppError> {
    developers::within_limit(tx, maker.id, Action::LinkCode, None).await?;
    developers::record(tx, maker.id, Action::LinkCode, None).await?;
    let code = Code::random()?;
    let runs_out_at = sqlx::query_scalar(
        "INSERT INTO app_link_codes (installation_id, code_hash, runs_out_at) \
         VALUES ($1, $2, now() + make_interval(secs => $3)) \
         ON CONFLICT (installation_id) DO UPDATE \
         SET code_hash = excluded.code_hash, runs_out_at = excluded.runs_out_at \
         RETURNING runs_out_at",
    )
    .bind(installation.as_uuid())
    .bind(code.fingerprint(key))
    .bind(GOOD_FOR.as_secs_f64())
    .fetch_one(tx)
    .await?;
    Ok(LinkCodeDto {
        code: code.shown(),
        runs_out_at,
    })
}

/// `POST /v1/installations/{id}/link`: a new code for the app `actor` made. The computer that's
/// linked goes on until the code is used.
async fn new_code(
    state: &AppState,
    proven: &Proven,
    installation: InstallationId,
) -> Result<LinkCodeDto, AppError> {
    let actor = proven.user();
    let mut tx = state.pool.begin().await?;
    proven.lock(&mut tx, &state.config.two_factor_key).await?;
    if ensure_made_by(&mut tx, actor, installation).await? {
        return Err(AppError::Conflict(
            "a code for an agent asks for your password: make it with the agent",
        ));
    }
    let code = code_of(&mut tx, &state.config.two_factor_key, actor, installation).await?;
    tx.commit().await?;
    Ok(code)
}

/// A new code for `installation`, which is `maker`'s, as long as they may still have its token.
pub(super) async fn code_of(
    tx: &mut PgConnection,
    key: &Key,
    maker: UserId,
    installation: InstallationId,
) -> Result<LinkCodeDto, AppError> {
    let maker = Developer::lock(&mut *tx, maker).await?;
    if maker.barred {
        return Err(AppError::Forbidden);
    }
    installs::may_have_token(&mut *tx, maker.id, installation).await?;
    code_for(tx, key, &maker, installation).await
}

/// `NotFound` unless the server made `installation`'s app for `person`. Whether it's an agent.
async fn ensure_made_by(
    conn: &mut PgConnection,
    person: UserId,
    installation: InstallationId,
) -> Result<bool, AppError> {
    let found: Option<bool> = sqlx::query_scalar(
        "SELECT a.agent FROM app_installations i JOIN apps a ON a.id = i.app_id \
         WHERE i.id = $1 AND a.made AND a.developer_id = $2",
    )
    .bind(installation.as_uuid())
    .bind(person.as_uuid())
    .fetch_optional(conn)
    .await?;
    found.ok_or(AppError::NotFound)
}

/// `GET /v1/installations/{id}/link`: how linking a computer is going, for the app's maker. The
/// computer's name often holds a person's, so nobody else gets it.
async fn link(
    state: &AppState,
    actor: UserId,
    installation: InstallationId,
) -> Result<AppLinkDto, AppError> {
    #[derive(FromRow)]
    struct Link {
        code_runs_out_at: Option<OffsetDateTime>,
        computer: Option<String>,
        linked_at: Option<OffsetDateTime>,
        sent_a_page: bool,
    }
    let mut conn = state.pool.acquire().await?;
    ensure_made_by(&mut conn, actor, installation).await?;
    let link: Link = sqlx::query_as(
        "SELECT (SELECT c.runs_out_at FROM app_link_codes c \
                 WHERE c.installation_id = i.id AND c.runs_out_at > now()) AS code_runs_out_at, \
         l.computer, l.linked_at, \
         EXISTS (SELECT 1 FROM app_panels p \
                 WHERE p.installation_id = i.id AND p.sent_at >= l.linked_at) AS sent_a_page \
         FROM app_installations i LEFT JOIN app_linked_computers l ON l.installation_id = i.id \
         WHERE i.id = $1",
    )
    .bind(installation.as_uuid())
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(AppError::NotFound)?;
    let panel: Option<(Uuid, String)> = sqlx::query_as(concat!(
        "SELECT p.channel_id, p.panel_id FROM app_panels p JOIN channels c ON c.id = p.channel_id \
         WHERE p.installation_id = $1 AND ",
        readable_predicate!("$2"),
        " ORDER BY p.added_at LIMIT 1"
    ))
    .bind(installation.as_uuid())
    .bind(actor.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let computer = link.computer.zip(link.linked_at);
    Ok(AppLinkDto {
        code_runs_out_at: link.code_runs_out_at,
        computer: computer.map(|(name, linked_at)| LinkedComputerDto {
            name,
            linked_at,
            sent_a_page: link.sent_a_page,
        }),
        panel: panel.map(|(channel, panel_id)| MadeWhereDto {
            channel_id: ChannelId::from_uuid(channel),
            panel_id,
        }),
    })
}

/// `POST /v1/app-links`: the token of the bot `req.code` is for, for whoever has the code, and
/// who made it. One
/// answer for every code that gives nothing.
async fn trade(state: &AppState, req: &TradeCodeRequest) -> Result<TradeCodeResponse, AppError> {
    let computer = req.computer.trim();
    let long = computer.chars().count() > COMPUTER_CHARS;
    if computer.is_empty() || long || has_hidden_characters(computer) {
        return Err(AppError::InvalidRequest(format!(
            "computer: 1 to {COMPUTER_CHARS} characters on one line"
        )));
    }
    let code = Code::parse(&req.code).ok_or(AppError::InvalidLinkCode)?;
    let (installation, maker, given) =
        use_code(state, &code, computer)
            .await
            .map_err(|e| match e {
                AppError::Internal(_) => e,
                _ => AppError::InvalidLinkCode,
            })?;
    tracing::info!(%installation, "computer linked to a made app");
    if let Some(workspace) = given.another_holder {
        state.members_changed(workspace);
    }
    super::changed(state, Whose::Installation(installation)).await;
    Ok(TradeCodeResponse {
        token: given.token,
        installation_id: installation,
        name: given.name,
        maker,
    })
}

async fn use_code(
    state: &AppState,
    code: &Code,
    computer: &str,
) -> Result<(InstallationId, UserId, Given), AppError> {
    let hash = code.fingerprint(&state.config.two_factor_key);
    let mut tx = state.pool.begin().await?;
    let found: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT i.id, a.developer_id FROM app_link_codes c \
         JOIN app_installations i ON i.id = c.installation_id JOIN apps a ON a.id = i.app_id \
         WHERE c.code_hash = $1 AND c.runs_out_at > now() AND a.made \
         AND a.developer_id IS NOT NULL",
    )
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    let (installation, maker) = found.ok_or(AppError::InvalidLinkCode)?;
    let (installation, maker) = (
        InstallationId::from_uuid(installation),
        UserId::from_uuid(maker),
    );
    // The maker, then the installation, as where a code is made. Then it's looked at again: of
    // two who use it at once, the second finds it gone.
    if Developer::lock(&mut tx, maker).await?.barred {
        return Err(AppError::Forbidden);
    }
    installs::may_have_token(&mut tx, maker, installation).await?;
    let still: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM app_link_codes \
         WHERE installation_id = $1 AND code_hash = $2 AND runs_out_at > clock_timestamp()",
    )
    .bind(installation.as_uuid())
    .bind(&hash)
    .fetch_optional(&mut *tx)
    .await?;
    still.ok_or(AppError::InvalidLinkCode)?;
    let given = installs::give_token(&mut tx, maker, installation, AuditAction::AppLinked).await?;
    sqlx::query(
        "INSERT INTO app_linked_computers (installation_id, computer, linked_at) \
         VALUES ($1, $2, now())",
    )
    .bind(installation.as_uuid())
    .bind(computer)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((installation, maker, given))
}

/// What a made app can be let do once it's there.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Lets {
    /// Write messages in the chat.
    Write,
    /// Be the program of the games that name it, which whoever says so was shown.
    RunItsGames(Vec<GameId>),
}

/// `POST /v1/installations/{id}/writes` and `/games`: a made app's bot may do that from now on.
/// `actor` manages the workspace's apps: it's for them to approve, not the maker alone,
/// as long as no other workspace has the app.
async fn let_it(
    state: &AppState,
    actor: UserId,
    installation: InstallationId,
    lets: Lets,
) -> Result<InstallationDto, AppError> {
    let mut tx = state.pool.begin().await?;
    let app = registry::lock_app_of(&mut tx, installation).await?;
    let row = installs::managed(&mut tx, actor, installation).await?;
    if app.agent {
        return Err(AppError::Conflict(
            "where an agent writes is for its owner to say, a channel at a time",
        ));
    }
    if !app.made {
        return Err(AppError::Conflict(
            "what this app may do is for its developer to ask for",
        ));
    }
    if app.killed {
        return Err(AppError::AppKilled);
    }
    // It would ask the same of every workspace that has it.
    if app.developer != Some(actor) && installed_elsewhere(&mut tx, app.id, installation).await? {
        return Err(AppError::Conflict(
            "other workspaces have this app too, so only whoever made it can have it ask to \
             do more",
        ));
    }
    let scope = match lets {
        Lets::Write => Scope::MessagesWrite,
        Lets::RunItsGames(mut shown) => {
            // None can name it meanwhile: that waits for the app, which is locked.
            let games = games_of(&mut *tx, app.id).await?;
            if games.is_empty() {
                return Err(AppError::Conflict(
                    "no game here names this app as its program",
                ));
            }
            shown.sort_unstable();
            if shown != games {
                return Err(AppError::Conflict(
                    "other games name this app as their program by now: look again at which",
                ));
            }
            Scope::Games
        }
    };
    let latest = installs::latest_version(&mut tx, app.id).await?;
    if latest.id != row.version_id {
        return Err(AppError::Conflict(
            "a new version of this app is waiting: look at that first",
        ));
    }
    let now = registry::stored(&row.manifest)?;
    if let Some(next) = manifest::with_scope(&now, scope)? {
        let ordinal = latest.ordinal + 1;
        let version = registry::insert_version(&mut tx, app.id, ordinal, &next).await?;
        installs::move_approved(&mut tx, actor, installation, &row, version, &next).await?;
        // Wherever else it is, someone there decides.
        installs::offer_version(&mut tx, app.id, version, &next).await?;
    }
    tx.commit().await?;
    installs::installation_dto(&state.pool, installation).await
}

/// Whether a workspace has `app` besides the one `installation` is in.
async fn installed_elsewhere(
    db: &mut PgConnection,
    app: AppId,
    installation: InstallationId,
) -> Result<bool, AppError> {
    let elsewhere = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM app_installations WHERE app_id = $1 AND id <> $2)",
    )
    .bind(app.as_uuid())
    .bind(installation.as_uuid());
    Ok(elsewhere.fetch_one(db).await?)
}
