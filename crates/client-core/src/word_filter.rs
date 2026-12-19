//! The word filter and messages held for review, from the client (beta slice 5b,
//! `moderation.v1`): owners and admins keep the list; those who work on reports
//! release or delete what it held. The server screens every message: this only asks.

use yapp_domain::{HeldMessageId, WordFilterEntryId, WorkspaceId};
use yapp_protocol::peace::{
    AddWordFilterRequest, FilterAction, FilterNoteRequest, HeldForReviewDto, HeldResponse,
    WordFilterEntryDto, WordFilterResponse,
};

use crate::client::ClientHandle;
use crate::error::ClientError;

impl ClientHandle {
    /// `workspace`'s word filter and the note a blocked sender sees.
    pub async fn word_filter(
        &self,
        workspace: WorkspaceId,
    ) -> Result<WordFilterResponse, ClientError> {
        Ok(self
            .shared
            .api
            .get_json(&format!("/v1/workspaces/{workspace}/word-filter"))
            .await?)
    }

    /// Add `pattern` (2–64 characters; a trailing `*` matches words starting with it).
    /// `NameTaken` for one that matches the same as an entry there.
    pub async fn add_filtered_word(
        &self,
        workspace: WorkspaceId,
        pattern: &str,
        action: FilterAction,
    ) -> Result<WordFilterEntryDto, ClientError> {
        let path = format!("/v1/workspaces/{workspace}/word-filter");
        let body = AddWordFilterRequest {
            pattern: pattern.into(),
            action,
        };
        let resp = self
            .shared
            .api
            .send_json(reqwest::Method::POST, &path, &body)
            .await?;
        resp.json()
            .await
            .map_err(|e| ClientError::Network(e.to_string()))
    }

    pub async fn remove_filtered_word(
        &self,
        workspace: WorkspaceId,
        entry: WordFilterEntryId,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/word-filter/{entry}");
        Ok(self.shared.api.send(reqwest::Method::DELETE, &path).await?)
    }

    /// Set the note a blocked sender sees; empty for the server's default.
    pub async fn set_filter_note(
        &self,
        workspace: WorkspaceId,
        note: &str,
    ) -> Result<(), ClientError> {
        let path = format!("/v1/workspaces/{workspace}/word-filter/note");
        let body = FilterNoteRequest { note: note.into() };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, &path, &body)
            .await?;
        Ok(())
    }

    /// Messages held for review in `workspace`, in channels you can read, oldest first.
    pub async fn held(&self, workspace: WorkspaceId) -> Result<Vec<HeldForReviewDto>, ClientError> {
        let r: HeldResponse = self
            .shared
            .api
            .get_json(&format!("/v1/workspaces/{workspace}/held"))
            .await?;
        Ok(r.held)
    }

    /// Release a held message: posted now, as its author sent it.
    pub async fn release_held(&self, id: HeldMessageId) -> Result<(), ClientError> {
        let path = format!("/v1/held/{id}/release");
        self.shared
            .api
            .send_json(reqwest::Method::POST, &path, &serde_json::json!({}))
            .await?;
        Ok(())
    }

    /// Delete a held message: it never reaches anyone.
    pub async fn delete_held(&self, id: HeldMessageId) -> Result<(), ClientError> {
        Ok(self
            .shared
            .api
            .send(reqwest::Method::DELETE, &format!("/v1/held/{id}"))
            .await?)
    }
}
