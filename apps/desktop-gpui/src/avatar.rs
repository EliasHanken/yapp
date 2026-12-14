//! Profile pictures (M1 slice 7b). A person without one gets their initials on a
//! color of their own, stable across devices because it comes from their id.
//! Avatars are softly rounded squares, YAPP's shape, not circles.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ObjectFit, ParentElement as _, Styled as _,
    StyledImage as _, div, hsla, img, px, white,
};
use unicode_segmentation::UnicodeSegmentation as _;
use yapp_client_core::ClientHandle;
use yapp_domain::{ProfileImageId, UserId};
use yapp_protocol::http::UserDto;

use crate::attachments::LocalFile;
use crate::shell::Shell;

/// Up to two letters for a name: the first of its first two words ("Alice Liddell"
/// → "AL", "bob" → "B"); whole characters, so an emoji or accented letter stays one.
pub fn initials(name: &str) -> String {
    let letters: String = name
        .split_whitespace()
        .take(2)
        .filter_map(|word| word.graphemes(true).next())
        .collect::<String>()
        .to_uppercase();
    if letters.is_empty() {
        "?".to_owned()
    } else {
        letters
    }
}

/// The hue (0–1) of someone's initials background: spread evenly over people, and the
/// same on every device.
pub fn hue(user: UserId) -> f32 {
    // FNV-1a over the id's bytes: ids are time-ordered, so their leading bytes are
    // similar for people who joined together; hashing spreads them.
    let hash = user
        .as_uuid()
        .as_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
        });
    (hash % 360) as f32 / 360.0
}

/// The corner radius of an avatar `size` across: YAPP's rounded square.
pub fn corner(size: f32) -> f32 {
    size * 0.3
}

/// The size of the initials on an avatar `size` across.
pub fn initials_size(size: f32) -> f32 {
    (size * 0.4).max(9.0)
}

/// How far to lift the initials so capitals look centred: the line box keeps room
/// below the baseline for descenders that capitals don't have, so centring the box
/// leaves them a little low.
pub fn initials_lift(size: f32) -> f32 {
    initials_size(size) * 0.05
}

/// Local copies of profile pictures and banners, fetched once each. A view keeps one
/// and asks it for paths while rendering.
#[derive(Default)]
pub struct ProfileImages {
    files: HashMap<ProfileImageId, LocalFile>,
}

impl ProfileImages {
    /// The image's local path if it's already here (never fetches: for rendering code
    /// that called [`get`](Self::get) earlier in the frame).
    pub fn ready(&self, id: ProfileImageId) -> Option<PathBuf> {
        match self.files.get(&id) {
            Some(LocalFile::Ready(path)) => Some(path.clone()),
            _ => None,
        }
    }

    /// The image's local path if it's here; otherwise start fetching it, and redraw
    /// the view (whose cache `slot` finds) when it arrives.
    pub fn get<V: 'static>(
        &mut self,
        id: ProfileImageId,
        client: &ClientHandle,
        rt: &tokio::runtime::Handle,
        cx: &mut Context<V>,
        slot: fn(&mut V) -> &mut ProfileImages,
    ) -> Option<PathBuf> {
        match self.files.get(&id) {
            Some(LocalFile::Ready(path)) => return Some(path.clone()),
            Some(_) => return None,
            None => {}
        }
        self.files.insert(id, LocalFile::Loading);
        let client = client.clone();
        let job = rt.spawn(async move { client.profile_image_file(id).await });
        cx.spawn(async move |this, cx| {
            let state = match job.await {
                Ok(Ok(path)) => LocalFile::Ready(path),
                Ok(Err(e)) => {
                    log::warn!("fetching a profile image: {e}");
                    LocalFile::Failed
                }
                Err(e) => {
                    log::warn!("fetching a profile image: {e}");
                    LocalFile::Failed
                }
            };
            let _ = this.update(cx, |view, cx| {
                slot(view).files.insert(id, state);
                cx.notify();
            });
        })
        .detach();
        None
    }
}

/// `user`'s picture (from `picture`, its local copy if here) at `size`, or their
/// initials on their color.
pub fn avatar(user: &UserDto, picture: Option<PathBuf>, size: f32) -> AnyElement {
    let frame = div()
        .flex_none()
        .size(px(size))
        .rounded(px(corner(size)))
        .overflow_hidden();
    if let Some(path) = picture {
        return frame
            .child(img(path).size_full().object_fit(ObjectFit::Cover))
            .into_any_element();
    }
    let name = if user.display_name.is_empty() {
        &user.username
    } else {
        &user.display_name
    };
    frame
        .bg(hsla(hue(user.id), 0.5, 0.45, 1.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(initials_size(size)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(white())
        .child(
            div()
                .line_height(px(initials_size(size)))
                .mt(px(-initials_lift(size)))
                .child(initials(name)),
        )
        .into_any_element()
}

impl Shell {
    /// `user`'s avatar at `size`, fetching their picture if needed.
    pub(crate) fn render_avatar(
        &mut self,
        user: &UserDto,
        size: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picture = user.avatar.and_then(|id| {
            self.profile_images
                .get(id, &self.client, &self.rt, cx, |s| &mut s.profile_images)
        });
        avatar(user, picture, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_take_the_first_two_words() {
        assert_eq!(initials("Alice Liddell"), "AL");
        assert_eq!(initials("  bob  "), "B");
        assert_eq!(initials("mary ann van der berg"), "MA");
        assert_eq!(initials("élodie"), "É");
        assert_eq!(initials("🦊 fox"), "🦊F");
        assert_eq!(initials(""), "?");
    }

    #[test]
    fn initials_are_lifted_a_little_and_in_proportion() {
        for size in [20.0, 24.0, 32.0, 80.0] {
            let lift = initials_lift(size);
            let font = initials_size(size);
            assert!(lift > 0.0, "{size}: capitals sit low without a lift");
            assert!(lift < font * 0.1, "{size}: a nudge, not a jump");
        }
        assert!(initials_lift(80.0) > initials_lift(20.0));
    }

    #[test]
    fn hues_are_stable_and_spread() {
        let id = UserId::new();
        assert_eq!(hue(id), hue(id));
        let hues: Vec<f32> = (0..64).map(|_| hue(UserId::new())).collect();
        assert!(hues.iter().all(|h| (0.0..1.0).contains(h)));
        let spread = hues.iter().cloned().fold(f32::MIN, f32::max)
            - hues.iter().cloned().fold(f32::MAX, f32::min);
        assert!(spread > 0.5, "64 people shouldn't share one color family");
    }
}
