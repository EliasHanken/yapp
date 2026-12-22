//! What the image viewer steps through (#147): the images of the messages loaded around
//! the one you clicked, in the order the list shows them, and how big to draw one in
//! the window. No drawing here, so it can be tested on its own.

use yapp_protocol::http::{AttachmentDto, ImageInfo};

use crate::attachments::fit_within;

/// Room the viewer keeps on the left and right of the image for its arrows, in px.
pub const SIDE_ROOM: f32 = 72.0;
/// Room the viewer keeps above and below the image for its toolbar and caption, in px.
pub const TOP_ROOM: f32 = 64.0;

/// The images an open viewer steps through, and which one it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gallery {
    images: Vec<AttachmentDto>,
    at: usize,
}

impl Gallery {
    /// The images among `files` (stickers left out), opened at `opened`. `None` when
    /// `opened` isn't among them, as when it's in a list other than `files`'.
    pub fn open(
        files: impl IntoIterator<Item = AttachmentDto>,
        opened: &AttachmentDto,
    ) -> Option<Gallery> {
        let images: Vec<AttachmentDto> = files
            .into_iter()
            .filter(|f| f.image.is_some() && !f.sticker)
            .collect();
        let at = images.iter().position(|f| f.id == opened.id)?;
        Some(Gallery { images, at })
    }

    /// Only `opened`: nothing to step to.
    pub fn single(opened: AttachmentDto) -> Gallery {
        Gallery {
            images: vec![opened],
            at: 0,
        }
    }

    /// The image shown.
    pub fn current(&self) -> &AttachmentDto {
        &self.images[self.at]
    }

    /// Move `by` images (negative goes back), stopping at either end. Returns whether
    /// the shown image changed.
    pub fn step(&mut self, by: isize) -> bool {
        let last = self.images.len().saturating_sub(1);
        let to = self.at.saturating_add_signed(by).min(last);
        let moved = to != self.at;
        self.at = to;
        moved
    }

    /// Whether there's an image before the shown one.
    pub fn has_previous(&self) -> bool {
        self.at > 0
    }

    /// Whether there's an image after the shown one.
    pub fn has_next(&self) -> bool {
        self.at + 1 < self.images.len()
    }

    /// "3 of 12", or `None` when there's only one image.
    pub fn position(&self) -> Option<String> {
        (self.images.len() > 1).then(|| format!("{} of {}", self.at + 1, self.images.len()))
    }
}

/// The size to draw an image of `info`'s pixel size at in a `window_w`×`window_h`
/// window: as large as fits beside the viewer's controls, keeping its shape, but never
/// past its own size (a small image blown up only looks blurry).
pub fn fitted_size(info: ImageInfo, window_w: f32, window_h: f32) -> (f32, f32) {
    let room_w = (window_w - 2.0 * SIDE_ROOM).max(1.0);
    let room_h = (window_h - 2.0 * TOP_ROOM).max(1.0);
    fit_within(info.width, info.height, room_w, room_h)
}

#[cfg(test)]
pub(crate) mod testing {
    use yapp_domain::AttachmentId;

    use super::*;

    /// A picture that was sent, by its file's name.
    pub(crate) fn image(name: &str) -> AttachmentDto {
        AttachmentDto {
            id: AttachmentId::new(),
            name: name.to_owned(),
            size: 1,
            content_type: "image/png".to_owned(),
            image: Some(ImageInfo {
                width: 40,
                height: 30,
            }),
            sticker: false,
            voice: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::image;
    use super::*;

    fn file(name: &str) -> AttachmentDto {
        AttachmentDto {
            image: None,
            content_type: "application/pdf".to_owned(),
            ..image(name)
        }
    }

    fn sticker(name: &str) -> AttachmentDto {
        AttachmentDto {
            sticker: true,
            ..image(name)
        }
    }

    fn names(g: &Gallery) -> Vec<String> {
        g.images.iter().map(|f| f.name.clone()).collect()
    }

    #[test]
    fn the_viewer_steps_through_images_but_not_files_or_stickers() {
        let (a, b, c) = (image("a.png"), image("b.png"), image("c.png"));
        let files = vec![
            a.clone(),
            file("notes.pdf"),
            sticker("wave.png"),
            b.clone(),
            c.clone(),
        ];
        let g = Gallery::open(files, &b).expect("b is among the files");
        assert_eq!(names(&g), ["a.png", "b.png", "c.png"]);
        assert_eq!(g.current(), &b, "it opens at the image clicked");
        assert_eq!(g.position().as_deref(), Some("2 of 3"));
    }

    #[test]
    fn an_image_from_another_list_does_not_open_a_gallery_there() {
        let elsewhere = image("thread.png");
        assert_eq!(Gallery::open(vec![image("a.png")], &elsewhere), None);
        let alone = Gallery::single(elsewhere.clone());
        assert_eq!(alone.current(), &elsewhere);
        assert_eq!(alone.position(), None, "one image needs no \"1 of 1\"");
        assert!(!alone.has_previous() && !alone.has_next());
    }

    #[test]
    fn stepping_stops_at_either_end_without_wrapping() {
        let (a, b, c) = (image("a.png"), image("b.png"), image("c.png"));
        let mut g = Gallery::open(vec![a.clone(), b.clone(), c.clone()], &a).expect("opens");
        assert!(!g.has_previous() && g.has_next());
        assert!(!g.step(-1), "nothing before the first");
        assert_eq!(g.current(), &a);
        assert!(g.step(1));
        assert_eq!(g.current(), &b);
        assert!(g.step(5), "a long step lands on the last");
        assert_eq!(g.current(), &c);
        assert!(g.has_previous() && !g.has_next());
        assert!(!g.step(1), "nothing after the last");
        assert!(g.step(-2));
        assert_eq!(g.current(), &a);
    }

    #[test]
    fn a_large_image_shrinks_to_fit_beside_the_controls_keeping_its_shape() {
        let big = ImageInfo {
            width: 4000,
            height: 2000,
        };
        let (w, h) = fitted_size(big, 1200.0, 800.0);
        assert_eq!(w, 1200.0 - 2.0 * SIDE_ROOM);
        assert_eq!(h, (w / 2.0).round());
        let tall = ImageInfo {
            width: 1000,
            height: 3000,
        };
        let (w, h) = fitted_size(tall, 1200.0, 800.0);
        assert_eq!(h, 800.0 - 2.0 * TOP_ROOM);
        assert_eq!(w, (h / 3.0).round());
    }

    #[test]
    fn a_small_image_keeps_its_own_size() {
        let small = ImageInfo {
            width: 320,
            height: 200,
        };
        assert_eq!(fitted_size(small, 1200.0, 800.0), (320.0, 200.0));
    }

    #[test]
    fn a_window_smaller_than_the_controls_still_draws_the_image() {
        let info = ImageInfo {
            width: 400,
            height: 300,
        };
        let (w, h) = fitted_size(info, 100.0, 80.0);
        assert!(w >= 1.0 && h >= 1.0, "{w}×{h}");
    }
}
