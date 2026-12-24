//! The picture under a workspace's name, made the size it's drawn at. Only the last one
//! asked for is kept: going to another workspace lets it go, on the GPU too.

use std::sync::Arc;

use gpui::{App, Context, RenderImage};
use image::Frame;
use yapp_client_core::ClientHandle;
use yapp_domain::LookPictureId;

use super::cut::middle;
use super::{DECODES, render_image, rendition};

/// Which picture, and its size in the display's pixels.
type Key = (LookPictureId, (u32, u32));

/// How far a picture is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookBanner {
    Coming,
    Here(Arc<RenderImage>),
    /// It can't be had.
    Missing,
}

/// The one shown now, if any.
#[derive(Default)]
pub struct LookBanners(Option<(Key, LookBanner)>);

impl LookBanners {
    /// Picture `id`, `size` points big on a display with this `scale`: fetched and made once,
    /// off the UI thread, and the view (whose banners `slot` finds) drawn again when it's
    /// done. `None` lets go of the one there was.
    pub fn show<V: 'static>(
        &mut self,
        id: Option<LookPictureId>,
        size: (f32, f32),
        scale: f32,
        (client, rt): (&ClientHandle, &tokio::runtime::Handle),
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut LookBanners,
    ) -> Option<LookBanner> {
        let pixels = |points: f32| (points * scale).ceil().clamp(1.0, 2048.0) as u32;
        let key = id.map(|id| (id, (pixels(size.0), pixels(size.1))));
        if let Some((now, banner)) = &self.0
            && Some(*now) == key
        {
            return Some(banner.clone());
        }
        self.let_go(cx);
        let key = key?;
        self.0 = Some((key, LookBanner::Coming));
        let job = rt.spawn(make(client.clone(), key));
        cx.spawn(async move |this, cx| {
            let made = job.await.unwrap_or_else(|e| {
                log::warn!("making a workspace's banner: {e}");
                None
            });
            let _ = this.update(cx, |view, cx| {
                // Another may be shown by now.
                if let Some((now, banner)) = &mut slot(view).0
                    && *now == key
                {
                    *banner =
                        made.map_or(LookBanner::Missing, |made| LookBanner::Here(Arc::new(made)));
                    cx.notify();
                }
            });
        })
        .detach();
        Some(LookBanner::Coming)
    }

    /// Forget the one there is, as the view it's in goes too.
    pub fn let_go(&mut self, cx: &mut App) {
        if let Some((_, LookBanner::Here(old))) = self.0.take() {
            // Given back to GPUI, or the GPU keeps its copy.
            cx.drop_image(old, None);
        }
    }

    /// Ask again for one that couldn't be had, when it's next drawn: there's a connection now.
    pub fn retry(&mut self) {
        self.0.take_if(|(_, banner)| *banner == LookBanner::Missing);
    }

    /// How much of the memory it takes, in bytes.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        match &self.0 {
            Some((_, LookBanner::Here(picture))) => picture.as_bytes(0).map_or(0, <[u8]>::len),
            _ => 0,
        }
    }
}

/// Fetch the picture (kept on disk after the first time) and make it `size` big, its middle.
/// `None` (logged) if it can't be had.
async fn make(client: ClientHandle, (id, size): Key) -> Option<RenderImage> {
    let path = client
        .look_picture_file(id)
        .await
        .inspect_err(|e| log::warn!("fetching a workspace's banner: {e}"))
        .ok()?;
    // Held while decoding; the semaphore is never closed.
    let _turn = DECODES.acquire().await.ok()?;
    let made = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&path)
            .inspect_err(|e| log::warn!("reading a workspace's banner: {e}"))
            .ok()?;
        let picture = rendition::upright(&bytes)
            .inspect_err(|e| log::warn!("making a workspace's banner: {e}"))
            .ok()?;
        let whole = picture.dimensions();
        if whole.0 == 0 || whole.1 == 0 {
            return None;
        }
        let picture = rendition::centre(&picture, middle(whole, size), size);
        Some(render_image(vec![Frame::new(picture)]))
    });
    made.await
        .inspect_err(|e| log::warn!("making a workspace's banner: {e}"))
        .ok()
        .flatten()
}
