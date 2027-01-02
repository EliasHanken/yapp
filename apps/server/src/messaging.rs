//! Message persistence: idempotent, sequenced writes, paged history, and edits and
//! deletes stamped with the channel's next revision (ADR-0004 and its amendment).

use std::collections::HashMap;

use sqlx::{FromRow, PgConnection, PgPool};
use time::OffsetDateTime;
use uuid::Uuid;
use yapp_domain::{
    AttachmentId, BodyError, ChannelId, ChannelKind, ChannelMedium, ClientMessageId, EventMakers,
    Level, MAX_ATTACHMENTS_PER_MESSAGE, MessageBody, MessageId, PollOptions, PostTitle, Power,
    RoleId, RoomMakers, Seq, Switch, Tone, UserId, WorkspaceId,
};
use yapp_protocol::forward::ForwardedDto;
use yapp_protocol::http::{
    AttachmentDto, AuditAction, CallRecordDto, ChannelDto, GifDto, MessageDto, ReplyRef, ThreadDto,
    WorkspaceDto,
};
use yapp_protocol::interactions::ComponentDto;

use crate::apps::agents::orders::{self, Choice};
use crate::apps::agents::stops;
use crate::apps::asks::{self, CheckedAsk};
use crate::apps::components::Components;
use crate::apps::outbox;
use crate::authz;
use crate::blocks;
use crate::channel_events::{self, CheckedEvent};
use crate::db::is_unique_violation;
use crate::error::AppError;
use crate::games::play_cards::{self, CheckedCard, StoredCard};
use crate::inbox;
use crate::looks;
use crate::moderation;
use crate::polls::{self, CheckedPoll};
use crate::profiles::user_dto;
use crate::reactions;
use crate::standing::{self, Standing};
use crate::threads;

/// Result of a post: a new message, or the original one for a repeated idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostOutcome {
    Created(Posted),
    Replayed(Posted),
    /// The word filter held it for review (beta slice 5b), now or when first sent: it
    /// reached no one.
    Held(Box<yapp_protocol::peace::HeldDto>),
}

/// A message as posted, with what else changed with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posted {
    pub message: MessageDto,
    /// For a reply in a thread: the thread's summary, read in the same transaction, so a
    /// post that committed never fails for want of it (ADR-0015).
    pub thread: Option<ThreadDto>,
    /// Who now follows the thread, or has read further, because of this reply.
    pub follows: Vec<crate::thread_follows::Changed>,
    /// Whom the conversation waits on (pending message requests): their requests now
    /// show this message.
    pub waiting_on: Vec<UserId>,
    /// Whose Activity it changed: those it needs, and its author if it answered
    /// something.
    pub inboxes: Vec<UserId>,
}

impl PostOutcome {
    /// The message posted; none for one held for review.
    pub fn message(&self) -> Option<&MessageDto> {
        match self {
            PostOutcome::Created(p) | PostOutcome::Replayed(p) => Some(&p.message),
            PostOutcome::Held(_) => None,
        }
    }
}

/// Which page of history to read. Results are always ascending by seq.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Latest,
    Before(Seq),
    After(Seq),
}

#[derive(FromRow)]
pub(crate) struct MessageRow {
    id: Uuid,
    channel_id: Uuid,
    seq: Option<i64>,
    client_message_id: Uuid,
    body: String,
    created_at: OffsetDateTime,
    edited_at: Option<OffsetDateTime>,
    deleted_at: Option<OffsetDateTime>,
    rev: i64,
    author_id: Uuid,
    username: String,
    display_name: String,
    avatar_id: Option<Uuid>,
    author_bot: bool,
    attachments: sqlx::types::Json<Vec<AttachmentDto>>,
    reply_to: Option<Uuid>,
    reply_to_seq: Option<i64>,
    gif: Option<sqlx::types::Json<GifDto>>,
    call: Option<sqlx::types::Json<CallRecordDto>>,
    reply_to_thread_seq: Option<i64>,
    thread_root: Option<Uuid>,
    thread_seq: Option<i64>,
    components: Option<sqlx::types::Json<Vec<ComponentDto>>>,
    poll: Option<sqlx::types::Json<crate::polls::StoredPoll>>,
    event: Option<sqlx::types::Json<channel_events::StoredEvent>>,
    play: Option<sqlx::types::Json<StoredCard>>,
    ask: Option<sqlx::types::Json<yapp_protocol::asks::AskDto>>,
    silent: bool,
    /// A forum post's title (NULL once deleted) and activity: set only on a post's root.
    forum_title: Option<String>,
    forum_activity: Option<OffsetDateTime>,
    forwarded: Option<sqlx::types::Json<ForwardedDto>>,
}

impl MessageRow {
    /// Whether it shows in the channel (it has a seq): a reply only in a thread doesn't.
    fn in_channel(&self) -> bool {
        self.seq.is_some()
    }

    pub(crate) fn into_dto(self) -> Result<MessageDto, AppError> {
        let id = MessageId::from_uuid(self.id);
        let channel_id = ChannelId::from_uuid(self.channel_id);
        let author = user_dto(
            self.author_id,
            self.username,
            self.display_name,
            self.avatar_id,
            self.author_bot,
        );
        // Without `mine`, as the poll: `channel_events::attach_mine` puts that on.
        let event = self
            .event
            .map(|e| e.0.into_dto(channel_id, id, author.clone()))
            .transpose()?
            .map(Box::new);
        Ok(MessageDto {
            forum_post: self.forum_activity.map(|last_activity_at| {
                yapp_protocol::forum::ForumPostDto {
                    title: self.forum_title,
                    last_activity_at,
                }
            }),
            id,
            channel_id,
            seq: self.seq.map(seq_of).transpose()?,
            author,
            client_message_id: ClientMessageId::from_uuid(self.client_message_id),
            body: self.body,
            created_at: self.created_at,
            edited_at: self.edited_at,
            deleted: self.deleted_at.is_some(),
            rev: self.rev.max(0) as u64,
            attachments: self.attachments.0,
            reply_to: self
                .reply_to
                .map(|id| {
                    Ok::<_, AppError>(ReplyRef {
                        id: MessageId::from_uuid(id),
                        seq: self.reply_to_seq.map(seq_of).transpose()?,
                        thread_seq: self.reply_to_thread_seq.map(seq_of).transpose()?,
                    })
                })
                .transpose()?,
            reactions: None,
            gif: self.gif.map(|g| g.0),
            call: self.call.map(|c| c.0),
            thread_root: self.thread_root.map(MessageId::from_uuid),
            thread_seq: self.thread_seq.map(seq_of).transpose()?,
            // Put on by `threads::attach` where it's wanted (history, a thread's root).
            thread: None,
            components: self.components.map(|c| c.0).unwrap_or_default(),
            // Without `mine`: `polls::attach_mine` puts that on for answers to one person.
            poll: self.poll.map(|p| p.0.into_dto()).transpose()?,
            event,
            play: self.play.map(|p| p.0.into_dto()).transpose()?.map(Box::new),
            ask: self.ask.map(|a| Box::new(a.0)),
            silent: self.silent,
            forwarded: self.forwarded.map(|f| f.0),
            link_cards: None,
        })
    }
}

/// A stored seq (channel or thread) as the protocol's.
fn seq_of(stored: i64) -> Result<Seq, AppError> {
    Seq::try_from(stored).map_err(|e| AppError::Internal(e.into()))
}

/// `SELECT ... FROM messages m JOIN users u` prefix shared by message queries.
macro_rules! select_messages {
    () => {
        concat!("SELECT m.id, m.channel_id, m.seq, m.client_message_id, m.body, m.created_at, \
         m.edited_at, m.deleted_at, m.rev, m.author_id, u.username, u.display_name, u.avatar_id, \
         u.kind = 'bot' AS author_bot, \
         coalesce((SELECT json_agg(json_build_object('id', a.id, 'name', a.name, \
             'size', a.size, 'content_type', a.content_type, 'image', CASE WHEN a.width IS NULL \
             THEN NULL ELSE json_build_object('width', a.width, 'height', a.height) END, \
             'sticker', a.sticker, 'voice', CASE WHEN a.voice_ms IS NULL THEN NULL ELSE \
             json_build_object('duration_ms', a.voice_ms, 'waveform', a.voice_waveform) END, \
             'video', CASE WHEN a.video_ms IS NULL THEN NULL ELSE \
             json_build_object('duration_ms', a.video_ms, 'width', a.video_width, \
             'height', a.video_height, 'codec', a.video_codec) END) \
             ORDER BY a.position) FROM attachments a WHERE a.message_id = m.id), '[]') AS attachments, \
         m.reply_to, r.seq AS reply_to_seq, m.gif, m.call, r.thread_seq AS reply_to_thread_seq, \
         m.thread_root, m.thread_seq, m.components, m.silent, \
         fp.title AS forum_title, fp.last_activity_at AS forum_activity, m.forwarded, ", $crate::polls::poll_column!(), ", ",
         $crate::channel_events::event_column!(), ", ", $crate::games::play_cards::card_column!(), ", ",
         $crate::apps::asks::ask_column!(), " \
         FROM messages m JOIN users u ON u.id = m.author_id \
         LEFT JOIN messages r ON r.id = m.reply_to \
         LEFT JOIN forum_posts fp ON fp.root_id = m.id ")
    };
}
pub(crate) use select_messages;

/// The messages `ids`, as anyone reading them sees them. The caller checks who may.
pub(crate) async fn by_ids(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<MessageId, MessageDto>, AppError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<MessageRow> = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = ANY($1)"))
        .bind(ids)
        .fetch_all(conn)
        .await?;
    rows.into_iter()
        .map(|row| row.into_dto().map(|m| (m.id, m)))
        .collect()
}

/// How much of a thread a message's author had seen when they wrote it there: sending it
/// marks no more than that read, and finishes no more in Activity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// All of it: they're sending it now.
    All,
    /// Up to this reply, as their app says: it waited in a queue there.
    UpTo(Seq),
    /// Nobody knows: they wrote it some time ago, and the server sends it.
    Unknown,
}

impl Seen {
    /// The last reply they had seen when theirs is `own` (thread seqs), if that's known.
    fn before(self, own: i64) -> Option<i64> {
        match self {
            Seen::All => Some(own),
            Seen::UpTo(seq) => Some(seq.get().min(own)),
            Seen::Unknown => None,
        }
    }
}

/// What a new message carries: text, files, a GIF, or a mix; and what it answers, if
/// anything.
pub struct Content {
    body: String,
    attachments: Vec<AttachmentId>,
    reply_to: Option<MessageId>,
    gif: Option<GifDto>,
    thread_root: Option<MessageId>,
    also_in_channel: bool,
    components: Components,
    poll: Option<CheckedPoll>,
    event: Option<CheckedEvent>,
    play: Option<CheckedCard>,
    ask: Option<Box<CheckedAsk>>,
    silent: bool,
    /// A forum post's title: a root in a forum must have one, nothing else may.
    title: Option<PostTitle>,
    /// A forwarded copy's mark ([`crate::forwards`]).
    forwarded: Option<ForwardedDto>,
    /// The word filter may hold it for review rather than block it: someone posting
    /// text from an app (beta slice 5b).
    may_hold: bool,
    /// A held message a moderator released: past the filter and the gate already.
    released: bool,
    /// How much of its thread its author had seen.
    seen: Seen,
    /// What its author chose with it, where it's an order to an agent of theirs.
    choice: Option<Choice>,
    /// An agent there says it, which it may not while they're stopped.
    by_agent_in: Option<WorkspaceId>,
}

impl Content {
    /// One with nothing in it yet.
    fn bare() -> Self {
        Content {
            body: String::new(),
            attachments: Vec::new(),
            reply_to: None,
            gif: None,
            thread_root: None,
            also_in_channel: false,
            components: Components::default(),
            poll: None,
            event: None,
            play: None,
            ask: None,
            silent: false,
            title: None,
            forwarded: None,
            may_hold: false,
            released: false,
            seen: Seen::All,
            choice: None,
            by_agent_in: None,
        }
    }

    /// Validate a send's text and files. The text may be blank here: a message with
    /// nothing in it is refused when it's posted ([`post_message`]), as a GIF may yet
    /// join it ([`Content::with_gif`]).
    pub fn new(text: &str, attachments: Vec<AttachmentId>) -> Result<Self, AppError> {
        let body = MessageBody::parse_optional(text)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        if attachments.len() > MAX_ATTACHMENTS_PER_MESSAGE {
            return Err(AppError::InvalidRequest(format!(
                "a message carries at most {MAX_ATTACHMENTS_PER_MESSAGE} files"
            )));
        }
        Ok(Content {
            body: body.map(MessageBody::into_string).unwrap_or_default(),
            attachments,
            ..Content::bare()
        })
    }

    /// With `gif`, as the server's GIF provider has it ([`crate::gifs::Gifs::resolve`]).
    pub fn with_gif(self, gif: GifDto) -> Self {
        Content {
            gif: Some(gif),
            ..self
        }
    }

    /// Answering `message`, which must be in the same channel: a channel message, or in
    /// a thread, the root or a reply in that thread.
    pub fn replying_to(self, message: Option<MessageId>) -> Self {
        Content {
            reply_to: message,
            ..self
        }
    }

    /// In the thread under `root` (ADR-0015), if any.
    pub fn in_thread(self, root: Option<MessageId>) -> Self {
        Content {
            thread_root: root,
            ..self
        }
    }

    /// In the channel too when `also` (a reply in a thread, ADR-0015): one message with
    /// both a seq and a thread seq.
    pub fn also_in_channel(self, also: bool) -> Self {
        Content {
            also_in_channel: also,
            ..self
        }
    }

    /// A poll (#161): its question as the text, and no files or GIF.
    pub fn poll(poll: CheckedPoll) -> Self {
        Content {
            body: poll.question.as_str().to_owned(),
            poll: Some(poll),
            ..Content::bare()
        }
    }

    /// A forwarded copy, marked `forwarded`.
    pub(crate) fn forwarded_as(self, forwarded: ForwardedDto) -> Self {
        Content {
            forwarded: Some(forwarded),
            ..self
        }
    }

    /// One the word filter may hold for review (beta slice 5b), if it's text alone:
    /// anything with files, a GIF, a poll, a title, a forwarded mark or a choice is blocked
    /// instead, as the held list keeps text only.
    pub fn holdable(self) -> Self {
        Content {
            may_hold: true,
            ..self
        }
    }

    /// Written when its author had `seen` that much of its thread.
    pub fn having_seen(self, seen: Seen) -> Self {
        Content { seen, ..self }
    }

    /// An order, with what its author chose.
    pub(crate) fn with_choice(self, choice: Option<Choice>) -> Self {
        Content { choice, ..self }
    }

    /// A held message a moderator released: not screened or gated again, and its author
    /// wrote it a while ago.
    pub(crate) fn released(self) -> Self {
        Content {
            released: true,
            seen: Seen::Unknown,
            ..self
        }
    }

    /// What the word filter reads: the text, a post's title, a poll's options, what an
    /// event is called and about.
    fn screened_text(&self) -> Vec<&str> {
        let mut texts = vec![self.body.as_str()];
        texts.extend(self.title.as_ref().map(PostTitle::as_str));
        if let Some(poll) = &self.poll {
            texts.extend(poll.options.as_slice().iter().map(String::as_str));
        }
        if let Some(event) = &self.event {
            texts.extend([event.name.as_str(), event.text.as_str()]);
        }
        texts
    }

    fn holds_as_text(&self) -> bool {
        self.may_hold
            && self.attachments.is_empty()
            && self.gif.is_none()
            && self.poll.is_none()
            && self.event.is_none()
            && self.play.is_none()
            && self.ask.is_none()
            && self.title.is_none()
            && self.forwarded.is_none()
            && self.choice.is_none()
    }

    /// With a bot's buttons and select (M3 slice 5), checked by the caller's rules.
    /// An agent's, in that workspace.
    pub(crate) fn by_agent_in(self, by_agent_in: Option<WorkspaceId>) -> Self {
        Content {
            by_agent_in,
            ..self
        }
    }

    pub fn with_components(self, components: Components) -> Self {
        Content { components, ..self }
    }

    /// Sent without notifying (#165) when `silent`: no ping or mention badge, still
    /// unread.
    pub fn silently(self, silent: bool) -> Self {
        Content { silent, ..self }
    }

    /// A new forum post titled `title` (docs/plans/2026-12-17-forum.md).
    pub fn as_post(self, title: PostTitle) -> Self {
        Content {
            title: Some(title),
            ..self
        }
    }

    /// An event (docs/plans/2026-12-22-events.md), said in one line as the text.
    pub(crate) fn event(event: CheckedEvent) -> Self {
        Content {
            body: event.line(),
            event: Some(event),
            ..Content::bare()
        }
    }

    /// A game to play with whoever wants to, said in one line as the text.
    pub(crate) fn play(card: CheckedCard) -> Self {
        Content {
            body: card.body.as_str().to_owned(),
            play: Some(card),
            ..Content::bare()
        }
    }

    /// What a bot asks a yes for. The text says nothing of it.
    pub(crate) fn ask(ask: CheckedAsk) -> Self {
        Content {
            body: yapp_protocol::asks::ASK_BODY.to_owned(),
            ask: Some(Box::new(ask)),
            ..Content::bare()
        }
    }

    /// Whether it shows in the channel: not in a thread, or also sent there.
    fn in_channel(&self) -> bool {
        self.thread_root.is_none() || self.also_in_channel
    }

    fn is_empty(&self) -> bool {
        self.body.is_empty() && self.attachments.is_empty() && self.gif.is_none()
    }
}

impl From<MessageBody> for Content {
    fn from(body: MessageBody) -> Self {
        Content {
            body: body.into_string(),
            ..Content::bare()
        }
    }
}

/// Post a message, which must carry something: authorize, lock the channel row, deduplicate by
/// `(author, client_message_id)`, assign the next seq, attach its files, commit, then
/// return.
pub async fn post_message(
    pool: &PgPool,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    content: impl Into<Content>,
) -> Result<PostOutcome, AppError> {
    let content = content.into();
    if content.is_empty() {
        return Err(AppError::InvalidRequest(BodyError::Empty.to_string()));
    }
    match try_post(pool, author, channel, client_message_id, &content).await {
        // A concurrent insert of the same key in a different channel: look again.
        Err(PostError::Db(e)) if is_unique_violation(&e) => {
            try_post(pool, author, channel, client_message_id, &content)
                .await
                .map_err(Into::into)
        }
        other => other.map_err(Into::into),
    }
}

enum PostError {
    App(AppError),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for PostError {
    fn from(e: sqlx::Error) -> Self {
        PostError::Db(e)
    }
}

impl From<PostError> for AppError {
    fn from(e: PostError) -> Self {
        match e {
            PostError::App(a) => a,
            PostError::Db(d) => d.into(),
        }
    }
}

async fn try_post(
    pool: &PgPool,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    content: &Content,
) -> Result<PostOutcome, PostError> {
    let mut tx = pool.begin().await?;
    let outcome = post_within(&mut tx, author, channel, client_message_id, content).await?;
    tx.commit().await?;
    Ok(outcome)
}

/// [`post_message`]'s work inside the caller's transaction, which commits it: for a post
/// that must land together with another change (a scheduled message leaving its queue).
/// The caller publishes the result after committing, as [`crate::chat`] does.
pub(crate) async fn post_in(
    tx: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    content: &Content,
) -> Result<PostOutcome, AppError> {
    if content.is_empty() {
        return Err(AppError::InvalidRequest(BodyError::Empty.to_string()));
    }
    post_within(tx, author, channel, client_message_id, content)
        .await
        .map_err(Into::into)
}

async fn post_within(
    tx: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    content: &Content,
) -> Result<PostOutcome, PostError> {
    if content.also_in_channel && content.thread_root.is_none() {
        return Err(PostError::App(AppError::InvalidRequest(
            "only a reply in a thread can also go to the channel".to_owned(),
        )));
    }
    if let Some(workspace) = content.by_agent_in {
        stops::ensure_on(&mut *tx, workspace)
            .await
            .map_err(PostError::App)?;
    }
    // Before the channel's row lock, so nobody who may not holds it up, and again once it's
    // held: that may have been taken from them while they waited.
    authz::ensure_can_post(&mut *tx, author, channel)
        .await
        .map_err(PostError::App)?;
    if content.event.is_some() {
        channel_events::lock_workspace(&mut *tx, channel).await?;
    }
    // Serializes writers per channel (thread replies included); seq order == commit
    // order, and so is thread_seq order.
    let (last_seq, last_rev, medium): (i64, i64, String) =
        sqlx::query_as("SELECT last_seq, last_rev, medium FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel.as_uuid())
            .fetch_optional(&mut *tx)
            .await?
            // A temporary room may have ended since.
            .ok_or(PostError::App(AppError::NotFound))?;
    authz::ensure_can_post(&mut *tx, author, channel)
        .await
        .map_err(PostError::App)?;
    let forum = medium == ChannelMedium::Forum.as_str();
    check_forum_rules(forum, content).map_err(PostError::App)?;

    let existing: Option<MessageRow> = sqlx::query_as(concat!(
        select_messages!(),
        "WHERE m.author_id = $1 AND m.client_message_id = $2"
    ))
    .bind(author.as_uuid())
    .bind(client_message_id.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(row) = existing {
        if row.channel_id != channel.as_uuid()
            || row.thread_root != content.thread_root.map(|r| r.as_uuid())
            || row.in_channel() != content.in_channel()
            || row.forum_activity.is_some() != content.title.is_some()
            || row.forwarded.is_some() != content.forwarded.is_some()
            || (content.event.is_some() && row.event.is_none())
            || (content.play.is_some() && row.play.is_none())
            || !orders::is_with(
                &mut *tx,
                MessageId::from_uuid(row.id),
                content.choice.as_ref(),
            )
            .await
            .map_err(PostError::App)?
        {
            return Err(PostError::App(AppError::InvalidRequest(
                "client_message_id reused".to_owned(),
            )));
        }
        let message = row.into_dto().map_err(PostError::App)?;
        let thread = thread_of(&mut *tx, &message)
            .await
            .map_err(PostError::App)?;
        // Published again, so whoever it waits on hears of it again (as `follows` don't:
        // a thread's state is only ever news once).
        let waiting_on = crate::dm_requests::waiting_on(&mut *tx, channel)
            .await
            .map_err(|e| PostError::App(e.into()))?;
        let inboxes = inbox::needed_by(&mut *tx, channel, message.id)
            .await
            .map_err(PostError::App)?;
        return Ok(PostOutcome::Replayed(Posted {
            message,
            thread,
            follows: Vec::new(),
            waiting_on,
            inboxes,
        }));
    }
    // Before anything is counted or held: what's refused here was never there.
    let ordered = match &content.choice {
        None => None,
        Some(choice) => {
            let order = orders::Order {
                author,
                channel,
                body: &content.body,
                reply_to: content.reply_to,
                is_read: content.in_channel() && content.poll.is_none(),
            };
            let agent = orders::check(&mut *tx, &order, choice).await;
            Some((agent.map_err(PostError::App)?, choice))
        }
    };
    // Sent again after it was held: held still, not held twice (beta slice 5b).
    if let Some(held) = crate::word_filter::held::replay(&mut *tx, author, client_message_id)
        .await
        .map_err(PostError::App)?
    {
        // What's held has no choice, so this is another one.
        if content.choice.is_some() {
            return Err(PostError::App(AppError::InvalidRequest(
                "client_message_id reused".to_owned(),
            )));
        }
        return Ok(PostOutcome::Held(Box::new(held)));
    }
    if blocks::blocks_direct(&mut *tx, author, channel)
        .await
        .map_err(PostError::App)?
    {
        return Err(PostError::App(AppError::Forbidden));
    }
    // Time-outs, a lockdown's read-only hour, slow mode and the word filter (beta slice
    // 5b); a replay above went through them already, and a released message did when
    // it was first sent.
    if !content.released {
        crate::peace::before_post(&mut *tx, author, channel)
            .await
            .map_err(PostError::App)?;
        let verdict = crate::word_filter::screen(
            &mut *tx,
            author,
            channel,
            &content.screened_text(),
            content.holds_as_text(),
        )
        .await
        .map_err(PostError::App)?;
        if let crate::word_filter::Verdict::Hold(pattern) = verdict {
            let holding = crate::word_filter::held::Holding {
                body: &content.body,
                thread_root: content.thread_root,
                reply_to: content.reply_to,
                also_in_channel: content.also_in_channel,
                silent: content.silent,
            };
            let held = crate::word_filter::held::hold(
                &mut *tx,
                author,
                channel,
                client_message_id,
                holding,
                &pattern,
            )
            .await
            .map_err(PostError::App)?;
            return Ok(PostOutcome::Held(Box::new(held)));
        }
    }

    // What's in the channel quotes only a channel message: one in a thread only has no
    // seq to show older apps (ADR-0015).
    if content.in_channel()
        && let Some(original) = content.reply_to
    {
        let here: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE id = $1 AND channel_id = $2 \
             AND seq IS NOT NULL)",
        )
        .bind(original.as_uuid())
        .bind(channel.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
        if !here {
            return Err(PostError::App(AppError::InvalidRequest(
                "the message replied to isn't in this channel".to_owned(),
            )));
        }
    }
    let seq = content.in_channel().then_some(last_seq + 1);
    // Deleted roots too: a reply queued offline still sends, and a deleted root keeps
    // its thread.
    let thread_seq = match content.thread_root {
        None => None,
        Some(root) => {
            threads::check_root(&mut *tx, channel, root)
                .await
                .map_err(PostError::App)?;
            if let Some(quoted) = content.reply_to {
                threads::check_quote(&mut *tx, root, quoted)
                    .await
                    .map_err(PostError::App)?;
            }
            let rev = last_rev + 1;
            let thread_seq = threads::take_reply_seq(&mut *tx, channel, root, author, rev)
                .await
                .map_err(PostError::App)?;
            sqlx::query("UPDATE channels SET last_rev = $2 WHERE id = $1")
                .bind(channel.as_uuid())
                .bind(rev)
                .execute(&mut *tx)
                .await?;
            Some(thread_seq)
        }
    };

    let id = MessageId::new();
    sqlx::query(
        "INSERT INTO messages (id, channel_id, seq, author_id, client_message_id, body, reply_to, gif, \
         thread_root, thread_seq, components, silent, forwarded) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(id.as_uuid())
    .bind(channel.as_uuid())
    .bind(seq)
    .bind(author.as_uuid())
    .bind(client_message_id.as_uuid())
    .bind(&content.body)
    .bind(content.reply_to.map(|m| m.as_uuid()))
    .bind(content.gif.clone().map(sqlx::types::Json))
    .bind(content.thread_root.map(|m| m.as_uuid()))
    .bind(thread_seq)
    .bind(components_json(&content.components))
    .bind(content.silent)
    .bind(content.forwarded.clone().map(sqlx::types::Json))
    .execute(&mut *tx)
    .await?;
    attach(&mut *tx, id, author, channel, &content.attachments).await?;
    if let Some((agent, choice)) = ordered {
        orders::keep(&mut *tx, id, agent, choice)
            .await
            .map_err(PostError::App)?;
    }
    match (&content.title, content.thread_root) {
        // A post: its title, and its activity starting at its own time.
        (Some(title), _) => {
            sqlx::query(
                "INSERT INTO forum_posts (root_id, channel_id, title, last_activity_at) \
                 VALUES ($1, $2, $3, now())",
            )
            .bind(id.as_uuid())
            .bind(channel.as_uuid())
            .bind(title.as_str())
            .execute(&mut *tx)
            .await?;
        }
        // A reply in a post moves it up the forum's list (edits don't).
        (None, Some(root)) if forum => {
            sqlx::query(
                "UPDATE forum_posts SET last_activity_at = greatest(last_activity_at, now()) \
                 WHERE root_id = $1",
            )
            .bind(root.as_uuid())
            .execute(&mut *tx)
            .await?;
        }
        _ => {}
    }
    let seen = thread_seq.and_then(|own| content.seen.before(own));
    let follows = match content.thread_root {
        Some(root) => crate::thread_follows::after_reply(
            &mut *tx,
            channel,
            root,
            author,
            seen.unwrap_or(0),
            &content.body,
            forum,
        )
        .await
        .map_err(PostError::App)?,
        None => Vec::new(),
    };
    let answered = content.thread_root.zip(seen);
    let mut inboxes = inbox::after_answer(&mut *tx, author, content.reply_to, answered)
        .await
        .map_err(PostError::App)?;
    // A forwarded copy's words are someone else's, said elsewhere: they name nobody here.
    if content.forwarded.is_none() {
        let needed = inbox::after_post(
            &mut *tx,
            channel,
            id,
            author,
            &content.body,
            content.reply_to,
        )
        .await
        .map_err(PostError::App)?;
        inboxes.extend(needed);
    }
    if let Some(poll) = &content.poll {
        polls::create(&mut *tx, id, poll)
            .await
            .map_err(PostError::App)?;
    }
    if let Some(event) = &content.event {
        channel_events::create(&mut *tx, author, channel, id, event)
            .await
            .map_err(PostError::App)?;
    }
    if let Some(card) = &content.play {
        play_cards::create(&mut *tx, id, card).await?;
    }
    if let Some(ask) = &content.ask {
        asks::create(&mut *tx, id, ask).await?;
    }
    if let Some(seq) = seq {
        sqlx::query("UPDATE channels SET last_seq = $1 WHERE id = $2")
            .bind(seq)
            .bind(channel.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    let row: MessageRow = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = $1"))
        .bind(id.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    let message = row.into_dto().map_err(PostError::App)?;
    let thread = thread_of(&mut *tx, &message)
        .await
        .map_err(PostError::App)?;
    outbox::message_created(&mut *tx, &message)
        .await
        .map_err(PostError::App)?;
    let waiting_on = crate::dm_requests::waiting_on(&mut *tx, channel).await?;
    Ok(PostOutcome::Created(Posted {
        message,
        thread,
        follows,
        waiting_on,
        inboxes,
    }))
}

/// What a forum takes, and what only a forum takes: in a forum, a root is a post with a
/// title, and nothing goes to a running chat it doesn't have (`also_in_channel`);
/// elsewhere, nothing has a title.
fn check_forum_rules(forum: bool, content: &Content) -> Result<(), AppError> {
    let refuse = |why: &str| Err(AppError::InvalidRequest(why.to_owned()));
    match (forum, content.thread_root, &content.title) {
        (true, None, None) => refuse("posts in a forum need a title"),
        (true, Some(_), Some(_)) => refuse("a reply has no title"),
        (true, Some(_), None) if content.also_in_channel => {
            refuse("a forum has no running chat to also send a reply to")
        }
        (false, _, Some(_)) => refuse("only a forum takes posts"),
        _ => Ok(()),
    }
}

/// The summary of the thread `message` is a reply in, if it is one.
async fn thread_of(
    conn: &mut PgConnection,
    message: &MessageDto,
) -> Result<Option<ThreadDto>, AppError> {
    match message.thread_root {
        Some(root) => threads::summary(conn, root).await,
        None => Ok(None),
    }
}

/// Give `files` to `message`, in order. Each must be `author`'s unsent upload to
/// `channel`; otherwise the whole post fails.
async fn attach(
    tx: &mut PgConnection,
    message: MessageId,
    author: UserId,
    channel: ChannelId,
    files: &[AttachmentId],
) -> Result<(), PostError> {
    if files.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = files.iter().map(|f| f.as_uuid()).collect();
    let voices: Vec<bool> = sqlx::query_scalar(
        "UPDATE attachments a SET message_id = $1, position = u.ord \
         FROM unnest($2::uuid[]) WITH ORDINALITY AS u(id, ord) \
         WHERE a.id = u.id AND a.uploader_id = $3 AND a.channel_id = $4 AND a.message_id IS NULL \
         RETURNING a.voice_ms IS NOT NULL",
    )
    .bind(message.as_uuid())
    .bind(&ids)
    .bind(author.as_uuid())
    .bind(channel.as_uuid())
    .fetch_all(&mut *tx)
    .await?;
    if voices.len() != files.len() {
        return Err(PostError::App(AppError::InvalidRequest(
            "a file is missing, already sent, or belongs to another channel".to_owned(),
        )));
    }
    if voices.iter().filter(|voice| **voice).count() > 1 {
        return Err(PostError::App(AppError::InvalidRequest(
            "a message carries one voice message".to_owned(),
        )));
    }
    Ok(())
}

/// Maximum page size for history reads.
pub const MAX_PAGE: u16 = 100;

/// Read one page of history. Returns messages ascending by seq and whether more exist
/// in the direction of the page.
pub async fn history(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
    page: Page,
    limit: u16,
) -> Result<(Vec<MessageDto>, bool), AppError> {
    let limit = i64::from(limit.clamp(1, MAX_PAGE));
    let mut conn = pool.acquire().await?;
    // Someone a conversation waits on may read it to decide (DM safety).
    if !authz::can_read_history(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let (sql, bound): (&'static str, _) = match page {
        Page::Latest => (
            concat!(
                select_messages!(),
                // Thread-only replies have no seq, and Postgres puts NULLs first here.
                "WHERE m.channel_id = $1 AND m.seq IS NOT NULL ORDER BY m.seq DESC LIMIT $2"
            ),
            None,
        ),
        Page::Before(s) => (
            concat!(
                select_messages!(),
                "WHERE m.channel_id = $1 AND m.seq < $3 ORDER BY m.seq DESC LIMIT $2"
            ),
            Some(s),
        ),
        Page::After(s) => (
            concat!(
                select_messages!(),
                "WHERE m.channel_id = $1 AND m.seq > $3 ORDER BY m.seq ASC LIMIT $2"
            ),
            Some(s),
        ),
    };
    let mut q = sqlx::query_as::<_, MessageRow>(sql)
        .bind(channel.as_uuid())
        .bind(limit + 1);
    if let Some(s) = bound {
        q = q.bind(s.get());
    }
    let mut rows = q.fetch_all(&mut *conn).await?;
    let has_more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    if !matches!(page, Page::After(_)) {
        rows.reverse();
    }
    let mut messages = rows
        .into_iter()
        .map(MessageRow::into_dto)
        .collect::<Result<Vec<_>, _>>()?;
    reactions::attach(&mut conn, viewer, &mut messages).await?;
    polls::attach_mine(&mut conn, viewer, &mut messages).await?;
    channel_events::attach_mine(&mut conn, viewer, &mut messages).await?;
    threads::attach(&mut conn, &mut messages).await?;
    Ok((messages, has_more))
}

/// A message about to change, read under the channel's row lock.
pub(crate) struct Changing {
    pub(crate) author: UserId,
    pub(crate) deleted: bool,
    /// The server's record of a call (ADR-0013): it doesn't change.
    pub(crate) call_record: bool,
    /// A reply only in a thread (no channel seq): news of it goes only to apps that
    /// speak threads (ADR-0015).
    pub(crate) thread_only: bool,
    /// The thread it's a reply in, if it is one.
    pub(crate) thread_root: Option<MessageId>,
    /// A forwarded copy: its text is someone else's words, so it isn't edited.
    pub(crate) forwarded: bool,
    pub(crate) workspace: Option<WorkspaceId>,
    /// The revision the change takes.
    pub(crate) rev: i64,
}

/// Lock `channel` (serializing changes with posts) and find `message` in it, if `actor`
/// can still read it: reacting, voting and deleting your own need no more. Anyone else gets
/// `NotFound`. Asked before the channel's row lock, so nobody outside holds it up, and again
/// once it's held: they may have been kept out while they waited.
pub(crate) async fn lock_for_change(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Changing, AppError> {
    authz::ensure_can_read(tx, actor, channel).await?;
    let found = lock_message(tx, channel, message).await?;
    authz::ensure_can_read(tx, actor, channel).await?;
    Ok(found)
}

/// Lock `channel` and read `message` in it for a change, with no check of who's asking.
async fn lock_message(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
) -> Result<Changing, AppError> {
    let (last_rev, workspace): (i64, Option<Uuid>) =
        sqlx::query_as("SELECT last_rev, workspace_id FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel.as_uuid())
            .fetch_optional(&mut *tx)
            .await?
            // A temporary room may have ended since.
            .ok_or(AppError::NotFound)?;
    let found: Option<(Uuid, bool, bool, bool, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT author_id, deleted_at IS NOT NULL, call IS NOT NULL, seq IS NULL, thread_root, \
         forwarded IS NOT NULL FROM messages WHERE id = $1 AND channel_id = $2",
    )
    .bind(message.as_uuid())
    .bind(channel.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (author, deleted, call_record, thread_only, thread_root, forwarded) =
        found.ok_or(AppError::NotFound)?;
    Ok(Changing {
        author: UserId::from_uuid(author),
        deleted,
        call_record,
        thread_only,
        thread_root: thread_root.map(MessageId::from_uuid),
        forwarded,
        workspace: workspace.map(WorkspaceId::from_uuid),
        rev: last_rev + 1,
    })
}

/// Lock `channel`, serializing with every other change in it, for one that changes a
/// message without touching what it says: the revision it takes ([`take_rev`]).
pub(crate) async fn next_rev(tx: &mut PgConnection, channel: ChannelId) -> Result<i64, AppError> {
    let last: Option<i64> =
        sqlx::query_scalar("SELECT last_rev FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel.as_uuid())
            .fetch_optional(tx)
            .await?;
    Ok(last.ok_or(AppError::NotFound)? + 1)
}

/// `actor` may delete `found`, someone else's message, and in which workspace: they have
/// the power there and outrank its author. In a conversation nobody may.
pub(crate) async fn may_delete_anothers(
    tx: &mut PgConnection,
    actor: UserId,
    found: &Changing,
) -> Result<WorkspaceId, AppError> {
    may_on_author(tx, actor, found, Power::DeleteOthersMessages).await
}

/// `actor` may use `power` on `found`, someone else's message, and in which workspace:
/// they have it there and stand high enough for its author.
pub(crate) async fn may_on_author(
    tx: &mut PgConnection,
    actor: UserId,
    found: &Changing,
    power: Power,
) -> Result<WorkspaceId, AppError> {
    let workspace = found.workspace.ok_or(AppError::Forbidden)?;
    let author_level = standing::level_of(&mut *tx, found.author, workspace).await?;
    Standing::of(&mut *tx, actor, workspace)
        .await?
        .may_on(power, author_level)?;
    Ok(workspace)
}

/// Record a change under the lock: `message` and `channel` take revision `rev`.
pub(crate) async fn take_rev(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    rev: i64,
) -> Result<(), AppError> {
    sqlx::query("UPDATE messages SET rev = $2 WHERE id = $1")
        .bind(message.as_uuid())
        .bind(rev)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE channels SET last_rev = $2 WHERE id = $1")
        .bind(channel.as_uuid())
        .bind(rev)
        .execute(&mut *tx)
        .await?;
    Ok(())
}

/// Apply a change under the lock: set `rev` on the message and the channel, then read
/// the message back.
/// What a change to a message tells bots ([`outbox`]).
enum Change {
    Edited,
    DeletedBy(UserId),
}

async fn finish_change(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    rev: i64,
    change: Change,
) -> Result<MessageDto, AppError> {
    sqlx::query("UPDATE channels SET last_rev = $2 WHERE id = $1")
        .bind(channel.as_uuid())
        .bind(rev)
        .execute(&mut *tx)
        .await?;
    let row: MessageRow = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = $1"))
        .bind(message.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    let mut changed = row.into_dto()?;
    // A root keeps its thread's summary through an edit or a delete, as history shows it.
    threads::attach(&mut *tx, std::slice::from_mut(&mut changed)).await?;
    match change {
        Change::Edited => outbox::message_updated(&mut *tx, &changed).await?,
        Change::DeletedBy(actor) => {
            outbox::message_deleted(&mut *tx, channel, message, actor).await?;
        }
    }
    Ok(changed)
}

/// Change what `message` says to `body`, for something it shows that changed (an event,
/// [`crate::channel_events`]): under its channel's lock, taking revision `rev`. Whether it
/// may is the caller's business.
pub(crate) async fn rewrite(
    tx: &mut PgConnection,
    channel: ChannelId,
    message: MessageId,
    rev: i64,
    body: &str,
) -> Result<MessageDto, AppError> {
    sqlx::query("UPDATE messages SET body = $2, edited_at = now(), rev = $3 WHERE id = $1")
        .bind(message.as_uuid())
        .bind(body)
        .bind(rev)
        .execute(&mut *tx)
        .await?;
    finish_change(tx, channel, message, rev, Change::Edited).await
}

/// What an edit changes: the text always; files, the GIF and components as asked.
pub struct Revision {
    pub body: Option<MessageBody>,
    /// Files to take off it.
    pub remove: Vec<AttachmentId>,
    pub gif: GifEdit,
    /// A bot's new components; `None` keeps them.
    pub components: Option<Components>,
    /// New options for the message's poll (allowed until the first vote); `None` keeps
    /// them.
    pub poll: Option<PollOptions>,
    /// Whether those it names only now hear of it, as they would of a new message.
    pub notifies: bool,
    /// An agent there makes it: while they're stopped only as its last word.
    pub(crate) by_agent_in: Option<WorkspaceId>,
}

impl Revision {
    /// New text, everything else kept.
    pub fn text(body: Option<MessageBody>) -> Self {
        Revision {
            body,
            remove: Vec::new(),
            gif: GifEdit::Keep,
            components: None,
            poll: None,
            notifies: true,
            by_agent_in: None,
        }
    }
}

/// Replace the text of your own message. Deleted messages can't be edited.
pub async fn edit_message(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
    revision: Revision,
) -> Result<Edited, AppError> {
    let Revision {
        body,
        remove,
        gif,
        components,
        poll,
        notifies,
        by_agent_in,
    } = revision;
    let mut tx = pool.begin().await?;
    let is_stopped = match by_agent_in {
        Some(workspace) => stops::hold(&mut tx, workspace).await?,
        None => false,
    };
    let found = lock_for_change(&mut tx, actor, channel, message).await?;
    if found.author != actor {
        return Err(AppError::Forbidden);
    }
    if found.deleted {
        return Err(AppError::NotFound);
    }
    if found.call_record {
        return Err(AppError::InvalidRequest(
            "a call's record can't be edited".into(),
        ));
    }
    if found.forwarded {
        return Err(AppError::InvalidRequest(
            "a forwarded message can't be edited".into(),
        ));
    }
    // Rewriting an old message is saying something new: it takes what posting does, a block
    // stops it too, and so do a time-out and a lockdown's read-only hour (beta slice 5b).
    authz::ensure_can_post(&mut tx, actor, channel).await?;
    if blocks::blocks_direct(&mut tx, actor, channel).await? {
        return Err(AppError::Forbidden);
    }
    crate::peace::ensure_may_act(&mut tx, actor, channel).await?;
    if is_stopped {
        let adds = components.as_ref().is_some_and(|new| !new.is_empty());
        let text = body.as_ref().map(MessageBody::as_str);
        match text.filter(|_| !adds) {
            Some(text) => stops::last_word(&mut tx, actor, (channel, message), text).await?,
            None => return Err(AppError::AgentsStopped),
        }
    }
    // The word filter reads the new text; a hold is a block here, as an edit can't be
    // held without hiding the original.
    let mut texts: Vec<&str> = body.iter().map(MessageBody::as_str).collect();
    if let Some(options) = &poll {
        texts.extend(options.as_slice().iter().map(String::as_str));
    }
    if !texts.is_empty() {
        crate::word_filter::screen(&mut tx, actor, channel, &texts, false).await?;
    }
    channel_events::refuse_edit(&mut tx, message).await?;
    play_cards::refuse_edit(&mut tx, message).await?;
    asks::refuse_edit(&mut tx, message).await?;
    polls::revise(
        &mut tx,
        message,
        body.as_ref(),
        matches!(gif, GifEdit::Keep),
        poll,
    )
    .await?;
    let ids: Vec<Uuid> = remove.iter().map(|f| f.as_uuid()).collect();
    let removed: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM attachments WHERE message_id = $1 AND id = ANY($2) RETURNING id",
    )
    .bind(message.as_uuid())
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    if removed.len() != remove.len() {
        // Dropping the transaction rolls the removal back.
        return Err(AppError::InvalidRequest(
            "only this message's own files can be removed".into(),
        ));
    }
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM attachments WHERE message_id = $1")
        .bind(message.as_uuid())
        .fetch_one(&mut *tx)
        .await?;
    let gif_left = match &gif {
        GifEdit::Keep => {
            sqlx::query_scalar("SELECT gif IS NOT NULL FROM messages WHERE id = $1")
                .bind(message.as_uuid())
                .fetch_one(&mut *tx)
                .await?
        }
        GifEdit::Remove => false,
        GifEdit::Replace(_) => true,
    };
    if body.is_none() && left == 0 && !gif_left {
        return Err(AppError::InvalidRequest(
            "a message needs text, a file or a GIF: delete it instead".into(),
        ));
    }
    let (change_gif, new_gif) = match gif {
        GifEdit::Keep => (false, None),
        GifEdit::Remove => (true, None),
        GifEdit::Replace(g) => (true, Some(sqlx::types::Json(g))),
    };
    let text = body.as_ref().map_or("", MessageBody::as_str);
    let old_text: String = sqlx::query_scalar(
        "UPDATE messages m SET body = $2, edited_at = now(), rev = $3,
         gif = CASE WHEN $4 THEN $5 ELSE m.gif END,
         components = CASE WHEN $6 THEN $7 ELSE m.components END
         FROM messages old WHERE m.id = $1 AND old.id = m.id RETURNING old.body",
    )
    .bind(message.as_uuid())
    .bind(text)
    .bind(found.rev)
    .bind(change_gif)
    .bind(new_gif)
    .bind(components.is_some())
    .bind(components.as_ref().and_then(components_json))
    .fetch_one(&mut *tx)
    .await?;
    let texts = inbox::Texts {
        old: &old_text,
        new: text,
        notifies,
    };
    let inboxes = inbox::after_edit(&mut tx, channel, message, actor, texts).await?;
    let message = finish_change(&mut tx, channel, message, found.rev, Change::Edited).await?;
    tx.commit().await?;
    Ok(Edited {
        message,
        files: removed.into_iter().map(AttachmentId::from_uuid).collect(),
        inboxes,
    })
}

/// What an edit does to a message's GIF; a new one as the provider has it
/// ([`crate::gifs::Gifs::resolve`]).
pub enum GifEdit {
    Keep,
    Remove,
    Replace(GifDto),
}

/// What [`edit_message`] did.
pub struct Edited {
    pub message: MessageDto,
    /// The files it removed, whose rows are gone: delete their stored bytes.
    pub files: Vec<AttachmentId>,
    /// Whose Activity it changed.
    pub inboxes: Vec<UserId>,
}

/// Delete a message: your own, or any in a workspace channel when you are its owner or an
/// admin. The row stays as a tombstone with no text. Returns the tombstone, and whether
/// this call deleted it (false if it already was).
pub async fn delete_message(
    pool: &PgPool,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Deleted, AppError> {
    let mut tx = pool.begin().await?;
    let deleted = delete_message_in(&mut tx, actor, channel, message).await?;
    tx.commit().await?;
    Ok(deleted)
}

/// [`delete_message`] in the caller's transaction `tx`, which commits it.
pub(crate) async fn delete_message_in(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Deleted, AppError> {
    let found = lock_for_change(&mut *tx, actor, channel, message).await?;
    if found.call_record {
        return Err(AppError::InvalidRequest(
            "a call's record can't be deleted".into(),
        ));
    }
    if found.author == actor {
        asks::refuse_own_delete(&mut *tx, message).await?;
    } else {
        let ws = may_delete_anothers(&mut *tx, actor, &found).await?;
        if !found.deleted {
            let place = moderated_where(&mut *tx, channel, found.thread_only).await?;
            moderation::record_in_channel(
                &mut *tx,
                ws,
                actor,
                AuditAction::MessageDeleted,
                Some(found.author),
                &place,
                channel,
            )
            .await?;
        }
    }
    erase(tx, actor, channel, message, found).await
}

/// Delete `message`, which `author` wrote, now that `author`'s account is deleted
/// (beta slice 7): they're no longer in the channel, so nobody's access is checked.
/// [`delete_message_in`] otherwise; `tx` is the caller's, which commits it.
pub(crate) async fn delete_departed_authors_in(
    tx: &mut PgConnection,
    author: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<Deleted, AppError> {
    let found = lock_message(&mut *tx, channel, message).await?;
    if found.author != author || found.call_record {
        return Err(AppError::NotFound);
    }
    erase(tx, author, channel, message, found).await
}

/// Empty `message`, found and locked, as `actor`'s doing: the delete itself, once who
/// may has been checked.
async fn erase(
    tx: &mut PgConnection,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
    found: Changing,
) -> Result<Deleted, AppError> {
    if found.deleted {
        let row: MessageRow = sqlx::query_as(concat!(select_messages!(), "WHERE m.id = $1"))
            .bind(message.as_uuid())
            .fetch_one(&mut *tx)
            .await?;
        return Ok(Deleted {
            tombstone: row.into_dto()?,
            changed: false,
            files: Vec::new(),
            thread: None,
            inboxes: Vec::new(),
        });
    }
    sqlx::query(
        "UPDATE messages SET body = '', gif = NULL, components = NULL, deleted_at = now(), \
         rev = $2 WHERE id = $1",
    )
    .bind(message.as_uuid())
    .bind(found.rev)
    .execute(&mut *tx)
    .await?;
    // A deleted post keeps its place for its replies, but not its title: the title can
    // be the offending part.
    sqlx::query("UPDATE forum_posts SET title = NULL WHERE root_id = $1")
        .bind(message.as_uuid())
        .execute(&mut *tx)
        .await?;
    // The poll goes with its message: options and votes too (#161).
    sqlx::query("DELETE FROM polls WHERE message_id = $1")
        .bind(message.as_uuid())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM play_cards WHERE message_id = $1")
        .bind(message.as_uuid())
        .execute(&mut *tx)
        .await?;
    asks::forget(&mut *tx, message).await?;
    let event = channel_events::before_message_goes(&mut *tx, actor, message).await?;
    let mut inboxes = inbox::after_delete(&mut *tx, channel, message).await?;
    if let Some(event) = event {
        inboxes.extend(event.tell(&mut *tx, channel, message).await?);
    }
    let files: Vec<Uuid> =
        sqlx::query_scalar("DELETE FROM attachments WHERE message_id = $1 RETURNING id")
            .bind(message.as_uuid())
            .fetch_all(&mut *tx)
            .await?;
    // One reply fewer in its thread; `last_seq` stays, as the thread's cursor.
    let thread = match found.thread_root {
        Some(root) => {
            threads::reply_deleted(&mut *tx, root, found.rev).await?;
            threads::summary(&mut *tx, root).await?
        }
        None => None,
    };
    let tombstone = finish_change(
        &mut *tx,
        channel,
        message,
        found.rev,
        Change::DeletedBy(actor),
    )
    .await?;
    Ok(Deleted {
        tombstone,
        changed: true,
        files: files.into_iter().map(AttachmentId::from_uuid).collect(),
        thread,
        inboxes,
    })
}

/// Where a moderator changed or deleted a message, for the audit log: the channel, and
/// whether it was a reply only in a thread (never its text).
pub(crate) async fn moderated_where(
    tx: &mut PgConnection,
    channel: ChannelId,
    thread_only: bool,
) -> Result<String, AppError> {
    let place = moderation::name_in_log(tx, channel).await?;
    Ok(match thread_only {
        true => format!("{place}, in a thread"),
        false => place,
    })
}

/// What [`delete_message`] did.
pub struct Deleted {
    pub tombstone: MessageDto,
    /// False if the message was already deleted.
    pub changed: bool,
    /// Its files, whose rows are gone: delete their stored bytes.
    pub files: Vec<AttachmentId>,
    /// For a reply in a thread: the thread's summary afterwards.
    pub thread: Option<ThreadDto>,
    /// Whose Activity it left.
    pub inboxes: Vec<UserId>,
}

/// The channel's latest revision: every edit and delete up to it is committed.
pub async fn last_rev(pool: &PgPool, channel: ChannelId) -> Result<u64, AppError> {
    let rev: i64 = sqlx::query_scalar("SELECT last_rev FROM channels WHERE id = $1")
        .bind(channel.as_uuid())
        .fetch_one(pool)
        .await?;
    Ok(rev.max(0) as u64)
}

/// The revision of the `count`th message changed in `channel` after revision `after`, if
/// more changed after that one.
pub async fn changes_end(
    pool: &PgPool,
    channel: ChannelId,
    after: u64,
    count: i64,
) -> Result<Option<u64>, AppError> {
    let revs: Vec<i64> = sqlx::query_scalar(
        "SELECT rev FROM messages WHERE channel_id = $1 AND rev > $2 \
         ORDER BY rev OFFSET $3 LIMIT 2",
    )
    .bind(channel.as_uuid())
    .bind(after as i64)
    .bind(count.max(1) - 1)
    .fetch_all(pool)
    .await?;
    Ok(match revs[..] {
        [last, _] => Some(last.max(0) as u64),
        _ => None,
    })
}

/// Messages changed in `channel` with a revision in `(after, up_to]`, by revision, at
/// most `limit`, with reactions as `viewer` sees them; and whether more remain. Not found
/// if `viewer` can't read it, as for [`history`].
pub async fn changes(
    pool: &PgPool,
    viewer: UserId,
    channel: ChannelId,
    after: u64,
    up_to: u64,
    limit: u16,
) -> Result<(Vec<MessageDto>, bool), AppError> {
    let limit = i64::from(limit.clamp(1, MAX_PAGE));
    let mut conn = pool.acquire().await?;
    if !authz::can_read_history(&mut conn, viewer, channel).await? {
        return Err(AppError::NotFound);
    }
    let mut rows: Vec<MessageRow> = sqlx::query_as(concat!(
        select_messages!(),
        "WHERE m.channel_id = $1 AND m.rev > $2 AND m.rev <= $3 ORDER BY m.rev LIMIT $4"
    ))
    .bind(channel.as_uuid())
    .bind(after as i64)
    .bind(up_to as i64)
    .bind(limit + 1)
    .fetch_all(&mut *conn)
    .await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    let mut messages = rows
        .into_iter()
        .map(MessageRow::into_dto)
        .collect::<Result<Vec<_>, _>>()?;
    reactions::attach(&mut conn, viewer, &mut messages).await?;
    polls::attach_mine(&mut conn, viewer, &mut messages).await?;
    channel_events::attach_mine(&mut conn, viewer, &mut messages).await?;
    Ok((messages, more))
}

#[derive(FromRow)]
struct ChannelRow {
    id: Uuid,
    workspace_id: Uuid,
    name: String,
    kind: String,
    medium: String,
    last_seq: i64,
    last_read: i64,
    topic: String,
    muted: bool,
    muted_until: Option<time::OffsetDateTime>,
    slow_mode_s: i32,
    /// It's a temporary room, and who made it.
    is_room: bool,
    room_maker: Option<Uuid>,
    section_id: Option<Uuid>,
    /// Its repository on GitHub, `owner/name`.
    repository: Option<String>,
}

/// A workspace as listed for its viewer.
#[derive(sqlx::FromRow)]
struct WorkspaceRow {
    id: Uuid,
    name: String,
    #[sqlx(flatten)]
    standing: standing::StandingRow,
    /// The custom roles they hold.
    roles: Vec<Uuid>,
    sign_up_allowed: bool,
    lockdown_since: Option<time::OffsetDateTime>,
    lockdown_reason: Option<String>,
    timed_out_until: Option<time::OffsetDateTime>,
    /// The rules' version, 0 while there are none, and the one `viewer` agreed to.
    rules_version: i32,
    rules_accepted: i32,
    welcome_waits: bool,
    room_makers: String,
    event_makers: String,
    link_cards: bool,
    games: bool,
    tone: String,
    soundboard: bool,
    #[sqlx(flatten)]
    look: looks::Stored,
}

/// What the app asking for the workspace list is told, beyond what every app is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listing {
    /// Where the viewer may make sign-up links (the operator allows them, and the app
    /// knows what they are).
    pub sign_up: bool,
    /// The app speaks `moderation.v1`: slow mode, lockdowns and time-outs.
    pub moderation: bool,
    /// The app speaks `welcome.v1`: where rules wait for the viewer.
    pub welcome: bool,
    /// The app speaks `welcome.v2`: where a welcome page the viewer hasn't seen waits.
    pub welcome_waits: bool,
    /// The app speaks `voice.host.v1`: where everyone may move people.
    pub voice_host: bool,
    /// The app speaks `channel.bans.v1`: where someone keeps the viewer out.
    pub channel_bans: bool,
    /// The app speaks `roles.v1`: where the viewer stands.
    pub roles: bool,
    /// The app speaks `sections.v1`: the sections channels are in.
    pub sections: bool,
    /// The app speaks `channel.access.v1`: what roles have to do with each channel.
    pub channel_access: bool,
}

/// Workspaces `viewer` belongs to, each with only the channels `viewer` may read, and
/// what `listing` says the app is told.
pub async fn list_workspaces(
    pool: &PgPool,
    viewer: UserId,
    listing: Listing,
) -> Result<Vec<WorkspaceDto>, AppError> {
    let Listing {
        sign_up,
        moderation,
        welcome,
        welcome_waits,
        voice_host,
        channel_bans,
        roles,
        sections,
        channel_access,
    } = listing;
    let workspaces: Vec<WorkspaceRow> = sqlx::query_as(concat!(
        "SELECT w.id, w.name, w.sign_up_allowed, l.started_at AS lockdown_since, \
         l.reason AS lockdown_reason, t.until AS timed_out_until, \
         CASE WHEN w.rules = '' THEN 0 ELSE w.rules_version END AS rules_version, \
         m.rules_accepted_version AS rules_accepted, m.welcome_waits AND ",
        crate::welcome::has_words!("w"),
        " AS welcome_waits, w.room_makers, w.event_makers, w.link_cards, w.games, w.tone, \
         w.soundboard, ",
        looks::look_columns!("k"),
        ", \
         ARRAY(SELECT mr.role_id FROM member_roles mr \
             JOIN workspace_roles r ON r.id = mr.role_id \
             WHERE mr.workspace_id = w.id AND mr.user_id = $1 ORDER BY lower(r.name)) AS roles, ",
        standing::standing_columns!("m"),
        "FROM workspaces w \
         JOIN memberships m ON m.workspace_id = w.id \
         LEFT JOIN workspace_lockdowns l ON l.workspace_id = w.id \
         LEFT JOIN workspace_looks k ON k.workspace_id = w.id AND NOT k.is_last \
         LEFT JOIN member_timeouts t ON t.workspace_id = w.id AND t.user_id = $1 \
             AND t.until > now()",
        standing::join_standing!("m"),
        "WHERE m.user_id = $1 ORDER BY w.name, w.id"
    ))
    .bind(viewer.as_uuid())
    .fetch_all(pool)
    .await?;
    let channels: Vec<ChannelRow> = sqlx::query_as(concat!(
        "SELECT c.id, c.workspace_id, c.name, c.kind, c.medium, c.last_seq, \
         coalesce(rs.seq, 0) AS last_read, c.topic, c.slow_mode_s, \
         cm.user_id IS NOT NULL AS muted, cm.until AS muted_until, \
         r.channel_id IS NOT NULL AS is_room, r.made_by AS room_maker, \
         p.section_id, g.owner || '/' || g.repo AS repository \
         FROM channels c \
         LEFT JOIN channel_repositories g ON g.channel_id = c.id \
         LEFT JOIN temporary_rooms r ON r.channel_id = c.id \
         LEFT JOIN channel_places p ON p.channel_id = c.id \
         LEFT JOIN channel_sections s ON s.id = p.section_id \
         LEFT JOIN read_states rs ON rs.channel_id = c.id AND rs.user_id = $1 \
         LEFT JOIN channel_mutes cm ON cm.channel_id = c.id AND cm.user_id = $1 \
             AND (cm.until IS NULL OR cm.until > now()) \
         WHERE c.kind <> 'direct' AND ",
        authz::readable_predicate!("$1"),
        // As they were arranged: those in no section, then by section; what nobody moved in
        // the order it was made. Temporary rooms last, whatever is made after them.
        " ORDER BY r.channel_id IS NOT NULL, s.position NULLS FIRST, s.id, \
         p.position NULLS LAST, c.created_at, c.name"
    ))
    .bind(viewer.as_uuid())
    .fetch_all(pool)
    .await?;

    let mut kept_out = match channel_bans {
        true => crate::channel_bans::kept_out_of(pool, viewer).await?,
        false => Default::default(),
    };
    let mut all_sections = match sections {
        true => crate::sections::of_workspaces_of(pool, viewer).await?,
        false => Default::default(),
    };
    let access = match channel_access {
        true => crate::channel_access::of_channels_of(pool, viewer).await?,
        false => Default::default(),
    };

    workspaces
        .into_iter()
        .map(|w| {
            // One this server doesn't know can't be stored (a CHECK).
            let room_makers = RoomMakers::parse(&w.room_makers);
            let event_makers = EventMakers::parse(&w.event_makers);
            let who = w.standing.standing().ok_or_else(|| {
                AppError::Internal(anyhow::anyhow!(
                    "unknown role in database: {:?}",
                    w.standing
                ))
            })?;
            let WorkspaceRow { id, name, .. } = w;
            let chans = channels
                .iter()
                .filter(|c| c.workspace_id == id)
                .map(|c| {
                    Ok(ChannelDto {
                        id: ChannelId::from_uuid(c.id),
                        workspace_id: WorkspaceId::from_uuid(c.workspace_id),
                        name: c.name.clone(),
                        kind: ChannelKind::parse(&c.kind).ok_or_else(|| {
                            AppError::Internal(anyhow::anyhow!("unknown channel kind {:?}", c.kind))
                        })?,
                        medium: ChannelMedium::parse(&c.medium).ok_or_else(|| {
                            AppError::Internal(anyhow::anyhow!("unknown medium {:?}", c.medium))
                        })?,
                        latest_seq: Seq::try_from(c.last_seq)
                            .map_err(|e| AppError::Internal(e.into()))?,
                        last_read_seq: Seq::try_from(c.last_read)
                            .map_err(|e| AppError::Internal(e.into()))?,
                        topic: c.topic.clone(),
                        muted: c.muted,
                        muted_until: c.muted_until,
                        slow_mode_s: match moderation {
                            true => u32::try_from(c.slow_mode_s).unwrap_or(0),
                            false => 0,
                        },
                        room: c.is_room.then(|| yapp_protocol::rooms::RoomDto {
                            made_by: c.room_maker.map(UserId::from_uuid),
                        }),
                        access: access.get(&c.id).cloned().unwrap_or_default(),
                        repository: c.repository.clone(),
                    })
                })
                .collect::<Result<Vec<_>, AppError>>()?;
            let places: Vec<_> = channels
                .iter()
                .filter(|c| c.workspace_id == id)
                .map(|c| (ChannelId::from_uuid(c.id), c.section_id))
                .collect();
            let sections = all_sections.remove(&id).unwrap_or_default();
            Ok(WorkspaceDto {
                sections: crate::sections::listed(sections, &places, &who),
                id: WorkspaceId::from_uuid(id),
                name,
                sign_up_allowed: sign_up && w.sign_up_allowed && who.level() == Level::Owner,
                role: who.role(),
                channels: chans,
                lockdown: w.lockdown_since.filter(|_| moderation).map(|since| {
                    yapp_protocol::peace::LockdownDto {
                        since,
                        reason: w.lockdown_reason.unwrap_or_default(),
                    }
                }),
                timed_out_until: w.timed_out_until.filter(|_| moderation),
                rules_pending: welcome
                    && crate::welcome::rules_pending(
                        &who,
                        u32::try_from(w.rules_version).unwrap_or(0),
                        u32::try_from(w.rules_accepted).unwrap_or(0),
                    ),
                welcome_waits: welcome_waits && w.welcome_waits,
                everyone_moves: voice_host && who.everyone().has(Switch::MovePeople),
                may_start_rooms: room_makers.is_some_and(|makers| makers.include(&who)),
                may_make_events: event_makers.is_some_and(|makers| makers.include(&who)),
                everyone_starts_rooms: room_makers == Some(RoomMakers::Everyone),
                everyone_makes_events: event_makers == Some(EventMakers::Everyone),
                link_cards_off: !w.link_cards,
                games_off: !w.games,
                kept_out: (kept_out.remove(&WorkspaceId::from_uuid(id))).unwrap_or_default(),
                // An unknown spelling can't be stored (a CHECK).
                tone: Tone::parse(&w.tone).unwrap_or_default(),
                soundboard: w.soundboard,
                standing: roles.then(|| yapp_protocol::roles::StandingDto {
                    level: who.level(),
                    switches: who.switches().iter().collect(),
                    roles: w.roles.into_iter().map(RoleId::from_uuid).collect(),
                }),
                look: w.look.look(),
            })
        })
        .collect()
}

/// A message's components as stored: none when there are none.
fn components_json(c: &Components) -> Option<sqlx::types::Json<&[ComponentDto]>> {
    (!c.is_empty()).then(|| sqlx::types::Json(c.as_slice()))
}
