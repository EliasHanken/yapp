//! GIFs (M1.5 slice 6): search and trending through our server, and sending one. The
//! server asks its GIF provider on our behalf, so the provider never learns who we are.
//!
//! A GIF's files are loaded from the provider's addresses (https only) by a client that
//! carries no credentials, and handed to the app as bytes: the app keeps them in memory
//! only, since the provider's terms don't allow keeping its content.

use std::sync::OnceLock;
use std::time::Duration;

use yapp_domain::{ChannelId, ClientMessageId};
use yapp_protocol::http::{GifDto, GifFileDto, GifPageDto, SendGifRequest};

use crate::client::ClientHandle;
use crate::error::{ClientError, Result};

/// The largest GIF file loaded.
pub const MAX_GIF_BYTES: usize = 8 * 1024 * 1024;
const FILE_TIMEOUT: Duration = Duration::from_secs(20);

impl ClientHandle {
    /// Page `page` (from 1) of GIFs matching `query`; `None` if this server has no GIF
    /// search.
    pub async fn search_gifs(&self, query: &str, page: u32) -> Result<Option<GifPageDto>> {
        Ok(self.shared.api.gifs("search", Some(query), page).await?)
    }

    /// Page `page` (from 1) of GIFs trending now; `None` if this server has no GIF search.
    pub async fn trending_gifs(&self, page: u32) -> Result<Option<GifPageDto>> {
        Ok(self.shared.api.gifs("trending", None, page).await?)
    }

    /// Send `gif` in `channel`, found by `query` (none from trending). Needs a
    /// connection: the server looks the GIF up with its provider when it's sent.
    pub async fn send_gif(
        &self,
        channel: ChannelId,
        gif: &GifDto,
        query: Option<&str>,
    ) -> Result<()> {
        let req = SendGifRequest {
            client_message_id: ClientMessageId::new(),
            gif_id: gif.id.clone(),
            query: query.map(str::to_owned),
            reply_to: None,
        };
        let message = self.shared.api.send_gif(channel, &req).await?;
        self.apply_sent(message).await
    }

    /// The bytes of one of a GIF's files, from its https address, at most
    /// [`MAX_GIF_BYTES`]. Sent without credentials, cookies or a referrer.
    pub async fn gif_bytes(&self, file: &GifFileDto) -> Result<Vec<u8>> {
        let url = url::Url::parse(&file.url)
            .ok()
            .filter(|u| u.scheme() == "https")
            .ok_or_else(|| ClientError::Refused("GIFs load only from https addresses".into()))?;
        let client = gif_client(&self.shared.api.tls())?;
        let mut resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| ClientError::Network(e.without_url().to_string()))?;
        if !resp.status().is_success() {
            return Err(ClientError::Network(format!(
                "the GIF host answered {}",
                resp.status()
            )));
        }
        let mut bytes = Capped::new(MAX_GIF_BYTES);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| ClientError::Network(e.without_url().to_string()))?
        {
            bytes.push(&chunk)?;
        }
        Ok(bytes.into_inner())
    }
}

/// The client GIF files are loaded with: our TLS trust, no credentials of any kind, no
/// proxy, no redirects.
fn gif_client(tls: &std::sync::Arc<rustls::ClientConfig>) -> Result<reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c.clone());
    }
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(rustls::ClientConfig::clone(tls))
        .user_agent("YAPP")
        .timeout(FILE_TIMEOUT)
        .connect_timeout(FILE_TIMEOUT)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| ClientError::Tls(e.to_string()))?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

/// Bytes collected up to a limit.
struct Capped {
    bytes: Vec<u8>,
    limit: usize,
}

impl Capped {
    fn new(limit: usize) -> Self {
        Capped {
            bytes: Vec::new(),
            limit,
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Result<()> {
        if self.bytes.len() + chunk.len() > self.limit {
            return Err(ClientError::Refused("that GIF is too large to show".into()));
        }
        self.bytes.extend_from_slice(chunk);
        Ok(())
    }

    fn into_inner(self) -> Vec<u8> {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_stops_at_the_limit() {
        let mut c = Capped::new(10);
        c.push(&[0; 6]).unwrap();
        c.push(&[0; 4]).unwrap();
        assert!(c.push(&[0; 1]).is_err());
        assert_eq!(c.into_inner().len(), 10);
    }
}
