//! Polls in the cache (#161): each message's poll as you see it (JSON, the protocol's
//! `PollDto` with `mine`), and the revision it's from. Versioned apart from the text, as
//! reactions are, so late news of one can't shadow the other. A copy that doesn't say
//! whose picks are yours (`mine` left out: a frame everyone shares) keeps the ones held.

use rusqlite::{Connection, OptionalExtension, params};
use yapp_domain::{MessageId, PollOptionId, UserId};
use yapp_protocol::polls::{PollChange, PollDto};

use super::Cache;
use super::codec::{blob, opt_uuid_at};
use crate::error::Result;

/// Where a poll that changed is shown: its message's thread, if it's a reply in one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollChanged {
    pub thread_root: Option<MessageId>,
}

/// A held message's poll, the revision it's from, and the thread the message is in.
struct Held {
    rev: u64,
    poll: Option<PollDto>,
    thread_root: Option<MessageId>,
}

fn held(conn: &Connection, id: &[u8]) -> Result<Option<Held>> {
    let row = conn
        .query_row(
            "SELECT poll_rev, poll, thread_root FROM messages WHERE id = ?1",
            [id],
            |r| {
                Ok(Held {
                    rev: r.get::<_, i64>(0)?.max(0) as u64,
                    poll: poll_from(r.get(1)?),
                    thread_root: opt_uuid_at(r, 2)?.map(MessageId::from_uuid),
                })
            },
        )
        .optional()?;
    Ok(row)
}

fn write(conn: &Connection, id: &[u8], rev: u64, poll: Option<&PollDto>) -> Result<()> {
    let json = poll.and_then(|p| serde_json::to_string(p).ok());
    conn.execute(
        "UPDATE messages SET poll = ?2, poll_rev = ?3 WHERE id = ?1",
        params![id, json, rev as i64],
    )?;
    Ok(())
}

/// A message's poll from its `poll` column; one this app can't read shows as none.
pub(crate) fn poll_from(json: Option<String>) -> Option<PollDto> {
    json.and_then(|j| serde_json::from_str(&j).ok())
}

/// `poll` with your picks: its own if it says, else those `held` (none if nothing is).
fn with_mine(poll: &PollDto, held: Option<&PollDto>) -> PollDto {
    let mine = poll
        .mine
        .clone()
        .or_else(|| held.and_then(|h| h.mine.clone()))
        .unwrap_or_default();
    PollDto {
        mine: Some(mine),
        ..poll.clone()
    }
}

/// Take a server copy of message `id`'s poll as of `rev` (`None`: it has none, or no
/// longer), unless what's held is newer. Returns whether anything changed.
pub(super) fn take(conn: &Connection, id: &[u8], poll: Option<&PollDto>, rev: u64) -> Result<bool> {
    let Some(held) = held(conn, id)? else {
        return Ok(false);
    };
    if rev < held.rev {
        return Ok(false);
    }
    let now = poll.map(|p| with_mine(p, held.poll.as_ref()));
    if now == held.poll && rev == held.rev {
        return Ok(false);
    }
    write(conn, id, rev, now.as_ref())?;
    Ok(now != held.poll)
}

impl Cache {
    /// Apply `poll.changed` if it's newer than what's held: the counts as everyone sees
    /// them, and your picks if the vote was yours (on any device), else those held.
    pub async fn apply_poll_change(
        &self,
        change: PollChange,
        me: UserId,
    ) -> Result<Option<PollChanged>> {
        self.inner
            .writer
            .run(move |conn| {
                let id = blob(change.message_id.as_uuid());
                let Some(held) = held(conn, &id)? else {
                    return Ok(None);
                };
                if change.rev <= held.rev || held.poll.is_none() {
                    return Ok(None);
                }
                let mine: Option<Vec<PollOptionId>> = match &change.vote {
                    Some(vote) if vote.user_id == me => Some(vote.choices.clone()),
                    _ => None,
                };
                let poll = PollDto {
                    mine,
                    ..change.poll
                };
                write(
                    conn,
                    &id,
                    change.rev,
                    Some(&with_mine(&poll, held.poll.as_ref())),
                )?;
                Ok(Some(PollChanged {
                    thread_root: held.thread_root,
                }))
            })
            .await
    }

    /// Apply the answer to your own vote or close: the poll as you see it at `rev`.
    pub async fn apply_own_poll(
        &self,
        message: MessageId,
        rev: u64,
        poll: PollDto,
    ) -> Result<Option<PollChanged>> {
        self.inner
            .writer
            .run(move |conn| {
                let id = blob(message.as_uuid());
                match held(conn, &id)? {
                    Some(held) if rev >= held.rev => {
                        write(conn, &id, rev, Some(&with_mine(&poll, held.poll.as_ref())))?;
                        Ok(Some(PollChanged {
                            thread_root: held.thread_root,
                        }))
                    }
                    _ => Ok(None),
                }
            })
            .await
    }
}
