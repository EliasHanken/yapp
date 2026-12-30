//! When the line isn't needed: while everything you share has its own tile whole in front of
//! you, large enough for its Stop and all else the line has. The tile says it then, and the
//! line only takes its room.
//!
//! In doubt the line shows. A tile counts only if the call's stage was last laid out with it,
//! large enough. If the stage then turns out otherwise, or isn't drawn at all, the next draw
//! has the line. Tiles in a crowd that scrolls never count, nor do those along a large one or
//! folded away beside it.
//!
//! What covers the window (a dialog, a question, an invite) covers the tiles as well. The line
//! lies over the top of the page then, which stays where it is: nothing jumps each time you
//! search.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    Size, Styled as _, Window, div, px, size,
};
use yapp_client_core::call::ShareId;

use super::{At, LINE_HIGH, Sign, SignMenuOf, Yours};
use crate::shell::Shell;
use crate::sidebar::Sits;
use crate::stage::{Shown, TileId, TileSize};
use crate::theme::Theme;
use crate::ui::menu::Edge;

/// The least a tile is to say it all: it then has all its buttons, put away too, and room for
/// what may not be as you think.
pub(crate) const LEAST: TileSize = TileSize {
    width: 220.0,
    height: 122.0,
};

/// How long something may take to end before the line comes to say so.
const ENDS_SOON: Duration = Duration::from_secs(1);

/// Whether a tile of `size` says all the line would.
pub(crate) fn says_it_all(size: TileSize) -> bool {
    size.width >= LEAST.width && size.height >= LEAST.height
}

/// Whether the tiles at `nth` say it all in `room`, as `lay` places them. With the line there
/// they have to in all the rooms that could be left without it as well, or it would go back
/// and forth: how much of its height the stage gets is up to the chat under it.
pub(crate) fn say_it_all(
    room: Size<Pixels>,
    away: bool,
    lay: impl Fn(Size<Pixels>) -> Vec<Option<TileSize>>,
) -> Vec<bool> {
    let more = if away { 0 } else { LINE_HIGH as usize };
    let mut say: Vec<bool> = Vec::new();
    for more in (0..=more).step_by(4) {
        let room = size(room.width, room.height + px(more as f32));
        let fit = lay(room)
            .into_iter()
            .map(|size| size.is_some_and(says_it_all));
        say = match more {
            0 => fit.collect(),
            _ => say
                .into_iter()
                .zip(fit)
                .map(|(was, fits)| was && fits)
                .collect(),
        };
    }
    say
}

/// What is known of your tiles from the last draws.
#[derive(Debug, Default)]
pub(crate) struct InSight {
    /// Yours that were laid out last, and whether each says it all.
    tiles: Vec<(TileId, bool)>,
    /// This draw has no line, or only one that takes no room.
    away: bool,
    /// It lies over the page: what covers the window covers the tiles.
    over: bool,
    /// The stage was laid out in this draw.
    laid_out: bool,
    /// Since when something of yours only ends.
    ending: Option<Instant>,
}

impl InSight {
    /// Whether the tile `id` says it all: not if it wasn't there when the stage was laid out.
    pub(super) fn says(&self, id: TileId) -> bool {
        self.tiles.iter().any(|(tile, says)| *tile == id && *says)
    }

    /// A draw begins, without the line if it's `away`.
    pub(super) fn begin(&mut self, away: bool) {
        (self.away, self.over, self.laid_out) = (away, false, false);
    }

    /// The draw is over. Whether another has to follow, as this one had neither line nor
    /// stage: no tile counts then.
    pub(super) fn end(&mut self) -> bool {
        let neither = self.away && !self.laid_out;
        if neither {
            self.tiles.clear();
        }
        neither
    }

    /// The stage was laid out with `now` of yours. Whether that's news.
    pub(super) fn lay_out(&mut self, now: Vec<(TileId, bool)>) -> bool {
        self.laid_out = true;
        let news = self.tiles != now;
        self.tiles = now;
        news
    }
}

impl Shell {
    /// Before each draw: whether the line is left out of it.
    pub(crate) fn settle_line(&mut self, window: &Window, cx: &mut Context<Self>) {
        let away = match self.your_sign() {
            Some(sign) => self.tiles_say_it(&sign, cx),
            None => {
                self.in_sight.ending = None;
                false
            }
        };
        self.in_sight.begin(away);
        self.in_sight.over = away && self.window_covered();
        if away {
            // Once this is drawn.
            cx.defer_in(window, |this, _, cx| {
                if this.in_sight.end() {
                    cx.notify();
                }
            });
        }
    }

    /// Whether the line lies over the page in this draw, and takes no room from it.
    pub(crate) fn line_lies_over(&self) -> bool {
        self.in_sight.over
    }

    /// Whether nothing makes room for the line in this draw though you share something.
    pub(crate) fn line_is_away(&self) -> bool {
        self.in_sight.away
    }

    fn tiles_say_it(&mut self, sign: &Sign, cx: &mut Context<Self>) -> bool {
        let was_away = self.in_sight.away;
        let ends = sign.parts.iter().any(|(_, at)| *at == At::Ending);
        let ends_soon = self.ends_soon(ends && was_away, cx);
        // Its menu keeps the line it hangs from.
        let has_menu = !was_away && self.sign_menu.target().is_some();
        if has_menu || !self.stage_is_clear() {
            return false;
        }
        (sign.parts.iter()).all(|(of, at)| match at {
            At::Out => self.tile_says(*of, &[Shown::Small, Shown::Large, Shown::Hidden]),
            At::Coming => self.tile_says(*of, &[Shown::Picking]),
            At::Ending => ends_soon,
        })
    }

    /// What `ends` now may do so without the line coming for it, if that's over at once.
    fn ends_soon(&mut self, ends: bool, cx: &mut Context<Self>) -> bool {
        if !ends {
            self.in_sight.ending = None;
            return false;
        }
        let now = cx.background_executor().now();
        if let Some(since) = self.in_sight.ending {
            return now.saturating_duration_since(since) < ENDS_SOON;
        }
        self.in_sight.ending = Some(now);
        let timer = cx.background_executor().timer(ENDS_SOON);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        true
    }

    /// Whether your call's stage is in front of you, but for what covers the whole window.
    fn stage_is_clear(&self) -> bool {
        // Folded, only what's large is left.
        let me = self.client.user_id();
        let yours_large = matches!(
            self.large_tile(),
            Some(id @ (TileId::Share(_) | TileId::Terminal(_))) if id.whose() == me
        );
        let folded = self.stage_folded == self.channel && !yours_large;
        self.call_in_view()
            && !self.picture_alone()
            && self.gone.is_none()
            && !folded
            && self.sidebar_is() != Sits::Over
            && self.client.incoming_calls().is_empty()
    }

    fn tile_says(&self, what: Yours, shown: &[Shown]) -> bool {
        let me = self.client.user_id();
        let id = match what {
            Yours::Screen(slot) => TileId::Share(ShareId::new(me, slot)),
            Yours::Terminal => TileId::Terminal(me),
            // It has none.
            Yours::Sound => return false,
        };
        self.in_sight.says(id)
            && self
                .brings(id)
                .is_some_and(|tile| shown.contains(&tile.shown))
    }

    /// The stage of your call was laid out in `room` with `tiles`, for which `lay` says how
    /// large each is in a room, or `None` where it isn't whole in sight.
    pub(crate) fn tiles_laid_out(
        &mut self,
        tiles: &[TileId],
        room: Size<Pixels>,
        lay: impl Fn(Size<Pixels>) -> Vec<Option<TileSize>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let me = self.client.user_id();
        let yours =
            |id: &TileId| id.whose() == me && matches!(id, TileId::Share(_) | TileId::Terminal(_));
        let at = &mut self.in_sight;
        let now: Vec<_> = match tiles.iter().any(yours) {
            true => {
                let say = say_it_all(room, at.away, lay);
                let all = tiles.iter().copied().zip(say);
                all.filter(|(id, _)| yours(id)).collect()
            }
            false => Vec::new(),
        };
        if at.lay_out(now) {
            // Afterwards: it is being drawn now.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
    }

    /// The line over the top of the page, under what is said there already.
    pub(crate) fn render_line_over(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let line = self
            .render_your_sign(cx)
            .filter(|_| self.line_lies_over())?;
        let over = div()
            .debug_selector(|| "line-over".into())
            .absolute()
            .top(self.bars_end.get())
            .left_0()
            .right_0()
            .bg(self.theme.colors.bg)
            .child(line);
        Some(over.into_any_element())
    }

    /// Where the question which share to switch hangs while there's no line.
    pub(crate) fn render_question_without_line(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sign_menu
            .target()
            .filter(|of| **of == SignMenuOf::Switch)?;
        let menu = self.render_which_to_switch(&self.your_sign()?, Edge::Right, cx)?;
        let at = div().absolute().top_0().right(Theme::space(4));
        let at = div().relative().flex_none().child(at.child(menu));
        Some(at.into_any_element())
    }
}
