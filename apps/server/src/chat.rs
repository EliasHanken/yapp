//! Changes to messages and reactions: committed, then published to everyone reading the
//! channel. The one path people and bots share (ADR-0016), so a bot's message reaches
//! the hub, search and threads exactly as a person's does. Callers authorize and count
//! their own limits first; each function here still runs its repository's checks. Events
//! for bots are written in each change's transaction; the sender is woken after commit.

use axum::http::StatusCode;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, ReactionEmoji, UserId};
use yapp_protocol::gateway::{ReactionChange, ServerFrame};
use yapp_protocol::http::MessageDto;

use crate::app::AppState;
use crate::attachments;
use crate::error::AppError;
use crate::hub::Audience;
use crate::messaging::{self, Content, PostOutcome, Revision};
use crate::reactions::{self, Changed};

/// What [`post`] did: `created` is false when the same `client_message_id` had already
/// posted it.
pub struct Sent {
    pub created: bool,
    pub message: MessageDto,
}

impl Sent {
    /// `201 Created` for a new message, `200 OK` for a replay.
    pub fn status(&self) -> StatusCode {
        if self.created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        }
    }
}

/// Post `content` as `author`'s message in `channel` and publish it.
pub async fn post(
    state: &AppState,
    author: UserId,
    channel: ChannelId,
    client_message_id: ClientMessageId,
    content: Content,
) -> Result<Sent, AppError> {
    let outcome =
        messaging::post_message(&state.pool, author, channel, client_message_id, content).await?;
    // A replay is published again: the first attempt may have committed and then been
    // cancelled (timeout, client disconnect) before it published. Clients drop
    // duplicates by message id, so a second delivery is harmless; a missing one is not.
    state.events_queued();
    let (created, posted) = match outcome {
        PostOutcome::Created(posted) => (true, posted),
        PostOutcome::Replayed(posted) => (false, posted),
        // Held for review: it reached no one. The HTTP post answers this (`202`).
        PostOutcome::Held(held) => {
            crate::word_filter::http::held_changed_soon(state, channel);
            return Err(AppError::Held(held));
        }
    };
    publish_post(state, channel, &posted);
    Ok(Sent {
        created,
        message: posted.message,
    })
}

/// Publish a committed post to everyone reading `channel`. Only after commit: the
/// transaction must already be durable.
pub(crate) fn publish_post(state: &AppState, channel: ChannelId, posted: &messaging::Posted) {
    let messaging::Posted {
        message,
        thread,
        follows,
        waiting_on,
        inboxes,
    } = posted;
    publish_thread_states(state, follows);
    crate::link_cards::posted(state, message);
    // Those it waits on aren't subscribed to it: only their requests list hears of it.
    crate::dm_requests::requests_changed(state, waiting_on);
    crate::inbox::announce(state, inboxes);
    match message.thread_root {
        // A reply only in a thread: never as `message.created`, and only to apps that
        // speak threads, with the thread's new summary (ADR-0015).
        Some(_) if message.seq.is_none() => {
            let reply = ServerFrame::ThreadReply {
                message: message.clone(),
            };
            state.hub.publish_to(channel, &reply, Audience::Threads);
            if let Some(thread) = thread {
                let summary = ServerFrame::ThreadUpdated {
                    thread: thread.clone(),
                };
                state.hub.publish_to(channel, &summary, Audience::Threads);
            }
        }
        _ => {
            state.hub.publish(
                channel,
                &ServerFrame::MessageCreated {
                    message: message.clone(),
                },
            );
            // A reply also sent to the channel: its thread's new summary too.
            if let Some(thread) = thread {
                let summary = ServerFrame::ThreadUpdated {
                    thread: thread.clone(),
                };
                state.hub.publish_to(channel, &summary, Audience::Threads);
            }
        }
    }
}

/// Tell each person whose state in a thread changed, on their own connections that
/// speak thread follows (and forums, for a forum post's).
pub(crate) fn publish_thread_states(state: &AppState, changed: &[crate::thread_follows::Changed]) {
    for c in changed {
        let frame = ServerFrame::ThreadState(c.state.clone());
        let audience = if c.in_forum {
            Audience::ForumFollows
        } else {
            Audience::ThreadFollows
        };
        state.hub.send_to_user_as(c.user, &frame, audience);
    }
}

/// Edit `editor`'s own `message` and publish the new text. The answer leaves reactions
/// out, as the shared frame does.
pub async fn edit(
    state: &AppState,
    editor: UserId,
    channel: ChannelId,
    message: MessageId,
    revision: Revision,
) -> Result<MessageDto, AppError> {
    let edited = messaging::edit_message(&state.pool, editor, channel, message, revision).await?;
    attachments::delete_objects(state, &edited.files).await;
    publish_edit(state, channel, &edited.message, &edited.inboxes).await;
    Ok(edited.message)
}

/// After a change to `message` committed: tell those reading `channel`, bots, and those
/// whose Activity it changed.
pub(crate) async fn publish_edit(
    state: &AppState,
    channel: ChannelId,
    message: &MessageDto,
    inboxes: &[UserId],
) {
    state.events_queued();
    let shown = crate::link_cards::with_cards(state, message).await;
    let (frame, audience) = crate::threads::updated(shown);
    state.hub.publish_to(channel, &frame, audience);
    crate::inbox::announce(state, inboxes);
    crate::link_cards::noticed(state, message);
}

/// Delete `message` as `actor` (see [`messaging::delete_message`] for who may) and
/// publish the tombstone, and the thread's new summary if it was a reply in one.
pub async fn delete(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
) -> Result<MessageDto, AppError> {
    let deleted = messaging::delete_message(&state.pool, actor, channel, message).await?;
    // It may have been their only one in the conversation whose call is direct.
    crate::direct_calls::recheck(state, actor).await;
    Ok(publish_delete(state, channel, deleted).await)
}

/// After a delete committed: forget its files and tell those reading the channel.
pub(crate) async fn publish_delete(
    state: &AppState,
    channel: ChannelId,
    deleted: messaging::Deleted,
) -> MessageDto {
    state.events_queued();
    attachments::delete_objects(state, &deleted.files).await;
    if deleted.changed {
        let (frame, audience) = crate::threads::updated(deleted.tombstone.clone());
        state.hub.publish_to(channel, &frame, audience);
        crate::apps::agents::doing::order_deleted(state, channel, deleted.tombstone.id);
        crate::link_cards::noticed(state, &deleted.tombstone);
    }
    crate::inbox::announce(state, &deleted.inboxes);
    if let Some(thread) = deleted.thread.clone() {
        let summary = ServerFrame::ThreadUpdated { thread };
        state.hub.publish_to(channel, &summary, Audience::Threads);
    }
    deleted.tombstone
}

/// Add (`on`) or remove `actor`'s `emoji` on `message`, and publish the change if there
/// was one.
pub async fn react(
    state: &AppState,
    actor: UserId,
    channel: ChannelId,
    message: MessageId,
    emoji: ReactionEmoji,
    on: bool,
) -> Result<Changed, AppError> {
    let changed = reactions::set(&state.pool, actor, channel, message, &emoji, on).await?;
    state.events_queued();
    if let Some(rev) = changed.rev {
        let change = ReactionChange {
            channel_id: channel,
            message_id: message,
            rev,
            reactions: changed.shared(),
            user_id: actor,
            emoji,
            added: on,
        };
        state.hub.publish_to(
            channel,
            &ServerFrame::ReactionChanged(change),
            changed.audience,
        );
    }
    Ok(changed)
}
