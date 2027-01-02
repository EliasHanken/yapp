//! The pages opened last on this device, as the server had them, to be read without a connection
//! (#1249). Only the server says who sees a page: whoever asks it takes out what it doesn't list
//! any more ([`Cache::keep_only_docs`]), and a page goes with its workspace. What you wrote and
//! the server doesn't have is never in here ([`super::docs`]).

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension as _, Transaction, params};
use yapp_domain::{DocId, MAX_DOC_CHARS, WorkspaceId};
use yapp_protocol::docs::DocSummaryDto;

use super::Cache;
use super::codec::{blob, uuid_at};
use super::docs::json;
use super::writer::wipe;
use crate::error::Result;

pub(super) const TABLE: &str = include_str!("doc_pages.sql");

/// So many are kept: with what each may be at most ([`MAX_DOC_CHARS`] of up to four bytes, and
/// [`MOST_ABOUT`]) that's 11 MB at the very most.
pub(crate) const MOST_PAGES: i64 = 50;

/// What is said about a page is at most so long, as JSON: its name and who wrote in it.
pub(crate) const MOST_ABOUT: usize = 16 * 1024;

/// A page goes when the server hasn't said for so long that you see it: 30 days.
const LONGEST_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

/// A page as the server had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptPage {
    pub(crate) doc: DocSummaryDto,
    pub(crate) text: String,
    /// When that was.
    pub(crate) seen_ms: i64,
}

impl Cache {
    /// Keep `page`, which was `opened` just now or has something new in it, and let go of those
    /// opened longest ago when there are too many: never of one with something in it that the
    /// server doesn't have. One whose workspace isn't here any more isn't kept. Nor is one over the
    /// limits, whatever the server sends, and what was kept of it before goes.
    pub(crate) async fn keep_doc_page(&self, page: KeptPage, opened: bool) -> Result<()> {
        let doc = json(&page.doc)?;
        if doc.len() > MOST_ABOUT || page.text.chars().nth(MAX_DOC_CHARS).is_some() {
            return self.forget_doc_page(page.doc.id).await;
        }
        let write = self.inner.writer.run(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT INTO doc_pages (doc_id, workspace_id, doc, text, seen_ms, sure_ms, turn)
                 SELECT ?1, id, ?3, ?4, ?5, ?5, (SELECT coalesce(max(turn), 0) + 1 FROM doc_pages)
                 FROM workspaces WHERE id = ?2
                 ON CONFLICT (doc_id) DO UPDATE SET workspace_id = excluded.workspace_id,
                 doc = excluded.doc, text = excluded.text, seen_ms = excluded.seen_ms,
                 sure_ms = max(sure_ms, excluded.sure_ms),
                 turn = iif(?6, excluded.turn, turn)",
                params![
                    blob(page.doc.id.as_uuid()),
                    blob(page.doc.workspace_id.as_uuid()),
                    doc,
                    page.text,
                    page.seen_ms,
                    opened
                ],
            )?;
            let gone = tx.execute(
                "DELETE FROM doc_pages WHERE doc_id IN (
                     SELECT doc_id FROM doc_pages
                     ORDER BY doc_id IN (SELECT doc_id FROM doc_unsent) DESC, turn DESC
                     LIMIT -1 OFFSET ?1)",
                [MOST_PAGES],
            )?;
            if gone > 0 {
                wipe();
            }
            tx.commit()?;
            Ok(())
        });
        write.await
    }

    /// The page `id`, if it's kept. One that can't be read is none: the server has it.
    pub(crate) fn doc_page(&self, id: DocId) -> Result<Option<KeptPage>> {
        let found = self.inner.reads.with(|conn| {
            let mut stmt =
                conn.prepare_cached("SELECT doc, text, seen_ms FROM doc_pages WHERE doc_id = ?1")?;
            let found = stmt.query_row([blob(id.as_uuid())], |r| {
                Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?))
            });
            Ok(found.optional()?)
        })?;
        Ok(found.and_then(|(doc, text, seen_ms)| {
            let doc = serde_json::from_str(&doc)
                // Not what's wrong with it: that can have words of the page in it.
                .inspect_err(|e| tracing::warn!("a kept page can't be read: {:?}", e.classify()));
            doc.ok().map(|doc| KeptPage { doc, text, seen_ms })
        }))
    }

    /// The pages kept of `workspace`, by title. None that can't be read.
    pub(crate) fn kept_docs(&self, workspace: WorkspaceId) -> Result<Vec<DocSummaryDto>> {
        let found: Vec<String> = self.inner.reads.with(|conn| {
            let mut stmt =
                conn.prepare_cached("SELECT doc FROM doc_pages WHERE workspace_id = ?1")?;
            let docs = stmt.query_map([blob(workspace.as_uuid())], |r| r.get(0))?;
            Ok(docs.collect::<rusqlite::Result<_>>()?)
        })?;
        let docs = found
            .iter()
            .filter_map(|doc| serde_json::from_str(doc).ok());
        let mut docs: Vec<DocSummaryDto> = docs.collect();
        docs.sort_by_cached_key(|doc| (doc.title.to_lowercase(), doc.id));
        Ok(docs)
    }

    /// The workspaces of the kept pages that the server hasn't given or listed since `before_ms`.
    pub(crate) fn workspaces_of_doc_pages(&self, before_ms: i64) -> Result<Vec<WorkspaceId>> {
        self.inner.reads.with(|conn| {
            let mut stmt = conn
                .prepare_cached("SELECT DISTINCT workspace_id FROM doc_pages WHERE sure_ms < ?1")?;
            let ids =
                stmt.query_map([before_ms], |r| Ok(WorkspaceId::from_uuid(uuid_at(r, 0)?)))?;
            Ok(ids.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// The server says `now` that you see these docs of `workspace` and no others: the rest goes.
    pub(crate) async fn keep_only_docs(
        &self,
        workspace: WorkspaceId,
        seen: HashSet<DocId>,
        now_ms: i64,
    ) -> Result<()> {
        let write = self.inner.writer.run(move |conn| {
            let tx = conn.transaction()?;
            let kept: Vec<DocId> = {
                let mut stmt =
                    tx.prepare("SELECT doc_id FROM doc_pages WHERE workspace_id = ?1")?;
                let ids = stmt.query_map([blob(workspace.as_uuid())], |r| {
                    Ok(DocId::from_uuid(uuid_at(r, 0)?))
                })?;
                ids.collect::<rusqlite::Result<_>>()?
            };
            for id in kept.into_iter().filter(|id| !seen.contains(id)) {
                forget(&tx, id)?;
            }
            tx.execute(
                "UPDATE doc_pages SET sure_ms = ?2 WHERE workspace_id = ?1",
                params![blob(workspace.as_uuid()), now_ms],
            )?;
            tx.commit()?;
            Ok(())
        });
        write.await
    }

    /// The page `id` is gone, or you don't see it any more.
    pub(crate) async fn forget_doc_page(&self, id: DocId) -> Result<()> {
        let write = self.inner.writer.run(move |conn| {
            let tx = conn.transaction()?;
            forget(&tx, id)?;
            tx.commit()?;
            Ok(())
        });
        write.await
    }

    /// Let go of those the server hasn't given or listed for [`LONGEST_MS`]: nobody can say that
    /// you still see them.
    pub(crate) async fn forget_old_doc_pages(&self, now_ms: i64) -> Result<()> {
        let write = (self.inner.writer).run(move |conn| forget_old(conn, now_ms));
        write.await
    }

    /// The server has no docs any more, for anyone.
    pub(crate) async fn forget_doc_pages(&self) -> Result<()> {
        let write = self.inner.writer.run(|conn| {
            if conn.execute("DELETE FROM doc_pages", [])? > 0 {
                wipe();
            }
            Ok(())
        });
        write.await
    }
}

/// As the cache is opened, and now and then after that.
pub(super) fn forget_old(conn: &Connection, now_ms: i64) -> Result<()> {
    let last = now_ms.saturating_sub(LONGEST_MS);
    if conn.execute("DELETE FROM doc_pages WHERE sure_ms < ?1", [last])? > 0 {
        wipe();
    }
    Ok(())
}

fn forget(tx: &Transaction<'_>, id: DocId) -> Result<()> {
    let gone = tx.execute(
        "DELETE FROM doc_pages WHERE doc_id = ?1",
        [blob(id.as_uuid())],
    )?;
    if gone > 0 {
        wipe();
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::json;
    use yapp_domain::DocKind;
    use yapp_protocol::http::WorkspaceDto;

    use super::*;

    fn page(workspace: WorkspaceId, text: &str) -> KeptPage {
        KeptPage {
            doc: DocSummaryDto {
                id: DocId::new(),
                workspace_id: workspace,
                kind: DocKind::Page,
                parent: None,
                closed: false,
                may_change: Some(true),
                may_delete: None,
                title: "House rules".into(),
                version: 1,
                changed_by: None,
                changed_at: time::OffsetDateTime::UNIX_EPOCH,
                authors: Vec::new(),
                more_authors: 0,
            },
            text: text.into(),
            seen_ms: 1_000,
        }
    }

    async fn are_in(cache: &Cache, workspaces: &[WorkspaceId]) {
        let workspaces = workspaces.iter().map(|id| {
            let said = json!({ "id": id, "name": "Gamers", "role": "member", "channels": [] });
            serde_json::from_value::<WorkspaceDto>(said).unwrap()
        });
        let workspaces = workspaces.collect();
        cache
            .upsert_directory(workspaces, Vec::new())
            .await
            .unwrap();
    }

    async fn of_one() -> (tempfile::TempDir, Cache, WorkspaceId) {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        let workspace = WorkspaceId::new();
        are_in(&cache, &[workspace]).await;
        (dir, cache, workspace)
    }

    #[tokio::test]
    async fn a_page_is_there_as_the_server_had_it_last() {
        let (_dir, cache, workspace) = of_one().await;
        let mut kept = page(workspace, "Be kind.");
        let id = kept.doc.id;
        assert_eq!(cache.doc_page(id).unwrap(), None);
        cache.keep_doc_page(kept.clone(), true).await.unwrap();
        assert_eq!(cache.doc_page(id).unwrap().as_ref(), Some(&kept));
        (kept.text, kept.seen_ms) = ("Be very kind.".into(), 2_000);
        cache.keep_doc_page(kept.clone(), false).await.unwrap();
        assert_eq!(cache.doc_page(id).unwrap(), Some(kept));
    }

    #[tokio::test]
    async fn the_one_opened_longest_ago_goes_first_but_none_with_something_unsent() {
        let (_dir, cache, workspace) = of_one().await;
        let pages: Vec<KeptPage> = (0..MOST_PAGES).map(|_| page(workspace, "x")).collect();
        for page in &pages {
            cache.keep_doc_page(page.clone(), true).await.unwrap();
        }
        let is_kept = |ix: usize| cache.doc_page(pages[ix].doc.id).unwrap().is_some();
        // The first has something unsent in it, the second is opened again, and in the third
        // somebody only wrote.
        let unsent = json!({ "number": 1, "theirs": "x", "sent": null,
            "waiting": [[{ "at": 0, "removed": 0, "text": "y" }]] });
        let unsent = (
            pages[0].doc.clone(),
            serde_json::from_value(unsent).unwrap(),
        );
        let written = cache.keep_unsent_doc(pages[0].doc.id, Some(unsent));
        written.await.unwrap();
        cache.keep_doc_page(pages[1].clone(), true).await.unwrap();
        cache.keep_doc_page(pages[2].clone(), false).await.unwrap();
        assert!((0..pages.len()).all(is_kept));
        for _ in 0..2 {
            let new = page(workspace, "x");
            cache.keep_doc_page(new, true).await.unwrap();
        }
        let gone: Vec<usize> = (0..pages.len()).filter(|ix| !is_kept(*ix)).collect();
        assert_eq!(gone, [2, 3]);
    }

    #[tokio::test]
    async fn what_the_server_doesnt_list_any_more_goes() {
        let (_dir, cache, here) = of_one().await;
        let there = WorkspaceId::new();
        are_in(&cache, &[here, there]).await;
        let (stays, lost, other) = (page(here, "a"), page(here, "b"), page(there, "c"));
        for page in [&stays, &lost, &other] {
            cache.keep_doc_page(page.clone(), true).await.unwrap();
        }
        let listed = cache.kept_docs(there).unwrap();
        let its_own = std::slice::from_ref(&other.doc);
        assert_eq!(listed, its_own, "each workspace has its own");
        let mut of = cache.workspaces_of_doc_pages(i64::MAX).unwrap();
        of.sort();
        let mut both = vec![here, there];
        both.sort();
        assert_eq!(of, both);

        let seen = HashSet::from([stays.doc.id]);
        cache.keep_only_docs(here, seen, 1_000).await.unwrap();
        let is_kept = |page: &KeptPage| cache.doc_page(page.doc.id).unwrap().is_some();
        assert_eq!([&stays, &lost, &other].map(is_kept), [true, false, true]);

        cache.forget_doc_page(stays.doc.id).await.unwrap();
        assert!(!is_kept(&stays));
        cache.forget_doc_pages().await.unwrap();
        assert!(!is_kept(&other));
    }

    #[tokio::test]
    async fn a_community_you_left_takes_its_pages_along_and_brings_none_back() {
        let (_dir, cache, workspace) = of_one().await;
        let kept = page(workspace, "Only for members.");
        cache.keep_doc_page(kept.clone(), true).await.unwrap();
        are_in(&cache, &[]).await;
        assert_eq!(cache.doc_page(kept.doc.id).unwrap(), None);
        // One that was on its way to the disk as you left.
        cache.keep_doc_page(kept.clone(), true).await.unwrap();
        assert_eq!(cache.doc_page(kept.doc.id).unwrap(), None);
    }

    #[tokio::test]
    async fn one_that_cant_be_read_is_none_and_nothing_of_it_is_logged() {
        let (_dir, cache, workspace) = of_one().await;
        let kept = page(workspace, "secret text");
        let id = kept.doc.id;
        let (log, mut read) = std::io::pipe().map(|(read, log)| (log, read)).unwrap();
        let to_log = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(std::sync::Mutex::new(log))
            .finish();
        // With one log alone, a line another test writes first, without a log, stays off here too.
        let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());
        let logged = tracing::subscriber::set_default(to_log);
        cache.keep_doc_page(kept, true).await.unwrap();
        let broken = cache.inner.writer.run(|conn| {
            conn.execute("UPDATE doc_pages SET doc = '{\"id\":\"secret name\"}'", [])?;
            Ok(())
        });
        broken.await.unwrap();
        assert_eq!(cache.doc_page(id).unwrap(), None);
        drop(logged);
        let mut log = String::new();
        std::io::Read::read_to_string(&mut read, &mut log).unwrap();
        assert!(log.contains("a kept page can't be read"), "{log}");
        assert!(!log.contains("secret"), "{log}");
    }

    const DAY: i64 = 24 * 60 * 60 * 1_000;

    /// Without a connection nobody says that you still see them.
    #[tokio::test]
    async fn what_the_server_hasnt_said_for_30_days_goes_also_at_the_next_start() {
        let (dir, cache, workspace) = of_one().await;
        let now = crate::engine::now_ms();
        let days_ago = |days: i64| KeptPage {
            seen_ms: now - days * DAY,
            ..page(workspace, "text")
        };
        let (old, newer) = (days_ago(31), days_ago(29));
        let (old_id, id) = (old.doc.id, newer.doc.id);
        cache.keep_doc_page(old, true).await.unwrap();
        cache.keep_doc_page(newer.clone(), true).await.unwrap();
        cache.close().await;
        let cache = Cache::open(&dir.path().join("c.sqlite3")).unwrap();
        assert_eq!(cache.doc_page(old_id).unwrap(), None);
        assert_eq!(cache.doc_page(id).unwrap().as_ref(), Some(&newer));

        // Listed, it's sure again, and still from when it was seen.
        let seen = HashSet::from([id]);
        cache.keep_only_docs(workspace, seen, now).await.unwrap();
        cache.forget_old_doc_pages(now + 29 * DAY).await.unwrap();
        assert_eq!(cache.doc_page(id).unwrap(), Some(newer));
        cache.forget_old_doc_pages(now + 31 * DAY).await.unwrap();
        assert_eq!(cache.doc_page(id).unwrap(), None);
    }

    /// Whatever a server sends: what's too long isn't kept, nor what was kept of it before.
    #[tokio::test]
    async fn a_page_over_the_limits_isnt_kept_any_more() {
        let (_dir, cache, workspace) = of_one().await;
        let most = page(workspace, &"é".repeat(MAX_DOC_CHARS));
        let id = most.doc.id;
        let too_long = KeptPage {
            text: format!("{}x", most.text),
            ..most.clone()
        };
        let mut named = most.clone();
        named.doc.title = "x".repeat(MOST_ABOUT);
        let mut written = most.clone();
        let author = json!({ "id": yapp_domain::UserId::new(), "username": "ada",
            "display_name": "Ada" });
        let author = serde_json::from_value(author).unwrap();
        written.doc.authors = vec![author; 1_000];
        for over in [too_long, named, written] {
            cache.keep_doc_page(most.clone(), true).await.unwrap();
            assert_eq!(cache.doc_page(id).unwrap().as_ref(), Some(&most));
            cache.keep_doc_page(over, true).await.unwrap();
            assert!(cache.doc_page(id).unwrap().is_none());
        }
    }

    /// Overwritten, and not only marked as free: neither file has the words any more.
    #[tokio::test]
    async fn a_page_thats_gone_isnt_left_in_the_files() {
        let (dir, cache, workspace) = of_one().await;
        let words = "a secret that only some may read";
        let kept = page(workspace, words);
        let id = kept.doc.id;
        let has_them = || {
            let files = std::fs::read_dir(dir.path()).unwrap();
            let mut files = files.map(|file| std::fs::read(file.unwrap().path()).unwrap());
            files.any(|file| file.windows(words.len()).any(|at| at == words.as_bytes()))
        };
        cache.keep_doc_page(kept, true).await.unwrap();
        assert!(has_them());
        cache.forget_doc_page(id).await.unwrap();
        cache.close().await;
        assert!(!has_them());
    }

    /// For a sign-out that can't delete the file: the page goes from it all the same.
    #[tokio::test]
    async fn an_emptied_cache_has_no_page_and_none_of_its_words() {
        let (dir, cache, workspace) = of_one().await;
        let path = dir.path().join("c.sqlite3");
        let words = "a secret that only some may read";
        let kept = page(workspace, words);
        let id = kept.doc.id;
        cache.keep_doc_page(kept, true).await.unwrap();
        cache.close().await;
        Cache::empty(&path).unwrap();
        let file = std::fs::read(&path).unwrap();
        assert!(!file.windows(words.len()).any(|at| at == words.as_bytes()));
        let cache = Cache::open(&path).unwrap();
        assert_eq!(cache.doc_page(id).unwrap(), None);
    }
}
