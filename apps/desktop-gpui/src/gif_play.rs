//! Whether a picture that moves does (idea 20): in Play it keeps going, in Mixed it plays
//! once and rests, in Focus it rests until you press Play. At rest it shows its first
//! frame and a Play button, which plays it once more. While the system asks for less
//! motion GPUI plays nothing, so there's no button either.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Image, ImageCacheError, ImageSource, ImgResourceLoader,
    InteractiveElement as _, IntoElement as _, ParentElement as _, RenderImage, Resource, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_domain::{AttachmentId, Tone};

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

/// When pictures play by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plays {
    Keeps,
    Once,
    WhenPressed,
}

impl Plays {
    fn in_tone(tone: Tone) -> Plays {
        match tone {
            Tone::Focus => Plays::WhenPressed,
            Tone::Mixed | Tone::Unknown => Plays::Once,
            Tone::Play => Plays::Keeps,
        }
    }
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
    since: Option<Instant>,
}

impl Playing {
    /// `watched`: the window is in front, where GPUI plays it.
    fn shown(&mut self, plays: Plays, watched: bool, now: Instant) -> Shown {
        let Some(round) = self.round.get() else {
            return Shown::Still;
        };
        if round.is_zero() {
            return Shown::Still;
        }
        if plays == Plays::Once && watched {
            self.since.get_or_insert(now);
        }
        match self.since {
            Some(since) if now.saturating_duration_since(since) < plays_for(round) => Shown::Moving,
            None if plays == Plays::Once => Shown::Moving,
            _ => Shown::Resting,
        }
    }
}

/// How long a picture that takes `round` to go round plays: whole rounds.
fn plays_for(round: Duration) -> Duration {
    let rounds = AT_LEAST.as_nanos().div_ceil(round.as_nanos().max(1));
    round.saturating_mul(u32::try_from(rounds.max(1)).unwrap_or(u32::MAX))
}

/// The pictures in the open channel that move, as far as they've played. Coming back to
/// a channel starts them again.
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

fn goes_round_in(image: &RenderImage) -> Duration {
    match image.frame_count() {
        0 | 1 => Duration::ZERO,
        frames => (0..frames).map(|ix| Duration::from(image.delay(ix))).sum(),
    }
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
        let plays = Plays::in_tone(self.tone_here());
        if plays == Plays::Keeps || cx.reduce_motion() {
            let picture = img(source.plain()).id(id).size_full();
            return (picture.into_any_element(), None);
        }
        let watched = self.window_active;
        let playing = self.pictures.0.entry(which).or_default();
        let shown = playing.shown(plays, watched, Instant::now());
        let picture = img(source.timed(playing.round.clone())).size_full();
        let picture = match shown {
            Shown::Moving => picture.id(id).into_any_element(),
            Shown::Resting | Shown::Still => picture.into_any_element(),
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

fn play_button(id: String, name: &str, t: &Theme) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(SharedString::from(id))
        .role(Role::Button)
        .aria_label(format!("Play {name}"))
        .map(reachable)
        .absolute()
        .left(Theme::space(2))
        .bottom(Theme::space(2))
        .px(Theme::space(2))
        .py(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
        .text_size(px(t.size.caption))
        .text_color(c.text)
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child("Play")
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
    fn once_is_once_and_a_short_one_a_few_times() {
        assert_eq!(plays_for(8 * SECOND), 8 * SECOND);
        assert_eq!(plays_for(SECOND), 3 * SECOND);
        assert_eq!(plays_for(2 * SECOND), 4 * SECOND);

        let start = Instant::now();
        let mut playing = of(5 * SECOND);
        let mut at = |s: u32, watched| playing.shown(Plays::Once, watched, start + s * SECOND);
        assert_eq!(at(0, false), Shown::Moving, "it waits for you to look");
        assert_eq!(at(60, true), Shown::Moving);
        assert_eq!(at(64, true), Shown::Moving);
        assert_eq!(at(65, true), Shown::Resting);
        assert_eq!(at(90, true), Shown::Resting);
    }

    #[test]
    fn in_focus_it_rests_until_its_pressed_and_then_again() {
        let start = Instant::now();
        let mut playing = of(5 * SECOND);
        let when = Plays::WhenPressed;
        assert_eq!(playing.shown(when, true, start), Shown::Resting);
        playing.since = Some(start);
        assert_eq!(playing.shown(when, true, start + SECOND), Shown::Moving);
        assert_eq!(
            playing.shown(when, true, start + 5 * SECOND),
            Shown::Resting
        );
    }

    #[test]
    fn a_picture_with_one_frame_has_nothing_to_play() {
        for round in [None, Some(Duration::ZERO)] {
            let mut still = of(SECOND);
            still.round = Rc::new(Cell::new(round));
            for plays in [Plays::Once, Plays::WhenPressed] {
                assert_eq!(still.shown(plays, true, Instant::now()), Shown::Still);
            }
        }
    }
}
