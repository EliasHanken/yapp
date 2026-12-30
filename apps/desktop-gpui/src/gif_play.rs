//! Whether a picture that moves does (idea 20): it keeps going, except in Focus, where it
//! rests until you press Play. At rest it shows its first frame and a Play button, which
//! plays it once. What plays it is `moving_picture.rs`. While the system asks for less motion
//! nothing plays, so there's no button either.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Image, ImageCacheError, ImageSource, Img, ImgResourceLoader,
    InteractiveElement as _, IntoElement as _, ParentElement as _, RenderImage, Resource, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, img,
    prelude::FluentBuilder as _, px, relative,
};
use yapp_domain::{AttachmentId, DocPictureId, Tone};

use crate::icons::{Icon, icon};
use crate::moving_picture::{moving_picture, stays};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// A picture shorter than this plays again until it's been going this long: a blink
/// tells nobody anything.
const AT_LEAST: Duration = Duration::from_secs(3);

/// Which picture on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Which {
    File(AttachmentId),
    /// A GIF from the library, by its message's local id.
    Gif(i64),
    Doc(DocPictureId),
}

/// Where it comes from.
#[derive(Clone)]
pub(crate) enum Source {
    File(PathBuf),
    Held(Arc<Image>),
}

/// Whether pictures wait for you to press Play. Only Focus asks for that: anywhere else a
/// GIF that stops is a GIF that looks broken.
pub(crate) fn wait_for_you(tone: Tone) -> bool {
    tone == Tone::Focus
}

/// How a picture is drawn now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Moving,
    /// At rest, with a Play button.
    Resting,
    /// It doesn't move, or isn't here yet.
    Still,
}

/// One picture, as far as it has played.
#[derive(Debug, Default)]
pub(crate) struct Playing {
    /// How long it takes to go round, once it's been read; nothing for one frame.
    round: Rc<Cell<Option<Duration>>>,
    /// When you pressed Play.
    since: Option<Instant>,
}

impl Playing {
    /// Play was pressed.
    pub(crate) fn press(&mut self) {
        self.since = Some(Instant::now());
    }

    fn shown(&self, now: Instant) -> Shown {
        let Some(round) = self.round.get() else {
            return Shown::Still;
        };
        if round.is_zero() {
            return Shown::Still;
        }
        match self.since {
            Some(since) if now.saturating_duration_since(since) < plays_for(round) => Shown::Moving,
            _ => Shown::Resting,
        }
    }
}

/// How long a picture that takes `round` to go round plays: whole rounds.
fn plays_for(round: Duration) -> Duration {
    let rounds = AT_LEAST.as_nanos().div_ceil(round.as_nanos().max(1));
    round.saturating_mul(u32::try_from(rounds.max(1)).unwrap_or(u32::MAX))
}

/// The pictures in the open channel that wait for you, as far as they've played. Coming
/// back to a channel, they wait again.
#[derive(Debug, Default)]
pub(crate) struct Pictures(HashMap<Which, Playing>);

impl Pictures {
    pub(crate) fn forget(&mut self) {
        self.0.clear();
    }
}

impl Source {
    fn load(
        &self,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        match self {
            Source::File(path) => {
                let file = Resource::Path(path.clone().into());
                window.use_asset::<ImgResourceLoader>(&file, cx)
            }
            Source::Held(image) => image.clone().use_render_image(window, cx).map(Ok),
        }
    }

    fn plain(self) -> ImageSource {
        match self {
            Source::File(path) => path.into(),
            Source::Held(image) => image.into(),
        }
    }

    /// The same, noting in `round` how long it takes to go round, and drawing again once
    /// that's known.
    fn timed(self, round: Rc<Cell<Option<Duration>>>) -> ImageSource {
        ImageSource::from(move |window: &mut Window, cx: &mut App| {
            let loaded = self.load(window, cx);
            if let Some(Ok(image)) = &loaded
                && round.get().is_none()
            {
                round.set(Some(match cx.reduce_motion() {
                    // Pressed, it still wouldn't.
                    true => Duration::ZERO,
                    false => goes_round_in(image),
                }));
                window.request_animation_frame();
            }
            loaded
        })
    }
}

fn goes_round_in(image: &RenderImage) -> Duration {
    match image.frame_count() {
        0 | 1 => Duration::ZERO,
        frames => (0..frames).map(|ix| stays(image, ix)).sum(),
    }
}

/// Whether a file of this type may have more than one frame that GPUI plays.
pub(crate) fn may_move(content_type: &str) -> bool {
    matches!(content_type, "image/gif" | "image/webp")
}

/// The picture, `dressed`, and while it rests the Play button to lay over it, without what
/// that does ([`Playing::press`]). One without a `playing` doesn't wait to be played. `name` is
/// what the button plays.
pub(crate) fn drawn(
    which: Which,
    source: Source,
    playing: Option<&Playing>,
    name: &str,
    dressed: impl FnOnce(Img) -> Img,
    t: &Theme,
) -> (AnyElement, Option<Stateful<Div>>) {
    let id = SharedString::from(format!("picture-{which:?}"));
    let Some(playing) = playing else {
        let picture = moving_picture(id, source.plain(), dressed);
        return (picture.into_any_element(), None);
    };
    let source = source.timed(playing.round.clone());
    let shown = playing.shown(Instant::now());
    if shown == Shown::Moving {
        let picture = moving_picture(id, source, dressed);
        return (picture.into_any_element(), None);
    }
    // At rest: GPUI's own shows the first frame.
    let button = || play_button(format!("play-{which:?}"), name, t);
    let button = (shown == Shown::Resting).then(button);
    (dressed(img(source)).into_any_element(), button)
}

impl Shell {
    /// How lively it is where you are: your own choice, or the open channel's workspace's.
    pub(crate) fn tone_here(&self) -> Tone {
        let workspace = self.channel.and_then(|channel| self.workspace_of(channel));
        self.client.tone_in(workspace)
    }

    /// The picture, filling what it's put in, and the Play button to lay over it while it
    /// rests. `name` is what the button plays.
    pub(crate) fn render_picture(
        &mut self,
        which: Which,
        source: Source,
        name: &str,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let waits = wait_for_you(self.tone_here()) && !cx.reduce_motion();
        let playing = waits.then(|| &*self.pictures.0.entry(which).or_default());
        let (picture, button) = drawn(which, source, playing, name, Img::size_full, &self.theme);
        let button = button.map(|button| {
            button
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Not the picture under it, which opens.
                    cx.stop_propagation();
                    this.pictures.0.entry(which).or_default().press();
                    cx.notify();
                }))
                .into_any_element()
        });
        (picture, button)
    }
}

/// How big the Play button is across.
const BUTTON: f32 = 44.0;

/// In the middle of the picture, as on a video. Its ring for the keys is the icon's white:
/// the usual ring is as blue as the button.
fn play_button(id: String, name: &str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(SharedString::from(id))
        .role(Role::Button)
        .aria_label(format!("Play {name}"))
        .map(reachable)
        .absolute()
        .top(relative(0.5))
        .left(relative(0.5))
        .mt(px(-BUTTON / 2.0))
        .ml(px(-BUTTON / 2.0))
        .size(px(BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(c.accent_strong)
        .bg(c.accent_strong)
        .shadow_md()
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .focus_visible(|s| s.border_color(c.on_strong))
        .child(icon(Icon::Play, 20.0, c.on_strong))
}

#[cfg(test)]
mod tests {
    use gpui::{ImageFormat, Render, TestAppContext, VisualTestContext};

    use super::*;
    use crate::moving_picture::testing::gif_file;

    fn of(round: Duration) -> Playing {
        Playing {
            round: Rc::new(Cell::new(Some(round))),
            since: None,
        }
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_gif_keeps_playing_unless_you_chose_focus() {
        for tone in [Tone::Mixed, Tone::Play, Tone::Unknown] {
            assert!(!wait_for_you(tone), "{tone:?}");
        }
        assert!(wait_for_you(Tone::Focus));
    }

    #[test]
    fn pressed_it_plays_once_and_a_short_one_a_few_times() {
        assert_eq!(plays_for(8 * SECOND), 8 * SECOND);
        assert_eq!(plays_for(SECOND), 3 * SECOND);
        assert_eq!(plays_for(2 * SECOND), 4 * SECOND);
    }

    #[test]
    fn in_focus_it_rests_until_its_pressed_and_then_again() {
        let start = Instant::now();
        let mut playing = of(5 * SECOND);
        assert_eq!(playing.shown(start), Shown::Resting);
        playing.since = Some(start);
        assert_eq!(playing.shown(start + SECOND), Shown::Moving);
        assert_eq!(playing.shown(start + 5 * SECOND), Shown::Resting);
    }

    #[test]
    fn a_picture_with_one_frame_has_nothing_to_play() {
        for round in [None, Some(Duration::ZERO)] {
            let mut still = of(SECOND);
            still.round = Rc::new(Cell::new(round));
            assert_eq!(still.shown(Instant::now()), Shown::Still);
        }
    }

    /// Else one without any times would take none: a picture that stands still.
    #[gpui::test]
    fn a_frame_without_a_time_counts_for_as_long_as_it_stays(cx: &mut TestAppContext) {
        let round = |delays: &[u32]| {
            let gif = Image::from_bytes(ImageFormat::Gif, gif_file(delays));
            let gif = gif.to_image_data(cx.update(|cx| cx.svg_renderer()));
            goes_round_in(&gif.expect("a GIF"))
        };
        assert_eq!(round(&[0, 0]), Duration::from_millis(200));
        assert_eq!(round(&[0, 10, 20]), Duration::from_millis(220));
    }

    /// A GIF that waits for you, and how often it was drawn.
    struct Waiting {
        gif: Arc<Image>,
        playing: Playing,
        rests: bool,
        draws: usize,
    }

    impl Render for Waiting {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            let (which, source) = (Which::Gif(1), Source::Held(self.gif.clone()));
            let (playing, t) = (Some(&self.playing), Theme::load(true));
            let (picture, button) = drawn(which, source, playing, "it", Img::size_full, &t);
            self.rests = button.is_some();
            self.draws += 1;
            div().size_full().child(picture).children(button)
        }
    }

    /// Nothing but the picture draws, so its own draws have to bring the button back.
    #[gpui::test]
    fn in_focus_nothing_is_drawn_but_while_it_plays(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(false));
        let gif = Image::from_bytes(ImageFormat::Gif, gif_file(&[100, 100]));
        let (waiting, cx) = cx.add_window_view(|_, _| Waiting {
            gif: Arc::new(gif),
            playing: Playing::default(),
            rests: false,
            draws: 0,
        });
        cx.update(|window, _| window.activate_window());
        let pass = |cx: &mut VisualTestContext| {
            let before = waiting.read_with(cx, |w, _| w.draws);
            for _ in 0..100 {
                cx.executor().advance_clock(Duration::from_millis(10));
                cx.update(|window, cx| window.simulate_next_frame(cx));
            }
            waiting.read_with(cx, |w, _| (w.rests, w.draws - before))
        };
        // It's read, and known to move.
        assert!(pass(cx).0);
        assert_eq!(pass(cx), (true, 0));
        waiting.update(cx, |w, cx| {
            w.playing.press();
            cx.notify();
        });
        assert_eq!(pass(cx), (false, 10), "ten frames a second");
        // As if it had gone on for its three seconds, which aren't the test's.
        waiting.update(cx, |w, _| {
            w.playing.since = Instant::now().checked_sub(3 * SECOND)
        });
        assert_eq!(pass(cx), (true, 1));
        assert_eq!(pass(cx), (true, 0));
    }
}
