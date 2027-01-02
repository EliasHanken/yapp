//! Whom a game's program knows (`games.program.v1`,
//! docs/plans/2026-12-25-networked-games.md, "Who is who"): people who said yes, each by a
//! number that is random for each person, app and community. Everybody else is a guest. What's
//! kept is who, which app in which community, the number and since when; never what is played.
//!
//! Taken back, the number is gone here at once, and the app is told to forget it, for as long as
//! it hasn't said it did. We can't make it.

use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Serialize;
use sqlx::{Connection as _, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_manifest::Scope;
use yapp_domain::{
    AppId, ChannelId, GameId, GameLabel, GamePlayerId, InstallationId, UserId, WorkspaceId,
};
use yapp_protocol::game_program::{GamePlayersResponse, KnownToDto};

use super::programs;
use super::tables::{Served, TableOf};
use crate::app::AppState;
use crate::apps::live::installation_live;
use crate::apps::panels;
use crate::auth::AuthedSession;
use crate::authz::readable_predicate;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::finish::to_the_end;
use crate::http::parse_id;
use crate::hub::TableSeat;

/// How long a program is asked to forget a player, each time it connects, if it never says it
/// did. Then the number is let go of here: nothing says any more that there was one.
const ASKED_FOR_DAYS: i32 = 30;
/// Within how many days after an account is deleted its apps are told. All at once, two hosts who
/// compare could tell by the moment that they knew the same person.
const SPREAD_OVER_DAYS: i32 = 7;
const SWEEP_EVERY: Duration = Duration::from_secs(3600);

fn require(features: &ClientFeatures) -> Result<(), AppError> {
    match features.games_program {
        true => Ok(()),
        false => Err(AppError::UnknownEndpoint),
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    workspace_id: Uuid,
    app_id: Uuid,
    name: String,
    since: OffsetDateTime,
}

/// What each app is called: its bot, there.
const KNOWN_TO: &str = "SELECT i.workspace_id, i.app_id, u.display_name AS name, p.since \
     FROM game_players p JOIN app_installations i ON i.id = p.installation_id \
     JOIN users u ON u.id = i.bot_id WHERE p.user_id = $1 ORDER BY p.since, p.id";

impl From<Row> for KnownToDto {
    fn from(row: Row) -> KnownToDto {
        KnownToDto {
            workspace_id: WorkspaceId::from_uuid(row.workspace_id),
            app_id: AppId::from_uuid(row.app_id),
            name: row.name,
            since: row.since,
        }
    }
}

/// `GET /v1/games/players`: which apps know you, also in communities you've left.
pub async fn list(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
) -> Result<Json<GamePlayersResponse>, AppError> {
    require(&features)?;
    let rows: Vec<Row> = sqlx::query_as(KNOWN_TO)
        .bind(session.user.id.as_uuid())
        .fetch_all(&state.pool)
        .await?;
    let known_to = rows.into_iter().map(KnownToDto::from).collect();
    Ok(Json(GamePlayersResponse { known_to }))
}

/// `PUT /v1/workspaces/{id}/apps/{app}/player`: the program of this app's games may know you
/// here, from when you next sit down. Fine if it does already. `404` for an app that has no
/// program for a game here: whoever asks isn't told which part is missing.
pub async fn say_yes(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, app)): Path<(String, String)>,
) -> Result<Json<KnownToDto>, AppError> {
    require(&features)?;
    let (workspace, app) = (
        parse_id::<WorkspaceId>(&workspace)?,
        parse_id::<AppId>(&app)?,
    );
    let user = session.user.id;
    state.limit_change(user)?;
    let mut tx = state.pool.begin().await?;
    let installation: Option<Uuid> = sqlx::query_scalar(concat!(
        "SELECT i.id FROM app_installations i JOIN apps a ON a.id = i.app_id \
         JOIN app_versions v ON v.id = i.version_id \
         JOIN memberships m ON m.workspace_id = i.workspace_id AND m.user_id = $3 \
         WHERE i.workspace_id = $1 AND i.app_id = $2 AND $4 = ANY(v.scopes) AND ",
        installation_live!(),
        " AND EXISTS (SELECT 1 FROM games g WHERE g.app_id = a.id) FOR SHARE OF i"
    ))
    .bind(workspace.as_uuid())
    .bind(app.as_uuid())
    .bind(user.as_uuid())
    .bind(Scope::Games.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    let installation = installation.ok_or(AppError::NotFound)?;
    // By the clock that says when they sat down ([`at_the_table`]).
    sqlx::query(
        "INSERT INTO game_players (installation_id, user_id, since, named) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (installation_id, user_id) DO UPDATE SET named = true \
         WHERE excluded.named AND NOT game_players.named",
    )
    .bind(installation)
    .bind(user.as_uuid())
    .bind(OffsetDateTime::now_utc())
    .bind(features.games_names)
    .execute(&mut *tx)
    .await?;
    let known_to: Vec<Row> = sqlx::query_as(KNOWN_TO)
        .bind(user.as_uuid())
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;
    let mut known_to = known_to.into_iter().map(KnownToDto::from);
    let this = known_to.find(|to| (to.workspace_id, to.app_id) == (workspace, app));
    Ok(Json(this.ok_or(AppError::NotFound)?))
}

/// `DELETE` there: it may not any more. You get up if you sit at one of its games, your number
/// is gone, and the program is told to forget it. Fine if it never knew you, and from outside
/// the community.
pub async fn take_back(
    State(state): State<AppState>,
    session: AuthedSession,
    features: ClientFeatures,
    Path((workspace, app)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    require(&features)?;
    let (workspace, app) = (
        parse_id::<WorkspaceId>(&workspace)?,
        parse_id::<AppId>(&app)?,
    );
    let user = session.user.id;
    state.limit_change(user)?;
    to_the_end(async move {
        // Held until they've got up: nobody comes to a table with the number meanwhile, and its
        // program isn't told yet.
        let numbers = state.tables.numbers.write().await;
        let mut conn = state.pool.acquire().await?;
        let which = Some((workspace, app));
        let mut tx = conn.begin().await?;
        // With the number, or an open page could keep the name: a second try finds no number.
        let named_on = match number(&mut tx, user, workspace, app).await? {
            Some((installation, number)) => panels::unnamed(&mut tx, installation, number).await?,
            None => Vec::new(),
        };
        let known = forget(&mut tx, user, which).await?;
        tx.commit().await?;
        panels::tell_unnamed(&state, named_on);
        if known {
            get_up(&state, &mut conn, user, workspace, app).await?;
            drop((conn, numbers));
            programs::recheck(&state, |p| {
                (p.served.app, p.served.workspace) == (app, workspace)
            })
            .await;
        }
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// `user`'s number at `which` app is gone, or with `None` at all of them, as their account goes.
/// Whether there was one.
///
/// Each app of a deleted account is told at a moment of its own, within [`SPREAD_OVER_DAYS`].
pub(crate) async fn forget(
    conn: &mut PgConnection,
    user: UserId,
    which: Option<(WorkspaceId, AppId)>,
) -> Result<bool, AppError> {
    let (workspace, app) = which.unzip();
    // Whose it was isn't written down with it.
    let gone: i64 = sqlx::query_scalar(
        "WITH gone AS (DELETE FROM game_players p USING app_installations i \
             WHERE i.id = p.installation_id AND p.user_id = $1 \
             AND ($2::uuid IS NULL OR (i.workspace_id = $2 AND i.app_id = $3)) \
             RETURNING p.id, p.installation_id, p.told), \
         left_to_say AS ( \
             INSERT INTO game_players_to_forget (player_id, installation_id, tell_at) \
             SELECT id, installation_id, CASE WHEN $2::uuid IS NULL \
                 THEN now() + make_interval(mins => 1) \
                     + random() * (make_interval(days => $4) - make_interval(mins => 1)) \
                 ELSE now() END \
             FROM gone WHERE told) \
         SELECT count(*) FROM gone",
    )
    .bind(user.as_uuid())
    .bind(workspace.map(|id| id.as_uuid()))
    .bind(app.map(|id| id.as_uuid()))
    .bind(SPREAD_OVER_DAYS)
    .fetch_one(conn)
    .await?;
    Ok(gone > 0)
}

/// The number `user` has at `app` in `workspace`, and where that's installed.
async fn number(
    conn: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
    app: AppId,
) -> Result<Option<(InstallationId, GamePlayerId)>, AppError> {
    let number: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT i.id, p.id FROM game_players p JOIN app_installations i ON i.id = p.installation_id \
         WHERE p.user_id = $1 AND i.workspace_id = $2 AND i.app_id = $3",
    )
    .bind(user.as_uuid())
    .bind(workspace.as_uuid())
    .bind(app.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(number.map(|(at, id)| (InstallationId::from_uuid(at), GamePlayerId::from_uuid(id))))
}

/// Who those of `numbers` are that players of `installation`'s games have, for its panel in
/// `channel`: whoever was told that it may name them, where they can read it. Everybody else's
/// number stays one.
pub(crate) async fn named(
    conn: &mut PgConnection,
    installation: InstallationId,
    channel: ChannelId,
    numbers: &[UserId],
) -> Result<HashMap<UserId, UserId>, AppError> {
    if numbers.is_empty() {
        return Ok(HashMap::new());
    }
    let numbers: Vec<Uuid> = numbers.iter().map(|id| id.as_uuid()).collect();
    let named: Vec<(Uuid, Uuid)> = sqlx::query_as(concat!(
        "SELECT p.id, p.user_id FROM game_players p JOIN channels c ON c.id = $2 \
         WHERE p.id = ANY($3) AND p.installation_id = $1 AND p.named AND ",
        readable_predicate!("p.user_id")
    ))
    .bind(installation.as_uuid())
    .bind(channel.as_uuid())
    .bind(numbers)
    .fetch_all(conn)
    .await?;
    let named = named.into_iter();
    Ok(named
        .map(|(number, user)| (UserId::from_uuid(number), UserId::from_uuid(user)))
        .collect())
}

/// `user` gets up from a table of `app`'s in `workspace`: back at it, they'd have the same seat,
/// and the program would know that seat by the number they took back.
async fn get_up(
    state: &AppState,
    conn: &mut PgConnection,
    user: UserId,
    workspace: WorkspaceId,
    app: AppId,
) -> Result<(), AppError> {
    for seat in state.hub.at_games(&[user]) {
        let of = table_of(conn, seat.channel, seat.game).await?;
        if of.is_some_and(|of| (of.workspace, of.app) == (Some(workspace), Some(app))) {
            // Also if they've said once more meanwhile that they sit there.
            state.hub.get_up_from(user, seat.channel, seat.game);
        }
    }
    Ok(())
}

/// The table of whoever has `seat`, and the number its program knows `user` by, if they said
/// yes to one before they sat down: said there, it would tell the program who the guest at that
/// seat was all along. From now on it may have heard of it. And its program's id, if that's one of
/// YAPP's own and runs there ([`official`]). `None`: the game or the channel is gone.
///
/// Whoever calls this holds [`super::tables::Tables::numbers`] until they're at the table.
pub(super) async fn at_the_table(
    pool: &PgPool,
    user: UserId,
    seat: &TableSeat,
) -> Result<Option<(TableOf, Option<GamePlayerId>, Option<String>)>, AppError> {
    let mut conn = pool.acquire().await?;
    let Some(of) = table_of(&mut conn, seat.channel, seat.game).await? else {
        return Ok(None);
    };
    let Some(served) = of.served_by() else {
        return Ok(Some((of, None, None)));
    };
    let official = official(&mut conn, served).await?;
    let Served { app, workspace } = served;
    let player: Option<Uuid> = sqlx::query_scalar(
        "UPDATE game_players p SET told = true FROM app_installations i \
         WHERE i.id = p.installation_id AND i.app_id = $1 AND i.workspace_id = $2 \
         AND p.user_id = $3 AND p.since < $4 RETURNING p.id",
    )
    .bind(app.as_uuid())
    .bind(workspace.as_uuid())
    .bind(user.as_uuid())
    .bind(seat.since)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(Some((of, player.map(GamePlayerId::from_uuid), official)))
}

/// The id of the app that serves there, if this server registered it itself as one of YAPP's own,
/// and it runs there now: not taken from everybody, nor switched off in that community.
async fn official(conn: &mut PgConnection, served: Served) -> sqlx::Result<Option<String>> {
    let id = concat!(
        "SELECT a.manifest_id FROM app_installations i JOIN apps a ON a.id = i.app_id \
         WHERE a.id = $1 AND i.workspace_id = $2 AND a.official AND ",
        installation_live!()
    );
    let id = sqlx::query_scalar(id).bind(served.app.as_uuid());
    let id = id.bind(served.workspace.as_uuid());
    id.fetch_optional(conn).await
}

/// An app may have been removed or switched off somewhere: once this returns, no page is told a
/// name any more where its program is one of those.
pub(super) async fn recheck_names(state: &AppState) {
    // Whoever comes read it before that, and is at the table by now, or reads it after.
    let _nobody_comes = state.tables.numbers.write().await;
    for served in state.tables.where_names_are_given() {
        let still = async {
            let mut conn = state.pool.acquire().await?;
            official(&mut conn, served).await
        };
        match still.await {
            Ok(Some(_)) => continue,
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(error = %e, "looking whether a game's program is ours failed");
            }
        }
        state.tables.gives_no_names(served);
    }
}

async fn table_of(
    conn: &mut PgConnection,
    channel: ChannelId,
    game: GameId,
) -> Result<Option<TableOf>, AppError> {
    let row: Option<(String, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT g.name, g.app_id, c.workspace_id FROM games g CROSS JOIN channels c \
         WHERE g.id = $1 AND c.id = $2",
    )
    .bind(game.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(conn)
    .await?;
    let Some((name, app, workspace)) = row else {
        return Ok(None);
    };
    let name = GameLabel::parse(&name)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("stored game: {e}")))?;
    Ok(Some(TableOf {
        channel,
        game,
        name,
        app: app.map(AppId::from_uuid),
        workspace: workspace.map(WorkspaceId::from_uuid),
    }))
}

/// Up to `most` players the program of `installation` has to forget, those who took it back
/// first in front.
pub(super) async fn to_forget(
    pool: &PgPool,
    installation: InstallationId,
    most: usize,
) -> Result<Vec<GamePlayerId>, AppError> {
    let players: Vec<Uuid> = sqlx::query_scalar(
        "SELECT player_id FROM game_players_to_forget WHERE installation_id = $1 \
         AND tell_at <= now() AND tell_at > now() - make_interval(days => $3) \
         ORDER BY tell_at, player_id LIMIT $2",
    )
    .bind(installation.as_uuid())
    .bind(i64::try_from(most).unwrap_or(i64::MAX))
    .bind(ASKED_FOR_DAYS)
    .fetch_all(pool)
    .await?;
    Ok(players.into_iter().map(GamePlayerId::from_uuid).collect())
}

/// The program of `installation` says it forgot `player`.
pub(super) async fn forgotten(
    pool: &PgPool,
    installation: InstallationId,
    player: GamePlayerId,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM game_players_to_forget WHERE player_id = $1 AND installation_id = $2")
        .bind(player.as_uuid())
        .bind(installation.as_uuid())
        .execute(pool)
        .await?;
    Ok(())
}

/// Let go of the numbers no program said it forgot in time. Returns how many.
pub async fn sweep(pool: &PgPool) -> Result<u64, AppError> {
    let gone = sqlx::query(
        "DELETE FROM game_players_to_forget WHERE tell_at <= now() - make_interval(days => $1)",
    )
    .bind(ASKED_FOR_DAYS)
    .execute(pool)
    .await?;
    Ok(gone.rows_affected())
}

/// [`sweep`] now and then, until shutdown.
pub fn spawn_sweeper(state: AppState) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(SWEEP_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = state.shutdown.cancelled() => return,
            }
            match sweep(&state.pool).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(numbers = n, "games' programs never said they forgot"),
                Err(e) => tracing::warn!(error = %e, "sweeping players' old numbers failed"),
            }
        }
    });
}

/// An app that knows the person whose export it is.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub(crate) struct Exported {
    app: String,
    workspace: String,
    workspace_id: Uuid,
    /// What it knows them by.
    number: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    since: OffsetDateTime,
}

pub(crate) async fn for_export(pool: &PgPool, user: UserId) -> Result<Vec<Exported>, AppError> {
    let rows = sqlx::query_as(
        "SELECT u.display_name AS app, w.name AS workspace, w.id AS workspace_id, \
             p.id AS number, p.since \
         FROM game_players p JOIN app_installations i ON i.id = p.installation_id \
         JOIN users u ON u.id = i.bot_id JOIN workspaces w ON w.id = i.workspace_id \
         WHERE p.user_id = $1 ORDER BY p.since, p.id",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows)
}
