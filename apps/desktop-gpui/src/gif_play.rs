//! Whether a picture that moves does (idea 20): it keeps going, except in Focus and while
//! the system asks for less motion, where it rests until you press Play. At rest it shows
//! its first frame and a Play button, which plays it once. GPUI plays only what's on the
//! screen, in a window that's in front, and nothing while the system asks for less motion:
//! what you press Play on then is drawn frame by frame here.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Corners, Image, ImageCacheError, ImageSource, ImgResourceLoader,
    InteractiveElement as _, IntoElement as _, ObjectFit, ParentElement as _, RenderImage,
    Resource, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas,
    div, img, prelude::FluentBuilder as _, px, relative,
};
use yapp_domain::{AttachmentId, Tone};

use crate::icons::{Icon, icon};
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
}

/// Where it comes from.
#[derive(Clone)]
pub(crate) enum Source {
    File(PathBuf),
    Held(Arc<Image>),
}

/// Whether pictures wait for you to press Play. Only Focus and a system that asks for less
/// motion do that: anywhere else a GIF that stops is a GIF that looks broken.
fn wait_for_you(tone: Tone, less_motion: bool) -> bool {
    tone == Tone::Focus || less_motion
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
struct Playing {
    /// How long it takes to go round, once it's been read; nothing for one frame.
    round: Rc<Cell<Option<Duration>>>,
    /// When you pressed Play.
    since: Option<Instant>,
}

impl Playing {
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
                round.set(Some(goes_round_in(image)));
                window.request_animation_frame();
            }
            loaded
        })
    }
}

fn delays(image: &RenderImage) -> impl Iterator<Item = Duration> + Clone + '_ {
    (0..image.frame_count()).map(|ix| Duration::from(image.delay(ix)))
}

fn goes_round_in(image: &RenderImage) -> Duration {
    match image.frame_count() {
        0 | 1 => Duration::ZERO,
        _ => delays(image).sum(),
    }
}

/// Which frame shows this long into playing, going round as often as it takes.
fn frame_at(delays: impl Iterator<Item = Duration> + Clone, played: Duration) -> usize {
    let round: Duration = delays.clone().sum();
    let Some(mut left) = played.as_nanos().checked_rem(round.as_nanos()) else {
        return 0;
    };
    for (ix, delay) in delays.enumerate() {
        let delay = delay.as_nanos();
        if left < delay {
            return ix;
        }
        left -= delay;
    }
    0
}

/// The picture, playing since `since`, for when GPUI won't play it: it plays nothing while
/// the system asks for less motion, not even what you pressed Play on.
fn played_here(source: Source, since: Instant) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let Some(Ok(image)) = source.load(window, cx) else {
                return;
            };
            if image.frame_count() == 0 {
                return;
            }
            let frame = frame_at(delays(&image), since.elapsed());
            let fitted = ObjectFit::Contain.get_bounds(bounds, image.size(frame));
            let square = Corners::default();
            if let Err(e) = window.paint_image(bounds, fitted, square, image, frame, false) {
                log::debug!("drawing a picture's frame: {e:#}");
            }
            if window.is_window_active() {
                window.request_animation_frame();
            }
        },
    )
    .size_full()
    .into_any_element()
}

/// Whether a file of this type may have more than one frame that GPUI plays.
pub(crate) fn may_move(content_type: &str) -> bool {
    matches!(content_type, "image/gif" | "image/webp")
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
        // GPUI plays a picture with an id (it keeps its frame there), and shows the first
        // frame of one without.
        let id = SharedString::from(format!("picture-{which:?}"));
        let less_motion = cx.reduce_motion();
        if !wait_for_you(self.tone_here(), less_motion) {
            let picture = img(source.plain()).id(id).size_full();
            return (picture.into_any_element(), None);
        }
        let playing = self.pictures.0.entry(which).or_default();
        let shown = playing.shown(Instant::now());
        let picture = match (shown, playing.since) {
            (Shown::Moving, Some(since)) if less_motion => played_here(source, since),
            (Shown::Moving, _) => img(source.timed(playing.round.clone()))
                .size_full()
                .id(id)
                .into_any_element(),
            (Shown::Resting | Shown::Still, _) => img(source.timed(playing.round.clone()))
                .size_full()
                .into_any_element(),
        };
        let button = (shown == Shown::Resting).then(|| {
            play_button(format!("play-{which:?}"), name, &self.theme)
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Not the picture under it, which opens.
                    cx.stop_propagation();
                    this.pictures.0.entry(which).or_default().since = Some(Instant::now());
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
    use super::*;

    fn of(round: Duration) -> Playing {
        Playing {
            round: Rc::new(Cell::new(Some(round))),
            since: None,
        }
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_gif_keeps_playing_unless_you_chose_focus_or_less_motion() {
        for tone in [Tone::Mixed, Tone::Play, Tone::Unknown] {
            assert!(!wait_for_you(tone, false), "{tone:?}");
            assert!(wait_for_you(tone, true), "{tone:?}");
        }
        assert!(wait_for_you(Tone::Focus, false));
    }

    #[test]
    fn each_frame_shows_for_its_own_time_and_then_it_goes_round() {
        let ms = Duration::from_millis;
        let delays = [ms(100), ms(300)];
        let at = |played| frame_at(delays.into_iter(), ms(played));
        assert_eq!([0, 99, 100, 399, 400, 500].map(at), [0, 0, 1, 1, 0, 1]);
        assert_eq!(frame_at([ms(0), ms(0)].into_iter(), ms(50)), 0);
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
}
