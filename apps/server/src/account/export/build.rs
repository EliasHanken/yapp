//! What goes in an export: read from the database as of now, for one person, and
//! nothing they couldn't read in the app now. Every query here is the owner's own:
//! their account row, their messages in channels they can read (the same
//! `readable_predicate` as everywhere), both sides only of their own conversations,
//! and lists the app already shows them. No column holding a secret is ever selected:
//! not the password hash, session, bot or AI tokens, recovery codes or app secrets.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{ChannelId, MessageId, UserId};
use yapp_protocol::http::{MessageDto, UserDto};

use super::names::{Names, part};
use crate::authz::readable_predicate;
use crate::error::AppError;
use crate::features::ClientFeatures;
use crate::messaging::{MessageRow, select_messages};

/// Every JSON file says what it is.
pub(super) const FORMAT: &str = "yapp-export-1";

/// What one export holds, ready to be written.
pub(super) struct Plan {
    pub made_at: OffsetDateTime,
    /// JSON and Markdown files, by name.
    pub texts: Vec<(String, Vec<u8>)>,
    /// Stored files, in the order written; those past the cap are only listed.
    pub files: Vec<FileEntry>,
}

/// One stored file the export names.
pub(super) struct FileEntry {
    /// Its object's key, if it's to be copied in.
    pub key: Option<String>,
    pub listed: FileListing,
}

/// A stored file as `files.json` lists it.
#[derive(Serialize)]
pub(super) struct FileListing {
    pub id: Uuid,
    pub kind: &'static str,
    pub name: String,
    pub size: u64,
    pub content_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<MessageId>,
    /// Where it is in the zip; none when left out.
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_out: Option<&'static str>,
}

/// Why a file isn't in the zip.
pub(super) const OVER_CAP: &str = "over the export's limit for files";
pub(super) const MISSING: &str = "missing on the server";

/// Everything a person's app may be sent, for the lists it shows.
fn every_feature() -> ClientFeatures {
    ClientFeatures {
        threads: true,
        forum: true,
        ..ClientFeatures::default()
    }
}

/// Read what `user`'s export holds. `files_cap` bounds the bytes of stored files.
pub(super) async fn plan(pool: &PgPool, user: UserId, files_cap: u64) -> Result<Plan, AppError> {
    let made_at = OffsetDateTime::now_utc();
    let mut names = Names::default();
    let mut texts = Vec::new();
    let mut files = Files::new(files_cap);

    let account = account(pool, user, &mut files).await?;
    texts.push(json_file("account.json", made_at, "account", account)?);

    let conversations = conversations(pool, user).await?;
    for conversation in &conversations {
        for m in conversation.messages.iter().filter(|m| m.author.id == user) {
            for a in &m.attachments {
                files.push(
                    a.id.as_uuid(),
                    "attachment",
                    &a.name,
                    a.size,
                    &a.content_type,
                    Some(m.id),
                );
            }
        }
    }
    for conversation in &conversations {
        let (dir, title) = match &conversation.place {
            Place::Channel {
                workspace, name, ..
            } => (format!("markdown/{}", part(&workspace.name)), name.clone()),
            Place::Direct { with } => ("markdown/direct".to_owned(), with_names(with)),
        };
        let name = names.claim(&dir, &title, ".md");
        texts.push((name, markdown(conversation, user).into_bytes()));
    }
    texts.push(json_file(
        "messages.json",
        made_at,
        "conversations",
        &conversations,
    )?);

    for (id, name, content_type, size) in stickers(pool, user).await? {
        files.push(id, "sticker", &name, size, &content_type, None);
    }
    let saved = crate::saved::list(pool, user, every_feature()).await?;
    texts.push(json_file("saved.json", made_at, "saved", saved)?);
    let scheduled = crate::scheduled::list(pool, user).await?;
    texts.push(json_file(
        "scheduled.json",
        made_at,
        "scheduled",
        scheduled,
    )?);
    let reminders = crate::reminders::list(pool, user, every_feature()).await?;
    texts.push(json_file(
        "reminders.json",
        made_at,
        "reminders",
        reminders,
    )?);
    texts.push(json_file(
        "apps.json",
        made_at,
        "apps",
        apps(pool, user).await?,
    )?);
    texts.push(json_file(
        "ai_tokens.json",
        made_at,
        "ai_tokens",
        crate::ai_tokens::for_export(pool, user).await?,
    )?);

    Ok(Plan {
        made_at,
        texts,
        files: files.entries,
    })
}

fn json_file(
    name: &str,
    made_at: OffsetDateTime,
    key: &str,
    value: impl Serialize,
) -> Result<(String, Vec<u8>), AppError> {
    let value = serde_json::to_value(value).map_err(|e| AppError::Internal(e.into()))?;
    let made_at = made_at
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| AppError::Internal(e.into()))?;
    let doc = json!({ "format": FORMAT, "made_at": made_at, key: value });
    let mut bytes = serde_json::to_vec_pretty(&doc).map_err(|e| AppError::Internal(e.into()))?;
    bytes.push(b'\n');
    Ok((name.to_owned(), bytes))
}

/// Stored files, in order, until their bytes reach the cap; the rest only listed.
struct Files {
    left: u64,
    entries: Vec<FileEntry>,
}

impl Files {
    fn new(cap: u64) -> Self {
        Files {
            left: cap,
            entries: Vec::new(),
        }
    }

    fn push(
        &mut self,
        id: Uuid,
        kind: &'static str,
        name: &str,
        size: u64,
        content_type: &str,
        message_id: Option<MessageId>,
    ) {
        let fits = size <= self.left;
        let dir = match kind {
            "sticker" => "stickers",
            "avatar" | "banner" => "profile",
            _ => "files",
        };
        // The id keeps every name apart, so none needs numbering.
        let path = match kind {
            "avatar" | "banner" => format!("{dir}/{kind}{}", extension(content_type)),
            _ => format!("{dir}/{id}-{}", part(name)),
        };
        if fits {
            self.left -= size;
        }
        self.entries.push(FileEntry {
            key: fits.then(|| id.to_string()),
            listed: FileListing {
                id,
                kind,
                name: name.to_owned(),
                size,
                content_type: content_type.to_owned(),
                message_id,
                path: fits.then_some(path),
                left_out: (!fits).then_some(OVER_CAP),
            },
        });
    }
}

/// A file extension for a profile picture's type.
fn extension(content_type: &str) -> &'static str {
    match content_type {
        "image/png" => ".png",
        "image/jpeg" => ".jpg",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        _ => ".bin",
    }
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

async fn account(pool: &PgPool, user: UserId, files: &mut Files) -> Result<Account, AppError> {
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
    let avatar = picture(pool, files, avatar, "avatar").await?;
    let banner = picture(pool, files, banner, "banner").await?;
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
    })
}

/// A profile picture, listed with the files; where it is in the zip, if it is.
async fn picture(
    pool: &PgPool,
    files: &mut Files,
    id: Option<Uuid>,
    kind: &'static str,
) -> Result<Option<String>, AppError> {
    let Some(id) = id else { return Ok(None) };
    let (content_type, size): (String, i64) =
        sqlx::query_as("SELECT content_type, size FROM profile_images WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await?;
    files.push(
        id,
        kind,
        kind,
        size.try_into().unwrap_or(0),
        &content_type,
        None,
    );
    Ok(files.entries.last().and_then(|f| f.listed.path.clone()))
}

/// A channel or conversation, with the messages the export holds from it.
#[derive(Serialize)]
struct Conversation {
    id: ChannelId,
    #[serde(flatten)]
    place: Place,
    messages: Vec<MessageDto>,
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

/// `user`'s messages in channels they can read now, and both sides of their
/// conversations; not deleted ones, nor calls' records.
async fn conversations(pool: &PgPool, user: UserId) -> Result<Vec<Conversation>, AppError> {
    const SQL: &str = concat!(
        select_messages!(),
        "JOIN channels c ON c.id = m.channel_id ",
        "WHERE (m.author_id = $1 OR c.kind = 'direct') AND m.deleted_at IS NULL ",
        "AND m.call IS NULL AND ",
        readable_predicate!("$1"),
        " ORDER BY m.channel_id, m.created_at, m.id"
    );
    let rows: Vec<MessageRow> = sqlx::query_as(SQL)
        .bind(user.as_uuid())
        .fetch_all(pool)
        .await?;
    let mut messages = rows
        .into_iter()
        .map(MessageRow::into_dto)
        .collect::<Result<Vec<_>, _>>()?;
    let mut conn = pool.acquire().await?;
    for chunk in messages.chunks_mut(1000) {
        crate::reactions::attach(&mut conn, user, chunk).await?;
    }
    drop(conn);

    let mut by_channel: BTreeMap<ChannelId, Vec<MessageDto>> = BTreeMap::new();
    for m in messages {
        by_channel.entry(m.channel_id).or_default().push(m);
    }
    let ids: Vec<Uuid> = by_channel.keys().map(|c| c.as_uuid()).collect();
    let channels: Vec<ChannelRow> = sqlx::query_as(
        "SELECT c.id, c.kind, c.name, w.id, w.name FROM channels c \
         LEFT JOIN workspaces w ON w.id = c.workspace_id WHERE c.id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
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
        let channel = ChannelId::from_uuid(id);
        out.push(Conversation {
            id: channel,
            place,
            messages: by_channel.remove(&channel).unwrap_or_default(),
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

/// One channel or conversation as Markdown, oldest first, with day headings (UTC).
fn markdown(c: &Conversation, user: UserId) -> String {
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
    let mut day = None;
    for m in &c.messages {
        let date = m.created_at.date();
        if day != Some(date) {
            let _ = writeln!(out, "## {date}\n");
            day = Some(date);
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
    out
}

async fn stickers(
    pool: &PgPool,
    user: UserId,
) -> Result<Vec<(Uuid, String, String, u64)>, AppError> {
    let rows: Vec<(Uuid, String, String, i64)> = sqlx::query_as(
        "SELECT id, name, content_type, size FROM stickers WHERE owner_id = $1 ORDER BY created_at",
    )
    .bind(user.as_uuid())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, ct, size)| (id, name, ct, size.try_into().unwrap_or(0)))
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
