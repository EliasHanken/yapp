//! Events in the cache (`events.v1`): each message's event as you see it (JSON, the
//! protocol's `EventDto` with `mine`), and the revision it's from. Versioned apart from
//! the text, as polls are. A copy that doesn't say what's yours (`mine` left out: a frame
//! everyone shares) keeps what's held.

use rusqlite::{Connection, OptionalExtension, params};
use yapp_domain::MessageId;
use yapp_protocol::channel_events::EventDto;

use super::Cache;
use super::codec::blob;
use crate::error::Result;

fn held(conn: &Connection, id: &[u8]) -> Result<Option<(u64, Option<EventDto>)>> {
    let row = conn
        .query_row(
            "SELECT event_rev, event FROM messages WHERE id = ?1",
            [id],
            |r| {
                let rev = u64::try_from(r.get::<_, i64>(0)?).unwrap_or_default();
                Ok((rev, event_from(r.get(1)?)))
            },
        )
        .optional()?;
    Ok(row)
}

fn write(conn: &Connection, id: &[u8], rev: u64, event: Option<&EventDto>) -> Result<()> {
    let json = event.and_then(|e| serde_json::to_string(e).ok());
    conn.execute(
        "UPDATE messages SET event = ?2, event_rev = ?3 WHERE id = ?1",
        params![id, json, i64::try_from(rev).unwrap_or(i64::MAX)],
    )?;
    Ok(())
}

/// A message's event from its `event` column; one this app can't read shows as none, so
/// its message shows as text.
pub(crate) fn event_from(json: Option<String>) -> Option<EventDto> {
    json.and_then(|j| serde_json::from_str(&j).ok())
}

/// `event` with what's yours: its own if it says, else what's `held`.
pub(crate) fn with_mine(event: &EventDto, held: Option<&EventDto>) -> EventDto {
    let mine = event.mine.clone();
    EventDto {
        mine: mine.or_else(|| held.and_then(|h| h.mine.clone())),
        ..event.clone()
    }
}

/// Take a server copy of message `id`'s event as of `rev` (`None`: it has none, or no
/// longer), unless what's held is newer. Returns whether anything changed.
pub(super) fn take(
    conn: &Connection,
    id: &[u8],
    event: Option<&EventDto>,
    rev: u64,
) -> Result<bool> {
    let Some((held_rev, held)) = held(conn, id)? else {
        return Ok(false);
    };
    if rev < held_rev {
        return Ok(false);
    }
    let now = event.map(|e| with_mine(e, held.as_ref()));
    if now == held && rev == held_rev {
        return Ok(false);
    }
    write(conn, id, rev, now.as_ref())?;
    Ok(now != held)
}

/// Take your own answer to message `id`'s event, as of `rev`. If what's held is newer, as
/// someone else answered meanwhile, only what's yours is taken, unless the event itself
/// changed since. Returns whether anything changed.
fn take_answer(conn: &Connection, id: &[u8], event: &EventDto, rev: u64) -> Result<bool> {
    match held(conn, id)? {
        Some((held_rev, Some(held))) if rev < held_rev => {
            if held.version != event.version || held.mine == event.mine {
                return Ok(false);
            }
            let now = with_mine(&held.shared(), Some(event));
            write(conn, id, held_rev, Some(&now))?;
            Ok(true)
        }
        _ => take(conn, id, Some(event), rev),
    }
}

impl Cache {
    /// Take `event`, your answer in it, its `message` at `rev`. Returns whether the message
    /// is held here and shows something new.
    pub(crate) async fn apply_event_answer(
        &self,
        message: MessageId,
        rev: u64,
        event: EventDto,
    ) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| take_answer(conn, &blob(message.as_uuid()), &event, rev))
            .await
    }

    /// Take `event`, its `message` at `rev`: what others answered.
    /// Returns whether the message is held here and shows something new.
    pub(crate) async fn apply_event(
        &self,
        message: MessageId,
        rev: u64,
        event: EventDto,
    ) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| take(conn, &blob(message.as_uuid()), Some(&event), rev))
            .await
    }
}

#[cfg(test)]
mod tests {
    use yapp_protocol::channel_events::MyEventDto;

    use super::*;
    use crate::channel_events::testing::an_event;

    #[test]
    fn your_answer_survives_a_newer_one_of_someone_else() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE messages (id BLOB, event TEXT, event_rev INTEGER)")
            .unwrap();
        let id = [7u8];
        conn.execute("INSERT INTO messages VALUES (?1, NULL, 0)", [&id[..]])
            .unwrap();
        let event = an_event("games", 5);
        let mut others = event.shared();
        others.dates[0].going_count = 2;
        assert!(take(&conn, &id, Some(&others), 8).unwrap());
        let mut answer = event.clone();
        answer.mine = Some(MyEventDto {
            interested: true,
            ..MyEventDto::default()
        });
        assert!(!take(&conn, &id, Some(&answer), 7).unwrap(), "an old copy");
        assert!(take_answer(&conn, &id, &answer, 7).unwrap());
        let (rev, now) = held(&conn, &id).unwrap().unwrap();
        let now = now.unwrap();
        assert_eq!(
            (rev, now.dates[0].going_count, now.mine),
            (8, 2, answer.mine.clone())
        );
        others.version += 1;
        others.mine = Some(MyEventDto::default());
        take(&conn, &id, Some(&others), 9).unwrap();
        assert!(!take_answer(&conn, &id, &answer, 7).unwrap(), "it changed");
    }
}
