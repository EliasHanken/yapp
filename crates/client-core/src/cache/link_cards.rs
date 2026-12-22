//! Link cards in the cache: each message's cards as the server last said (JSON, a list of
//! the protocol's `LinkCardDto`), and the revision they're from. Versioned apart from the
//! text, as polls are. A copy that doesn't say (a frame made before any were looked up)
//! keeps the ones held.

use rusqlite::{Connection, OptionalExtension, params};
use yapp_domain::MessageId;
use yapp_protocol::link_cards::{LinkCardDto, LinkCardsChange};

use super::codec::{blob, opt_uuid_at};
use super::{AppliedDelta, Cache};
use crate::error::Result;

/// A message's cards from its `link_cards` column; what this app can't read shows as none.
pub(super) fn cards_from(json: Option<String>) -> Vec<LinkCardDto> {
    json.and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default()
}

/// Take a server copy of message `id`'s cards as of `rev`, unless it doesn't say or what's
/// held is newer. The same revision may come again with newer times. Returns whether
/// anything changed.
pub(super) fn take(
    conn: &Connection,
    id: &[u8],
    cards: Option<&[LinkCardDto]>,
    rev: u64,
) -> Result<bool> {
    let Some(cards) = cards else {
        return Ok(false);
    };
    let json = match cards {
        [] => None,
        cards => serde_json::to_string(cards).ok(),
    };
    let changed = conn.execute(
        "UPDATE messages SET link_cards = ?2, link_cards_rev = ?3
         WHERE id = ?1 AND link_cards_rev <= ?3 AND link_cards IS NOT ?2",
        params![id, json, rev as i64],
    )?;
    if changed == 0 {
        // The same cards, but as of a later revision: older news mustn't replace them.
        conn.execute(
            "UPDATE messages SET link_cards_rev = ?2 WHERE id = ?1 AND link_cards_rev < ?2",
            params![id, rev as i64],
        )?;
    }
    Ok(changed == 1)
}

impl Cache {
    /// Apply `link_card.changed`, unless what's held is newer. What it changed: nothing
    /// for a message this device doesn't hold.
    pub async fn apply_link_cards(&self, change: LinkCardsChange) -> Result<AppliedDelta> {
        self.inner
            .writer
            .run(move |conn| {
                let id = blob(change.message_id.as_uuid());
                if !take(conn, &id, Some(&change.cards), change.rev)? {
                    return Ok(AppliedDelta::default());
                }
                let root = conn
                    .query_row(
                        "SELECT thread_root FROM messages WHERE id = ?1",
                        [&id],
                        |r| opt_uuid_at(r, 0),
                    )
                    .optional()?
                    .flatten()
                    .map(MessageId::from_uuid);
                Ok(AppliedDelta {
                    channels: vec![change.channel_id],
                    threads: root.map(|r| (change.channel_id, r)).into_iter().collect(),
                    inserted: 0,
                })
            })
            .await
    }
}
