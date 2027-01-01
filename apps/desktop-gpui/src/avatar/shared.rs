//! Pictures any part of the app has made, so a page that opens has them in its first frame,
//! and what stands in for one that's being made. Each is held only as long as some part
//! still has it: signing out lets go of them all.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};

use gpui::RenderImage;
use image::imageops::{FilterType, resize};
use image::{Frame, RgbaImage};
use yapp_client_core::AccountKey;

use super::PictureId;

/// Whose client it was fetched with, which picture, and its size.
pub(super) type Key = (AccountKey, PictureId, u32);

static MADE: LazyLock<Mutex<HashMap<Key, Weak<RenderImage>>>> = LazyLock::new(Mutex::default);

/// A calm patch for each size asked for: grey you see through, on light and dark.
static PATCHES: LazyLock<Mutex<HashMap<u32, Arc<RenderImage>>>> = LazyLock::new(Mutex::default);
const PATCH: image::Rgba<u8> = image::Rgba([128, 128, 128, 40]);

fn lock<T>(all: &'static LazyLock<Mutex<T>>) -> MutexGuard<'static, T> {
    all.lock().unwrap_or_else(|p| p.into_inner())
}

/// The picture `key`, if someone has it.
pub(super) fn made(key: Key) -> Option<Arc<RenderImage>> {
    lock(&MADE).get(&key)?.upgrade()
}

pub(super) fn keep(key: Key, picture: &Arc<RenderImage>) {
    let mut all = lock(&MADE);
    all.retain(|_, made| made.strong_count() > 0);
    all.insert(key, Arc::downgrade(picture));
}

/// What to draw until the picture `key` is made: the same one from another size if there is
/// one, or else a calm patch.
pub(super) fn stand_in((whose, id, side): Key) -> Arc<RenderImage> {
    let other = (lock(&MADE).iter())
        .filter(|((account, other, _), _)| (*account, *other) == (whose, id))
        .filter_map(|((.., side), made)| Some((*side, made.upgrade()?)))
        .max_by_key(|(side, _)| *side);
    let resized = other.and_then(|(_, made)| {
        let size = made.size(0);
        let (width, height) = (size.width.0 as u32, size.height.0 as u32);
        let pixels = RgbaImage::from_raw(width, height, made.as_bytes(0)?.to_vec())?;
        let resized = resize(&pixels, side, side, FilterType::Triangle);
        Some(Arc::new(RenderImage::new(vec![Frame::new(resized)])))
    });
    resized.unwrap_or_else(|| patch(side))
}

pub(super) fn patch(side: u32) -> Arc<RenderImage> {
    let new = || {
        let patch = RgbaImage::from_pixel(side.max(1), side.max(1), PATCH);
        Arc::new(RenderImage::new(vec![Frame::new(patch)]))
    };
    lock(&PATCHES).entry(side).or_insert_with(new).clone()
}

#[cfg(test)]
mod tests {
    use yapp_domain::ProfileImageId;

    use super::*;

    fn picture(side: u32, colour: [u8; 4]) -> Arc<RenderImage> {
        let picture = RgbaImage::from_pixel(side, side, image::Rgba(colour));
        Arc::new(RenderImage::new(vec![Frame::new(picture)]))
    }

    #[test]
    fn a_picture_stands_in_for_itself_at_another_size() {
        let whose = crate::equal_ids_tests::keys()[0];
        let id = PictureId::Person(ProfileImageId::new());
        let small = picture(8, [1, 2, 3, 255]);
        keep((whose, id, 8), &small);
        assert!(made((whose, id, 8)).is_some_and(|m| Arc::ptr_eq(&m, &small)));
        assert!(made((whose, id, 32)).is_none());
        let larger = stand_in((whose, id, 32));
        assert_eq!(larger.size(0).width.0, 32);
        assert_eq!(larger.as_bytes(0).unwrap()[..4], [1, 2, 3, 255]);

        drop(small);
        assert!(made((whose, id, 8)).is_none(), "nobody has it any more");
        let patch = stand_in((whose, id, 32));
        assert_eq!(patch.as_bytes(0).unwrap()[..4], PATCH.0);
    }
}
