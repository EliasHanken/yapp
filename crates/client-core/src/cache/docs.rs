//! Docs on this device (`docs.live.v1`): what you wrote in one that the server doesn't have yet,
//! and "Your copy" of a text that couldn't be joined with it. Neither is ever synced, and both go
//! only when they're no longer needed: the first once the server has it, the second when you
//! say so.

use rusqlite::{Row, Transaction, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use yapp_domain::DocId;
use yapp_protocol::docs::DocSummaryDto;

use super::Cache;
use super::codec::{blob, uuid_at};
use crate::error::Result;
use crate::live_docs::{DocCopy, Unsent, WhyCopied};

/// A doc with something in it that the server hasn't.
pub(crate) struct UnsentDoc {
    pub(crate) id: DocId,
    pub(crate) doc: DocSummaryDto,
    pub(crate) unsent: Unsent,
}

/// Add the tables, to a cache from before them too.
pub(super) fn add_tables(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE doc_unsent (
             doc_id BLOB PRIMARY KEY,
             doc    TEXT NOT NULL,
             unsent TEXT NOT NULL
         ) STRICT;
         CREATE TABLE doc_copies (
             id     INTEGER PRIMARY KEY AUTOINCREMENT,
             doc_id BLOB NOT NULL,
             title  TEXT NOT NULL,
             text   TEXT NOT NULL,
             why    TEXT NOT NULL,
             at_ms  INTEGER NOT NULL
         ) STRICT;",
    )?;
    Ok(())
}

fn json_at<T: DeserializeOwned>(row: &Row<'_>, at: usize) -> Option<T> {
    let text: String = row.get(at).ok()?;
    serde_json::from_str(&text)
        .inspect_err(|e| tracing::warn!("a stored doc can't be read: {e}"))
        .ok()
}

fn json(value: &impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(value).map_err(std::io::Error::other)?)
}

impl Cache {
    /// Keep what isn't sent of `doc`; `None` once everything is.
    pub(crate) async fn keep_unsent_doc(
        &self,
        id: DocId,
        unsent: Option<(DocSummaryDto, Unsent)>,
    ) -> Result<()> {
        let unsent = match unsent {
            Some((doc, unsent)) => Some((json(&doc)?, json(&unsent)?)),
            None => None,
        };
        let write = self.inner.writer.run(move |conn| {
            match unsent {
                Some((doc, unsent)) => conn.execute(
                    "INSERT INTO doc_unsent (doc_id, doc, unsent) VALUES (?1, ?2, ?3)
                     ON CONFLICT (doc_id) DO UPDATE SET doc = excluded.doc,
                     unsent = excluded.unsent",
                    params![blob(id.as_uuid()), doc, unsent],
                )?,
                None => conn.execute(
                    "DELETE FROM doc_unsent WHERE doc_id = ?1",
                    [blob(id.as_uuid())],
                )?,
            };
            Ok(())
        });
        write.await
    }

    /// The docs with something the server hasn't, or only `one` of them.
    pub(crate) fn unsent_docs(&self, one: Option<DocId>) -> Result<Vec<UnsentDoc>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT doc_id, doc, unsent FROM doc_unsent WHERE ?1 IS NULL OR doc_id = ?1",
            )?;
            let one = one.map(|id| blob(id.as_uuid()));
            let rows = stmt.query_map([one], |r| {
                let id = DocId::from_uuid(uuid_at(r, 0)?);
                Ok(json_at(r, 1)
                    .zip(json_at(r, 2))
                    .map(|(doc, unsent)| UnsentDoc { id, doc, unsent }))
            })?;
            let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.into_iter().flatten().collect())
        })
    }

    /// Keep `text` as your copy of `doc`, in place of what wasn't sent.
    pub(crate) async fn add_doc_copy(
        &self,
        doc: DocId,
        title: String,
        text: String,
        why: WhyCopied,
        at_ms: i64,
    ) -> Result<()> {
        let why = why.as_str();
        let write = self.inner.writer.run(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO doc_copies (doc_id, title, text, why, at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![blob(doc.as_uuid()), title, text, why, at_ms],
            )?;
            tx.execute(
                "DELETE FROM doc_unsent WHERE doc_id = ?1",
                [blob(doc.as_uuid())],
            )?;
            tx.commit()?;
            Ok(())
        });
        write.await
    }

    /// Your copies, the newest first.
    pub(crate) fn doc_copies(&self) -> Result<Vec<DocCopy>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT id, doc_id, title, text, why, at_ms FROM doc_copies ORDER BY id DESC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(DocCopy {
                    id: r.get(0)?,
                    doc: DocId::from_uuid(uuid_at(r, 1)?),
                    title: r.get(2)?,
                    text: r.get(3)?,
                    why: WhyCopied::parse(&r.get::<_, String>(4)?),
                    at_ms: r.get(5)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub(crate) async fn forget_doc_copy(&self, id: i64) -> Result<()> {
        let write = self.inner.writer.run(move |conn| {
            conn.execute("DELETE FROM doc_copies WHERE id = ?1", [id])?;
            Ok(())
        });
        write.await
    }
}
