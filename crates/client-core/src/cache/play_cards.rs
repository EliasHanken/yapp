//! Games people are asked to in the cache (`games.card.v1`): the card on a message (JSON, the
//! protocol's `PlayCardDto`), and the revision it's from. Versioned apart from the text, as
//! polls are. It's the same for everyone, so a copy is taken as it is.

use rusqlite::{Connection, OptionalExtension, params};
use yapp_domain::MessageId;
use yapp_protocol::play_cards::PlayCardDto;

use super::Cache;
use super::codec::blob;
use crate::error::Result;

/// A message's card from its `play` column; one this app can't read shows as none, so its
/// message shows as text.
pub(crate) fn card_from(json: Option<String>) -> Option<PlayCardDto> {
    json.and_then(|j| serde_json::from_str(&j).ok())
}

/// Take a server copy of message `id`'s card as of `rev` (`None`: it has none, or no longer),
/// unless what's held is newer. Returns whether anything changed.
pub(super) fn take(
    conn: &Connection,
    id: &[u8],
    card: Option<&PlayCardDto>,
    rev: u64,
) -> Result<bool> {
    let held = conn
        .query_row(
            "SELECT play_rev, play FROM messages WHERE id = ?1",
            [id],
            |r| Ok((r.get::<_, i64>(0)?, card_from(r.get(1)?))),
        )
        .optional()?;
    let Some((held_rev, held)) = held else {
        return Ok(false);
    };
    let rev = i64::try_from(rev).unwrap_or(i64::MAX);
    if rev < held_rev || (rev == held_rev && held.as_ref() == card) {
        return Ok(false);
    }
    let json = card.and_then(|c| serde_json::to_string(c).ok());
    conn.execute(
        "UPDATE messages SET play = ?2, play_rev = ?3 WHERE id = ?1",
        params![id, json, rev],
    )?;
    Ok(held.as_ref() != card)
}

impl Cache {
    /// Take `card`, its `message` at `rev`. Returns whether the message is held here and shows
    /// something new.
    pub(crate) async fn apply_play_card(
        &self,
        message: MessageId,
        rev: u64,
        card: PlayCardDto,
    ) -> Result<bool> {
        self.inner
            .writer
            .run(move |conn| take(conn, &blob(message.as_uuid()), Some(&card), rev))
            .await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::play_cards::testing::a_card;

    #[test]
    fn an_old_copy_of_a_card_changes_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE messages (id BLOB, play TEXT, play_rev INTEGER)")
            .unwrap();
        let id = [7u8];
        conn.execute("INSERT INTO messages VALUES (?1, NULL, 0)", [&id[..]])
            .unwrap();
        let held = |conn: &Connection| {
            let json = conn.query_row("SELECT play FROM messages", [], |r| r.get(0));
            card_from(json.unwrap())
        };
        let asked = a_card("Chess", Some(2));
        let began = PlayCardDto {
            began: true,
            ..asked.clone()
        };
        assert!(take(&conn, &id, Some(&began), 8).unwrap());
        assert!(!take(&conn, &id, Some(&asked), 7).unwrap(), "from before");
        assert!(!take(&conn, &id, Some(&began), 8).unwrap(), "the same");
        assert_eq!(held(&conn), Some(began));
        assert!(take(&conn, &id, None, 9).unwrap(), "taken back");
        assert_eq!(held(&conn), None);
        assert!(!take(&conn, &[8], Some(&asked), 9).unwrap(), "not here");
    }
}
