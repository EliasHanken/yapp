//! A workspace's docs from the client (`docs.v1`, docs/plans/2026-12-27-docs.md): asked for
//! when they're shown. The pages opened last are kept ([`crate::live_docs::kept`]). Who may see
//! and write them is the server's to say.

use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{DocId, DocKind, WorkspaceId};
use yapp_protocol::docs::{
    DocAccessResponse, DocBinResponse, DocDto, DocInBinDto, DocVersionsResponse, DocsResponse,
    MoveDocRequest, NewDocRequest, SaveDocRequest, SetDocAccessRequest,
};
use yapp_protocol::docs_search::DocSearchResponse;
use yapp_protocol::http::ErrorCode;

use crate::api::{ApiError, transport};
use crate::client::ClientHandle;
use crate::error::ClientError;
use crate::live_docs::kept;

/// What came of saving a doc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocSaved {
    /// As it is now.
    Saved(Box<DocDto>),
    /// Someone saved another version since the one you wrote on: nothing changed.
    ChangedMeanwhile,
}

impl ClientHandle {
    /// Whether the server has docs (`docs.v1`): offer them only then.
    pub fn server_has_docs(&self) -> bool {
        self.shared.server_docs.load(Ordering::Relaxed)
    }

    /// Whether they stand in a tree there (`docs.tree.v1`): folders, pages in pages, and moving
    /// them. Without it there are only pages, next to each other.
    pub fn server_has_doc_trees(&self) -> bool {
        self.shared.server_doc_trees.load(Ordering::Relaxed)
    }

    /// Whether each doc there says who sees and changes it (`docs.access.v1`).
    pub fn server_has_doc_access(&self) -> bool {
        self.shared.server_doc_access.load(Ordering::Relaxed)
    }

    /// Whether it finds words in their text (`docs.search.v1`). Without it there are only the names
    /// in the list.
    pub fn server_has_doc_search(&self) -> bool {
        self.shared.server_doc_search.load(Ordering::Relaxed)
    }

    /// Pretend that it does.
    #[cfg(feature = "testing")]
    pub fn pretend_doc_search(&self) {
        (self.shared.server_doc_search).store(true, Ordering::Relaxed);
    }

    /// Whether deleting an account there can take its comments in docs along
    /// (`account.comments.v1`). Without it they stay, whatever was asked.
    pub fn server_deletes_comments(&self) -> bool {
        self.shared.server_deletes_comments.load(Ordering::Relaxed)
    }

    /// Pretend that it can, or can't.
    #[cfg(feature = "testing")]
    pub fn pretend_comments_can_go(&self, can: bool) {
        (self.shared.server_deletes_comments).store(can, Ordering::Relaxed);
    }

    /// Pretend the server has docs, and whether in a tree and with who sees them, for an app's
    /// tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_docs(&self, in_a_tree: bool) {
        self.shared.server_docs.store(true, Ordering::Relaxed);
        (self.shared.server_doc_trees).store(in_a_tree, Ordering::Relaxed);
        (self.shared.server_doc_access).store(in_a_tree, Ordering::Relaxed);
    }

    /// `workspace`'s docs by title, without their texts, and whether you may write them.
    pub async fn docs(&self, workspace: WorkspaceId) -> Result<DocsResponse, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/docs");
        let answer: Result<DocsResponse, _> = self.shared.api.get_json(&path).await;
        let seen = match &answer {
            Ok(answer) => Some(answer.docs.as_slice()),
            Err(e) => kept::sees_none(e).then_some(&[][..]),
        };
        if let Some(seen) = seen
            && let Err(e) = kept::listed(&self.shared, workspace, seen).await
        {
            tracing::warn!("letting go of pages you don't see any more failed: {e}");
        }
        Ok(answer?)
    }

    /// The pages of `workspace` that you see and whose text has every word of `query`
    /// ([`yapp_protocol::docs_search`]).
    pub async fn search_docs(
        &self,
        workspace: WorkspaceId,
        query: &str,
    ) -> Result<DocSearchResponse, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/docs/search");
        let query = [("q", query.to_owned())];
        Ok(self.shared.api.get_json_query(&path, &query).await?)
    }

    /// `doc` as it is now.
    pub async fn doc(&self, doc: DocId) -> Result<DocDto, ClientError> {
        Ok(self.shared.api.get_json(&format!("/v1/docs/{doc}")).await?)
    }

    /// The kept versions of `doc`, newest first, and whether more was written since.
    pub async fn doc_versions(&self, doc: DocId) -> Result<DocVersionsResponse, ClientError> {
        let path = format!("/v1/docs/{doc}/versions");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// `doc` as `version` left it.
    pub async fn doc_version(&self, doc: DocId, version: u32) -> Result<DocDto, ClientError> {
        let path = format!("/v1/docs/{doc}/versions/{version}");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Make a page in `workspace`, in `parent` or at the top.
    pub async fn new_doc(
        &self,
        workspace: WorkspaceId,
        parent: Option<DocId>,
        title: &str,
        text: &str,
    ) -> Result<DocDto, ClientError> {
        let page = NewDocRequest {
            title: title.to_owned(),
            text: text.to_owned(),
            kind: DocKind::Page,
            parent,
        };
        self.make_doc(workspace, &page).await
    }

    /// Make a folder in `workspace`, in `parent` or at the top.
    pub async fn new_doc_folder(
        &self,
        workspace: WorkspaceId,
        parent: Option<DocId>,
        title: &str,
    ) -> Result<DocDto, ClientError> {
        let folder = NewDocRequest {
            title: title.to_owned(),
            text: String::new(),
            kind: DocKind::Folder,
            parent,
        };
        self.make_doc(workspace, &folder).await
    }

    async fn make_doc(
        &self,
        workspace: WorkspaceId,
        new: &NewDocRequest,
    ) -> Result<DocDto, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/docs");
        let made = self.shared.api.send_json(Method::POST, &path, new).await?;
        Ok(made.json().await.map_err(transport)?)
    }

    /// Save a doc called `title` that says `text`, written on `was`.
    pub async fn save_doc(
        &self,
        was: &DocDto,
        title: &str,
        text: &str,
    ) -> Result<DocSaved, ClientError> {
        let body = SaveDocRequest {
            title: title.to_owned(),
            text: text.to_owned(),
            version: was.summary.version,
            number: was.number,
        };
        let path = format!("/v1/docs/{}", was.summary.id);
        match self.shared.api.send_json(Method::PUT, &path, &body).await {
            Ok(saved) => Ok(DocSaved::Saved(saved.json().await.map_err(transport)?)),
            Err(ApiError::Status {
                code: ErrorCode::Conflict,
                ..
            }) => Ok(DocSaved::ChangedMeanwhile),
            Err(e) => Err(e.into()),
        }
    }

    /// Have a doc say again what it did in its version `old`, whatever is typed in it now, unless
    /// somebody made another version than `newest` meanwhile.
    pub async fn restore_doc(&self, old: &DocDto, newest: u32) -> Result<DocSaved, ClientError> {
        let now = self.doc(old.summary.id).await?;
        match now.summary.version == newest {
            true => self.save_doc(&now, &old.summary.title, &old.text).await,
            false => Ok(DocSaved::ChangedMeanwhile),
        }
    }

    /// Put `doc`, with everything in it, into `to`, or to the top of its workspace.
    pub async fn move_doc(&self, doc: DocId, to: Option<DocId>) -> Result<(), ClientError> {
        let path = format!("/v1/docs/{doc}/place");
        let to = MoveDocRequest { parent: to };
        self.shared.api.send_json(Method::PUT, &path, &to).await?;
        Ok(())
    }

    /// Delete `doc`, with everything in it, which whoever does this was told is `inside` others: the
    /// server refuses if it isn't. It can be restored for some weeks ([`Self::take_out_of_bin`]).
    pub async fn delete_doc(&self, doc: DocId, inside: usize) -> Result<(), ClientError> {
        let path = format!("/v1/docs/{doc}");
        let told = [("inside", inside.to_string())];
        let sent = self.shared.api.send_query(Method::DELETE, &path, &told);
        Ok(sent.await?)
    }

    /// The deleted docs of `workspace` you may restore, deleted last first; none if you may
    /// delete nothing there.
    pub async fn docs_in_bin(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Vec<DocInBinDto>, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/docs/bin");
        let bin: DocBinResponse = self.shared.api.get_json(&path).await?;
        Ok(bin.docs)
    }

    /// Restore `doc`, which was deleted, with everything that was deleted with it: where it was if
    /// that's still there.
    pub async fn take_out_of_bin(&self, doc: DocId) -> Result<(), ClientError> {
        let path = format!("/v1/docs/{doc}/restore");
        self.shared.api.send(Method::POST, &path).await?;
        Ok(())
    }

    /// Who sees and who changes `doc`, as it says itself; for those who may set it.
    pub async fn doc_access(&self, doc: DocId) -> Result<DocAccessResponse, ClientError> {
        let path = format!("/v1/docs/{doc}/access");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Set that. What holds then: you're in it, whoever you named.
    pub async fn set_doc_access(
        &self,
        doc: DocId,
        to: &SetDocAccessRequest,
    ) -> Result<DocAccessResponse, ClientError> {
        let path = format!("/v1/docs/{doc}/access");
        let set = self.shared.api.send_json(Method::PUT, &path, to).await?;
        Ok(set.json().await.map_err(transport)?)
    }
}
