//! Agents (docs/plans/2026-12-29-agents-server.md, threats T142 to T147): a bot of somebody's own
//! that their AI tool speaks through. An agent is an app the server made ([`super::making`]) with a
//! row in `agents` that says whose it is.
//!
//! - **It's there while its owner may have it:** asked at each call ([`ensure_may_run`]) and, for an
//!   open connection, as soon as the owner may do less. When they leave, or are removed, banned or
//!   deleted, it's uninstalled with them ([`remove_of`]).
//! - **Of the docs** it sees the pages it was let into, while its owner does ([`crate::docs::agents`]).
//!   It changes what they say where it was let in to write and its owner may
//!   ([`crate::docs::live::change`]), and there it makes pages ([`crate::docs::agents::making`]) and
//!   adds pictures ([`crate::docs::pictures`]).
//! - **In channels** it's like any other bot for now, but for private ones: nobody adds it there
//!   ([`ensure_none`]).
//! - **What it said** it may change, where it said it, as with "Working" that turns into "Done".
//!   Such a change notifies nobody, shows as one, and counts as a message does. It can't delete any.
//! - **A tab for a job** it makes where whoever manages the channel allows it
//!   ([`super::panels::jobs`]).
//! - **While it works** it shows as typing, where it may write. No other bot does. And it says what
//!   kind of work it does for a job ([`doing`]).
//! - **All of them can be stopped** at once ([`stops`]).
//! - **With an order** its owner may choose what it does with it, and the model ([`offers`],
//!   [`orders`]).
//! - **On the bot API** it reaches what's meant for agents ([`super::bot::AgentOrBot`]) and nothing
//!   else.

pub mod doing;
pub mod http;
pub(in crate::apps) mod offers;
pub(crate) mod orders;
pub(crate) mod readers;
pub(crate) mod stops;

use std::collections::BTreeSet;

use axum::body::Body;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{
    ChannelId, DocId, InstallationId, Power, UserId, WorkspaceId, check_changes,
    has_hidden_characters,
};
use yapp_protocol::agents::{
    AgentDocDto, AgentDocResponse, AgentDocsResponse, AgentDto, AgentMay, AgentReadersDto,
    AgentsResponse, COMPUTER_LABEL_CHARS, ChangeDocRequest, ChangedDocResponse, LetAgentInRequest,
    LinkAgentRequest, MadeAgentResponse, MakeAgentRequest, MakePageRequest,
};
use yapp_protocol::docs::DocPictureDto;
use yapp_protocol::http::AuditAction;
use yapp_protocol::making::LinkCodeDto;

use crate::account;
use crate::app::AppState;
use crate::apps::bot::BotPrincipal;
use crate::apps::developers::Developer;
use crate::apps::installs::Arrival;
use crate::apps::limits::Use;
use crate::apps::live::installation_live;
use crate::apps::making::{self, manifest};
use crate::apps::registry::{self, Origin};
use crate::apps::{api, installs};
use crate::authz;
use crate::docs::agents::{self, Agent};
use crate::docs::live::{self, Writer};
use crate::docs::pictures;
use crate::error::AppError;
use crate::profiles::user_dto;
use crate::standing;
use crate::two_factor::SignInCode;
use readers::Of;

/// What an agent may ask for. The rest is for bots people start things with: commands, widgets,
/// a game's program.
const SCOPES: [Scope; 4] = [
    Scope::DocsRead,
    Scope::DocsWrite,
    Scope::MessagesRead,
    Scope::MessagesWrite,
];
/// The last part of its app's id, where its name has no letters for one.
const NAMELESS: &str = "agent";

/// An agent asked for, its own fields read before any password is tried.
struct NewAgent {
    name: String,
    scopes: Vec<Scope>,
    label: Option<String>,
    password: String,
    code: Option<String>,
}

impl NewAgent {
    fn read(req: MakeAgentRequest) -> Result<NewAgent, AppError> {
        Ok(NewAgent {
            scopes: scopes(&req.scopes)?,
            label: req.computer_label.as_deref().map(label).transpose()?,
            name: req.name,
            password: req.password,
            code: req.code,
        })
    }
}

/// `POST /v1/workspaces/{id}/agents`: an agent of `actor`'s own, let in nowhere yet, and the code
/// that links its computer. It goes on without them, so their password is asked for, and the
/// caller counted that.
async fn make(
    state: &AppState,
    actor: UserId,
    workspace: WorkspaceId,
    new: NewAgent,
) -> Result<MadeAgentResponse, AppError> {
    let NewAgent {
        name,
        scopes,
        label,
        password,
        code,
    } = new;
    let config = &state.config;
    let checked = account::check_password(&state.pool, actor, &password).await?;
    let mut tx = state.pool.begin().await?;
    // The workspace before the person, as wherever someone is moderated.
    standing::take_turn(&mut tx, actor, workspace, Power::ManageApps).await?;
    ensure_ai_tools(&mut tx, workspace).await?;
    let code = SignInCode {
        key: &config.two_factor_key,
        code: code.as_deref(),
    };
    checked.lock_with_code(&mut tx, code).await?;
    let owner = Developer::lock(&mut tx, actor).await?;
    if !owner.may_register(config.app_registration) {
        return Err(AppError::Forbidden);
    }
    // Their account may have been deleted while this waited for it.
    standing::ensure_may(&mut tx, actor, workspace, Power::ManageApps).await?;
    let name = manifest::name(&name, &owner, &config.official_bots)?;
    registry::ensure_room(&mut tx, &owner).await?;
    let ids = manifest::ids(&name, NAMELESS, &owner, &config.official_bots);
    let write = |id: &str| manifest::write_agent(id, &name, &scopes);
    let made = (Origin::Agent, Arrival::for_all(AuditAction::AgentAdded));
    let (app, installation, bot) =
        making::put_in(&mut tx, config, &owner, workspace, (ids, write), made).await?;
    sqlx::query(
        "UPDATE memberships SET only_let_in = true WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace.as_uuid())
    .bind(bot.as_uuid())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO agents (installation_id, bot_id, owner_id, computer_label) \
         VALUES ($1, $2, $3, $4)",
    )
    .bind(installation.as_uuid())
    .bind(bot.as_uuid())
    .bind(actor.as_uuid())
    .bind(label)
    .execute(&mut *tx)
    .await?;
    stops::comes_in(&mut tx, workspace, bot).await?;
    let link = making::code_for(&mut tx, &config.two_factor_key, &owner, installation).await?;
    let agent = dto(&mut tx, actor, (workspace, bot)).await?;
    tx.commit().await?;
    tracing::info!(%app, owner = %actor, "agent made");
    state.members_changed(workspace);
    Ok(MadeAgentResponse { agent, link })
}

/// `POST /v1/agents/{bot}/link`: a new code for `bot`, `actor`'s own, whose password is asked for
/// and counted as in [`make`].
async fn link(
    state: &AppState,
    actor: UserId,
    bot: UserId,
    req: &LinkAgentRequest,
) -> Result<LinkCodeDto, AppError> {
    let config = &state.config;
    let agent = find(&mut *state.pool.acquire().await?, actor, bot).await?;
    if agent.owner != actor {
        return Err(AppError::Forbidden);
    }
    let checked = account::check_password(&state.pool, actor, &req.password).await?;
    let mut tx = state.pool.begin().await?;
    let code = SignInCode {
        key: &config.two_factor_key,
        code: req.code.as_deref(),
    };
    checked.lock_with_code(&mut tx, code).await?;
    let installation: Option<Uuid> =
        sqlx::query_scalar("SELECT installation_id FROM agents WHERE bot_id = $1")
            .bind(bot.as_uuid())
            .fetch_optional(&mut *tx)
            .await?;
    let installation = InstallationId::from_uuid(installation.ok_or(AppError::NotFound)?);
    let code = making::code_of(&mut tx, &config.two_factor_key, actor, installation).await?;
    tx.commit().await?;
    Ok(code)
}

/// `owner`'s password changed or was reset, or they asked for their account to be deleted: no
/// computer has any of their agents now, and no code links one. The agents stay, and where they
/// were let in, and their owner links them anew. The caller has `owner`'s row
/// locked, which making a code and using one wait for, and has the connections looked at once it's
/// committed ([`AppState::agents_look_again`]).
///
/// With them go the unused codes for the apps the server made for them, which nobody misses. What
/// those have stays here ([`super::tokens`]).
pub(crate) async fn unlink_all_of(tx: &mut PgConnection, owner: UserId) -> Result<u64, AppError> {
    super::tokens::hold_all_of(&mut *tx, owner, None).await?;
    let mut tokens = 0;
    for gone in [
        "DELETE FROM app_link_codes c USING app_installations i, apps a \
         WHERE i.id = c.installation_id AND a.id = i.app_id AND a.made AND a.developer_id = $1",
        "DELETE FROM app_linked_computers l USING agents g \
         WHERE g.installation_id = l.installation_id AND g.owner_id = $1",
        "DELETE FROM bot_tokens t USING agents g \
         WHERE g.installation_id = t.installation_id AND g.owner_id = $1",
    ] {
        let gone = sqlx::query(gone).bind(owner.as_uuid());
        tokens = gone.execute(&mut *tx).await?.rows_affected();
    }
    Ok(tokens)
}

/// The scopes asked for, each one an agent may have.
fn scopes(asked: &[String]) -> Result<Vec<Scope>, AppError> {
    let may = |name: &String| SCOPES.into_iter().find(|s| s.as_str() == name);
    let scopes: Option<BTreeSet<Scope>> = asked.iter().map(may).collect();
    match scopes {
        Some(s) if s.contains(&Scope::DocsWrite) && !s.contains(&Scope::DocsRead) => Err(
            AppError::InvalidRequest("scopes: docs:write needs docs:read".into()),
        ),
        Some(scopes) if !scopes.is_empty() => Ok(scopes.into_iter().collect()),
        _ => Err(AppError::InvalidRequest(format!(
            "scopes: one or more of {}",
            SCOPES.map(Scope::as_str).join(", ")
        ))),
    }
}

fn label(typed: &str) -> Result<String, AppError> {
    let label = typed.trim();
    let long = label.chars().count() > COMPUTER_LABEL_CHARS;
    if label.is_empty() || long || has_hidden_characters(label) {
        return Err(AppError::InvalidRequest(format!(
            "computer_label: 1 to {COMPUTER_LABEL_CHARS} characters on one line"
        )));
    }
    Ok(label.to_owned())
}

/// The workspace has AI tools on, and does until the transaction ends.
async fn ensure_ai_tools(conn: &mut PgConnection, workspace: WorkspaceId) -> Result<(), AppError> {
    let on: Option<bool> =
        sqlx::query_scalar("SELECT ai_tools_enabled FROM workspaces WHERE id = $1 FOR SHARE")
            .bind(workspace.as_uuid())
            .fetch_optional(conn)
            .await?;
    match on {
        Some(true) => Ok(()),
        Some(false) => Err(AppError::Conflict(
            "AI tools are off in this community: an admin can turn them on in its settings",
        )),
        None => Err(AppError::NotFound),
    }
}

/// `GET /v1/workspaces/{id}/agents`, for `viewer`, a member.
async fn list(
    state: &AppState,
    viewer: UserId,
    workspace: WorkspaceId,
) -> Result<AgentsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    let member = standing::look_up(&mut conn, viewer, workspace).await?;
    member.ok_or(AppError::NotFound)?;
    Ok(AgentsResponse {
        stopped: stops::stopped(&mut conn, workspace).await?,
        agents: read(&mut conn, viewer, workspace, None).await?,
    })
}

/// `bot`, an agent in `workspace`, as `viewer` may see it.
async fn dto(
    conn: &mut PgConnection,
    viewer: UserId,
    (workspace, bot): (WorkspaceId, UserId),
) -> Result<AgentDto, AppError> {
    let mut found = read(conn, viewer, workspace, Some(bot)).await?;
    found.pop().ok_or(AppError::NotFound)
}

#[derive(FromRow)]
struct AgentRow {
    installation_id: Uuid,
    bot_id: Uuid,
    bot_username: String,
    bot_name: String,
    bot_avatar: Option<Uuid>,
    owner_id: Uuid,
    owner_username: String,
    owner_name: String,
    owner_avatar: Option<Uuid>,
    enabled: bool,
    connected: bool,
    heard_at: Option<OffsetDateTime>,
    computer_label: Option<String>,
    scopes: Vec<String>,
    stop_id: Option<Uuid>,
    asked_at: Option<OffsetDateTime>,
    answered_at: Option<OffsetDateTime>,
}

/// The agents of `workspace`, or `only` that one, oldest first, as `viewer`, who is in it, may see
/// them.
async fn read(
    conn: &mut PgConnection,
    viewer: UserId,
    workspace: WorkspaceId,
    only: Option<UserId>,
) -> Result<Vec<AgentDto>, AppError> {
    // An open connection is noted once a minute, a little late at times.
    let rows: Vec<AgentRow> = sqlx::query_as(concat!(
        "SELECT i.id AS installation_id, \
         b.id AS bot_id, b.username AS bot_username, b.display_name AS bot_name, \
         b.avatar_id AS bot_avatar, o.id AS owner_id, o.username AS owner_username, \
         o.display_name AS owner_name, o.avatar_id AS owner_avatar, i.enabled, ",
        installation_live!(),
        " AND coalesce(i.heard_at > now() - interval '2 minutes', false) AS connected, \
         i.heard_at, g.computer_label, v.scopes, s.stop_id, s.asked_at, s.answered_at \
         FROM agents g JOIN app_installations i ON i.id = g.installation_id \
         JOIN app_versions v ON v.id = i.version_id \
         JOIN apps a ON a.id = i.app_id JOIN users b ON b.id = g.bot_id \
         JOIN users o ON o.id = g.owner_id JOIN workspaces w ON w.id = i.workspace_id \
         LEFT JOIN agent_stops s ON s.bot_id = g.bot_id AND s.here \
         AND (w.agents_stop_id IS NOT NULL OR (s.answered_at IS NULL AND s.passed_at IS NULL)) \
         WHERE i.workspace_id = $1 AND ($2::uuid IS NULL OR g.bot_id = $2) \
         ORDER BY i.created_at, i.id"
    ))
    .bind(workspace.as_uuid())
    .bind(only.map(|bot| bot.as_uuid()))
    .fetch_all(&mut *conn)
    .await?;
    let mut places = agents::places(&mut *conn, viewer, workspace).await?;
    let agent = |r: AgentRow| AgentDto {
        installation_id: InstallationId::from_uuid(r.installation_id),
        bot: user_dto(r.bot_id, r.bot_username, r.bot_name, r.bot_avatar, true),
        owner: user_dto(
            r.owner_id,
            r.owner_username,
            r.owner_name,
            r.owner_avatar,
            false,
        ),
        connected: r.connected,
        heard_at: r.heard_at,
        off: !r.enabled,
        stop: (r.stop_id.zip(r.asked_at))
            .map(|(id, asked_at)| stops::how(id, asked_at, r.answered_at)),
        computer_label: (r.computer_label).filter(|_| r.owner_id == viewer.as_uuid()),
        places: places.remove(&r.bot_id).unwrap_or_default(),
        scopes: r.scopes,
        channel: None,
        ways: Vec::new(),
        models: Vec::new(),
        usual_model: None,
        quick_model: None,
        deep_model: None,
        computer: None,
    };
    let mut all: Vec<AgentDto> = rows.into_iter().map(agent).collect();
    offers::on(conn, viewer, workspace, &mut all).await?;
    Ok(all)
}

/// The agent `bot`, for `actor`. `NotFound` outside its workspace, where everyone knows of it.
async fn find(conn: &mut PgConnection, actor: UserId, bot: UserId) -> Result<Agent, AppError> {
    let row: Option<(Uuid, Uuid, String)> = sqlx::query_as(
        "SELECT i.workspace_id, g.owner_id, u.display_name FROM agents g \
         JOIN app_installations i ON i.id = g.installation_id JOIN users u ON u.id = g.bot_id \
         WHERE g.bot_id = $1",
    )
    .bind(bot.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    let (workspace, owner, name) = row.ok_or(AppError::NotFound)?;
    let workspace = WorkspaceId::from_uuid(workspace);
    let member = standing::look_up(conn, actor, workspace).await?;
    member.ok_or(AppError::NotFound)?;
    Ok(Agent {
        bot,
        name,
        owner: UserId::from_uuid(owner),
        workspace,
    })
}

/// `PUT /v1/agents/{bot}/places`: its owner, `actor`, lets `bot` read a page, or change it too.
async fn let_in(
    state: &AppState,
    actor: UserId,
    bot: UserId,
    req: &LetAgentInRequest,
) -> Result<AgentDto, AppError> {
    let writes = match req.may {
        AgentMay::Read => false,
        AgentMay::Write => true,
        AgentMay::Unknown => return Err(AppError::InvalidRequest("may: read or write".into())),
    };
    let mut tx = state.pool.begin().await?;
    let agent = find(&mut tx, actor, bot).await?;
    if agent.owner != actor {
        return Err(AppError::Forbidden);
    }
    standing::take_turn(&mut tx, actor, agent.workspace, Power::ManageApps).await?;
    ensure_ai_tools(&mut tx, agent.workspace).await?;
    agents::let_in(&mut tx, &agent, req.doc_id, writes).await?;
    let now = dto(&mut tx, actor, (agent.workspace, bot)).await?;
    // Said rather than let in to read alone, which would look the same until it writes.
    if writes && !now.scopes.iter().any(|s| s == Scope::DocsWrite.as_str()) {
        return Err(AppError::Conflict(
            "this agent was made without the right to write in docs, and can't get it later: make \
             a new one, and let that in",
        ));
    }
    tx.commit().await?;
    Ok(now)
}

/// `DELETE /v1/agents/{bot}/places/docs/{doc}`, by `actor`.
async fn take_out(
    state: &AppState,
    actor: UserId,
    bot: UserId,
    doc: DocId,
) -> Result<AgentDto, AppError> {
    let mut tx = state.pool.begin().await?;
    let agent = find(&mut tx, actor, bot).await?;
    agents::take_out(&mut tx, actor, &agent, doc).await?;
    let now = dto(&mut tx, actor, (agent.workspace, bot)).await?;
    tx.commit().await?;
    Ok(now)
}

/// An agent of `owner`'s may run in `workspace` now: they're in it and may manage its apps, they
/// haven't asked for their account to be deleted, and it has AI tools on. `AppDisabled` otherwise,
/// without saying why. It works again once all of that holds again.
pub(super) async fn ensure_may_run(
    state: &AppState,
    owner: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    let mut conn = state.pool.acquire().await?;
    ensure_may_run_on(state, &mut conn, owner, workspace).await
}

/// [`ensure_may_run`], asked on `conn`: in a transaction of its caller's. It locks nothing.
pub(crate) async fn ensure_may_run_on(
    state: &AppState,
    conn: &mut PgConnection,
    owner: UserId,
    workspace: WorkspaceId,
) -> Result<(), AppError> {
    if !state.config.agents() {
        return Err(AppError::AppDisabled);
    }
    let on: Option<bool> =
        sqlx::query_scalar("SELECT ai_tools_enabled FROM workspaces WHERE id = $1")
            .bind(workspace.as_uuid())
            .fetch_optional(&mut *conn)
            .await?;
    if on != Some(true) {
        return Err(AppError::AppDisabled);
    }
    let owner = Developer::read(&mut *conn, owner, false).await?;
    // Asked for, and waiting: signing in takes it back.
    let leaving: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account_deletions WHERE user_id = $1)")
            .bind(owner.id.as_uuid())
            .fetch_one(&mut *conn)
            .await?;
    if owner.barred || leaving {
        return Err(AppError::AppDisabled);
    }
    match standing::ensure_may(&mut *conn, owner.id, workspace, Power::ManageApps).await {
        Ok(_) => Ok(()),
        Err(e @ AppError::Internal(_)) => Err(e),
        Err(_) => Err(AppError::AppDisabled),
    }
}

/// None of `people` is an agent, which gets nothing by name or role: its owner lets it in.
pub(crate) async fn ensure_none(conn: &mut PgConnection, people: &[Uuid]) -> Result<(), AppError> {
    let found: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM agents WHERE bot_id = ANY($1))")
            .bind(people)
            .fetch_one(conn)
            .await?;
    match found {
        true => Err(AppError::Conflict(
            "an agent only gets in where its owner lets it in",
        )),
        false => Ok(()),
    }
}

/// `owner` goes from `workspace`, by `actor`: so do their agents there.
pub(crate) async fn remove_of(
    tx: &mut PgConnection,
    actor: UserId,
    workspace: WorkspaceId,
    owner: UserId,
) -> Result<(), AppError> {
    let theirs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT g.installation_id FROM agents g JOIN app_installations i \
         ON i.id = g.installation_id WHERE g.owner_id = $1 AND i.workspace_id = $2 \
         ORDER BY g.installation_id",
    )
    .bind(owner.as_uuid())
    .bind(workspace.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    for installation in theirs {
        let installation = InstallationId::from_uuid(installation);
        let app = registry::lock_app_of(&mut *tx, installation).await?;
        installs::take_away(&mut *tx, actor, installation, &app).await?;
    }
    Ok(())
}

/// The bot API's order for the agents' own routes: its limits, that it's an agent, then its scope.
/// To any other bot there are no docs.
fn ensure_docs(state: &AppState, bot: &BotPrincipal, what: Use) -> Result<(), AppError> {
    api::count(state, bot, what)?;
    if bot.owner.is_none() {
        return Err(AppError::NotFound);
    }
    api::require(bot, Scope::DocsRead)
}

/// [`ensure_docs`] for one that writes there: who that is.
fn ensure_writes(state: &AppState, bot: &BotPrincipal, what: Use) -> Result<Writer, AppError> {
    ensure_docs(state, bot, what)?;
    api::require(bot, Scope::DocsWrite)?;
    writer(bot)
}

fn writer(bot: &BotPrincipal) -> Result<Writer, AppError> {
    Ok(Writer {
        bot: bot.user.id,
        username: bot.user.username.clone(),
        installation: bot.installation,
        workspace: bot.workspace,
        owner: bot.owner.as_ref().ok_or(AppError::NotFound)?.id,
        token: bot.token.clone(),
    })
}

/// Hold what lets the agent `bot` say anything until `tx` ends ([`Writer::hold`]). Whose it is.
pub(super) async fn hold(
    state: &AppState,
    tx: &mut PgConnection,
    bot: &BotPrincipal,
) -> Result<Owned, AppError> {
    stops::ensure_on(&mut *tx, bot.workspace).await?;
    hold_even_stopped(state, tx, bot).await
}

/// [`hold`], also while the workspace's agents are stopped.
pub(super) async fn hold_even_stopped(
    state: &AppState,
    tx: &mut PgConnection,
    bot: &BotPrincipal,
) -> Result<Owned, AppError> {
    writer(bot)?.hold_even_stopped(state, tx).await?;
    let owner = bot.owner.as_ref().ok_or(AppError::NotFound)?;
    Ok(Owned {
        id: owner.id,
        name: owner.display_name.clone(),
    })
}

/// The owner of an agent, as people read of them.
pub(super) struct Owned {
    pub(super) id: UserId,
    pub(super) name: String,
}

/// `GET /v1/bot/docs`.
async fn docs(state: &AppState, bot: &BotPrincipal) -> Result<AgentDocsResponse, AppError> {
    ensure_docs(state, bot, Use::Read)?;
    agents::list(state, bot.user.id, bot.workspace).await
}

/// `GET /v1/bot/docs/{id}`.
async fn page(
    state: &AppState,
    bot: &BotPrincipal,
    doc: DocId,
) -> Result<AgentDocResponse, AppError> {
    ensure_docs(state, bot, Use::Read)?;
    agents::page(state, bot.user.id, doc).await
}

/// `GET /v1/bot/docs/{id}/readers`.
async fn page_readers(
    state: &AppState,
    bot: &BotPrincipal,
    doc: DocId,
) -> Result<AgentReadersDto, AppError> {
    ensure_docs(state, bot, Use::Read)?;
    let (readers, above) = agents::readers(state, bot.user.id, doc).await?;
    let told = readers.told(state, bot.user.id, Of::Page(doc)).await?;
    Ok(AgentReadersDto { above, ..told })
}

/// `GET /v1/bot/channels/{id}/readers`.
async fn channel_readers(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
) -> Result<AgentReadersDto, AppError> {
    api::count(state, bot, Use::Read)?;
    if bot.owner.is_none() {
        return Err(AppError::NotFound);
    }
    api::require(bot, Scope::MessagesRead)?;
    let mut conn = state.pool.acquire().await?;
    api::may_read(&mut conn, bot, channel).await?;
    let readers = authz::people_who_read(&mut conn, channel).await?;
    drop(conn);
    readers.told(state, bot.user.id, Of::Channel(channel)).await
}

/// `POST /v1/bot/docs/{id}/edits`: one more change, whatever becomes of it.
async fn change(
    state: &AppState,
    bot: &BotPrincipal,
    doc: DocId,
    req: &ChangeDocRequest,
) -> Result<ChangedDocResponse, AppError> {
    let checked = check_changes(&req.changes);
    let puts = checked.as_ref().map_or(0, |bytes| *bytes);
    let puts = u32::try_from(puts).unwrap_or(u32::MAX);
    let writer = ensure_writes(state, bot, Use::DocChange(puts))?;
    checked.map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    let number = live::change(state, &writer, doc, req).await?;
    Ok(ChangedDocResponse { number })
}

/// `POST /v1/bot/docs`: one more page, whatever becomes of it.
async fn make_page(
    state: &AppState,
    bot: &BotPrincipal,
    req: &MakePageRequest,
) -> Result<AgentDocDto, AppError> {
    let puts = u32::try_from(req.text.len()).unwrap_or(u32::MAX);
    let writer = ensure_writes(state, bot, Use::NewPage(puts))?;
    agents::making::make(state, &writer, req).await
}

/// `POST /v1/bot/docs/{id}/pictures`: one more picture, whatever becomes of it.
async fn add_picture(
    state: &AppState,
    bot: &BotPrincipal,
    doc: DocId,
    body: Body,
) -> Result<DocPictureDto, AppError> {
    let writer = ensure_writes(state, bot, Use::DocPicture)?;
    pictures::add(state, pictures::By::Agent(writer), doc, body).await
}
