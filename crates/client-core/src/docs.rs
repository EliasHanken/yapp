//! A workspace's docs from the client (`docs.v1`, docs/plans/2026-12-27-docs.md): asked for
//! when they're shown, and not kept. Who may write them is the server's to say.

use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{DocId, DocKind, WorkspaceId};
use yapp_protocol::docs::{
    DocDto, DocSummaryDto, DocVersionsResponse, DocsResponse, NewDocRequest, SaveDocRequest,
};
use yapp_protocol::http::ErrorCode;

use crate::api::{ApiError, transport};
use crate::client::ClientHandle;
use crate::error::ClientError;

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

    /// Pretend the server has docs, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_docs(&self) {
        self.shared.server_docs.store(true, Ordering::Relaxed);
    }

    /// `workspace`'s docs by title, without their texts, and whether you may write them.
    pub async fn docs(&self, workspace: WorkspaceId) -> Result<DocsResponse, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/docs");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// `doc` as it is now.
    pub async fn doc(&self, doc: DocId) -> Result<DocDto, ClientError> {
        Ok(self.shared.api.get_json(&format!("/v1/docs/{doc}")).await?)
    }

    /// The kept versions of `doc`, newest first.
    pub async fn doc_versions(&self, doc: DocId) -> Result<Vec<DocSummaryDto>, ClientError> {
        let path = format!("/v1/docs/{doc}/versions");
        let kept: DocVersionsResponse = self.shared.api.get_json(&path).await?;
        Ok(kept.versions)
    }

    /// `doc` as `version` left it.
    pub async fn doc_version(&self, doc: DocId, version: u32) -> Result<DocDto, ClientError> {
        let path = format!("/v1/docs/{doc}/versions/{version}");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Make a doc in `workspace`.
    pub async fn new_doc(
        &self,
        workspace: WorkspaceId,
        title: &str,
        text: &str,
    ) -> Result<DocDto, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/docs");
        let body = NewDocRequest {
            title: title.to_owned(),
            text: text.to_owned(),
            kind: DocKind::Page,
            parent: None,
        };
        let made = self
            .shared
            .api
            .send_json(Method::POST, &path, &body)
            .await?;
        Ok(made.json().await.map_err(transport)?)
    }

    /// Save `doc`, written on `version`.
    pub async fn save_doc(
        &self,
        doc: DocId,
        version: u32,
        title: &str,
        text: &str,
    ) -> Result<DocSaved, ClientError> {
        let body = SaveDocRequest {
            title: title.to_owned(),
            text: text.to_owned(),
            version,
        };
        let path = format!("/v1/docs/{doc}");
        match self.shared.api.send_json(Method::PUT, &path, &body).await {
            Ok(saved) => Ok(DocSaved::Saved(saved.json().await.map_err(transport)?)),
            Err(ApiError::Status {
                code: ErrorCode::Conflict,
                ..
            }) => Ok(DocSaved::ChangedMeanwhile),
            Err(e) => Err(e.into()),
        }
    }

    /// Delete `doc`, with its versions.
    pub async fn delete_doc(&self, doc: DocId) -> Result<(), ClientError> {
        let none = serde_json::json!({});
        let path = format!("/v1/docs/{doc}");
        self.shared
            .api
            .send_json(Method::DELETE, &path, &none)
            .await?;
        Ok(())
    }
}
