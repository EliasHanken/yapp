//! Docs in a tree, for tests: making, moving and listing them. Goes with `peace.rs`.
#![allow(dead_code, clippy::unwrap_used)]

use reqwest::StatusCode;
use serde_json::{Value, json};
use yapp_domain::{DocId, DocKind, WorkspaceId};
use yapp_protocol::docs::{DocBinResponse, DocDto, DocInBinDto, DocSummaryDto, DocsResponse};

use super::support::Ctx;

impl Ctx {
    async fn made_in(&self, token: &str, ws: WorkspaceId, body: Value) -> DocId {
        let path = format!("/v1/workspaces/{ws}/docs");
        let r = self.post_json(token, &path, &body).await;
        assert_eq!(r.status(), StatusCode::CREATED, "{body}");
        r.json::<DocDto>().await.unwrap().summary.id
    }

    /// A folder called `title`, made by `token`.
    pub async fn folder(
        &self,
        token: &str,
        ws: WorkspaceId,
        title: &str,
        parent: Option<DocId>,
    ) -> DocId {
        let body = json!({ "title": title, "kind": "folder", "parent": parent });
        self.made_in(token, ws, body).await
    }

    /// A page called `title`, whose text says so too, made by `token`.
    pub async fn page(
        &self,
        token: &str,
        ws: WorkspaceId,
        title: &str,
        parent: Option<DocId>,
    ) -> DocId {
        let body = json!({ "title": title, "text": format!("In {title}"), "parent": parent });
        self.made_in(token, ws, body).await
    }

    /// Only those who manage the workspace change `doc`.
    pub async fn for_managers(&self, doc: DocId) {
        let set = "UPDATE workspace_docs SET changers = 'managers' WHERE id = $1";
        let set = sqlx::query(set).bind(doc.as_uuid()).execute(&self.pool);
        set.await.unwrap();
    }

    /// Put `doc` into `to`: how that's answered.
    pub async fn moved(&self, token: &str, doc: DocId, to: Option<DocId>) -> StatusCode {
        let path = format!("/v1/docs/{doc}/place");
        let to = json!({ "parent": to });
        self.put_json(token, &path, &to).await.status()
    }

    /// Delete `doc`, told that there are `inside` in it: how that's answered.
    pub async fn deleted(&self, token: &str, doc: DocId, inside: usize) -> StatusCode {
        let path = format!("/v1/docs/{doc}?inside={inside}");
        self.delete(token, &path).await.status()
    }

    /// Restore `doc` from the bin: how that's answered.
    pub async fn restored(&self, token: &str, doc: DocId) -> StatusCode {
        let path = format!("/v1/docs/{doc}/restore");
        self.post_json(token, &path, &json!({})).await.status()
    }

    /// What's in `ws`'s bin for `token`.
    pub async fn bin(&self, token: &str, ws: WorkspaceId) -> Vec<DocInBinDto> {
        let r = self
            .get(token, &format!("/v1/workspaces/{ws}/docs/bin"))
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        r.json::<DocBinResponse>().await.unwrap().docs
    }

    /// As if what's in the bin had been there `days` longer; and what's due then.
    pub async fn in_the_bin_for(&self, days: i32) {
        let older = "UPDATE workspace_docs SET deleted_at = deleted_at - make_interval(days => $1)";
        let older = sqlx::query(older).bind(days);
        older.execute(&self.pool).await.unwrap();
        let state = self.srv.state();
        yapp_server::attachments::sweep_unsent(state).await.unwrap();
    }

    /// What an app that knows trees is sent.
    pub async fn docs_in_a_tree(&self, token: &str, ws: WorkspaceId) -> DocsResponse {
        let r = self
            .http
            .get(self.url(&format!("/v1/workspaces/{ws}/docs")));
        let r = r.header("yapp-features", "docs.v1, docs.tree.v1");
        let r = r.bearer_auth(token).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        r.json().await.unwrap()
    }

    /// The docs `token` sees as paths, a folder's with a slash at its end. Panics if one stands
    /// in something they aren't sent.
    pub async fn tree(&self, token: &str, ws: WorkspaceId) -> Vec<String> {
        let docs = self.docs_in_a_tree(token, ws).await.docs;
        let find = |id: DocId| docs.iter().find(|d| d.id == id).unwrap();
        let path = |doc: &DocSummaryDto| {
            let over = |d: &&DocSummaryDto| d.parent.map(find);
            let mut names: Vec<&str> = std::iter::successors(Some(doc), over)
                .map(|d| d.title.as_str())
                .collect();
            names.reverse();
            let end = if doc.kind == DocKind::Folder { "/" } else { "" };
            format!("{}{end}", names.join("/"))
        };
        let mut paths: Vec<String> = docs.iter().map(path).collect();
        paths.sort();
        paths
    }
}
