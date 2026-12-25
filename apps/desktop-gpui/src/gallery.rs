//! What the image viewer steps through (#147): the images around the one you clicked, in
//! the order the list shows them (`image_viewer/beyond.rs` finds more of them as you get
//! near either end), and how big to draw one in the window. No drawing here, so it can be tested on its own.

use yapp_client_core::Toward;
use yapp_client_core::cache::MessageView;
use yapp_domain::MessageId;
use yapp_protocol::http::{AttachmentDto, ImageInfo};

use crate::attachments::fit_within;

/// Room the viewer keeps on the left and right of the image for its arrows, in px.
pub const SIDE_ROOM: f32 = 72.0;
/// Room the viewer keeps above and below the image for its toolbar and caption, in px.
pub const TOP_ROOM: f32 = 64.0;

/// A file that was sent, and the message it's in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub file: AttachmentDto,
    /// `None` while it's on its way.
    pub message: Option<MessageId>,
}

impl Sent {
    /// The files of `row`.
    pub fn in_message(row: MessageView) -> impl Iterator<Item = Sent> {
        let message = row.id;
        (row.attachments.into_iter()).map(move |file| Sent { file, message })
    }
}

/// The images an open viewer steps through, and which one it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gallery {
    images: Vec<Sent>,
    at: usize,
}

/// Those of `files` that are images to step to: no stickers.
fn pictures(files: impl IntoIterator<Item = Sent>) -> impl Iterator<Item = Sent> {
    (files.into_iter()).filter(|f| f.file.image.is_some() && !f.file.sticker)
}

impl Gallery {
    /// The images among `files` (stickers left out), opened at `opened`. `None` when
    /// `opened` isn't among them, as when it's in a list other than `files`'.
    pub fn open(files: impl IntoIterator<Item = Sent>, opened: &AttachmentDto) -> Option<Gallery> {
        let images: Vec<Sent> = pictures(files).collect();
        let at = images.iter().position(|f| f.file.id == opened.id)?;
        Some(Gallery { images, at })
    }

    /// Only `opened`: nothing to step to, and no message.
    pub fn single(opened: AttachmentDto) -> Gallery {
        Gallery {
            images: vec![Sent {
                file: opened,
                message: None,
            }],
            at: 0,
        }
    }

    /// The image shown.
    pub fn current(&self) -> &AttachmentDto {
        &self.images[self.at].file
    }

    /// The message the image shown is in, if it's seen among its channel's.
    pub fn message(&self) -> Option<MessageId> {
        self.images[self.at].message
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

    /// How many images there are `toward` older or newer than the shown one.
    pub fn left(&self, toward: Toward) -> usize {
        match toward {
            Toward::Older => self.at,
            Toward::Newer => self.images.len() - 1 - self.at,
        }
    }

    /// Put the images among `files` at the end that is `toward`, in the list's order.
    pub fn extend(&mut self, toward: Toward, files: impl IntoIterator<Item = Sent>) {
        match toward {
            Toward::Older => {
                let before = self.images.len();
                self.images.splice(0..0, pictures(files));
                self.at += self.images.len() - before;
            }
            Toward::Newer => self.images.extend(pictures(files)),
        }
    }

    /// "3 of 12", or "3 of 12+" while `more` may turn up; `None` for a lone image.
    pub fn position(&self, more: bool) -> Option<String> {
        let and_more = if more { "+" } else { "" };
        (self.images.len() > 1)
            .then(|| format!("{} of {}{and_more}", self.at + 1, self.images.len()))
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
            video: None,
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
        g.images.iter().map(|f| f.file.name.clone()).collect()
    }

    /// `files` in one message.
    fn sent(files: Vec<AttachmentDto>) -> impl Iterator<Item = Sent> {
        let message = Some(MessageId::new());
        (files.into_iter()).map(move |file| Sent { file, message })
    }

    /// How many images there are before the shown one, and after it.
    fn ends(g: &Gallery) -> (usize, usize) {
        (g.left(Toward::Older), g.left(Toward::Newer))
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
        let g = Gallery::open(sent(files), &b).expect("b is among the files");
        assert_eq!(names(&g), ["a.png", "b.png", "c.png"]);
        assert_eq!(g.current(), &b, "it opens at the image clicked");
        assert_eq!(g.position(false).as_deref(), Some("2 of 3"));
    }

    #[test]
    fn an_image_from_another_list_does_not_open_a_gallery_there() {
        let elsewhere = image("thread.png");
        assert_eq!(Gallery::open(sent(vec![image("a.png")]), &elsewhere), None);
        let alone = Gallery::single(elsewhere.clone());
        assert_eq!(alone.current(), &elsewhere);
        assert_eq!(alone.position(true), None, "one image needs no \"1 of 1\"");
        assert!(ends(&alone) == (0, 0));
    }

    #[test]
    fn more_images_go_at_either_end_and_the_shown_one_stays() {
        let (a, b, c, d) = (
            image("a.png"),
            image("b.png"),
            image("c.png"),
            image("d.png"),
        );
        let mut g = Gallery::single(c.clone());
        g.extend(Toward::Older, sent(vec![a, file("notes.pdf"), b]));
        assert_eq!(g.message(), None, "the shown one was seen by itself");
        assert_eq!(names(&g), ["a.png", "b.png", "c.png"]);
        assert_eq!(g.current(), &c);
        assert_eq!(ends(&g), (2, 0));
        assert_eq!(g.position(true).as_deref(), Some("3 of 3+"));

        g.extend(Toward::Newer, sent(vec![sticker("wave.png"), d]));
        assert_eq!(names(&g), ["a.png", "b.png", "c.png", "d.png"]);
        assert_eq!(g.current(), &c);
        assert_eq!(ends(&g), (2, 1));
        assert_eq!(g.position(false).as_deref(), Some("3 of 4"));
    }

    #[test]
    fn stepping_stops_at_either_end_without_wrapping() {
        let (a, b, c) = (image("a.png"), image("b.png"), image("c.png"));
        let mut g = Gallery::open(sent(vec![a.clone(), b.clone(), c.clone()]), &a).expect("opens");
        assert!(ends(&g) == (0, 2));
        assert!(!g.step(-1), "nothing before the first");
        assert_eq!(g.current(), &a);
        assert!(g.step(1));
        assert_eq!(g.current(), &b);
        assert!(g.step(5), "a long step lands on the last");
        assert_eq!(g.current(), &c);
        assert!(ends(&g) == (2, 0));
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
