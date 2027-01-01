//! Channel sections as the server last listed them, whether you folded each, and when you
//! last opened each channel. The last two are this device's own and never leave it.

use rusqlite::{Transaction, params};
use yapp_domain::{ChannelId, SectionId, WorkspaceId};
use yapp_protocol::http::WorkspaceDto;

use super::Cache;
use super::codec::{blob, uuid_at};
use crate::error::Result;

/// A section of a workspace's channels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionView {
    pub id: SectionId,
    pub name: String,
    /// You folded it on this device.
    pub folded: bool,
    /// The channels in it that you can see, in order.
    pub channels: Vec<ChannelId>,
}

/// Add the tables to a cache from before them. A channel's newest message you've read says
/// when you were last there, near enough; without one, it counts from now.
pub(super) fn add_tables(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE channel_sections (
             id           BLOB PRIMARY KEY,
             workspace_id BLOB NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
             name         TEXT NOT NULL,
             position     INTEGER NOT NULL,
             folded       INTEGER NOT NULL DEFAULT 0
         ) STRICT;
         CREATE TABLE section_channels (
             channel_id BLOB PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
             section_id BLOB NOT NULL REFERENCES channel_sections (id) ON DELETE CASCADE
         ) STRICT;
         CREATE TABLE channel_opened (
             channel_id BLOB PRIMARY KEY REFERENCES channels (id) ON DELETE CASCADE,
             at_ms      INTEGER NOT NULL
         ) STRICT;
         INSERT INTO channel_opened (channel_id, at_ms)
         SELECT c.id, coalesce(
             (SELECT m.created_at_ms FROM messages m
              WHERE m.channel_id = c.id AND m.seq <= c.last_read_seq
              ORDER BY m.seq DESC LIMIT 1),
             CAST(strftime('%s', 'now') AS INTEGER) * 1000)
         FROM channels c WHERE c.workspace_id IS NOT NULL;",
    )?;
    Ok(())
}

/// Keep `workspace`'s sections as listed, after its channels are stored. Those that stay
/// stay folded.
pub(super) fn take(tx: &Transaction<'_>, workspace: &WorkspaceDto, now_ms: i64) -> Result<()> {
    let ws = blob(workspace.id.as_uuid());
    let listed: Vec<Vec<u8>> = (workspace.sections.iter())
        .map(|s| blob(s.id.as_uuid()))
        .collect();
    let held: Vec<Vec<u8>> = tx
        .prepare_cached("SELECT id FROM channel_sections WHERE workspace_id = ?1")?
        .query_map([&ws], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for gone in held.iter().filter(|id| !listed.contains(id)) {
        tx.execute("DELETE FROM channel_sections WHERE id = ?1", [gone])?;
    }
    tx.execute(
        "DELETE FROM section_channels
         WHERE channel_id IN (SELECT id FROM channels WHERE workspace_id = ?1)",
        [&ws],
    )?;
    for (position, (id, section)) in listed.iter().zip(&workspace.sections).enumerate() {
        tx.execute(
            "INSERT INTO channel_sections (id, workspace_id, name, position)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (id) DO UPDATE SET workspace_id = excluded.workspace_id,
             name = excluded.name, position = excluded.position",
            params![id, ws, section.name, position as i64],
        )?;
        for channel in &section.channels {
            // One this build doesn't show isn't held (`as_this_build_sees_it`).
            tx.execute(
                "INSERT OR REPLACE INTO section_channels (channel_id, section_id)
                 SELECT id, ?2 FROM channels WHERE id = ?1 AND workspace_id = ?3",
                params![blob(channel.as_uuid()), id, ws],
            )?;
        }
    }
    tx.execute(
        "INSERT OR IGNORE INTO channel_opened (channel_id, at_ms)
         SELECT id, ?2 FROM channels WHERE workspace_id = ?1",
        params![ws, now_ms],
    )?;
    Ok(())
}

impl Cache {
    /// `workspace`'s sections, in order, each with its channels in order.
    pub fn sections(&self, workspace: WorkspaceId) -> Result<Vec<SectionView>> {
        let ws = blob(workspace.as_uuid());
        self.inner.reads.with(|conn| {
            let mut sections: Vec<SectionView> = conn
                .prepare_cached(
                    "SELECT id, name, folded FROM channel_sections
                     WHERE workspace_id = ?1 ORDER BY position",
                )?
                .query_map([&ws], |r| {
                    Ok(SectionView {
                        id: SectionId::from_uuid(uuid_at(r, 0)?),
                        name: r.get(1)?,
                        folded: r.get(2)?,
                        channels: Vec::new(),
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut channels = conn.prepare_cached(
                "SELECT s.section_id, c.id FROM channels c
                 JOIN section_channels s ON s.channel_id = c.id
                 WHERE c.workspace_id = ?1 ORDER BY c.position",
            )?;
            let rows = channels.query_map([&ws], |r| Ok((uuid_at(r, 0)?, uuid_at(r, 1)?)))?;
            for row in rows {
                let (section, channel) = row?;
                if let Some(s) = sections.iter_mut().find(|s| s.id.as_uuid() == section) {
                    s.channels.push(ChannelId::from_uuid(channel));
                }
            }
            Ok(sections)
        })
    }

    /// The channels of `workspace` in no section, in order, temporary rooms among them.
    pub(crate) fn in_no_section(&self, workspace: WorkspaceId) -> Result<Vec<ChannelId>> {
        self.inner.reads.with(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT c.id FROM channels c
                     WHERE c.workspace_id = ?1
                     AND NOT EXISTS (SELECT 1 FROM section_channels s WHERE s.channel_id = c.id)
                     ORDER BY c.position",
                )?
                .query_map([blob(workspace.as_uuid())], |r| {
                    Ok(ChannelId::from_uuid(uuid_at(r, 0)?))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Fold `section` here, or open it, without waiting for it to be written.
    pub(crate) fn queue_fold(&self, section: SectionId, folded: bool) -> Result<()> {
        self.inner.writer.queue(move |conn| {
            conn.execute(
                "UPDATE channel_sections SET folded = ?2 WHERE id = ?1",
                params![blob(section.as_uuid()), folded],
            )?;
            Ok(())
        })
    }

    /// You had `channel` open at `now_ms`, without waiting for it to be written.
    pub(crate) fn queue_opened(&self, channel: ChannelId, now_ms: i64) -> Result<()> {
        self.inner.writer.queue(move |conn| {
            conn.execute(
                "UPDATE channel_opened SET at_ms = max(at_ms, ?2) WHERE channel_id = ?1",
                params![blob(channel.as_uuid()), now_ms],
            )?;
            Ok(())
        })
    }

    /// The channels of `workspace` you haven't opened since `since_ms`, here or, as far as
    /// what you've read tells, anywhere. Never a voice channel: who's in one is the point
    /// of it, whether or not you join.
    pub(crate) fn unopened_since(
        &self,
        workspace: WorkspaceId,
        since_ms: i64,
    ) -> Result<Vec<ChannelId>> {
        self.inner.reads.with(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT c.id FROM channels c JOIN channel_opened o ON o.channel_id = c.id
                     WHERE c.workspace_id = ?1 AND c.medium <> 'voice' AND o.at_ms < ?2
                     AND coalesce((SELECT m.created_at_ms FROM messages m
                          WHERE m.channel_id = c.id AND m.seq <= c.last_read_seq
                          ORDER BY m.seq DESC LIMIT 1), 0) < ?2
                     ORDER BY c.position",
                )?
                .query_map(params![blob(workspace.as_uuid()), since_ms], |r| {
                    Ok(ChannelId::from_uuid(uuid_at(r, 0)?))
                })?
                .collect::<rusqlite::Result<_>>()?)
        })
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use yapp_domain::{ChannelId, WorkspaceId};
    use yapp_protocol::http::WorkspaceDto;

    use super::super::Cache;
    use super::super::codec::blob;

    /// Quiet is what you haven't opened since then and haven't read since then either (you
    /// may have been there on another device), and never a voice channel.
    #[tokio::test]
    async fn what_you_havent_opened_or_read_for_a_while_is_quiet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.sqlite3");
        let cache = Cache::open(&path).unwrap();
        let (ws, ids) = (WorkspaceId::new(), [(); 4].map(|()| ChannelId::new()));
        let channel = |n: usize, medium: &str| {
            serde_json::json!({
                "id": ids[n], "workspace_id": ws, "name": format!("c{n}"), "kind": "public",
                "medium": medium, "latest_seq": 1, "last_read_seq": 1,
            })
        };
        let listed = serde_json::json!({
            "id": ws, "name": "W", "role": "member", "channels": [
                channel(0, "text"), channel(1, "text"), channel(2, "text"), channel(3, "voice"),
            ],
        });
        let listed: WorkspaceDto = serde_json::from_value(listed).unwrap();
        let store = async || {
            let list = vec![listed.clone()];
            cache.upsert_directory(list, vec![]).await.unwrap();
        };
        store().await;
        assert!(cache.unopened_since(ws, 1_000).unwrap().is_empty());
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute("UPDATE channel_opened SET at_ms = 10", [])
                .unwrap();
            // Read up to a message from after then, in the second one.
            conn.execute(
                "INSERT INTO messages (channel_id, author_id, client_message_id, id, seq, body,
                 state, created_at_ms) VALUES (?1, x'01', x'02', x'03', 1, 'hi', 'sent', 2000)",
                params![blob(ids[1].as_uuid())],
            )
            .unwrap();
        }
        assert_eq!(cache.unopened_since(ws, 1_000).unwrap(), [ids[0], ids[2]]);

        // Opening one brings it back, and listing them again changes nothing.
        cache.queue_opened(ids[2], 1_500).unwrap();
        store().await;
        assert_eq!(cache.unopened_since(ws, 1_000).unwrap(), [ids[0]]);
        cache.close().await;
    }
}
