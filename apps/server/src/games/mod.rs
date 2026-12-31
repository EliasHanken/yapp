//! Games (`games.v1`, ADR-0021): those whoever runs the server approved, each kept as one
//! file, a package ([`yapp_web_game::package`]). Everyone signed in lists and fetches them.
//! Only the server's own command adds and removes them ([`operator`]), but for those that come
//! with the server ([`shipped`]). People sit down at them
//! in channels, so that others see it and play too ([`seats`]), and their
//! games' pages talk to each other at a table ([`tables`], [`table_line`]). A game's own program,
//! on its host's computer, may be there too ([`programs`], [`program_line`]), and knows people
//! by numbers of its own ([`players`]). A message can ask people to one ([`play_cards`]).

mod copies;
mod exports;
pub mod http;
pub mod operator;
pub mod play_cards;
pub mod players;
pub mod program_line;
pub mod programs;
pub mod seats;
pub mod shipped;
pub mod table_line;
pub mod tables;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, header};
use sqlx::PgPool;
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::{AppId, GameDigest, GameId, GameLabel, UserId, WorkspaceId};
use yapp_protocol::games::{GameDto, GameKind};

use crate::app::AppState;
use crate::apps::live::{app_live, installation_live};
use crate::attachments::{OCTET_STREAM, served_file_headers};
use crate::error::AppError;

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    name: String,
    maker: String,
    version: String,
    licence: String,
    by_keyboard: bool,
    places: Option<i16>,
    size: i64,
    digest: String,
    app_id: Option<Uuid>,
    /// Of the one who asks, for a game that isn't everywhere.
    only_in: Option<Vec<Uuid>>,
    /// The id of its program's app, if that's an official one that runs.
    official: Option<String>,
}

impl TryFrom<Row> for GameDto {
    type Error = AppError;

    fn try_from(row: Row) -> Result<GameDto, AppError> {
        let odd = |what: &str| AppError::Internal(anyhow::anyhow!("stored game: {what}"));
        let label = |text: &str| GameLabel::parse(text).map_err(|e| odd(&e.to_string()));
        Ok(GameDto {
            id: GameId::from_uuid(row.id),
            kind: GameKind::Web,
            name: label(&row.name)?,
            maker: label(&row.maker)?,
            version: label(&row.version)?,
            licence: label(&row.licence)?,
            by_keyboard: row.by_keyboard,
            places: read_places(row.places)?,
            size: u64::try_from(row.size).map_err(|_| odd("size"))?,
            digest: GameDigest::parse(&row.digest).map_err(|_| odd("digest"))?,
            program: row.app_id.map(AppId::from_uuid),
            only_in: (row.only_in)
                .map(|those| those.into_iter().map(WorkspaceId::from_uuid).collect()),
            comes_with_server: false,
        })
    }
}

/// How many can play at one table, as stored.
fn read_places(stored: Option<i16>) -> Result<Option<u8>, AppError> {
    let places = stored.map(u8::try_from).transpose();
    places.map_err(|e| AppError::Internal(e.into()))
}

/// The games `person` may play, by name. Those that come with the server only where they're in a
/// community that added its bot, and `only_in` is those where it runs. That may be none, while an
/// instance admin or the community's switched it off: apps delete what a game kept once it isn't
/// on their list, and it may come back.
pub async fn list_for(state: &AppState, person: UserId) -> Result<Vec<GameDto>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "SELECT g.id, g.name, g.maker, g.version, g.licence, g.by_keyboard, g.places, g.size, g.digest, \
                g.app_id, \
                CASE WHEN a.official THEN ARRAY( \
                    SELECT i.workspace_id FROM app_installations i \
                    JOIN memberships m ON m.workspace_id = i.workspace_id AND m.user_id = $1 \
                    WHERE i.app_id = a.id AND ",
        installation_live!(),
        " ORDER BY i.workspace_id) END AS only_in, \
                CASE WHEN a.official AND ",
        app_live!(),
        " THEN a.manifest_id END AS official \
         FROM games g LEFT JOIN apps a ON a.id = g.app_id \
         WHERE a.official IS NOT TRUE OR EXISTS ( \
             SELECT 1 FROM app_installations i \
             JOIN memberships m ON m.workspace_id = i.workspace_id AND m.user_id = $1 \
             WHERE i.app_id = a.id) \
         ORDER BY lower(g.name)",
    ))
    .bind(person.as_uuid())
    .fetch_all(&state.pool)
    .await?;
    let read = |row: Row| {
        let comes_with_server = state
            .shipped_pages
            .is_ours(row.official.as_deref(), &row.digest);
        let game = GameDto::try_from(row)?;
        Ok(GameDto {
            comes_with_server,
            ..game
        })
    };
    rows.into_iter().map(read).collect()
}

/// Every game, by name, for whoever runs the server.
pub async fn list(pool: &PgPool) -> Result<Vec<GameDto>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, maker, version, licence, by_keyboard, places, size, digest, app_id, \
         NULL::uuid[] AS only_in, NULL::text AS official FROM games \
         ORDER BY lower(name)",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(GameDto::try_from).collect()
}

/// The package of `game` with this digest, if it's still the one that is offered. To an app
/// that `takes_gzip`, packed with it if there's a copy ([`copies`]).
async fn package(
    state: &AppState,
    game: GameId,
    digest: &GameDigest,
    takes_gzip: bool,
) -> Result<(HeaderMap, Body), AppError> {
    let row: Option<(Uuid, i64)> =
        sqlx::query_as("SELECT package, size FROM games WHERE id = $1 AND digest = $2")
            .bind(game.as_uuid())
            .bind(digest.as_str())
            .fetch_optional(&state.pool)
            .await?;
    let (package, size) = row.ok_or(AppError::NotFound)?;
    let answer = |file, size| {
        let mut headers = served_file_headers(OCTET_STREAM, size, "attachment")?;
        // The same address has two answers.
        headers.insert(
            header::VARY,
            HeaderValue::from_name(header::ACCEPT_ENCODING),
        );
        Ok((headers, Body::from_stream(ReaderStream::new(file))))
    };
    if takes_gzip && let Some((copy, size)) = copies::open(&state.objects, package).await {
        let (mut headers, body) = answer(copy, size)?;
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        return Ok((headers, body));
    }
    let file = state
        .objects
        .open(&package.to_string())
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    answer(file, size)
}
