//! Panels on the server (`panels.v1`, docs/plans/2026-12-23-app-panels.md): a person puts a
//! panel of an installed app in a channel, its bot sends the page, and people read it.
//!
//! - **Who may add, show and take one out**: someone who may manage channels, asked again
//!   once it's their turn ([`turn`]). A panel can be tried first: only the one trying it sees
//!   its page, and they may always take it out.
//! - **Who sees a page, and may press its buttons**: whoever reads the channel, while the
//!   app runs, is approved for `widgets`, still declares the panel, and its bot reads the
//!   channel ([`Placed::open_to`]). To anyone else it isn't there.
//! - **Who may send a page**: the bot, where a person added the panel and its bot reads the
//!   channel. It needn't be allowed to post there: a panel says nothing to anyone.
//!
//! - **An agent's tab** for a job is one too, which nobody adds: [`jobs`].
//! - **Lines that come live** are apart from the page, and never stored: [`live_lines`].
//! - **What open apps are told**: [`telling`]; to whom, of a new page: [`lookers`]; a crowd a
//!   few at a time: [`rounds`]; and since when one is quiet: [`quiet`].
//!
//! A page's `rev` is the time it changed, or one more than before ([`next_rev`]), so none comes
//! back, also when a page is cleared or its panel is added again.

mod live_lines;
mod lookers;
mod quiet;
mod rounds;
mod telling;
mod watched;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_content::page::{self, Live, Page};
use yapp_app_content::tree::{Named, has_button, has_row_button, name};
use yapp_app_manifest::{Manifest, Scope, WidgetSlot};
use yapp_domain::{
    AppId, ChannelId, GamePlayerId, InstallationId, Power, SessionId, UserId, WorkspaceId,
};
use yapp_protocol::agent_tabs::PanelJobDto;
use yapp_protocol::events::Event;
use yapp_protocol::http::{AuditAction, UserDto};
use yapp_protocol::panels::{
    AddPanelRequest, AvailablePanelDto, AvailablePanelsResponse, BotPanelDto, BotPanelsResponse,
    ChangePanelRequest, ClearPanelResponse, PanelAnswer, PanelDto, PanelGone, PanelState,
    PanelsResponse, SetPanelResponse,
};
use yapp_protocol::widgets::WidgetNode;

use crate::app::AppState;
use crate::apps::api::{count, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::limits::{Refused, Use};
use crate::apps::live::{app_live, installation_live};
use crate::apps::outbox::{self, Interacted};
use crate::apps::registry;
use crate::authz::{self, readable_predicate};
use crate::channel_settings;
use crate::db;
use crate::error::AppError;
use crate::games::players;
use crate::moderation::{self, BanLock, lock_bans};
use crate::profiles::user_dto;
use crate::standing;

pub(super) use live_lines::looked_at;
pub use live_lines::{
    Has, Sent, leave as leave_lines, look as look_at_lines, open_lines, recheck as recheck_lines,
    send as send_lines, session_over, spawn_sweeper as spawn_lines_sweeper,
};
pub use lookers::{Lookers, Place};
pub use rounds::Rounds;
pub use telling::{Whose, spawn_listener, tell_gone, tell_of};
pub use watched::Watched;

use jobs::More;
use telling::{page_changed, tell};
use watched::{LiveSheet, SheetAt};

/// How often at most those who look at a panel are told that it has a new page.
pub const TOLD_EVERY: Duration = Duration::from_secs(3);
/// Panels in one channel, trials and stopped ones too.
const MOST: i64 = 5;
/// The same page again is noted this often, in seconds.
const NOTED_EVERY_S: f64 = 10.0;

/// Why some bots can have no live lines.
const NOT_CONNECTED: &str = "This bot is called at a web address, and lines can only come live \
                             from one that stays connected.";

/// Whether installation `i` of app `a`, on version `v`, runs and may show things.
macro_rules! runs {
    () => {
        concat!("(", installation_live!(), " AND 'widgets' = ANY(v.scopes))")
    };
}

/// A changed panel's `rev`: the time in milliseconds, which is a whole number in JavaScript
/// too, unless the panel is ahead of it.
macro_rules! next_rev {
    () => {
        "greatest(rev + 1, (extract(epoch FROM clock_timestamp()) * 1000)::bigint)"
    };
}

/// The panels `p` in channels, each with its app and bot, and how they are doing there. Not
/// with the app's manifest, up to 64 KB, which [`placed`] reads once for all of them.
macro_rules! placed {
    ($which:literal) => {
        concat!(
            "SELECT p.panel_id, p.channel_id, p.added_by, p.trying, p.rev, \
             i.id AS installation, i.app_id AS app, i.workspace_id AS workspace, v.id AS version, \
             p.sent_at, p.fresh_for_s, p.content IS NOT NULL AS filled, \
             p.open_sheets, p.placement, i.heard_at, \
             a.webhook_url IS NOT NULL AS webhook, i.last_delivery_error IS NOT NULL AS failing, \
             p.job_title, p.job_order, p.job_ended_at, p.job_kept, g.owner_id AS job_owner, \
             now() AS now, CASE WHEN p.job_order IS NULL THEN ",
            runs!(),
            " ELSE ",
            app_live!(),
            " END AS runs, ",
            readable_predicate!("i.bot_id"),
            " AS bot_reads, u.id AS bot_id, u.username, u.display_name, u.avatar_id \
             FROM app_panels p JOIN channels c ON c.id = p.channel_id \
             JOIN app_installations i ON i.id = p.installation_id \
             JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
             JOIN users u ON u.id = i.bot_id \
             LEFT JOIN agents g ON g.installation_id = i.id WHERE ",
            $which,
            " ORDER BY p.added_at, p.installation_id, p.panel_id"
        )
    };
}

// Down here for the macros above.
pub mod jobs;

const IN_CHANNEL: &str = placed!("p.channel_id = $1");
const OF_INSTALLATION: &str = placed!("p.installation_id = $1");
const OF_APP: &str = placed!("i.app_id = $1");
/// An agent's tab in a channel that's past its time (`$1`), if nobody kept it. One whose job never
/// ended counts from its last word.
const OLD_JOBS: &str = placed!(
    "p.job_order IS NOT NULL AND NOT p.job_kept AND p.sent_at < $1 \
     AND coalesce(p.job_ended_at, p.sent_at) < $1"
);
const OF_BOTS: &str = placed!("i.bot_id = ANY($1)");
/// Of the bots that `$1` holds the token of, or whose app is theirs; in channel `$2`, if named.
const BY_KEEPER: &str = placed!(
    "i.bot_id IN (SELECT k.bot_id FROM bot_keepers k WHERE k.user_id = $1) \
     AND ($2::uuid IS NULL OR p.channel_id = $2)"
);
const THESE: &str = placed!(
    "(p.channel_id, p.installation_id, p.panel_id) IN \
     (SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::text[]))"
);
const ONE: &str = placed!("p.channel_id = $1 AND p.installation_id = $2 AND p.panel_id = $3");

#[derive(FromRow)]
struct Row {
    panel_id: String,
    channel_id: Uuid,
    added_by: Option<Uuid>,
    trying: bool,
    rev: i64,
    installation: Uuid,
    app: Uuid,
    workspace: Uuid,
    version: Uuid,
    sent_at: Option<OffsetDateTime>,
    fresh_for_s: Option<i32>,
    filled: bool,
    open_sheets: Vec<String>,
    placement: Uuid,
    heard_at: Option<OffsetDateTime>,
    webhook: bool,
    failing: bool,
    job_title: Option<String>,
    job_order: Option<Uuid>,
    job_ended_at: Option<OffsetDateTime>,
    job_kept: bool,
    job_owner: Option<Uuid>,
    now: OffsetDateTime,
    runs: bool,
    bot_reads: bool,
    bot_id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
}

/// A panel in a channel.
pub struct Placed {
    to: Interacted,
    channel: ChannelId,
    panel_id: String,
    title: String,
    bot: UserDto,
    added_by: Option<UserId>,
    trying: bool,
    rev: u64,
    /// Why it isn't running, if it isn't.
    why: Option<PanelGone>,
    heard: quiet::Bot,
    /// Since when it's quiet, if it runs and has a page.
    quiet_since: Option<OffsetDateTime>,
    /// Its live sheets that are for whoever sees it, not only for those who may manage channels.
    open_sheets: Vec<String>,
    /// Another one each time it's added, and once it's shown: what was sent live before isn't
    /// there after.
    placement: Uuid,
    /// It's an agent's tab, for this job.
    job: Option<PanelJobDto>,
}

impl Placed {
    /// `row`, with the title its app's manifest gives it, if it still does. A job has its own.
    fn new(title: Option<String>, row: Row) -> Placed {
        let job = jobs::of(&row);
        let title = row.job_title.or(title);
        let why = match (row.runs && title.is_some(), row.bot_reads) {
            (false, _) => Some(PanelGone::Stopped),
            (true, false) => Some(PanelGone::BotLeft),
            (true, true) => None,
        };
        let heard = quiet::Bot {
            heard_at: row.heard_at,
            webhook: row.webhook,
            failing: row.failing,
            now: row.now,
        };
        // Of a job that's over nothing more is to come.
        let is_over = job.as_ref().is_some_and(|job| job.over);
        let page = (row.sent_at).filter(|_| row.filled && why.is_none() && !is_over);
        Placed {
            quiet_since: page.and_then(|sent_at| heard.quiet_since(sent_at, row.fresh_for_s)),
            heard,
            to: Interacted {
                installation: InstallationId::from_uuid(row.installation),
                app: AppId::from_uuid(row.app),
                workspace: WorkspaceId::from_uuid(row.workspace),
            },
            channel: ChannelId::from_uuid(row.channel_id),
            title: title.unwrap_or_else(|| row.panel_id.clone()),
            panel_id: row.panel_id,
            bot: user_dto(
                row.bot_id,
                row.username,
                row.display_name,
                row.avatar_id,
                true,
            ),
            added_by: row.added_by.map(UserId::from_uuid),
            trying: row.trying,
            open_sheets: row.open_sheets,
            placement: row.placement,
            rev: unsigned(row.rev),
            why,
            job,
        }
    }

    async fn one(
        conn: &mut PgConnection,
        channel: ChannelId,
        installation: InstallationId,
        panel: &str,
    ) -> Result<Option<Placed>, AppError> {
        // Whatever a path or a press says: the database takes no NUL.
        if !yapp_app_manifest::is_name(panel) {
            return Ok(None);
        }
        let rows: Vec<Row> = sqlx::query_as(ONE)
            .bind(channel.as_uuid())
            .bind(installation.as_uuid())
            .bind(panel)
            .fetch_all(&mut *conn)
            .await?;
        Ok(placed(conn, rows).await?.pop())
    }

    /// Those of `places` that are there.
    async fn each(
        conn: &mut PgConnection,
        places: HashSet<&Place>,
    ) -> Result<HashMap<Place, Placed>, AppError> {
        let ids = |of: fn(&Place) -> Uuid| places.iter().map(|at| of(at)).collect::<Vec<Uuid>>();
        let names: Vec<&str> = places.iter().map(|at| at.panel.as_str()).collect();
        let rows: Vec<Row> = sqlx::query_as(THESE)
            .bind(ids(|at| at.channel.as_uuid()))
            .bind(ids(|at| at.installation.as_uuid()))
            .bind(names)
            .fetch_all(&mut *conn)
            .await?;
        let panels = placed(conn, rows).await?.into_iter();
        Ok(panels.map(|panel| (panel.place(), panel)).collect())
    }

    fn place(&self) -> Place {
        Place {
            channel: self.channel,
            installation: self.to.installation,
            panel: self.panel_id.clone(),
        }
    }

    /// Its sheet of this name.
    fn sheet(&self, sheet: &str) -> LiveSheet {
        let (place, sheet) = (self.place(), sheet.to_owned());
        LiveSheet {
            at: SheetAt { place, sheet },
            placement: self.placement,
        }
    }

    fn tried_by(&self, person: UserId) -> bool {
        self.trying && self.added_by == Some(person)
    }

    /// Whether `person`, who reads the channel, sees its page.
    fn open_to(&self, person: UserId) -> bool {
        self.why.is_none() && (!self.trying || self.tried_by(person))
    }

    /// Whether `person`, who reads the channel, is told that it's there. Those who `manage`
    /// channels are always: they may take it out.
    fn known_to(&self, person: UserId, manages: bool) -> bool {
        manages || self.open_to(person) || self.tried_by(person)
    }

    fn state(&self) -> PanelState {
        match self.trying {
            true => PanelState::Trying,
            false => PanelState::Shown,
        }
    }

    fn dto(self) -> PanelDto {
        PanelDto {
            state: self.state(),
            installation_id: self.to.installation,
            panel_id: self.panel_id,
            title: self.title,
            bot: self.bot,
            why: self.why,
            rev: self.rev,
            added_by: self.added_by,
            quiet_since: self.quiet_since,
            open_sheets: self.open_sheets,
            job: self.job,
        }
    }

    /// Whether it's a job of `person`'s own agent.
    fn is_job_of(&self, person: UserId) -> bool {
        self.job.as_ref().is_some_and(|job| job.owner == person)
    }

    /// Record what `actor` did to it, as "Scores in #games": in the channel, whose name not
    /// everyone who reads the log may know.
    async fn record(
        &self,
        conn: &mut PgConnection,
        actor: UserId,
        action: AuditAction,
    ) -> Result<(), AppError> {
        self.record_of(conn, actor, action, None).await
    }

    /// [`Self::record`], of its sheet with this title: `"Game log" on Scores in #games`.
    async fn record_of(
        &self,
        conn: &mut PgConnection,
        actor: UserId,
        action: AuditAction,
        sheet: Option<&str>,
    ) -> Result<(), AppError> {
        let channel = moderation::name_in_log(conn, self.channel).await?;
        let sheet = sheet.map_or_else(String::new, |title| format!("\"{title}\" on "));
        let detail = match (action, self.trying) {
            // Some who read the log can't read the channel, and what a job is called is the AI's word.
            _ if self.job.is_some() => format!("a tab in {channel}"),
            (AuditAction::PanelAdded, true) => format!("{} in {channel}, to try", self.title),
            _ => format!("{sheet}{} in {channel}", self.title),
        };
        let bot = Some(self.bot.id);
        moderation::record_in_channel(
            conn,
            self.to.workspace,
            actor,
            action,
            bot,
            &detail,
            self.channel,
        )
        .await
    }
}

/// The title of `manifest`'s panel `id`, if it declares one.
fn title_of(manifest: &Manifest, id: &str) -> Option<String> {
    let mut panels = manifest.widgets_in(WidgetSlot::ChannelPanel);
    panels.find(|w| w.id == id).map(|w| w.title.clone())
}

fn unsigned(rev: i64) -> u64 {
    u64::try_from(rev).unwrap_or(0)
}

async fn in_channel(conn: &mut PgConnection, channel: ChannelId) -> Result<Vec<Placed>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(IN_CHANNEL)
        .bind(channel.as_uuid())
        .fetch_all(&mut *conn)
        .await?;
    placed(conn, rows).await
}

/// `rows` as panels. Each app's manifest is read once, however many of its panels there are.
async fn placed(conn: &mut PgConnection, rows: Vec<Row>) -> Result<Vec<Placed>, AppError> {
    let versions: BTreeSet<Uuid> = rows.iter().map(|row| row.version).collect();
    if versions.is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, manifest FROM app_versions WHERE id = ANY($1)")
            .bind(Vec::from_iter(versions))
            .fetch_all(conn)
            .await?;
    // An app whose manifest doesn't read isn't running, and can still be taken out.
    let manifests: HashMap<Uuid, Manifest> =
        registry::readable(stored, |(id, json)| Ok((id, registry::shown(&json)?)))
            .into_iter()
            .collect();
    let title = |row: &Row| title_of(manifests.get(&row.version)?, &row.panel_id);
    Ok(rows
        .into_iter()
        .map(|row| Placed::new(title(&row), row))
        .collect())
}

// ---- People ----

/// `GET /v1/channels/{id}/panels`: the panels `person` sees or may take out, oldest first.
pub async fn list(
    state: &AppState,
    person: UserId,
    channel: ChannelId,
) -> Result<PanelsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    ensure_reads(&mut conn, person, channel).await?;
    let placed = in_channel(&mut conn, channel).await?;
    let manages = match placed.first() {
        Some(one) => manages(&mut conn, person, one.to.workspace).await?,
        None => false,
    };
    let known = placed.into_iter().filter(|p| p.known_to(person, manages));
    Ok(PanelsResponse {
        panels: known.map(Placed::dto).collect(),
    })
}

/// `GET /v1/channels/{id}/panels/{installation}/{panel_id}`: its page, unless `person` has
/// it already, as `rev`. Their `device` is told of the next one, for a while.
pub async fn page(
    state: &AppState,
    (person, device): (UserId, SessionId),
    channel: ChannelId,
    (installation, panel): (InstallationId, &str),
    rev: Option<u64>,
) -> Result<PanelAnswer, AppError> {
    #[derive(FromRow)]
    struct Page {
        rev: i64,
        filled: bool,
        /// Left out if the reader has it: it's up to 24 KB.
        content: Option<Json<Vec<WidgetNode>>>,
        changed_at: Option<OffsetDateTime>,
        sent_at: Option<OffsetDateTime>,
        fresh_for_s: Option<i32>,
        job: Option<Json<More>>,
    }
    let mut conn = state.pool.acquire().await?;
    let placed = open(&mut conn, person, channel, installation, panel).await?;
    // Before the page is read, so that no change falls between the two.
    let place = Place {
        channel,
        installation,
        panel: panel.to_owned(),
    };
    (state.panel_lookers).look(place, (person, device), Instant::now());
    let page: Option<Page> = sqlx::query_as(
        "SELECT rev, content IS NOT NULL AS filled, \
         CASE WHEN rev IS DISTINCT FROM $4 THEN content END AS content, changed_at, sent_at, \
         fresh_for_s, job \
         FROM app_panels WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(channel.as_uuid())
    .bind(installation.as_uuid())
    .bind(panel)
    .bind(rev.and_then(|rev| i64::try_from(rev).ok()))
    .fetch_optional(&mut *conn)
    .await?;
    let page = page.ok_or(AppError::NotFound)?;
    let rev = unsigned(page.rev);
    let (true, Some(changed_at), Some(sent_at)) = (page.filled, page.changed_at, page.sent_at)
    else {
        return Ok(PanelAnswer::Nothing { rev });
    };
    let quiet_since = match &placed.job {
        Some(job) if job.over => None,
        _ => placed.heard.quiet_since(sent_at, page.fresh_for_s),
    };
    let job = match page.job {
        Some(job) => {
            let workspace = placed.to.workspace;
            let job = job.0.shown(state, &mut conn, (person, workspace)).await?;
            Some(job)
        }
        None => None,
    };
    let content = match page.content {
        Some(Json(mut content)) => {
            let said = Named::on(&content).people;
            let named = players::named(&mut conn, installation, channel, &said).await?;
            if !named.is_empty() {
                name(&mut content, &named);
            }
            Some(content)
        }
        None => None,
    };
    Ok(match content {
        None => PanelAnswer::Unchanged {
            rev,
            sent_at,
            quiet_since,
            made: job.map(|job| job.made).unwrap_or_default(),
        },
        Some(content) => PanelAnswer::Page {
            rev,
            content,
            changed_at,
            sent_at,
            quiet_since,
            now: Some(OffsetDateTime::now_utc()),
            job,
        },
    })
}

/// A player takes back `number`: a page of `installation`'s with it has another `rev` from then
/// on, as it's nobody's name there any more ([`players::named`]). Which those are, for
/// [`tell_unnamed`] once it's saved.
///
/// Before the number goes: uninstalling an app takes its panels and then its numbers, too.
pub(crate) async fn unnamed(
    tx: &mut PgConnection,
    installation: InstallationId,
    number: GamePlayerId,
) -> Result<Vec<Place>, AppError> {
    // No page comes in between and names them until the number is gone.
    sqlx::query(
        "SELECT FROM app_panels WHERE installation_id = $1 ORDER BY channel_id, panel_id FOR UPDATE",
    )
    .bind(installation.as_uuid())
    .execute(&mut *tx)
    .await?;
    let changed: Vec<(Uuid, String)> = sqlx::query_as(concat!(
        "UPDATE app_panels SET rev = ",
        next_rev!(),
        " WHERE installation_id = $1 AND position($2 IN content::text) > 0 \
         RETURNING channel_id, panel_id"
    ))
    .bind(installation.as_uuid())
    .bind(number.to_string())
    .fetch_all(tx)
    .await?;
    let changed = changed.into_iter();
    Ok(changed
        .map(|(channel, panel)| Place {
            channel: ChannelId::from_uuid(channel),
            installation,
            panel,
        })
        .collect())
}

/// Whoever looks at these pages is to read them anew. Returns at once.
pub(crate) fn tell_unnamed(state: &AppState, places: Vec<Place>) {
    for place in places {
        page_changed(state, place);
    }
}

/// `GET /v1/channels/{id}/panels/available`: what `person` could add there.
pub async fn available(
    state: &AppState,
    person: UserId,
    channel: ChannelId,
) -> Result<AvailablePanelsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    managed(&mut conn, person, channel).await?;
    let there = in_channel(&mut conn, channel).await?;
    let mut panels = offers(&mut conn, channel, None).await?;
    panels.retain(|offer| {
        let same =
            |p: &Placed| p.to.installation == offer.installation_id && p.panel_id == offer.panel_id;
        !there.iter().any(same)
    });
    let taken = i64::try_from(there.len()).unwrap_or(MOST);
    Ok(AvailablePanelsResponse {
        panels,
        left: u32::try_from(MOST - taken).unwrap_or(0),
    })
}

/// Every panel of the apps that run in `channel`'s workspace, or of `only` one of them, by bot
/// name, then as each manifest lists them.
async fn offers(
    conn: &mut PgConnection,
    channel: ChannelId,
    only: Option<InstallationId>,
) -> Result<Vec<AvailablePanelDto>, AppError> {
    #[derive(FromRow)]
    struct App {
        installation: Uuid,
        manifest: String,
        bot_reads: bool,
        bot_id: Uuid,
        username: String,
        display_name: String,
        avatar_id: Option<Uuid>,
    }
    let apps: Vec<App> = sqlx::query_as(concat!(
        "SELECT i.id AS installation, v.manifest, ",
        readable_predicate!("i.bot_id"),
        " AS bot_reads, u.id AS bot_id, u.username, u.display_name, u.avatar_id \
         FROM channels c JOIN app_installations i ON i.workspace_id = c.workspace_id \
         JOIN apps a ON a.id = i.app_id JOIN app_versions v ON v.id = i.version_id \
         JOIN users u ON u.id = i.bot_id WHERE c.id = $1 AND ",
        runs!(),
        " AND ($2::uuid IS NULL OR i.id = $2) ORDER BY lower(u.display_name), i.id"
    ))
    .bind(channel.as_uuid())
    .bind(only.map(|installation| installation.as_uuid()))
    .fetch_all(conn)
    .await?;
    let read = registry::readable(apps, |app| Ok((registry::shown(&app.manifest)?, app)));
    let mut offers = Vec::new();
    for (manifest, app) in read {
        let bot = user_dto(
            app.bot_id,
            app.username,
            app.display_name,
            app.avatar_id,
            true,
        );
        offers.extend(manifest.widgets_in(WidgetSlot::ChannelPanel).map(|panel| {
            AvailablePanelDto {
                installation_id: InstallationId::from_uuid(app.installation),
                panel_id: panel.id.clone(),
                title: panel.title.clone(),
                bot: bot.clone(),
                bot_reads: app.bot_reads,
            }
        }));
    }
    Ok(offers)
}

/// `POST /v1/channels/{id}/panels`: put a panel in the channel, for everyone or to try.
pub async fn add(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    req: AddPanelRequest,
) -> Result<PanelDto, AppError> {
    let mut tx = state.pool.begin().await?;
    turn(&mut tx, actor, channel).await?;
    let placed = put_in(&mut tx, actor, channel, &req).await?;
    tx.commit().await?;
    Ok(put(state, placed))
}

/// Put a panel in `channel` for `actor`, whose [`turn`] it is.
pub(super) async fn put_in(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    req: &AddPanelRequest,
) -> Result<Placed, AppError> {
    let medium: String = sqlx::query_scalar("SELECT medium FROM channels WHERE id = $1")
        .bind(channel.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    if medium != "text" {
        return Err(AppError::InvalidRequest(
            "panels go in text channels".into(),
        ));
    }
    let (installation, panel) = (req.installation_id, req.panel_id.as_str());
    outbox::hold_app(tx, installation).await?;
    let there = in_channel(tx, channel).await?;
    if (there.iter()).any(|p| p.to.installation == installation && p.panel_id == panel) {
        return Err(AppError::Conflict("this panel is in the channel already"));
    }
    if i64::try_from(there.len()).unwrap_or(MOST) >= MOST {
        return Err(AppError::Conflict(
            "there are 5 panels in this channel, and that's the most: remove one first",
        ));
    }
    let offers = offers(tx, channel, Some(installation)).await?;
    let offer = (offers.iter())
        .find(|o| o.panel_id == panel)
        .ok_or(AppError::NotFound)?;
    if !offer.bot_reads {
        return Err(AppError::Conflict(
            "this panel's bot can't see the channel: add it to the channel first",
        ));
    }
    sqlx::query(
        "INSERT INTO app_panels (installation_id, panel_id, channel_id, added_by, trying) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(installation.as_uuid())
    .bind(panel)
    .bind(channel.as_uuid())
    .bind(actor.as_uuid())
    .bind(req.state == PanelState::Trying)
    .execute(&mut *tx)
    .await
    .map_err(db::not_found_if_gone)?;
    let placed = Placed::one(tx, channel, installation, panel).await?;
    let placed = placed.ok_or(AppError::NotFound)?;
    placed.record(tx, actor, AuditAction::PanelAdded).await?;
    outbox::panel(tx, installation, channel, panel, Event::PanelAdded).await?;
    Ok(placed)
}

/// `placed` is saved: its bot and open apps are told.
pub(super) fn put(state: &AppState, placed: Placed) -> PanelDto {
    state.events_queued();
    tell(state, std::slice::from_ref(&placed));
    placed.dto()
}

/// `PATCH /v1/channels/{id}/panels/{installation}/{panel_id}`: show the panel `actor` is
/// trying to everyone.
pub async fn change(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    (installation, panel): (InstallationId, &str),
    req: ChangePanelRequest,
) -> Result<PanelDto, AppError> {
    if req.state != PanelState::Shown {
        return Err(AppError::InvalidRequest(
            "a panel in the channel can only be shown".into(),
        ));
    }
    let mut tx = state.pool.begin().await?;
    turn(&mut tx, actor, channel).await?;
    let placed = Placed::one(&mut tx, channel, installation, panel).await?;
    let mut placed = placed.ok_or(AppError::NotFound)?;
    if !placed.trying {
        // Asked twice, or someone else was quicker: it's as they want it.
        return Ok(placed.dto());
    }
    if !placed.tried_by(actor) {
        return Err(AppError::Forbidden);
    }
    sqlx::query(
        "UPDATE app_panels \
         SET trying = false, placement = gen_random_uuid(), open_sheets = '{}' \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(channel.as_uuid())
    .bind(installation.as_uuid())
    .bind(panel)
    .execute(&mut *tx)
    .await?;
    placed.trying = false;
    // Its live sheets are other lines from now on: whoever opened one meant those of the trial.
    placed.open_sheets.clear();
    placed
        .record(&mut tx, actor, AuditAction::PanelShown)
        .await?;
    tx.commit().await?;
    // If its app is stopped, nobody saw it go: it was never there for them.
    let why = placed.why.take();
    tell(state, std::slice::from_ref(&placed));
    placed.why = why;
    Ok(placed.dto())
}

/// `DELETE /v1/channels/{id}/panels/{installation}/{panel_id}`: take it out, with its page.
/// Someone who tries it may, whatever they may do in the channel now, and so may whoever's agent
/// made it.
pub async fn remove(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    (installation, panel): (InstallationId, &str),
) -> Result<(), AppError> {
    let mut tx = state.pool.begin().await?;
    let place = (installation, panel);
    // First without waiting, and once it's their turn, as in [`turn`].
    let placed = removable(&mut tx, actor, channel, place).await?;
    lock_bans(&mut tx, placed.to.workspace, BanLock::Change).await?;
    let placed = removable(&mut tx, actor, channel, place).await?;
    outbox::hold_app(&mut tx, installation).await?;
    sqlx::query(
        "DELETE FROM app_panels WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(channel.as_uuid())
    .bind(installation.as_uuid())
    .bind(panel)
    .execute(&mut *tx)
    .await?;
    placed
        .record(&mut tx, actor, AuditAction::PanelRemoved)
        .await?;
    // An agent finds out at its next word about the job.
    if placed.job.is_none() {
        outbox::panel(&mut tx, installation, channel, panel, Event::PanelRemoved).await?;
    }
    tx.commit().await?;
    state.events_queued();
    tell_gone(state, vec![placed], PanelGone::Removed);
    Ok(())
}

/// The panel, if `actor` may take it out now.
async fn removable(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    (installation, panel): (InstallationId, &str),
) -> Result<Placed, AppError> {
    ensure_reads(conn, actor, channel).await?;
    let found = Placed::one(conn, channel, installation, panel).await?;
    let placed = found.ok_or(AppError::NotFound)?;
    if !placed.tried_by(actor) && !placed.is_job_of(actor) {
        let manages = manages(conn, actor, placed.to.workspace).await?;
        if !placed.known_to(actor, manages) {
            return Err(AppError::NotFound);
        }
        managed(conn, actor, channel).await?;
    }
    Ok(placed)
}

/// A press on a panel.
pub struct Pressed {
    pub to: Interacted,
    /// Whoever pressed is trying the panel: nobody else sees it.
    pub trying: bool,
}

/// `person`'s press, and the app it goes to: button `custom_id` is on the panel's newest page,
/// on `row` if one is named, and the page is open to them. `None` if any of that isn't so.
pub async fn pressable(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
    (installation, panel): (InstallationId, &str),
    custom_id: &str,
    row: Option<&str>,
) -> Result<Option<Pressed>, AppError> {
    let placed = match open(conn, person, channel, installation, panel).await {
        Err(AppError::NotFound) => return Ok(None),
        placed => placed?,
    };
    let content: Option<Option<Json<Vec<WidgetNode>>>> = sqlx::query_scalar(
        "SELECT content FROM app_panels \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
    )
    .bind(channel.as_uuid())
    .bind(installation.as_uuid())
    .bind(panel)
    .fetch_optional(&mut *conn)
    .await?;
    let there = content.flatten().is_some_and(|content| match row {
        Some(row) => has_row_button(&content.0, row, custom_id),
        None => has_button(&content.0, custom_id),
    });
    Ok(there.then_some(Pressed {
        to: placed.to,
        trying: placed.trying,
    }))
}

/// The panel, if `person` sees its page.
async fn open(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
    installation: InstallationId,
    panel: &str,
) -> Result<Placed, AppError> {
    ensure_reads(conn, person, channel).await?;
    Placed::one(conn, channel, installation, panel)
        .await?
        .filter(|placed| placed.open_to(person))
        .ok_or(AppError::NotFound)
}

async fn ensure_reads(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    match authz::can_read(conn, person, channel).await? {
        true => Ok(()),
        false => Err(AppError::NotFound),
    }
}

/// Whether `person` holds the power over channels, timed out or not.
async fn manages(
    conn: &mut PgConnection,
    person: UserId,
    workspace: WorkspaceId,
) -> Result<bool, AppError> {
    match standing::ensure_may_view(conn, person, workspace, Power::ManageChannels).await {
        Ok(_) => Ok(true),
        Err(AppError::Forbidden) => Ok(false),
        Err(e) => Err(e),
    }
}

/// `actor` may add panels to `channel` and take them out, now.
async fn managed(
    conn: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
) -> Result<WorkspaceId, AppError> {
    channel_settings::managed(conn, actor, channel, "panels", Power::ManageChannels).await
}

/// [`managed`], and nobody else changes the workspace's panels or who may do what until `tx`
/// ends. Asked before and after waiting: only those who may hold others up, and what was
/// taken from them meanwhile is gone.
pub(super) async fn turn(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
) -> Result<WorkspaceId, AppError> {
    let workspace = managed(tx, actor, channel).await?;
    lock_bans(tx, workspace, BanLock::Change).await?;
    managed(tx, actor, channel).await
}

/// The panels of `installation`, to tell that they went with it ([`tell_gone`]).
pub async fn of_installation(
    conn: &mut PgConnection,
    installation: InstallationId,
) -> Result<Vec<Placed>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(OF_INSTALLATION)
        .bind(installation.as_uuid())
        .fetch_all(&mut *conn)
        .await?;
    placed(conn, rows).await
}

// ---- Bots ----

/// `GET /v1/bot/panels`: where people added the bot's panels, and it may fill them.
pub async fn of_bot(state: &AppState, bot: &BotPrincipal) -> Result<BotPanelsResponse, AppError> {
    count(state, bot, Use::Read)?;
    require(bot, Scope::Widgets)?;
    let mut conn = state.pool.acquire().await?;
    let panels = of_installation(&mut conn, bot.installation).await?;
    Ok(BotPanelsResponse {
        panels: (panels.into_iter())
            .filter(|p| p.why.is_none())
            .map(|p| BotPanelDto {
                state: p.state(),
                channel_id: p.channel,
                panel_id: p.panel_id,
                rev: p.rev,
            })
            .collect(),
    })
}

/// What's kept of a panel's page besides its content, held until the transaction ends: two
/// pages at once come one after the other.
#[derive(FromRow)]
struct Kept {
    rev: i64,
    content_hash: Option<Vec<u8>>,
    fresh_for_s: Option<i32>,
    /// Seconds until it may change again.
    wait: Option<f64>,
    noted: bool,
    /// Of an agent's tab: what's told of its job beside the page.
    job: Option<Json<More>>,
}

impl Kept {
    /// The bot's own panel in `channel`, if it may fill it, and what's kept of its page.
    async fn hold(
        state: &AppState,
        tx: &mut PgConnection,
        bot: &BotPrincipal,
        channel: ChannelId,
        panel: &str,
    ) -> Result<(Placed, Kept), AppError> {
        let placed = Placed::one(tx, channel, bot.installation, panel)
            .await?
            .filter(|placed| placed.why.is_none())
            .ok_or(AppError::NotFound)?;
        let every = state.config.bot_limits.panel_change_every;
        let kept: Option<Kept> = sqlx::query_as(
            "SELECT rev, content_hash, fresh_for_s, \
             extract(epoch FROM changed_at + make_interval(secs => $4) - now())::float8 AS wait, \
             coalesce(sent_at > now() - make_interval(secs => $5), false) AS noted, job \
             FROM app_panels WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3 \
             FOR UPDATE",
        )
        .bind(channel.as_uuid())
        .bind(bot.installation.as_uuid())
        .bind(panel)
        .bind(every.as_secs_f64())
        .bind(NOTED_EVERY_S)
        .fetch_optional(tx)
        .await?;
        Ok((placed, kept.ok_or(AppError::NotFound)?))
    }

    /// Whether `page` is the one that stands there, with this `job`. A tab from before jobs were kept
    /// goes by its page.
    fn has(&self, page: &Page, job: &More) -> Result<bool, AppError> {
        let content = serde_json::to_vec(&page.content).map_err(anyhow::Error::from)?;
        let same_job = self.job.as_ref().is_none_or(|kept| kept.0 == *job);
        Ok(same_job && self.content_hash.as_deref() == Some(Sha256::digest(&content).as_slice()))
    }

    /// Store `page`, and of an agent's tab its `job`, or that it's still the same: its `rev`, and
    /// whether it changed.
    async fn takes(
        &self,
        state: &AppState,
        tx: &mut PgConnection,
        bot: &BotPrincipal,
        (channel, panel): (ChannelId, &str),
        page: &Page,
        job: Option<&More>,
    ) -> Result<(i64, bool), AppError> {
        let content = serde_json::to_string(&page.content).map_err(anyhow::Error::from)?;
        let hash = Sha256::digest(content.as_bytes()).to_vec();
        let fresh_for = page.fresh_for.and_then(|s| i32::try_from(s).ok());
        let changed = self.content_hash.as_ref() != Some(&hash)
            || self.job.as_ref().map(|kept| &kept.0) != job;
        let rev = if changed {
            let job = job.map(serde_json::to_string).transpose();
            let job = job.map_err(anyhow::Error::from)?;
            let bytes = content.len() + job.as_ref().map_or(0, String::len);
            self.may_change(state, bot, bytes)?;
            sqlx::query_scalar(concat!(
                "UPDATE app_panels SET content = $4::jsonb, content_hash = $5, fresh_for_s = $6, \
                 job = $7::jsonb, rev = ",
                next_rev!(),
                ", changed_at = now(), sent_at = now() \
                 WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3 RETURNING rev",
            ))
            .bind(channel.as_uuid())
            .bind(bot.installation.as_uuid())
            .bind(panel)
            .bind(&content)
            .bind(&hash)
            .bind(fresh_for)
            .bind(job)
            .fetch_one(&mut *tx)
            .await?
        } else {
            // Noted at once, so it counts as a change: a bot could send another each time.
            let holds_for_another_time = self.fresh_for_s != fresh_for;
            if holds_for_another_time {
                count(state, bot, Use::PanelChange(0))?;
            }
            if holds_for_another_time || !self.noted {
                sqlx::query(
                    "UPDATE app_panels SET sent_at = now(), fresh_for_s = $4 \
                     WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3",
                )
                .bind(channel.as_uuid())
                .bind(bot.installation.as_uuid())
                .bind(panel)
                .bind(fresh_for)
                .execute(&mut *tx)
                .await?;
            }
            self.rev
        };
        Ok((rev, changed))
    }

    /// Whether it may change now, to a page of `bytes`; counted if so.
    fn may_change(
        &self,
        state: &AppState,
        bot: &BotPrincipal,
        bytes: usize,
    ) -> Result<(), AppError> {
        if let Some(wait) = self.wait.filter(|wait| *wait > 0.0) {
            return Err(AppError::BotLimited(Refused {
                retry_after_s: wait.ceil() as u64,
                limit: "one change to a panel every 2 seconds",
            }));
        }
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
        count(state, bot, Use::PanelChange(bytes))
    }
}

/// `PUT /v1/bot/channels/{id}/panels/{panel_id}`: the page as it is now. Counted already
/// ([`Use::Panel`]), before `body` was read.
pub async fn set(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    panel: &str,
    body: &serde_json::Value,
) -> Result<SetPanelResponse, AppError> {
    require(bot, Scope::Widgets)?;
    let mut tx = state.pool.begin().await?;
    let (placed, kept) = Kept::hold(state, &mut tx, bot, channel, panel).await?;
    let live = match placed.heard.webhook {
        false => Live::Can,
        true => Live::Cant(NOT_CONNECTED),
    };
    let page = page::read_with(body, live).map_err(AppError::InvalidPage)?;
    let (rev, changed) = kept
        .takes(state, &mut tx, bot, (channel, panel), &page, None)
        .await?;
    tx.commit().await?;
    if changed {
        page_changed(state, Place::of(bot, channel, panel));
    }
    Ok(SetPanelResponse {
        rev: unsigned(rev),
        changed,
        mended: page.mended,
    })
}

/// `DELETE /v1/bot/channels/{id}/panels/{panel_id}`: nothing is on it, and it stays where it
/// is. Counted already, as a page is.
pub async fn clear(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    panel: &str,
) -> Result<ClearPanelResponse, AppError> {
    require(bot, Scope::Widgets)?;
    let mut tx = state.pool.begin().await?;
    let (_, kept) = Kept::hold(state, &mut tx, bot, channel, panel).await?;
    if kept.content_hash.is_none() {
        return Ok(ClearPanelResponse {
            rev: unsigned(kept.rev),
        });
    }
    kept.may_change(state, bot, 0)?;
    let rev: i64 = sqlx::query_scalar(concat!(
        "UPDATE app_panels SET content = NULL, content_hash = NULL, fresh_for_s = NULL, rev = ",
        next_rev!(),
        ", changed_at = now(), sent_at = now() \
         WHERE channel_id = $1 AND installation_id = $2 AND panel_id = $3 RETURNING rev",
    ))
    .bind(channel.as_uuid())
    .bind(bot.installation.as_uuid())
    .bind(panel)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    page_changed(state, Place::of(bot, channel, panel));
    Ok(ClearPanelResponse { rev: unsigned(rev) })
}
