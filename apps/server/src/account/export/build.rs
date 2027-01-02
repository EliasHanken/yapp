//! What goes in an export: read from the database as of now, for one person, and
//! nothing they couldn't read in the app now. Messages, pages and files, which may be many, are
//! read a few at a time and written as they come; the rest are short lists.
//!
//! Every query here is the owner's own: their account row, their messages in channels
//! they can read (the same `readable_predicate` as everywhere), both sides only of their
//! own conversations, what they wrote in docs ([`crate::docs::export`]), and lists the app
//! already shows them. No column holding a secret is ever selected: not the password hash,
//! session, bot or AI tokens, recovery codes or app secrets.

use std::collections::HashMap;
use std::fmt::Write as _;

use futures_util::TryStreamExt as _;
use futures_util::stream::BoxStream;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::http::{MessageDto, UserDto};

use super::files::{StoredFile, extension};
use super::names::{Names, part};
use super::zipfile::ExportZip;
use crate::app::AppState;
use crate::authz::readable_predicate;
use crate::docs::export as docs;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::messaging::{MessageRow, select_messages};

/// Every JSON file says what it is.
pub(super) const FORMAT: &str = "yapp-export-1";

/// Everything a person's app may be sent, for the lists it shows.
fn every_feature() -> ClientFeatures {
    ClientFeatures {
        threads: true,
        forum: true,
        ..ClientFeatures::default()
    }
}

/// Messages read and written at a time.
const BATCH: usize = 100;

/// Bytes of short things written at a time.
const PIECE: usize = 64 * 1024;

/// Build `user`'s export as `id`. Its zip's size in bytes; nothing is left behind on
/// failure.
pub(super) async fn build(state: &AppState, id: Uuid, user: UserId) -> Result<u64, AppError> {
    let pool = &state.pool;
    let config = &state.config.exports;
    // By the database's clock, as messages' times are.
    let made_at = sqlx::query_scalar("SELECT now()").fetch_one(pool).await?;
    let objects = state.objects.clone();
    let mut zip = ExportZip::create(&config.dir, id, made_at, objects, config.files_cap)
        .await
        .map_err(internal)?;

    let account = account(pool, user, &mut zip).await?;
    json_file(&mut zip, made_at, "account", account).await?;

    let conversations = conversations(pool, user, made_at).await?;
    write_markdown(pool, &mut zip, user, made_at, &conversations).await?;
    write_messages(pool, &mut zip, user, made_at, &conversations).await?;
    for conversation in &conversations {
        add_attachments(pool, &mut zip, user, made_at, conversation.id).await?;
    }
    for sticker in stickers(pool, user).await? {
        zip.add_file(sticker).await.map_err(internal)?;
    }
    // Without docs nobody can read them in the app.
    if state.config.docs {
        write_pages(pool, &mut zip, user).await?;
        write_docs(pool, &mut zip, user, made_at).await?;
        let mentioned = docs::mentioned(state, user).await?;
        json_file(&mut zip, made_at, "doc_mentions", mentioned).await?;
    }

    let saved = crate::saved::list(pool, user, every_feature()).await?;
    json_file(&mut zip, made_at, "saved", saved).await?;
    let scheduled = crate::scheduled::list(pool, user).await?;
    json_file(&mut zip, made_at, "scheduled", scheduled).await?;
    let reminders = crate::reminders::list(pool, user, every_feature()).await?;
    json_file(&mut zip, made_at, "reminders", reminders).await?;
    let inbox = crate::inbox::for_export(pool, user).await?;
    json_file(&mut zip, made_at, "inbox", inbox).await?;
    let events = crate::channel_events::for_export(pool, user).await?;
    json_file(&mut zip, made_at, "events", events).await?;
    let apps = apps(pool, user).await?;
    json_file(&mut zip, made_at, "apps", apps).await?;
    let answers = crate::apps::asks::answers::for_export(pool, user).await?;
    json_file(&mut zip, made_at, "answers_to_bots", answers).await?;
    let ai_tokens = crate::ai_tokens::for_export(pool, user).await?;
    json_file(&mut zip, made_at, "ai_tokens", ai_tokens).await?;
    let passkeys = crate::passkeys::for_export(pool, user).await?;
    json_file(&mut zip, made_at, "passkeys", passkeys).await?;
    let players = crate::games::players::for_export(pool, user).await?;
    json_file(&mut zip, made_at, "game_players", players).await?;
    zip.finish().await.map_err(internal)
}

fn internal(e: impl Into<anyhow::Error>) -> AppError {
    AppError::Internal(e.into())
}

pub(super) fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Write `<key>.json`: what it is, and `value` as `key`.
async fn json_file(
    zip: &mut ExportZip,
    made_at: OffsetDateTime,
    key: &str,
    value: impl Serialize,
) -> Result<(), AppError> {
    let value = serde_json::to_value(value).map_err(internal)?;
    let doc = json!({ "format": FORMAT, "made_at": rfc3339(made_at), key: value });
    let mut bytes = serde_json::to_vec_pretty(&doc).map_err(internal)?;
    bytes.push(b'\n');
    zip.start(format!("{key}.json")).await.map_err(internal)?;
    zip.write(bytes).await.map_err(internal)
}

/// `object` as JSON, left open in a list of its own named `list`: its items and `]}`
/// follow.
fn with_open_list(object: impl Serialize, list: &str) -> Result<Vec<u8>, AppError> {
    let mut json = serde_json::to_vec(&object).map_err(internal)?;
    json.pop();
    json.extend_from_slice(format!(",\"{list}\":[").as_bytes());
    Ok(json)
}

/// Write one readable file per conversation.
async fn write_markdown(
    pool: &PgPool,
    zip: &mut ExportZip,
    user: UserId,
    made_at: OffsetDateTime,
    conversations: &[Conversation],
) -> Result<(), AppError> {
    let mut names = Names::default();
    for conversation in conversations {
        let (dir, title) = match &conversation.place {
            Place::Channel {
                workspace, name, ..
            } => (format!("markdown/{}", part(&workspace.name)), name.clone()),
            Place::Direct { with } => ("markdown/direct".to_owned(), with_names(with)),
        };
        let name = names.claim(&dir, &title, ".md");
        zip.start(name).await.map_err(internal)?;
        let mut text = heading(conversation);
        let mut day = None;
        let mut said = Said::read(pool, user, conversation.id, made_at);
        loop {
            let batch = said.next().await?;
            for m in &batch {
                markdown(&mut text, m, user, &mut day);
            }
            zip.write(std::mem::take(&mut text).into_bytes())
                .await
                .map_err(internal)?;
            if batch.is_empty() {
                break;
            }
        }
    }
    Ok(())
}

/// Write `messages.json`: every conversation and its messages, with their reactions.
async fn write_messages(
    pool: &PgPool,
    zip: &mut ExportZip,
    user: UserId,
    made_at: OffsetDateTime,
    conversations: &[Conversation],
) -> Result<(), AppError> {
    zip.start("messages.json".to_owned())
        .await
        .map_err(internal)?;
    let head = json!({ "format": FORMAT, "made_at": rfc3339(made_at) });
    let mut json = with_open_list(head, "conversations")?;
    for (i, conversation) in conversations.iter().enumerate() {
        json.extend_from_slice(if i > 0 { b",\n" } else { b"\n" });
        json.append(&mut with_open_list(conversation, "messages")?);
        let mut said = Said::read(pool, user, conversation.id, made_at);
        let mut first = true;
        loop {
            let mut batch = said.next().await?;
            if batch.is_empty() {
                break;
            }
            let mut conn = pool.acquire().await?;
            crate::reactions::attach(&mut conn, user, &mut batch).await?;
            drop(conn);
            for m in &batch {
                json.extend_from_slice(if first { b"\n" } else { b",\n" });
                first = false;
                serde_json::to_writer(&mut json, m).map_err(internal)?;
            }
            zip.write(std::mem::take(&mut json))
                .await
                .map_err(internal)?;
        }
        json.extend_from_slice(b"\n]}");
    }
    json.extend_from_slice(b"\n]}\n");
    zip.write(json).await.map_err(internal)
}

/// Write one Markdown file for each page of `user`'s, and copy in the pictures they and their
/// agents added to it.
async fn write_pages(pool: &PgPool, zip: &mut ExportZip, user: UserId) -> Result<(), AppError> {
    let mut names = Names::default();
    for place in docs::places(pool, user).await? {
        let Some(mut wrote) = docs::Wrote::open(pool, user, &place).await? else {
            continue;
        };
        let dir = format!("docs/{}", part(&place.name));
        let mut pictures = Vec::new();
        while let Some(page) = wrote.next_page().await? {
            if page.unreadable || !page.doc.summary.kind.is_page() {
                continue;
            }
            for picture in wrote.pictures(&page).await? {
                pictures.push(StoredFile {
                    id: picture.id,
                    kind: "doc_picture",
                    name: format!("picture{}", extension(&picture.content_type)),
                    size: picture.size.try_into().unwrap_or(0),
                    content_type: picture.content_type,
                    message_id: None,
                });
            }
            let name = names.claim(&dir, &page.doc.summary.title, ".md");
            zip.start(name).await.map_err(internal)?;
            let text = page.doc.text.into_bytes();
            zip.write(text).await.map_err(internal)?;
        }
        // They may be large: the database isn't kept waiting for them.
        drop(wrote);
        for picture in pictures {
            zip.add_file(picture).await.map_err(internal)?;
        }
    }
    Ok(())
}

/// Write `docs.json`: by workspace, the pages of `user`'s and their comments.
async fn write_docs(
    pool: &PgPool,
    zip: &mut ExportZip,
    user: UserId,
    made_at: OffsetDateTime,
) -> Result<(), AppError> {
    zip.start("docs.json".to_owned()).await.map_err(internal)?;
    let head = json!({ "format": FORMAT, "made_at": rfc3339(made_at) });
    let mut json = with_open_list(head, "workspaces")?;
    let mut first_place = true;
    for place in docs::places(pool, user).await? {
        let Some(mut wrote) = docs::Wrote::open(pool, user, &place).await? else {
            continue;
        };
        json.extend_from_slice(if first_place { b"\n" } else { b",\n" });
        first_place = false;
        json.append(&mut with_open_list(place, "pages")?);
        let mut first = true;
        while let Some(page) = wrote.next_page().await? {
            json.extend_from_slice(if first { b"\n" } else { b",\n" });
            first = false;
            serde_json::to_writer(&mut json, &page).map_err(internal)?;
            zip.write(std::mem::take(&mut json))
                .await
                .map_err(internal)?;
        }
        json.extend_from_slice(b"\n],\"comments\":[");
        let mut comments = wrote.comments();
        let mut first = true;
        while let Some(comment) = comments.try_next().await? {
            json.extend_from_slice(if first { b"\n" } else { b",\n" });
            first = false;
            serde_json::to_writer(&mut json, &comment).map_err(internal)?;
            if json.len() >= PIECE {
                zip.write(std::mem::take(&mut json))
                    .await
                    .map_err(internal)?;
            }
        }
        json.extend_from_slice(b"\n]}");
    }
    json.extend_from_slice(b"\n]}\n");
    zip.write(json).await.map_err(internal)
}

/// Copy in the files `user` sent in `channel`.
async fn add_attachments(
    pool: &PgPool,
    zip: &mut ExportZip,
    user: UserId,
    made_at: OffsetDateTime,
    channel: ChannelId,
) -> Result<(), AppError> {
    const SQL: &str = concat!(
        "SELECT a.id, a.name, a.size, a.content_type, m.id FROM attachments a \
         JOIN messages m ON m.id = a.message_id JOIN channels c ON c.id = m.channel_id \
         WHERE m.channel_id = $3 AND m.author_id = $1 AND ",
        exported!(),
        " ORDER BY m.created_at, m.id, a.position"
    );
    let mut files = sqlx::query_as::<_, (Uuid, String, i64, String, Uuid)>(SQL)
        .bind(user.as_uuid())
        .bind(made_at)
        .bind(channel.as_uuid())
        .fetch(pool);
    while let Some((id, name, size, content_type, message)) = files.try_next().await? {
        let file = StoredFile {
            id,
            kind: "attachment",
            name,
            size: size.try_into().unwrap_or(0),
            content_type,
            message_id: Some(MessageId::from_uuid(message)),
        };
        zip.add_file(file).await.map_err(internal)?;
    }
    Ok(())
}

#[derive(Serialize)]
struct Account {
    id: UserId,
    username: String,
    display_name: String,
    bio: String,
    #[serde(with = "time::serde::rfc3339")]
    joined_at: OffsetDateTime,
    presence: String,
    avatar: Option<String>,
    banner: Option<String>,
    /// The profile's extras (`profile_extras.v1`), as stored.
    #[serde(flatten)]
    extras: Extras,
    /// Who can message them (DM safety).
    dm_from: &'static str,
    /// The conversations waiting on them: pending requests and those they ignored.
    message_requests: Vec<crate::dm_requests::ExportedRequest>,
    /// Who can send them friend requests (Friends).
    friend_requests_from: &'static str,
    /// Their friends, the requests waiting on them, those they declined, and those they
    /// sent (as sent, with a date only).
    friends: crate::friends::Exported,
    /// Who their calls may connect to directly (direct calls).
    direct_connections: &'static str,
    /// Others in a call may talk to them aside (side talk).
    aside_reachable: bool,
    /// The workspaces they're in, and their own roles there (`roles.v1`).
    workspaces: Vec<crate::roles::Held>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Extras {
    status_text: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    status_clear_at: Option<OffsetDateTime>,
    local_time: bool,
    utc_offset_minutes: Option<i16>,
    colour: Option<String>,
}

/// `user`'s account, their picture and banner copied into `zip`.
async fn account(pool: &PgPool, user: UserId, zip: &mut ExportZip) -> Result<Account, AppError> {
    let (username, display_name, bio, joined_at, presence, avatar, banner): (
        String,
        String,
        String,
        OffsetDateTime,
        String,
        Option<Uuid>,
        Option<Uuid>,
    ) = sqlx::query_as(
        "SELECT username, display_name, bio, created_at, presence, avatar_id, banner_id \
         FROM users WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(user.as_uuid())
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    let extras: Extras = sqlx::query_as(
        "SELECT status_text, status_clear_at, local_time, utc_offset_minutes, colour \
         FROM users WHERE id = $1",
    )
    .bind(user.as_uuid())
    .fetch_one(pool)
    .await?;
    let dm_from = crate::dm_requests::dm_from(pool, user).await?.as_str();
    let message_requests = crate::dm_requests::exported(pool, user).await?;
    let friend_requests_from = crate::friends::requests_from(pool, user).await?.as_str();
    let friends = crate::friends::exported(pool, user).await?;
    let direct_connections = crate::direct_calls::connections(pool, user).await?.as_str();
    let aside_reachable = crate::voice::asides::reachable(pool, user).await?;
    let workspaces = crate::roles::exported(pool, user).await?;
    let avatar = picture(pool, zip, avatar, "avatar").await?;
    let banner = picture(pool, zip, banner, "banner").await?;
    Ok(Account {
        id: user,
        username,
        display_name,
        bio,
        joined_at,
        presence,
        avatar,
        banner,
        extras,
        dm_from,
        message_requests,
        friend_requests_from,
        friends,
        direct_connections,
        aside_reachable,
        workspaces,
    })
}

/// Copy a profile picture in; where it is in the zip, if it is.
async fn picture(
    pool: &PgPool,
    zip: &mut ExportZip,
    id: Option<Uuid>,
    kind: &'static str,
) -> Result<Option<String>, AppError> {
    let Some(id) = id else { return Ok(None) };
    let (content_type, size): (String, i64) =
        sqlx::query_as("SELECT content_type, size FROM profile_images WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await?;
    let file = StoredFile {
        id,
        kind,
        name: kind.to_owned(),
        size: size.try_into().unwrap_or(0),
        content_type,
        message_id: None,
    };
    zip.add_file(file).await.map_err(internal)
}

/// A channel or conversation the export holds messages from.
#[derive(Serialize)]
struct Conversation {
    id: ChannelId,
    #[serde(flatten)]
    place: Place,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Place {
    /// Your messages in a workspace's channel.
    Channel {
        workspace: Workspace,
        name: String,
        private: bool,
    },
    /// Both sides of a conversation you're in.
    Direct { with: Vec<UserDto> },
}

#[derive(Serialize)]
struct Workspace {
    id: Uuid,
    name: String,
}

fn with_names(with: &[UserDto]) -> String {
    match with {
        [] => "yourself".to_owned(),
        _ => with
            .iter()
            .map(|u| u.username.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A channel's id, kind and name, and its workspace's id and name (none for a
/// conversation).
type ChannelRow = (Uuid, String, String, Option<Uuid>, Option<String>);

/// Which messages `m` in channels `c` the export of `$1`, made at `$2`, holds: theirs in
/// channels they can read now, and both sides of their conversations; not deleted ones,
/// nor calls' records.
macro_rules! exported {
    () => {
        concat!(
            "(m.author_id = $1 OR c.kind = 'direct') AND m.deleted_at IS NULL \
             AND m.call IS NULL AND m.created_at <= $2 AND ",
            readable_predicate!("$1")
        )
    };
}
use exported;

/// The messages the export holds from one conversation, oldest first, read [`BATCH`] at
/// a time.
struct Said<'a> {
    rows: BoxStream<'a, Result<MessageRow, sqlx::Error>>,
}

impl<'a> Said<'a> {
    fn read(pool: &'a PgPool, user: UserId, channel: ChannelId, made_at: OffsetDateTime) -> Self {
        const SQL: &str = concat!(
            select_messages!(),
            "JOIN channels c ON c.id = m.channel_id WHERE m.channel_id = $3 AND ",
            exported!(),
            " ORDER BY m.created_at, m.id"
        );
        let rows = sqlx::query_as(SQL)
            .bind(user.as_uuid())
            .bind(made_at)
            .bind(channel.as_uuid())
            .fetch(pool);
        Said { rows }
    }

    /// The next ones, without their reactions; none at the end.
    async fn next(&mut self) -> Result<Vec<MessageDto>, AppError> {
        let mut batch = Vec::with_capacity(BATCH);
        while batch.len() < BATCH
            && let Some(row) = self.rows.try_next().await?
        {
            batch.push(row.into_dto()?);
        }
        Ok(batch)
    }
}

/// Where the export of `user` made at `made_at` holds messages from.
async fn conversations(
    pool: &PgPool,
    user: UserId,
    made_at: OffsetDateTime,
) -> Result<Vec<Conversation>, AppError> {
    const SQL: &str = concat!(
        "SELECT c.id, c.kind, c.name, w.id, w.name FROM channels c \
         LEFT JOIN workspaces w ON w.id = c.workspace_id WHERE c.id IN \
         (SELECT m.channel_id FROM messages m JOIN channels c ON c.id = m.channel_id WHERE ",
        exported!(),
        ")"
    );
    let channels: Vec<ChannelRow> = sqlx::query_as(SQL)
        .bind(user.as_uuid())
        .bind(made_at)
        .fetch_all(pool)
        .await?;
    let ids: Vec<Uuid> = channels.iter().map(|c| c.0).collect();
    let others: Vec<(Uuid, Uuid, String, String, bool)> = sqlx::query_as(
        "SELECT cm.channel_id, u.id, u.username, u.display_name, u.kind = 'bot' \
         FROM channel_members cm JOIN users u ON u.id = cm.user_id \
         WHERE cm.channel_id = ANY($1) AND cm.user_id <> $2 ORDER BY u.username",
    )
    .bind(&ids)
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    let mut with: HashMap<Uuid, Vec<UserDto>> = HashMap::new();
    for (channel, id, username, display_name, bot) in others {
        with.entry(channel).or_default().push(UserDto {
            id: UserId::from_uuid(id),
            username,
            display_name,
            avatar: None,
            bot,
        });
    }
    let mut out = Vec::new();
    for (id, kind, name, workspace, workspace_name) in channels {
        let place = match (workspace, workspace_name) {
            (Some(ws), Some(ws_name)) if kind != "direct" => Place::Channel {
                workspace: Workspace {
                    id: ws,
                    name: ws_name,
                },
                name,
                private: kind == "private",
            },
            _ => Place::Direct {
                with: with.remove(&id).unwrap_or_default(),
            },
        };
        out.push(Conversation {
            id: ChannelId::from_uuid(id),
            place,
        });
    }
    out.sort_by_key(sort_key);
    Ok(out)
}

fn sort_key(c: &Conversation) -> (u8, String, String) {
    match &c.place {
        Place::Channel {
            workspace, name, ..
        } => (0, workspace.name.to_lowercase(), name.to_lowercase()),
        Place::Direct { with } => (1, with_names(with), String::new()),
    }
}

/// How a conversation's Markdown file begins.
fn heading(c: &Conversation) -> String {
    let mut out = String::new();
    match &c.place {
        Place::Channel {
            workspace, name, ..
        } => {
            let _ = writeln!(out, "# #{name} ({})\n", workspace.name);
            let _ = writeln!(out, "Your messages here, oldest first. Times are UTC.\n");
        }
        Place::Direct { with } => {
            let _ = writeln!(out, "# Conversation with {}\n", with_names(with));
            let _ = writeln!(out, "Both sides, oldest first. Times are UTC.\n");
        }
    }
    out
}

/// Add `m` to `out` as Markdown, after its day's heading if it's that day's first (UTC).
fn markdown(out: &mut String, m: &MessageDto, user: UserId, day: &mut Option<time::Date>) {
    let date = m.created_at.date();
    if *day != Some(date) {
        let _ = writeln!(out, "## {date}\n");
        *day = Some(date);
    }
    let time = m.created_at.time();
    let who = if m.author.id == user {
        "You".to_owned()
    } else {
        m.author.display_name.clone()
    };
    let mut notes = Vec::new();
    if m.thread_root.is_some() {
        notes.push("in a thread");
    }
    if m.reply_to.is_some() {
        notes.push("a reply");
    }
    if m.edited_at.is_some() {
        notes.push("edited");
    }
    let notes = match notes.is_empty() {
        true => String::new(),
        false => format!(" ({})", notes.join(", ")),
    };
    let _ = writeln!(
        out,
        "**{who}** · {:02}:{:02}{notes}\n",
        time.hour(),
        time.minute()
    );
    if let Some(title) = m.forum_post.as_ref().and_then(|p| p.title.as_ref()) {
        let _ = writeln!(out, "**{title}**\n");
    }
    if !m.body.is_empty() {
        let _ = writeln!(out, "{}\n", m.body);
    }
    if let Some(gif) = &m.gif {
        let _ = writeln!(out, "GIF: {}\n", gif.title);
    }
    for a in &m.attachments {
        let _ = writeln!(out, "File: {} ({} bytes)\n", a.name, a.size);
    }
}

async fn stickers(pool: &PgPool, user: UserId) -> Result<Vec<StoredFile>, AppError> {
    let rows: Vec<(Uuid, String, String, i64)> = sqlx::query_as(
        "SELECT id, name, content_type, size FROM stickers WHERE owner_id = $1 ORDER BY created_at",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, content_type, size)| StoredFile {
            id,
            kind: "sticker",
            name,
            size: size.try_into().unwrap_or(0),
            content_type,
            message_id: None,
        })
        .collect())
}

/// Apps `user` registered: what their latest manifest says about them, and the
/// workspaces they're in that have them; never a token or the webhook secret.
async fn apps(pool: &PgPool, user: UserId) -> Result<Vec<Value>, AppError> {
    let rows: Vec<(Uuid, String, OffsetDateTime, String, String)> = sqlx::query_as(
        "SELECT a.id, a.manifest_id, a.created_at, v.version, v.manifest FROM apps a \
         JOIN LATERAL (SELECT version, manifest FROM app_versions WHERE app_id = a.id \
             ORDER BY ordinal DESC LIMIT 1) v ON true \
         WHERE a.developer_id = $1 ORDER BY a.created_at",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    let installs: Vec<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT i.app_id, CASE WHEN m.user_id IS NULL THEN NULL ELSE w.name END \
         FROM app_installations i JOIN workspaces w ON w.id = i.workspace_id \
         LEFT JOIN memberships m ON m.workspace_id = i.workspace_id AND m.user_id = $2 \
         WHERE i.app_id = ANY($1) ORDER BY w.name",
    )
    .bind(&ids)
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for (id, manifest_id, created_at, version, manifest) in rows {
        let manifest: Value = serde_json::from_str(&manifest).unwrap_or(Value::Null);
        let commands: Vec<Value> = manifest["commands"]
            .as_array()
            .map(|cs| {
                cs.iter()
                    .map(|c| json!({ "name": c["name"], "description": c["description"] }))
                    .collect()
            })
            .unwrap_or_default();
        let here: Vec<&Option<String>> = installs
            .iter()
            .filter(|(app, _)| *app == id)
            .map(|(_, ws)| ws)
            .collect();
        let yours: Vec<&String> = here.iter().filter_map(|ws| ws.as_ref()).collect();
        let elsewhere = here.len() - yours.len();
        out.push(json!({
            "id": id,
            "manifest_id": manifest_id,
            "registered_at": created_at
                .format(&time::format_description::well_known::Rfc3339)
                .map_err(|e| AppError::Internal(e.into()))?,
            "version": version,
            "name": manifest["name"],
            "description": manifest["description"],
            "commands": commands,
            "installed_in": yours,
            "installed_in_other_workspaces": elsewhere,
        }));
    }
    Ok(out)
}
