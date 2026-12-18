//! Forwarding from the client (`forward.v1`, beta slice 9): a copy of a message's text,
//! GIF and stickers, sent where you can post. Not queued: it needs the server, which
//! makes the copy (and copies the stickers) from the original it holds.

use std::sync::atomic::Ordering;

use yapp_domain::{ChannelId, ClientMessageId, MessageId};
use yapp_protocol::forward::ForwardRequest;
use yapp_protocol::http::MessageDto;

use crate::api::{Api, ApiError, transport};
use crate::client::ClientHandle;
use crate::error::Result;

impl ClientHandle {
    /// Whether the server forwards messages (`forward.v1`), as of the last connection:
    /// offer Forward only then.
    pub fn server_has_forward(&self) -> bool {
        self.shared.server_forward.load(Ordering::Relaxed)
    }

    /// Forward `message` (in `from`) to `to`. The copy shows once the server has it.
    pub async fn forward(&self, from: ChannelId, message: MessageId, to: ChannelId) -> Result<()> {
        let req = ForwardRequest {
            client_message_id: ClientMessageId::new(),
            channel_id: from,
            message_id: message,
        };
        let copy = self.shared.api.forward(to, &req).await?;
        self.apply_sent(copy).await
    }
}

impl Api {
    async fn forward(&self, to: ChannelId, req: &ForwardRequest) -> Result<MessageDto, ApiError> {
        let path = format!("/v1/channels/{to}/forwards");
        let resp = self.send_json(reqwest::Method::POST, &path, req).await?;
        resp.json().await.map_err(transport)
    }
}
