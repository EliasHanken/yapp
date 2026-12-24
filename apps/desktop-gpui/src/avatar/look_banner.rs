//! The picture under a workspace's name, made the size it's drawn at. The last few shown are
//! kept, so going back to one shows it at once. Every other is given back, on the GPU too,
//! and nothing is fetched or made for one that isn't shown any more.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, RenderImage, Task};
use image::Frame;
use yapp_client_core::ClientHandle;
use yapp_domain::LookPictureId;

use super::cut::middle;
use super::{DECODES, render_image, rendition};
use crate::job::Job;

/// How many are kept.
pub(crate) const KEPT: usize = 4;

/// How long one that couldn't be had is left alone. Each time after that it's twice as long,
/// up to the longest.
pub(crate) const TRY_AGAIN_AFTER: Duration = Duration::from_secs(5);
const LONGEST: Duration = Duration::from_secs(5 * 60);

/// Which picture, and its size in the display's pixels.
type Key = (LookPictureId, (u32, u32));

/// How far a picture is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LookBanner {
    Coming,
    Here(Arc<RenderImage>),
    /// It can't be had for now.
    Missing,
}

/// The one shown now, and the ones shown before it.
#[derive(Default)]
pub struct LookBanners {
    /// The ones that are here, the last shown last.
    kept: VecDeque<(Key, Arc<RenderImage>)>,
    /// The one shown now, while it isn't here.
    awaited: Option<Awaited>,
}

struct Awaited {
    key: Key,
    /// It couldn't be had, and is tried again after a while.
    missing: bool,
    /// Gets it. Once let go of, it stops and says nothing more.
    _getting: Task<()>,
}

impl LookBanners {
    /// Picture `id`, `size` points big on a display with this `scale`: fetched and made once,
    /// off the UI thread, and the view (whose banners `slot` finds) drawn again when it's
    /// done. One that can't be had is tried again for as long as it's shown.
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
        self.awaited.take_if(|awaited| Some(awaited.key) != key);
        let key = key?;
        if let Some(at) = self.kept.iter().position(|(kept, _)| *kept == key) {
            // It's the last shown now.
            self.kept.make_contiguous()[at..].rotate_left(1);
            let (_, picture) = self.kept.back()?;
            return Some(LookBanner::Here(picture.clone()));
        }
        let awaited = self.awaited.get_or_insert_with(|| Awaited {
            key,
            missing: false,
            _getting: get(key, client.clone(), rt.clone(), cx, slot),
        });
        Some(match awaited.missing {
            true => LookBanner::Missing,
            false => LookBanner::Coming,
        })
    }

    /// What came of getting the awaited one, `key`.
    fn got(&mut self, key: Key, made: Option<RenderImage>, cx: &mut App) {
        let Some(made) = made else {
            if let Some(awaited) = &mut self.awaited {
                awaited.missing = true;
            }
            return;
        };
        self.awaited = None;
        self.kept.push_back((key, Arc::new(made)));
        while self.kept.len() > KEPT {
            self.let_go_of_the_first(cx);
        }
    }

    fn let_go_of_the_first(&mut self, cx: &mut App) {
        if let Some((_, old)) = self.kept.pop_front() {
            // Given back to GPUI, or the GPU keeps its copy.
            cx.drop_image(old, None);
        }
    }

    /// Forget them all, as the view they're in goes too.
    pub fn let_go(&mut self, cx: &mut App) {
        self.awaited = None;
        while !self.kept.is_empty() {
            self.let_go_of_the_first(cx);
        }
    }

    /// Ask again for one that couldn't be had, when it's next drawn: there's a connection now.
    pub fn retry(&mut self) {
        self.awaited.take_if(|awaited| awaited.missing);
    }

    /// The ones that are here.
    #[cfg(test)]
    pub(crate) fn pictures(&self) -> Vec<Arc<RenderImage>> {
        self.kept.iter().map(|(_, one)| one.clone()).collect()
    }
}

/// Get the picture `key` for the view whose banners `slot` finds, however often that takes.
fn get<V: 'static>(
    key: Key,
    client: ClientHandle,
    rt: tokio::runtime::Handle,
    cx: &mut Context<V>,
    slot: fn(&mut V) -> &mut LookBanners,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut pause = TRY_AGAIN_AFTER;
        loop {
            let job = rt.spawn(make(client.clone(), key));
            let _stops_with_this = Job(job.abort_handle());
            let made = job.await.unwrap_or_else(|e| {
                log::warn!("making a workspace's banner: {e}");
                None
            });
            let is_here = made.is_some();
            let told = this.update(cx, |view, cx| {
                slot(view).got(key, made, cx);
                cx.notify();
            });
            if is_here || told.is_err() {
                return;
            }
            cx.background_executor().timer(pause).await;
            pause = (pause * 2).min(LONGEST);
        }
    })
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

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::avatar::rendition::tests::png;
    use crate::form::testing::{offline_client, run_jobs_until};

    #[derive(Default)]
    struct Shows(LookBanners);

    struct Shown<'a> {
        view: Entity<Shows>,
        cx: &'a mut VisualTestContext,
        rt: tokio::runtime::Runtime,
        client: ClientHandle,
        _dir: tempfile::TempDir,
    }

    fn shown(cx: &mut TestAppContext) -> Shown<'_> {
        let (rt, client, _dir) = offline_client();
        let cx = cx.add_empty_window();
        Shown {
            view: cx.new(|_| Shows::default()),
            cx,
            rt,
            client,
            _dir,
        }
    }

    impl Shown<'_> {
        fn show(&mut self, id: LookPictureId) -> LookBanner {
            let (client, rt) = (self.client.clone(), self.rt.handle().clone());
            let now = self.view.update(self.cx, |view, cx| {
                let by = (&client, &rt);
                (view.0).show(Some(id), (30.0, 10.0), 1.0, by, cx, |view| &mut view.0)
            });
            self.cx.run_until_parked();
            now.expect("one is asked for")
        }

        fn file(&self, id: LookPictureId) {
            let picture = image::RgbaImage::from_pixel(30, 10, image::Rgba([90, 40, 160, 255]));
            let kept = self.client.pretend_look_picture(id, &png(&picture));
            kept.expect("written");
        }

        fn jobs(&self) -> usize {
            self.rt.metrics().num_alive_tasks()
        }

        /// Wait until no more than `base` jobs run.
        fn until_done(&mut self, base: usize) {
            let metrics = self.rt.metrics();
            let done = |_: &mut VisualTestContext| metrics.num_alive_tasks() <= base;
            assert!(run_jobs_until(&self.rt, self.cx, done));
            self.cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn nothing_is_made_for_one_that_isnt_shown_any_more(cx: &mut TestAppContext) {
        let mut s = shown(cx);
        let base = s.jobs();
        let [a, b, c] = std::array::from_fn(|_| LookPictureId::new());
        for id in [a, b, c] {
            s.file(id);
        }
        for id in [a, b, c, a] {
            assert_eq!(s.show(id), LookBanner::Coming);
        }
        // One turn, in which what was stopped goes.
        s.rt.block_on(tokio::task::yield_now());
        assert!(s.jobs() <= base + 1, "{} of {base}", s.jobs());
        s.until_done(base);
        assert!(matches!(s.show(a), LookBanner::Here(_)));
        assert_eq!(s.view.read_with(s.cx, |v, _| v.0.pictures().len()), 1);
    }

    #[gpui::test]
    fn one_that_cant_be_had_is_tried_again_less_and_less(cx: &mut TestAppContext) {
        let mut s = shown(cx);
        let base = s.jobs();
        let id = LookPictureId::new();
        s.show(id);
        s.until_done(base);
        assert_eq!(s.show(id), LookBanner::Missing);

        s.cx.executor().advance_clock(TRY_AGAIN_AFTER);
        s.cx.run_until_parked();
        assert!(s.jobs() > base, "it's tried again");
        assert_eq!(
            s.show(id),
            LookBanner::Missing,
            "and nothing jumps meanwhile"
        );
        s.until_done(base);

        s.file(id);
        s.cx.executor().advance_clock(TRY_AGAIN_AFTER);
        s.cx.run_until_parked();
        assert_eq!(s.jobs(), base, "not so soon this time");
        s.cx.executor().advance_clock(TRY_AGAIN_AFTER);
        s.cx.run_until_parked();
        s.until_done(base);
        assert!(matches!(s.show(id), LookBanner::Here(_)));
    }
}
