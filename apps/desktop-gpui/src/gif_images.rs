//! GIF files in memory (M1.5 slice 6), shared by the picker and the messages: each
//! loaded once from its https address and kept while there's room. Never written to
//! disk, as the GIF provider's terms don't allow keeping its content.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use gpui::{Context, Image, ImageFormat};
use yapp_client_core::ClientHandle;
use yapp_protocol::http::GifFileDto;

/// How much loaded GIF data is kept; the least recently loaded goes first.
const BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// A GIF file as far as it has got.
#[derive(Clone)]
pub enum GifImage {
    Loading,
    Ready(Arc<Image>),
    Failed,
}

pub struct GifImages {
    client: ClientHandle,
    rt: tokio::runtime::Handle,
    held: HashMap<String, GifImage>,
    kept: Kept,
}

impl GifImages {
    pub fn new(client: ClientHandle, rt: tokio::runtime::Handle) -> Self {
        GifImages {
            client,
            rt,
            held: HashMap::new(),
            kept: Kept::new(BUDGET_BYTES),
        }
    }

    /// `file` if it's here; otherwise start loading it (observers are told when it's
    /// done).
    pub fn get(&mut self, file: &GifFileDto, cx: &mut Context<Self>) -> GifImage {
        if let Some(image) = self.held.get(&file.url) {
            return image.clone();
        }
        self.held.insert(file.url.clone(), GifImage::Loading);
        let (client, wanted) = (self.client.clone(), file.clone());
        let job = self
            .rt
            .spawn(async move { client.gif_bytes(&wanted).await });
        let url = file.url.clone();
        cx.spawn(async move |this, cx| {
            let loaded = match job.await {
                Ok(Ok(bytes)) => Some(bytes),
                Ok(Err(e)) => {
                    log::warn!("loading a GIF: {e}");
                    None
                }
                Err(e) => {
                    log::warn!("loading a GIF: {e}");
                    None
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.loaded(url, loaded);
                cx.notify();
            });
        })
        .detach();
        GifImage::Loading
    }

    fn loaded(&mut self, url: String, bytes: Option<Vec<u8>>) {
        let image = bytes.and_then(|bytes| Some((format_of(&bytes)?, bytes)));
        let Some((format, bytes)) = image else {
            self.held.insert(url, GifImage::Failed);
            return;
        };
        for gone in self.kept.add(url.clone(), bytes.len()) {
            self.held.remove(&gone);
        }
        let image = Arc::new(Image::from_bytes(format, bytes));
        self.held.insert(url, GifImage::Ready(image));
    }
}

/// What kind of image `bytes` are, from their first bytes: GIF, WebP, JPEG or PNG.
pub(crate) fn format_of(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else {
        None
    }
}

/// Which loaded files are kept, oldest first, within a byte budget.
struct Kept {
    order: VecDeque<(String, usize)>,
    total: usize,
    budget: usize,
}

impl Kept {
    fn new(budget: usize) -> Self {
        Kept {
            order: VecDeque::new(),
            total: 0,
            budget,
        }
    }

    /// Keep `key` (`len` bytes); returns the keys let go to stay within the budget. A
    /// file larger than the whole budget is still kept, alone.
    fn add(&mut self, key: String, len: usize) -> Vec<String> {
        self.order.push_back((key, len));
        self.total += len;
        let mut gone = Vec::new();
        while self.total > self.budget && self.order.len() > 1 {
            let (old, old_len) = self.order.pop_front().expect("more than one");
            self.total -= old_len;
            gone.push(old);
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_comes_from_the_first_bytes() {
        assert_eq!(format_of(b"GIF89a...."), Some(ImageFormat::Gif));
        assert_eq!(format_of(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageFormat::Webp));
        assert_eq!(
            format_of(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(format_of(b"\x89PNG\r\n\x1a\n...."), Some(ImageFormat::Png));
        assert_eq!(format_of(b"<html>not an image"), None);
        assert_eq!(format_of(b"RIFF\0\0\0\0WAVE"), None, "RIFF but not WebP");
    }

    #[test]
    fn the_oldest_files_go_first_to_stay_within_the_budget() {
        let mut kept = Kept::new(10);
        assert!(kept.add("a".into(), 4).is_empty());
        assert!(kept.add("b".into(), 4).is_empty());
        assert_eq!(kept.add("c".into(), 4), ["a"]);
        assert_eq!(kept.add("big".into(), 30), ["b", "c"], "kept alone");
        assert_eq!(kept.add("d".into(), 1), ["big"]);
    }
}
