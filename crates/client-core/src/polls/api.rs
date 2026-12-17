//! The server's poll endpoints (#161).

use yapp_domain::{ChannelId, MessageId, PollOptionId};
use yapp_protocol::http::MessageDto;
use yapp_protocol::polls::{EditPollRequest, OptionVoters, PollResponse, PollVotersResponse};

use crate::api::{Api, ApiError, transport};

impl Api {
    /// Vote for (`on`) or take back your vote for `option`.
    pub(crate) async fn vote(
        &self,
        channel: ChannelId,
        message: MessageId,
        option: PollOptionId,
        on: bool,
    ) -> Result<PollResponse, ApiError> {
        let path = format!("/v1/channels/{channel}/messages/{message}/poll/votes/{option}");
        let method = if on {
            reqwest::Method::PUT
        } else {
            reqwest::Method::DELETE
        };
        let resp = self
            .send_json(method, &path, &serde_json::json!({}))
            .await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn close_poll(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> Result<PollResponse, ApiError> {
        let path = format!("/v1/channels/{channel}/messages/{message}/poll/close");
        let resp = (self.send_json(reqwest::Method::POST, &path, &serde_json::json!({}))).await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn edit_poll(
        &self,
        channel: ChannelId,
        message: MessageId,
        req: &EditPollRequest,
    ) -> Result<MessageDto, ApiError> {
        let path = format!("/v1/channels/{channel}/messages/{message}/poll");
        let resp = self.send_json(reqwest::Method::PATCH, &path, req).await?;
        resp.json().await.map_err(transport)
    }

    pub(crate) async fn poll_voters(
        &self,
        channel: ChannelId,
        message: MessageId,
    ) -> Result<Vec<OptionVoters>, ApiError> {
        let path = format!("/v1/channels/{channel}/messages/{message}/poll/voters");
        let r: PollVotersResponse = self.get_json(&path).await?;
        Ok(r.options)
    }
}
