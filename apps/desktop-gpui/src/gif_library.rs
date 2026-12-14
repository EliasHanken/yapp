//! Your favorite GIFs, held in memory for drawing (the picker and every GIF message ask
//! whether a GIF is one) and written through to the client, which keeps them on this
//! device. Recent GIFs are read from the client when asked: sending adds to them there.

use gpui::Context;
use yapp_client_core::ClientHandle;
use yapp_client_core::gifs::same_gif;
use yapp_protocol::http::GifDto;

pub struct GifLibrary {
    client: ClientHandle,
    rt: tokio::runtime::Handle,
    favorites: Vec<GifDto>,
}

impl GifLibrary {
    pub fn new(client: ClientHandle, rt: tokio::runtime::Handle) -> Self {
        GifLibrary {
            favorites: client.favorite_gifs(),
            client,
            rt,
        }
    }

    /// Newest first.
    pub fn favorites(&self) -> &[GifDto] {
        &self.favorites
    }

    /// GIFs sent from this device, newest first.
    pub fn recent(&self) -> Vec<GifDto> {
        self.client.recent_gifs()
    }

    pub fn is_favorite(&self, gif: &GifDto) -> bool {
        self.favorites.iter().any(|g| same_gif(g, gif))
    }

    /// Make `gif` a favorite, or stop it being one.
    pub fn toggle(&mut self, gif: &GifDto, cx: &mut Context<Self>) {
        let favorite = !self.is_favorite(gif);
        match favorite {
            true => self.favorites.insert(0, gif.clone()),
            false => self.favorites.retain(|g| !same_gif(g, gif)),
        }
        let (client, gif) = (self.client.clone(), gif.clone());
        let job = self
            .rt
            .spawn(async move { client.set_gif_favorite(&gif, favorite).await });
        cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e.to_string()),
                Err(e) => Some(e.to_string()),
            };
            if let Some(e) = failed {
                log::warn!("keeping a favorite GIF: {e}");
                // What's kept is the truth: show that again.
                let _ = this.update(cx, |this, cx| {
                    this.favorites = this.client.favorite_gifs();
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
}
