//! Forwarding (`forward.v1`, beta slice 9): a copy of a message's text, GIF and
//! stickers, posted as the forwarder's own where they can post, marked as forwarded. It
//! needs read access to the original and post access where it goes; anyone lacking
//! either learns only `not_found`. The mark names the source channel only if everyone
//! who can read the copy may know of the source too, and keeps no link or id to it, so the
//! copy shows its readers nothing they couldn't see anyway.

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{AttachmentId, ChannelId, ClientMessageId, MessageId, UserId};
use yapp_protocol::forward::ForwardedDto;
use yapp_protocol::http::GifDto;

use crate::app::AppState;
use crate::authz::{self, belongs_predicate};
use crate::chat::{self, Sent};
use crate::error::AppError;
use crate::messaging::Content;
use crate::stickers;

/// The message forwarded, as far as a copy takes it.
#[derive(sqlx::FromRow)]
struct Original {
    body: String,
    gif: Option<sqlx::types::Json<GifDto>>,
    call_record: bool,
    poll: bool,
    play: bool,
    /// It would be a copy without its story, and can't be answered.
    ask: bool,
    files: sqlx::types::Json<Vec<File>>,
    /// Its channel's name; `None` for a conversation, which has none to give.
    place: Option<String>,
}

#[derive(serde::Deserialize)]
struct File {
    id: Uuid,
    name: String,
    sticker: bool,
}

/// Forward `message` (in `from`) to `to` as `user`'s message `key`.
pub async fn forward(
    state: &AppState,
    user: UserId,
    to: ChannelId,
    key: ClientMessageId,
    from: ChannelId,
    message: MessageId,
) -> Result<Sent, AppError> {
    let (original, named) = {
        let mut conn = state.pool.acquire().await?;
        let original = read(&mut conn, user, from, message).await?;
        authz::ensure_can_post(&mut conn, user, to).await?;
        if original.call_record
            || original.poll
            || original.play
            || original.ask
            || original.files.iter().any(|f| !f.sticker)
        {
            return Err(AppError::InvalidRequest(
                "only text, GIFs and stickers can be forwarded".into(),
            ));
        }
        let named = match original.place.is_some() {
            true => all_know_of(&mut conn, to, from).await?,
            false => false,
        };
        (original, named)
    };
    // Each sticker becomes an unsent attachment here, sent with the copy. If the post
    // fails (or replays an earlier one), they're swept like any upload never sent.
    let mut copies: Vec<AttachmentId> = Vec::with_capacity(original.files.len());
    for file in original.files.iter() {
        let (key, name) = (file.id.to_string(), file.name.clone());
        let needed = "a sticker in that message";
        let copy = stickers::copy_sticker(state, &key, needed, to, user, name).await?;
        copies.push(copy.id);
    }
    let mut content = Content::new(&original.body, copies)?;
    if let Some(gif) = original.gif {
        content = content.with_gif(gif.0);
    }
    let mark = ForwardedDto {
        from: original.place.filter(|_| named),
    };
    chat::post(state, user, to, key, content.forwarded_as(mark)).await
}

/// `message` in `channel`, if `user` can read it there and it isn't deleted.
async fn read(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Original, AppError> {
    if !authz::can_read(conn, user, channel).await? {
        return Err(AppError::NotFound);
    }
    let found: Option<Original> = sqlx::query_as(
        "SELECT m.body, m.gif, m.call IS NOT NULL AS call_record, \
         EXISTS (SELECT 1 FROM polls p WHERE p.message_id = m.id) AS poll, \
         EXISTS (SELECT 1 FROM play_cards p WHERE p.message_id = m.id) AS play, \
         EXISTS (SELECT 1 FROM app_asks k WHERE k.message_id = m.id) AS ask, \
         coalesce((SELECT json_agg(json_build_object('id', a.id, 'name', a.name, \
             'sticker', a.sticker) ORDER BY a.position) \
             FROM attachments a WHERE a.message_id = m.id), '[]') AS files, \
         CASE WHEN c.kind = 'direct' THEN NULL ELSE c.name END AS place \
         FROM messages m JOIN channels c ON c.id = m.channel_id \
         WHERE m.id = $1 AND m.channel_id = $2 AND m.deleted_at IS NULL",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *conn)
    .await?;
    found.ok_or(AppError::NotFound)
}

/// Whether everyone in `to` belongs in `from` too: then naming `from` on a copy in `to`
/// tells them nothing new, not even someone kept out of `from`, who was told where.
async fn all_know_of(
    conn: &mut PgConnection,
    to: ChannelId,
    from: ChannelId,
) -> Result<bool, AppError> {
    const SQL: &str = concat!(
        "SELECT NOT EXISTS (SELECT 1 FROM (",
        authz::those_who!("$1", belongs_predicate!("r.user_id")),
        " UNION SELECT waiting.user_id FROM channel_members waiting WHERE waiting.channel_id = $1) \
         there JOIN channels c ON c.id = $2 WHERE NOT ",
        belongs_predicate!("there.user_id"),
        ")"
    );
    Ok(sqlx::query_scalar(SQL)
        .bind(to.as_uuid())
        .bind(from.as_uuid())
        .fetch_one(conn)
        .await?)
}
