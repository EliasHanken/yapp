//! Link cards in the cache: each message's cards as the server last said (JSON, a list of
//! the protocol's `LinkCardDto`), and the revision they're from. Versioned apart from the
//! text, as polls are. A copy that doesn't say (a frame made before any were looked up)
//! keeps the ones held. What YouTube said isn't shown past its 30 days, and goes a day before
//! they end, connected or not.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use time::{Duration, OffsetDateTime};
use yapp_domain::{LinkPictureId, MessageId};
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardsChange, YOUTUBE_KEPT_DAYS};

use super::codec::{blob, opt_uuid_at};
use super::{AppliedDelta, Cache};
use crate::error::{ClientError, Result};

/// How often cards too old to keep are looked for, besides at the start.
pub(crate) const LOOKED_FOR_EVERY: Duration = Duration::DAY;

/// A message's cards from its `link_cards` column, without those too old to show; what this
/// app can't read shows as none.
pub(super) fn cards_from(json: Option<String>) -> Vec<LinkCardDto> {
    let mut cards: Vec<LinkCardDto> = json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default();
    if !cards.is_empty() {
        let now = OffsetDateTime::now_utc();
        cards.retain(|card| !too_old(card, now));
    }
    cards
}

/// Whether `card` may not be shown any more. One of a kind this app doesn't know may be from
/// a site that asks the same, so it goes too: it isn't shown anyway.
fn too_old(card: &LinkCardDto, now: OffsetDateTime) -> bool {
    matches!(card.kind, LinkCardKind::YouTube | LinkCardKind::Unknown)
        && now - card.as_of >= Duration::days(YOUTUBE_KEPT_DAYS)
}

/// Whether `card` is to go: it would be too old before the next look for such cards.
fn is_to_go(card: &LinkCardDto, now: OffsetDateTime) -> bool {
    too_old(card, now + LOOKED_FOR_EVERY)
}

/// Take a server copy of message `id`'s cards as of `rev`, unless it doesn't say or what's
/// held is newer. The same revision may come again with newer times. One that would be too
/// old before it's looked for isn't taken. Returns whether anything changed.
pub(super) fn take(
    conn: &Connection,
    id: &[u8],
    cards: Option<&[LinkCardDto]>,
    rev: u64,
) -> Result<bool> {
    let Some(cards) = cards else {
        return Ok(false);
    };
    let now = OffsetDateTime::now_utc();
    let cards: Vec<&LinkCardDto> = cards.iter().filter(|card| !is_to_go(card, now)).collect();
    let json = match cards.as_slice() {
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

/// Forget the cards of `messages` that are to go as of `now`.
fn forget_old(conn: &mut Connection, messages: &[Vec<u8>], now: OffsetDateTime) -> Result<()> {
    let tx = conn.transaction()?;
    for id in messages {
        let held: Option<Option<String>> = tx
            .query_row("SELECT link_cards FROM messages WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        let mut cards: Vec<LinkCardDto> = (held.flatten())
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        cards.retain(|card| !is_to_go(card, now));
        let json = match cards.as_slice() {
            [] => None,
            cards => serde_json::to_string(cards).ok(),
        };
        tx.execute(
            "UPDATE messages SET link_cards = ?2 WHERE id = ?1",
            params![id, json],
        )?;
    }
    tx.commit()?;
    Ok(())
}

impl Cache {
    /// Forget the cards that would be too old before the next look, a day after `now`. The
    /// pictures of those that stay.
    pub async fn forget_old_link_cards(
        &self,
        now: OffsetDateTime,
    ) -> Result<HashSet<LinkPictureId>> {
        // Every message is gone through, so not where writes wait for it.
        let cache = self.clone();
        let (pictures, old) = tokio::task::spawn_blocking(move || cache.look_through_cards(now))
            .await
            .map_err(|_| ClientError::Closed)??;
        if !old.is_empty() {
            (self.inner.writer)
                .run(move |conn| forget_old(conn, &old, now))
                .await?;
        }
        Ok(pictures)
    }

    /// The pictures of the cards that stay as of `now`, and the messages with a card that
    /// doesn't.
    fn look_through_cards(
        &self,
        now: OffsetDateTime,
    ) -> Result<(HashSet<LinkPictureId>, Vec<Vec<u8>>)> {
        self.inner.reads.with(|conn| {
            let (mut pictures, mut old) = (HashSet::new(), Vec::new());
            let mut held =
                conn.prepare("SELECT id, link_cards FROM messages WHERE link_cards IS NOT NULL")?;
            let mut rows = held.query([])?;
            while let Some(row) = rows.next()? {
                let json: String = row.get(1)?;
                let cards: Vec<LinkCardDto> = serde_json::from_str(&json).unwrap_or_default();
                let (gone, kept): (Vec<_>, Vec<_>) =
                    cards.into_iter().partition(|card| is_to_go(card, now));
                pictures.extend(kept.iter().filter_map(|card| card.picture));
                if !gone.is_empty() {
                    old.push(row.get(0)?);
                }
            }
            Ok((pictures, old))
        })
    }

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
