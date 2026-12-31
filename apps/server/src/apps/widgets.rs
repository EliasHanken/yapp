//! Widgets (M3 slice 6, ADR-0016 section 8): a bot sets what its widget shows in a
//! channel, and people who can read the channel get it.
//!
//! - **Who may set one**: the bot of an installation approved for `widgets`, for a widget
//!   its approved manifest declares, in a channel it may post in; checked in the bot
//!   API's order (limits, scope, read rule, then the widget's own rule). The content is
//!   checked strictly ([`WidgetTree`]).
//! - **Who sees it**: anyone who can read the channel, while the installation is enabled,
//!   not switched off, approved for `widgets`, its bot can read the channel, and its
//!   approved manifest still declares the widget.
//! - **Its buttons** send the bot interactions (section 7) under the `widgets` scope.

use sqlx::types::Json;
use sqlx::{FromRow, PgConnection};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_app_content::tree::{WidgetTree, has_button};
use yapp_app_manifest::{Scope, WidgetSlot};
use yapp_domain::{ChannelId, InstallationId, UserId};
use yapp_protocol::gateway::ServerFrame;
use yapp_protocol::widgets::{SetWidgetRequest, WidgetDto, WidgetNode, WidgetsResponse};

use crate::app::AppState;
use crate::apps::api::{count, may_post, require};
use crate::apps::bot::BotPrincipal;
use crate::apps::commands::{self, Reachable};
use crate::apps::limits::Use;
use crate::authz;
use crate::error::AppError;

#[derive(FromRow)]
struct Row {
    installation_id: Uuid,
    widget_id: String,
    content: Json<Vec<WidgetNode>>,
    rev: i64,
    updated_at: OffsetDateTime,
}

/// `installation`, if its bot may set widget `widget` in `channel`, or people may press
/// its buttons there: reachable by `widgets`, the widget in its approved manifest.
async fn declaring(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
    installation: InstallationId,
    widget: &str,
) -> Result<Reachable, AppError> {
    commands::reachable_one(conn, person, channel, Scope::Widgets, installation)
        .await?
        .filter(|r| {
            let mut widgets = r.manifest.widgets_in(WidgetSlot::ChannelDetails);
            widgets.any(|w| w.id == widget)
        })
        .ok_or(AppError::NotFound)
}

/// `PUT /v1/bot/channels/{id}/widgets/{widget_id}`: what the widget shows now.
pub async fn set(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    widget: &str,
    req: SetWidgetRequest,
) -> Result<WidgetDto, AppError> {
    count(state, bot, Use::Write(channel))?;
    require(bot, Scope::Widgets)?;
    let tree = WidgetTree::parse(req.content).map_err(AppError::InvalidRequest)?;
    let mut conn = state.pool.acquire().await?;
    may_post(&mut conn, bot, channel).await?;
    let to = declaring(&mut conn, bot.user.id, channel, bot.installation, widget).await?;
    let row: Row = sqlx::query_as(
        "INSERT INTO app_widgets (installation_id, widget_id, channel_id, content) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (installation_id, widget_id, channel_id) DO UPDATE \
         SET content = EXCLUDED.content, rev = app_widgets.rev + 1, updated_at = now() \
         RETURNING installation_id, widget_id, content, rev, updated_at",
    )
    .bind(bot.installation.as_uuid())
    .bind(widget)
    .bind(channel.as_uuid())
    .bind(Json(tree.as_slice()))
    .fetch_one(&mut *conn)
    .await?;
    drop(conn);
    changed(state, channel);
    Ok(dto(&to, row))
}

/// `DELETE /v1/bot/channels/{id}/widgets/{widget_id}`: show nothing (done if nothing was).
pub async fn clear(
    state: &AppState,
    bot: &BotPrincipal,
    channel: ChannelId,
    widget: &str,
) -> Result<(), AppError> {
    count(state, bot, Use::Write(channel))?;
    require(bot, Scope::Widgets)?;
    let mut conn = state.pool.acquire().await?;
    may_post(&mut conn, bot, channel).await?;
    declaring(&mut conn, bot.user.id, channel, bot.installation, widget).await?;
    let gone = sqlx::query(
        "DELETE FROM app_widgets \
         WHERE installation_id = $1 AND widget_id = $2 AND channel_id = $3",
    )
    .bind(bot.installation.as_uuid())
    .bind(widget)
    .bind(channel.as_uuid())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if gone > 0 {
        changed(state, channel);
    }
    Ok(())
}

/// `GET /v1/channels/{id}/widgets`: the widgets `person` sees in `channel`, by bot name
/// then as each manifest lists them.
pub async fn list(
    state: &AppState,
    person: UserId,
    channel: ChannelId,
) -> Result<WidgetsResponse, AppError> {
    let mut conn = state.pool.acquire().await?;
    if !authz::can_read(&mut conn, person, channel).await? {
        return Err(AppError::NotFound);
    }
    let reachable = commands::reachable(&mut conn, person, channel, Scope::Widgets).await?;
    let installations: Vec<Uuid> = reachable
        .iter()
        .map(|r| r.to.installation.as_uuid())
        .collect();
    let mut rows: Vec<Row> = sqlx::query_as(
        "SELECT installation_id, widget_id, content, rev, updated_at FROM app_widgets \
         WHERE channel_id = $1 AND installation_id = ANY($2)",
    )
    .bind(channel.as_uuid())
    .bind(&installations)
    .fetch_all(&mut *conn)
    .await?;
    let mut widgets = Vec::new();
    for r in &reachable {
        for declared in r.manifest.widgets_in(WidgetSlot::ChannelDetails) {
            let found = rows.iter().position(|row| {
                row.installation_id == r.to.installation.as_uuid() && row.widget_id == declared.id
            });
            if let Some(at) = found {
                widgets.push(dto(r, rows.swap_remove(at)));
            }
        }
    }
    Ok(WidgetsResponse { widgets })
}

/// Who `installation` is, if people may press button `custom_id` of its widget `widget`
/// in `channel`: declared, set there, and holding that button.
pub async fn pressable(
    conn: &mut PgConnection,
    person: UserId,
    channel: ChannelId,
    installation: InstallationId,
    widget: &str,
    custom_id: &str,
) -> Result<Reachable, AppError> {
    let to = declaring(conn, person, channel, installation, widget).await?;
    let content: Option<Json<Vec<WidgetNode>>> = sqlx::query_scalar(
        "SELECT content FROM app_widgets \
         WHERE installation_id = $1 AND widget_id = $2 AND channel_id = $3",
    )
    .bind(installation.as_uuid())
    .bind(widget)
    .bind(channel.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    match content {
        Some(content) if has_button(&content.0, custom_id) => Ok(to),
        _ => Err(AppError::NotFound),
    }
}

/// Tell the channel's readers to fetch its widgets again.
fn changed(state: &AppState, channel: ChannelId) {
    state.hub.publish(
        channel,
        &ServerFrame::WidgetsChanged {
            channel_id: channel,
        },
    );
}

fn dto(r: &Reachable, row: Row) -> WidgetDto {
    let title = r
        .manifest
        .widgets()
        .iter()
        .find(|w| w.id == row.widget_id)
        .map(|w| w.title.clone())
        .unwrap_or_default();
    WidgetDto {
        installation_id: InstallationId::from_uuid(row.installation_id),
        widget_id: row.widget_id,
        title,
        bot: r.bot.clone(),
        content: row.content.0,
        rev: u64::try_from(row.rev).unwrap_or(0),
        updated_at: row.updated_at,
    }
}
