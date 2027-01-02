//! GIFs (M1.5 slice 6): search and trending through our server, and sending one, with
//! text and files if wanted, as one message. The server asks its GIF provider on our
//! behalf, so the provider never learns who we are.
//!
//! A GIF's files are loaded from the provider's addresses (https only) by a client that
//! carries no credentials, and handed to the app as bytes: the app keeps them in memory
//! only, since the provider's terms don't allow keeping its content.
//!
//! Favorites and recently sent GIFs are kept on this device, newest first.

use std::sync::OnceLock;
use std::time::Duration;

use yapp_domain::{
    ChannelId, ClientMessageId, MAX_ATTACHMENTS_PER_MESSAGE, MessageBody, MessageId, Seq,
};
use yapp_protocol::http::{
    AttachmentDto, GifChoice, GifDto, GifFileDto, GifPageDto, PostMessageRequest,
};

use crate::cache::Before;
use crate::client::ClientHandle;
use crate::error::{ClientError, Result};
use crate::shown;

/// The largest GIF file loaded.
pub const MAX_GIF_BYTES: usize = 8 * 1024 * 1024;
/// At most this many favorites and recent GIFs are kept; the oldest go first.
pub const MAX_FAVORITE_GIFS: usize = 200;
pub const MAX_RECENT_GIFS: usize = 30;
const FAVORITES_KEY: &str = "gifs.favorites";
const RECENTS_KEY: &str = "gifs.recent";
const FILE_TIMEOUT: Duration = Duration::from_secs(20);

/// A message carrying a GIF, and the text and files that go with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GifMessage {
    /// The message's idempotency key: sending the same `GifMessage` again (a retry after
    /// an answer that never came) posts it once.
    pub client_message_id: ClientMessageId,
    pub gif: GifDto,
    /// The search that found it (none from trending), which the provider may want.
    pub query: Option<String>,
    /// May be blank.
    pub text: String,
    /// Uploaded with [`ClientHandle::upload_attachment`].
    pub attachments: Vec<AttachmentDto>,
    /// The message in the same channel (or thread) this one answers.
    pub reply_to: Option<MessageId>,
    /// In the thread under this message (ADR-0015), if any.
    pub thread_root: Option<MessageId>,
    /// With `thread_root`: in the channel too.
    pub also_in_channel: bool,
    /// Sent without notifying (#165).
    pub silent: bool,
}

impl GifMessage {
    /// `gif` on its own, found by `query` (none from trending), with a new key.
    pub fn new(gif: GifDto, query: Option<String>) -> Self {
        GifMessage {
            client_message_id: ClientMessageId::new(),
            gif,
            query,
            text: String::new(),
            attachments: Vec::new(),
            reply_to: None,
            thread_root: None,
            also_in_channel: false,
            silent: false,
        }
    }

    /// The request, if the text and files may be sent; in the channel too only if the
    /// server `takes_also` (it refuses the field otherwise). `thread_read_seq` as
    /// [`Shared::thread_read_seq`](crate::engine::Shared::thread_read_seq) says.
    fn request(
        &self,
        takes_also: bool,
        thread_read_seq: Option<Seq>,
    ) -> Result<PostMessageRequest> {
        let invalid = |why: String| ClientError::InvalidMessage(why);
        let body = MessageBody::parse_optional(&self.text).map_err(|e| invalid(e.to_string()))?;
        if self.attachments.len() > MAX_ATTACHMENTS_PER_MESSAGE {
            return Err(invalid(format!(
                "a message carries at most {MAX_ATTACHMENTS_PER_MESSAGE} files"
            )));
        }
        Ok(PostMessageRequest {
            client_message_id: self.client_message_id,
            body: body.map(MessageBody::into_string).unwrap_or_default(),
            attachment_ids: self.attachments.iter().map(|a| a.id).collect(),
            reply_to: self.reply_to,
            gif: Some(GifChoice {
                gif_id: self.gif.id.clone(),
                query: self.query.clone(),
            }),
            thread_root: self.thread_root,
            also_in_channel: self.thread_root.is_some() && self.also_in_channel && takes_also,
            poll: None,
            silent: self.silent,
            thread_read_seq,
            way: None,
            model: None,
            effort: None,
        })
    }
}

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

    /// Send `message` in `channel`: its GIF, with its text and files, as one message.
    /// Not queued: it needs a connection, as the server looks the GIF up with its
    /// provider when it's sent. Offline, this fails and nothing is left to go later.
    pub async fn send_gif(&self, channel: ChannelId, message: GifMessage) -> Result<()> {
        let thread_read_seq = self.shared.thread_read_seq(message.thread_root)?;
        let req = message.request(self.server_takes_also_in_channel(), thread_read_seq)?;
        // Text held for Undo Send goes first: a GIF isn't queued behind it.
        let before = Before::of(channel, message.thread_root, message.also_in_channel);
        self.let_holds_go(before).await?;
        let sent = self.shared.api.post_message(channel, &req).await?;
        let gif = sent.gif.clone();
        self.apply_sent(sent).await?;
        // Recents are a convenience: a failed write only loses this one.
        if let Some(gif) = gif
            && let Err(e) = self
                .keep_gifs(RECENTS_KEY, |list| remember(list, gif, MAX_RECENT_GIFS))
                .await
        {
            tracing::debug!(error = %e, "noting a recent GIF failed");
        }
        Ok(())
    }

    /// Your favorite GIFs, newest first.
    pub fn favorite_gifs(&self) -> Vec<GifDto> {
        self.kept_gifs(FAVORITES_KEY)
    }

    /// GIFs you sent from this device, newest first.
    pub fn recent_gifs(&self) -> Vec<GifDto> {
        self.kept_gifs(RECENTS_KEY)
    }

    /// Whether `gif` (or the same GIF found another way) is a favorite.
    pub fn is_gif_favorite(&self, gif: &GifDto) -> bool {
        self.favorite_gifs().iter().any(|g| same_gif(g, gif))
    }

    /// Make `gif` a favorite (newest first; one already keeps its place), or not.
    pub async fn set_gif_favorite(&self, gif: &GifDto, favorite: bool) -> Result<()> {
        let gif = gif.clone();
        self.keep_gifs(FAVORITES_KEY, |list| match favorite {
            // Already one: it keeps its place.
            true if list.iter().any(|g| same_gif(g, &gif)) => list,
            true => remember(list, gif, MAX_FAVORITE_GIFS),
            false => list.into_iter().filter(|g| !same_gif(g, &gif)).collect(),
        })
        .await
    }

    fn kept_gifs(&self, key: &str) -> Vec<GifDto> {
        let stored = self.shared.cache.pref(key).ok().flatten();
        stored
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    async fn keep_gifs(
        &self,
        key: &str,
        change: impl FnOnce(Vec<GifDto>) -> Vec<GifDto>,
    ) -> Result<()> {
        let list = change(self.kept_gifs(key));
        let json = serde_json::to_string(&list).expect("GIFs serialize");
        self.shared.cache.set_pref(key, &json).await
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
        shown::library_gif(bytes.into_inner()).await
    }
}

/// Whether `a` and `b` are the same GIF: the same id, or the same file (a provider may
/// give one GIF a different id in each search).
pub fn same_gif(a: &GifDto, b: &GifDto) -> bool {
    a.id == b.id || a.preview.url == b.preview.url
}

/// `list` with `gif` first, once, and at most `max` long.
fn remember(list: Vec<GifDto>, gif: GifDto, max: usize) -> Vec<GifDto> {
    let rest: Vec<GifDto> = list.into_iter().filter(|g| !same_gif(g, &gif)).collect();
    std::iter::once(gif).chain(rest).take(max).collect()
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

    fn gif(id: &str) -> GifDto {
        let file = GifFileDto {
            url: format!("https://media.example.test/{id}"),
            width: 1,
            height: 1,
            size: 1,
        };
        GifDto {
            id: id.into(),
            title: String::new(),
            preview: file.clone(),
            full: file.clone(),
            still: file,
        }
    }

    #[test]
    fn remembering_puts_a_gif_first_once_within_the_limit() {
        let list = vec![gif("a"), gif("b"), gif("c")];
        assert_eq!(
            remember(list.clone(), gif("c"), 3),
            [gif("c"), gif("a"), gif("b")]
        );
        assert_eq!(remember(list, gif("d"), 3), [gif("d"), gif("a"), gif("b")]);
    }

    #[test]
    fn a_file_stops_at_the_limit() {
        let mut c = Capped::new(10);
        c.push(&[0; 6]).unwrap();
        c.push(&[0; 4]).unwrap();
        assert!(c.push(&[0; 1]).is_err());
        assert_eq!(c.into_inner().len(), 10);
    }
}
