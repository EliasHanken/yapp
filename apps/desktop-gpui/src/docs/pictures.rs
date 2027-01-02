//! The pictures of a doc: brought from the server when the text that names them is shown, and
//! drawn in it. Only a doc's own pictures are ever shown, so reading a page asks nobody but the
//! server the page is from.
//!
//! Each is made as big as it's drawn, a few at a time, and let go when the page is left: a photo
//! at its own size takes some 50 MB of memory.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, ImageSource, Img, ImgResourceLoader,
    InteractiveElement as _, IntoElement as _, ParentElement as _, RenderImage, Resource, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task, WeakEntity,
    div, img, prelude::FluentBuilder as _, px,
};
use image::codecs::webp::WebPDecoder;
use tokio::sync::Semaphore;
use yapp_client_core::{ClientError, ClientHandle, DocPictureFile};
use yapp_domain::{DocId, DocPictureId, WorkspaceId};
use yapp_protocol::http::ImageInfo;

use super::reader::COLUMN;
use crate::attachments::damaged_in_place;
use crate::avatar::render_image;
use crate::beside_chat::Landing;
use crate::gif_play::{self, Playing};
use crate::icons::{Icon, icon};
use crate::job::Job;
use crate::theme::Theme;
use crate::ui::load_failed::retry_button;

/// No picture gets taller, so there's always some text beside it.
const TALLEST: f32 = 560.0;

/// How many pixels they're made with for each one of the layout: as many as the finest displays
/// have, so one that's moved to such a display is still sharp.
const FINE: f32 = 2.0;

/// How many are fetched and made at once.
static AT_ONCE: Semaphore = Semaphore::const_new(3);

enum Fetched {
    Coming(#[expect(dead_code, reason = "dropped, it stops")] Task<()>),
    Here(ImageInfo, Drawn),
    /// The doc has no such picture.
    Gone,
    Failed,
}

/// What's drawn of a picture that's here.
enum Drawn {
    /// Made as big as it's drawn.
    Made(Arc<RenderImage>),
    /// The file, which GPUI reads at its own size: it moves, or can't be made smaller. And how
    /// far it has played, where pictures wait for that.
    File(PathBuf, Playing),
}

impl Drawn {
    /// Give its memory back.
    fn let_go(self, cx: &mut App) {
        match self {
            Drawn::Made(picture) => cx.drop_image(picture, None),
            Drawn::File(path, _) => {
                let file = Resource::Path(path.into());
                if let Some(Ok(picture)) = cx.fetch_asset::<ImgResourceLoader>(&file) {
                    cx.drop_image(picture, None);
                }
                cx.remove_asset::<ImgResourceLoader>(&file);
            }
        }
    }
}

/// How big a picture is drawn: as wide as the text at most, and not taller than
/// [`TALLEST`].
fn drawn_width(width: u32, height: u32) -> f32 {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    w.min(COLUMN).min(TALLEST * w / h)
}

/// Fetch picture `id` of `doc` (kept on disk after the first time) and make it.
async fn bring(
    client: ClientHandle,
    doc: DocId,
    id: DocPictureId,
) -> Result<(DocPictureFile, Option<RenderImage>), ClientError> {
    // Held until it's made; the semaphore is never closed.
    let _turn = AT_ONCE.acquire().await;
    let file = client.doc_picture(doc, id).await?;
    let path = file.path.clone();
    let made = tokio::task::spawn_blocking(move || made(&path)).await;
    Ok((file, made.ok().flatten()))
}

/// The picture in `file`, as big as it's drawn. `None` for one that moves or can't be read.
fn made(file: &Path) -> Option<RenderImage> {
    let bytes = std::fs::read(file)
        .inspect_err(|e| log::warn!("reading a doc's picture: {e}"))
        .ok()?;
    if may_move(&bytes) {
        return None;
    }
    smaller(&bytes)
}

/// Picture `id` of `doc` as it's shown outside of its page: as big as there, and one that moves stands
/// still. Nothing for one that can't be read.
pub(crate) async fn still(
    client: ClientHandle,
    doc: DocId,
    id: DocPictureId,
) -> Result<Option<RenderImage>, ClientError> {
    let _turn = AT_ONCE.acquire().await;
    let file = client.doc_picture(doc, id).await?;
    let made = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&file.path)
            .inspect_err(|e| log::warn!("reading a doc's picture: {e}"))
            .ok()?;
        smaller(&bytes)
    });
    Ok(made.await.ok().flatten())
}

/// The picture in these `bytes`, as big as it's drawn.
fn smaller(bytes: &[u8]) -> Option<RenderImage> {
    let picture = yapp_rendition::upright(bytes)
        .inspect_err(|e| log::warn!("making a doc's picture smaller: {e}"))
        .ok()?;
    let whole @ (w, h) = picture.dimensions();
    let width = (drawn_width(w, h) * FINE).ceil() as u32;
    let picture = match width < w {
        true => {
            let height = (f64::from(h) * f64::from(width) / f64::from(w)).round() as u32;
            yapp_rendition::centre(&picture, whole, (width, height.max(1)))
        }
        false => picture,
    };
    Some(render_image(vec![image::Frame::new(picture)]))
}

fn may_move(bytes: &[u8]) -> bool {
    match image::guess_format(bytes) {
        Ok(image::ImageFormat::Gif) => true,
        Ok(image::ImageFormat::WebP) => {
            WebPDecoder::new(Cursor::new(bytes)).is_ok_and(|webp| webp.has_animation())
        }
        _ => false,
    }
}

/// Those of the doc that's shown.
pub(crate) struct DocPictures {
    rt: crate::job::Jobs,
    client: ClientHandle,
    /// Itself, for the button that tries again.
    me: WeakEntity<DocPictures>,
    doc: Option<DocId>,
    /// Where that is: its tone says whether pictures that move wait for you.
    workspace: Option<WorkspaceId>,
    all: HashMap<DocPictureId, Fetched>,
    /// One may be on its way here from a card in the chat.
    landing: Landing,
}

impl DocPictures {
    pub(crate) fn new(rt: crate::job::Jobs, client: ClientHandle, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            cx.on_release(|this: &mut Self, cx| this.let_go(cx))
                .detach();
            DocPictures {
                rt,
                client,
                me: cx.weak_entity(),
                doc: None,
                workspace: None,
                all: HashMap::new(),
                landing: Landing::of(cx),
            }
        })
    }

    /// What's shown is in `workspace`.
    pub(crate) fn are_in(&mut self, workspace: WorkspaceId) {
        self.workspace = Some(workspace);
    }

    /// The page was left: its pictures' memory is given back.
    pub(crate) fn let_go(&mut self, cx: &mut App) {
        self.doc = None;
        self.keep_only(&HashSet::new(), cx);
    }

    /// Picture `id` is here already, from `file`.
    #[cfg(feature = "drawing-bench")]
    pub(super) fn has_for_bench(&mut self, id: DocPictureId, size: ImageInfo, file: PathBuf) {
        let here = Fetched::Here(size, Drawn::File(file, Playing::default()));
        self.all.insert(id, here);
    }

    #[cfg(test)]
    pub(super) fn are_here(&self) -> usize {
        let here = |one: &&Fetched| matches!(one, Fetched::Here(..));
        self.all.values().filter(here).count()
    }

    fn keep_only(&mut self, named: &HashSet<DocPictureId>, cx: &mut App) {
        for (_, old) in self.all.extract_if(|id, _| !named.contains(id)) {
            if let Fetched::Here(_, drawn) = old {
                drawn.let_go(cx);
            }
        }
    }

    /// `doc` is shown, with `pictures` in its text: get those that aren't here.
    pub(crate) fn show(
        &mut self,
        doc: DocId,
        pictures: impl IntoIterator<Item = DocPictureId>,
        cx: &mut Context<Self>,
    ) {
        if self.doc != Some(doc) {
            self.let_go(cx);
            self.doc = Some(doc);
        }
        let pictures: Vec<DocPictureId> = pictures.into_iter().collect();
        self.keep_only(&pictures.iter().copied().collect(), cx);
        // In their order: the first ones are seen first.
        for id in pictures {
            if !matches!(
                self.all.get(&id),
                Some(Fetched::Coming(_) | Fetched::Here(..))
            ) {
                self.get(doc, id, cx);
            }
        }
        cx.notify();
    }

    fn try_again(&mut self, id: DocPictureId, cx: &mut Context<Self>) {
        if let Some(doc) = self.doc {
            self.get(doc, id, cx);
            cx.notify();
        }
    }

    fn play(&mut self, id: DocPictureId, cx: &mut Context<Self>) {
        if let Some(Fetched::Here(_, Drawn::File(_, playing))) = self.all.get_mut(&id) {
            playing.press();
            cx.notify();
        }
    }

    fn get(&mut self, doc: DocId, id: DocPictureId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = (self.rt).spawn(bring(client, doc, id));
        let task = cx.spawn(async move |this, cx| {
            let _stops_with_this = Job(job.abort_handle());
            let got = match job.await {
                Ok(Ok((file, Some(made)))) => Fetched::Here(file.size, Drawn::Made(Arc::new(made))),
                Ok(Ok((file, None))) => {
                    Fetched::Here(file.size, Drawn::File(file.path, Playing::default()))
                }
                Ok(Err(ClientError::NotFound)) => Fetched::Gone,
                _ => Fetched::Failed,
            };
            let _ = this.update(cx, |this, cx| {
                if this.doc == Some(doc) {
                    this.all.insert(id, got);
                    cx.notify();
                }
            });
        });
        self.all.insert(id, Fetched::Coming(task));
    }

    /// Picture `id`, which shows `what`, as the block `ix` of a text.
    pub(super) fn render(
        &self,
        ix: usize,
        id: DocPictureId,
        what: &SharedString,
        t: &Theme,
    ) -> AnyElement {
        let named = |says: String| {
            div()
                .id(("doc-block", ix))
                .debug_selector(move || format!("doc-picture-{ix}"))
                .role(Role::Image)
                .aria_label(says)
                .my(Theme::space(2))
        };
        let shows = match what.is_empty() {
            true => "a picture without a description".to_owned(),
            false => what.to_string(),
        };
        let instead = |says: String, shape: Icon| {
            let c = t.colors;
            named(says.clone())
                .max_w_full()
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(3))
                .py(Theme::space(3))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .text_color(c.muted)
                .child(icon(shape, t.layout.icon, c.muted))
                .child(div().min_w_0().child(says))
                .into_any_element()
        };
        match self.all.get(&id) {
            Some(Fetched::Here(size, drawn)) => {
                let (w, h) = (size.width.max(1) as f32, size.height.max(1) as f32);
                let width = drawn_width(size.width, size.height);
                let t = *t;
                let dressed = |picture: Img| {
                    picture
                        .size_full()
                        .rounded(px(t.radius.md))
                        .with_fallback(move || damaged_in_place(&t))
                };
                let (picture, play) = match drawn {
                    Drawn::Made(picture) => {
                        let source = ImageSource::from(picture.clone());
                        (dressed(img(source)).into_any_element(), None)
                    }
                    Drawn::File(path, playing) => {
                        let waits = gif_play::wait_for_you(self.client.tone_in(self.workspace));
                        let (which, playing) = (gif_play::Which::Doc(id), waits.then_some(playing));
                        let source = gif_play::Source::File(path.clone());
                        gif_play::drawn(which, source, playing, &shows, dressed, &t)
                    }
                };
                let me = self.me.clone();
                let play = play.map(|button| {
                    button
                        .debug_selector(move || format!("doc-picture-play-{ix}"))
                        .on_click(move |_, _, cx| {
                            let _ = me.update(cx, |this, cx| this.play(id, cx));
                        })
                });
                let picture = named(match what.is_empty() {
                    true => "Picture without a description".to_owned(),
                    false => shows,
                })
                .w_full()
                .aspect_ratio(w / h)
                .child(picture);
                // Beside it, as nothing in a picture can be pressed.
                div()
                    .relative()
                    .w(px(width))
                    .max_w_full()
                    .when(self.landing.is_empty_for(id), |d| d.opacity(0.0))
                    .child(picture)
                    .child(self.landing.place_of(id))
                    .children(play)
                    .into_any_element()
            }
            Some(Fetched::Coming(_)) => instead(format!("Loading: {shows}"), Icon::File),
            Some(Fetched::Failed) => {
                let me = self.me.clone();
                let again = retry_button(("doc-picture-retry", ix), t)
                    .debug_selector(move || format!("doc-picture-retry-{ix}"))
                    .on_click(move |_, _, cx| {
                        let _ = me.update(cx, |this, cx| this.try_again(id, cx));
                    });
                // Beside it, as nothing in a picture can be pressed.
                div()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(instead(format!("Couldn’t load: {shows}"), Icon::Failed))
                    .child(again)
                    .into_any_element()
            }
            Some(Fetched::Gone) | None => {
                instead(format!("Not in this page any more: {shows}"), Icon::File)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;
    use yapp_rendition::samples::png;

    use super::*;

    fn made_of(width: u32, height: u32) -> (i32, i32) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("photo");
        std::fs::write(&file, png(&RgbaImage::new(width, height))).unwrap();
        let size = made(&file).unwrap().size(0);
        (size.width.0, size.height.0)
    }

    #[test]
    fn a_picture_is_made_as_big_as_its_drawn_on_a_fine_display() {
        assert_eq!(made_of(4000, 3000), (1360, 1020));
        assert_eq!(made_of(1000, 4000), (280, 1120), "a tall one");
        assert_eq!(made_of(300, 200), (300, 200), "never bigger than it is");
        assert_eq!(made_of(3000, 1), (1360, 1));
    }

    #[test]
    fn what_isnt_a_picture_is_left_to_be_told_where_its_drawn() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("photo");
        assert!(made(&file).is_none());
        std::fs::write(&file, "words").unwrap();
        assert!(made(&file).is_none());
    }
}
