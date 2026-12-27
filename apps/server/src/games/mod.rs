//! Games (`games.v1`, ADR-0021): those whoever runs the server approved, each kept as one
//! file, a package ([`yapp_web_game::package`]). Everyone signed in lists and fetches them.
//! Only the server's own command adds and removes them ([`operator`]). People sit down at them
//! in channels, so that others see it and play too ([`seats`]), and their
//! games' pages talk to each other at a table ([`tables`], [`table_line`]). A game's own program,
//! on its host's computer, may be there too ([`programs`], [`program_line`]), and knows people
//! by numbers of its own ([`players`]).

pub mod http;
pub mod operator;
pub mod players;
pub mod program_line;
pub mod programs;
pub mod seats;
pub mod table_line;
pub mod tables;

use axum::body::Body;
use axum::http::HeaderMap;
use sqlx::PgPool;
use tokio_util::io::ReaderStream;
use uuid::Uuid;
use yapp_domain::{AppId, GameDigest, GameId, GameLabel};
use yapp_protocol::games::{GameDto, GameKind};

use crate::app::AppState;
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
    size: i64,
    digest: String,
    app_id: Option<Uuid>,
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
            size: u64::try_from(row.size).map_err(|_| odd("size"))?,
            digest: GameDigest::parse(&row.digest).map_err(|_| odd("digest"))?,
            program: row.app_id.map(AppId::from_uuid),
        })
    }
}

/// Every game, by name.
pub async fn list(pool: &PgPool) -> Result<Vec<GameDto>, AppError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, maker, version, licence, by_keyboard, size, digest, app_id FROM games \
         ORDER BY lower(name)",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(GameDto::try_from).collect()
}

/// The package of `game` with this digest, if it's still the one that is offered.
async fn package(
    state: &AppState,
    game: GameId,
    digest: &GameDigest,
) -> Result<(HeaderMap, Body), AppError> {
    let row: Option<(Uuid, i64)> =
        sqlx::query_as("SELECT package, size FROM games WHERE id = $1 AND digest = $2")
            .bind(game.as_uuid())
            .bind(digest.as_str())
            .fetch_optional(&state.pool)
            .await?;
    let (package, size) = row.ok_or(AppError::NotFound)?;
    let file = state
        .objects
        .open(&package.to_string())
        .await
        .map_err(|e| AppError::Internal(e.into()))?
        .ok_or(AppError::NotFound)?;
    let headers = served_file_headers(OCTET_STREAM, size, "attachment")?;
    Ok((headers, Body::from_stream(ReaderStream::new(file))))
}
