//! What you had written in a channel and not sent, when the channel goes: a temporary
//! room that ended, a channel or workspace you're no longer in. Its rows go with it, so
//! this is gathered first, in the same transaction, and kept (in memory) until the app
//! has said so.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::{Transaction, params};
use yapp_domain::{ChannelId, MessageId};

use super::codec::{blob, uuid_at};
use super::{Cache, Timeline, attachments_from};
use crate::error::Result;

/// What you hadn't sent in a channel that's gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsent {
    pub channel: ChannelId,
    /// What it was called; empty for a conversation.
    pub name: String,
    /// Messages waiting to be sent, and those that couldn't be, in the order you wrote
    /// them.
    pub messages: Vec<UnsentMessage>,
    /// What you had typed in it and in its threads.
    pub drafts: Vec<(Timeline, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnsentMessage {
    pub text: String,
    /// The names of its files.
    pub files: Vec<String>,
}

/// [`Unsent`] the app hasn't taken yet.
#[derive(Clone, Default)]
pub(super) struct Left(Arc<Mutex<Vec<Unsent>>>);

impl Left {
    fn lock(&self) -> MutexGuard<'_, Vec<Unsent>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Delete `channels` in `tx`, keeping what wasn't sent in them. Kept before `tx`
    /// commits, so that whoever sees that a channel is gone finds it.
    pub(super) fn delete(&self, tx: &Transaction<'_>, channels: &[ChannelId]) -> Result<()> {
        let ids: Vec<_> = channels.iter().map(|c| blob(c.as_uuid())).collect();
        super::deleting_messages_of(tx, &ids, || {
            for (channel, id) in channels.iter().zip(&ids) {
                let unsent = gather(tx, *channel)?;
                tx.execute("DELETE FROM channels WHERE id = ?1", [id])?;
                super::writer::wipe();
                let mut left = self.lock();
                left.retain(|u| u.channel != *channel);
                left.extend(unsent);
            }
            Ok(())
        })
    }
}

/// What isn't sent in `channel`; `None` for nothing.
fn gather(tx: &Transaction<'_>, channel: ChannelId) -> Result<Option<Unsent>> {
    let id = blob(channel.as_uuid());
    let mut stmt = tx.prepare_cached("SELECT name, draft FROM channels WHERE id = ?1")?;
    let mut found = stmt.query([&id])?;
    let Some(row) = found.next()? else {
        return Ok(None);
    };
    let (name, draft): (String, String) = (row.get(0)?, row.get(1)?);
    let mut stmt = tx.prepare_cached(
        "SELECT body, attachments, post_title, gif IS NOT NULL FROM messages
         WHERE channel_id = ?1 AND state <> 'sent' AND NOT deleted ORDER BY local_id",
    )?;
    let messages = stmt.query_map([&id], |r| {
        let (body, title): (String, Option<String>) = (r.get(0)?, r.get(2)?);
        let files = attachments_from(&r.get::<_, String>(1)?);
        let gif = r.get::<_, bool>(3)?.then(|| "GIF".to_owned());
        Ok(UnsentMessage {
            text: match title {
                Some(title) => format!("{title}\n{body}"),
                None => body,
            },
            files: files.into_iter().map(|f| f.name).chain(gif).collect(),
        })
    })?;
    let messages = messages.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut stmt = tx.prepare_cached(
        "SELECT root_id, text FROM thread_drafts WHERE channel_id = ?1 ORDER BY root_id",
    )?;
    let threads = stmt.query_map(params![&id], |r| {
        let root = MessageId::from_uuid(uuid_at(r, 0)?);
        Ok((Timeline::Thread { channel, root }, r.get(1)?))
    })?;
    let mut drafts = vec![(Timeline::Channel(channel), draft)];
    drafts.extend(threads.collect::<rusqlite::Result<Vec<_>>>()?);
    drafts.retain(|(_, text)| !text.trim().is_empty());
    let unsent = Unsent {
        channel,
        name,
        messages,
        drafts,
    };
    Ok((!unsent.messages.is_empty() || !unsent.drafts.is_empty()).then_some(unsent))
}

/// The cached channels that aren't in `keep`.
pub(super) fn missing(tx: &Transaction<'_>, keep: &BTreeSet<Vec<u8>>) -> Result<Vec<ChannelId>> {
    let mut stmt = tx.prepare_cached("SELECT id FROM channels")?;
    let all = stmt.query_map([], |r| Ok(ChannelId::from_uuid(uuid_at(r, 0)?)))?;
    let mut all = all.collect::<rusqlite::Result<Vec<_>>>()?;
    all.retain(|c| !keep.contains(&blob(c.as_uuid())));
    Ok(all)
}

impl Cache {
    /// Take what you hadn't sent in channels that went, once: those `known` doesn't know
    /// any more, as the lists last read say.
    pub fn take_unsent(&self, known: impl Fn(ChannelId) -> bool) -> Vec<Unsent> {
        let mut left = self.inner.left.lock();
        let (stay, gone) = left.drain(..).partition(|u| known(u.channel));
        *left = stay;
        gone
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::{
        AttachmentId, ChannelKind, ClientMessageId, MessageBody, Role, Seq, UserId, WorkspaceId,
    };
    use yapp_protocol::http::{AttachmentDto, ChannelDto, UserDto, WorkspaceDto};

    use super::super::Draft;
    use super::*;

    fn workspace(channels: &[ChannelId]) -> WorkspaceDto {
        let id = WorkspaceId::new();
        let channel = |c: &ChannelId| ChannelDto {
            id: *c,
            workspace_id: id,
            name: "adas-room".into(),
            kind: ChannelKind::Public,
            medium: Default::default(),
            latest_seq: Seq::ZERO,
            last_read_seq: Seq::ZERO,
            topic: String::new(),
            muted: false,
            muted_until: None,
            slow_mode_s: 0,
            room: None,
            access: Default::default(),
            repository: None,
        };
        WorkspaceDto {
            id,
            name: "W".into(),
            role: Role::Member,
            sign_up_allowed: false,
            channels: channels.iter().map(channel).collect(),
            lockdown: None,
            timed_out_until: None,
            rules_pending: false,
            welcome_waits: false,
            may_start_rooms: false,
            may_make_events: false,
            everyone_starts_rooms: false,
            everyone_makes_events: false,
            everyone_moves: false,
            link_cards_off: false,
            youtube_cards_off: false,
            games_off: false,
            kept_out: Vec::new(),
            tone: Default::default(),
            soundboard: false,
            standing: None,
            sections: Vec::new(),
            look: Default::default(),
        }
    }

    fn me() -> UserDto {
        UserDto {
            id: UserId::new(),
            username: "me".into(),
            display_name: "me".into(),
            avatar: None,
            bot: false,
        }
    }

    #[tokio::test]
    async fn what_wasnt_sent_outlives_its_channel_until_its_taken() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let (stays, listed, unavailable) = (ChannelId::new(), ChannelId::new(), ChannelId::new());
        let list =
            |channels: &[ChannelId]| cache.upsert_directory(vec![workspace(channels)], vec![]);
        list(&[stays, listed, unavailable]).await.unwrap();
        // Each has a thread, under a message with the channel's id.
        let thread = |channel: ChannelId| Timeline::Thread {
            channel,
            root: MessageId::from_uuid(channel.as_uuid()),
        };
        for channel in [stays, listed, unavailable] {
            let held = MessageBody::parse("held").unwrap();
            (cache
                .enqueue_held(channel, ClientMessageId::new(), held, me(), 1, 9)
                .await)
                .unwrap();
            let file = AttachmentDto {
                id: AttachmentId::new(),
                name: "cat.png".into(),
                size: 4,
                content_type: "image/png".into(),
                image: None,
                sticker: false,
                voice: None,
                video: None,
            };
            let draft = Draft {
                body: "look".into(),
                attachments: vec![file],
                reply_to: None,
                thread_root: None,
                also_in_channel: false,
                silent: false,
                held_until_ms: None,
                post_title: None,
            };
            let failed = cache.enqueue_text(channel, ClientMessageId::new(), draft, me(), 1);
            let failed = failed.await.unwrap();
            cache.mark_failed(failed, "too long".into()).await.unwrap();
            let reply = cache.save_draft(thread(channel), "half a reply");
            reply.await.unwrap();
        }

        list(&[stays, unavailable]).await.unwrap();
        cache.remove_channel(unavailable).await.unwrap();
        let known = |c| c == stays;
        let taken = cache.take_unsent(known);
        assert_eq!(
            taken.iter().map(|u| u.channel).collect::<Vec<_>>(),
            [listed, unavailable]
        );
        for unsent in taken {
            assert_eq!(unsent.name, "adas-room");
            let said = |text: &str, files: &[&str]| UnsentMessage {
                text: text.into(),
                files: files.iter().map(|f| (*f).to_owned()).collect(),
            };
            assert_eq!(
                unsent.messages,
                [said("held", &[]), said("look", &["cat.png"])]
            );
            let draft = (thread(unsent.channel), "half a reply".to_owned());
            assert_eq!(unsent.drafts, [draft]);
        }
        assert_eq!(cache.take_unsent(known), [], "once");
    }

    #[tokio::test]
    async fn a_channel_the_lists_still_have_keeps_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let channel = ChannelId::new();
        let listed = cache.upsert_directory(vec![workspace(&[channel])], vec![]);
        listed.await.unwrap();
        cache
            .save_draft(Timeline::Channel(channel), "soon")
            .await
            .unwrap();
        cache.remove_channel(channel).await.unwrap();
        assert_eq!(cache.take_unsent(|_| true), [], "not read again yet");
        assert_eq!(cache.take_unsent(|_| false).len(), 1);
    }
}
