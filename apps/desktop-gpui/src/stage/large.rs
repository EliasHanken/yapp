//! One tile made large, with the others in a strip along it: beside it where the room is
//! wide, else under it, the way that leaves the picture the most. A press on one of those
//! makes that one large instead. Where there's no room for a strip, their faces stand
//! beside the call's buttons.

use std::ops::Range;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Pixels,
    Point, Role, Size, StatefulInteractiveElement as _, Styled as _, Window, container_query, div,
    prelude::FluentBuilder as _, px, size,
};

use super::arrange::LaidOut;
use super::{OnStage, TileId, TileSize};
use crate::shell::Shell;
use crate::ui::in_view::{follow, follow_sideways, in_view};
use crate::ui::scrollbar::Scrolls as _;

/// Wider for its height than this, the strip stands beside the picture.
const WIDE: f32 = 1.45;
/// How much of the room's width a tile beside the picture takes, and of its height one
/// under it.
const BESIDE_PART: f32 = 0.2;
const UNDER_PART: f32 = 0.18;
/// A tile in the strip is at least this wide, so it has its name, and at most this.
const NARROWEST: f32 = 112.0;
const WIDEST: f32 = 220.0;
/// The least room, for the picture and the strip, that has one: less is the picture's.
const LEAST: (f32, f32) = (360.0, 260.0);
/// Between the strip's tiles, and round them.
const GAP: f32 = 8.0;
const AROUND: f32 = 12.0;
/// The call's buttons under the picture, with the line over them.
const BUTTONS: f32 = 55.0;

/// A picture this wide has all the buttons of a share of yours beside each other.
const ROOM_FOR_BUTTONS: f32 = 250.0;

/// Where the others stand.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Strip {
    Beside(TileSize),
    Under(TileSize),
}

impl Strip {
    /// The strip along what's large in `room`, for `count` others; `None` where there's none.
    /// Its tiles get smaller so that all are seen, as long as they have their names; else it
    /// scrolls.
    fn in_room(room: Size<Pixels>, count: usize) -> Option<Strip> {
        let (wide, high) = (f32::from(room.width), f32::from(room.height));
        if wide < LEAST.0 || high < LEAST.1 {
            return None;
        }
        let tile = |width: f32, all_of_them: f32| {
            let width = width.min(all_of_them).clamp(NARROWEST, WIDEST).floor();
            TileSize {
                width,
                height: (width * 9.0 / 16.0).round(),
            }
        };
        // How long each is in a row this long, at least `least`: so that all of them are in
        // it, or that it ends in half a tile, which says there are more.
        let each = |long: f32, least: f32| {
            let all = (long - 2.0 * AROUND + GAP) / count.max(1) as f32 - GAP;
            let whole = ((long - AROUND - least / 2.0) / (least + GAP)).floor();
            match all >= least {
                true => all,
                false => (long - AROUND - whole * GAP) / (whole + 0.5),
            }
        };
        const SHAPE: f32 = 16.0 / 9.0;
        Some(match wide / high > WIDE {
            true => Strip::Beside(tile(
                wide * BESIDE_PART,
                each(high, NARROWEST / SHAPE) * SHAPE,
            )),
            false => Strip::Under(tile(high * UNDER_PART * SHAPE, each(wide, NARROWEST))),
        })
    }

    /// Which of `count` tiles are in sight in `room`, scrolled by `scrolled`.
    fn in_sight(self, room: Size<Pixels>, scrolled: Point<Pixels>, count: usize) -> Range<usize> {
        let tile = self.tile();
        let (each, long, past) = match self {
            Strip::Beside(_) => (tile.height, room.height, scrolled.y),
            Strip::Under(_) => (tile.width, room.width, scrolled.x),
        };
        let nth = |at: f32| ((at - AROUND) / (each + GAP)).max(0.0);
        let past = -f32::from(past);
        let end = nth(past + f32::from(long)).ceil() as usize;
        (nth(past) as usize).min(count)..end.min(count)
    }

    fn tile(self) -> TileSize {
        match self {
            Strip::Beside(tile) | Strip::Under(tile) => tile,
        }
    }
}

/// How large the picture is in `room`, with `along` others along it.
fn picture_in(room: Size<Pixels>, along: usize) -> TileSize {
    let strip = (along > 0).then(|| Strip::in_room(room, along)).flatten();
    let (wide, high) = match strip {
        Some(Strip::Beside(tile)) => (tile.width, 0.0),
        Some(Strip::Under(tile)) => (0.0, tile.height),
        None => (0.0, 0.0),
    };
    TileSize {
        width: f32::from(room.width) - 2.0 * AROUND - wide,
        height: f32::from(room.height) - 2.0 * AROUND - high,
    }
}

impl Shell {
    /// What fills the main area, alone.
    fn render_large_picture(&mut self, large: TileId, cx: &mut Context<Self>) -> AnyElement {
        let drawn = match large {
            TileId::Share(_) => {
                (self.enlarged_share_here()).map(|tile| self.render_enlarged_share(tile, cx))
            }
            TileId::Person(user) => Some(self.render_enlarged_camera(user, cx)),
            TileId::Terminal(user) => Some(self.render_opened_terminal(user, cx)),
            TileId::Game(_) => self.render_large_game(cx),
        };
        drawn.unwrap_or_else(|| div().into_any_element())
    }

    /// The tile you made large, if one is: with the others along it and the call's buttons
    /// under it, or alone in the window. It takes all the room there is, or where the chat is
    /// `over_the_chat` as much of it as the stage would.
    pub(crate) fn render_large(
        &mut self,
        over_the_chat: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let large = self.large_tile()?;
        self.stage_look.follow_keys(window, cx);
        self.stage_look.not_laid_out();
        self.stage_look.opening.away();
        if self.picture_alone() {
            self.stage_look.strip = None;
            return Some(self.render_large_picture(large, cx));
        }
        let channel = self.channel?;
        // A game can be large in a channel that isn't your call's: it has no tiles beside it.
        let in_the_call = self.client.voice_here() == Some(channel);
        let others = match in_the_call {
            true => {
                let people = self.client.voice_in(channel);
                let shared = self.shared_tiles_in(&people);
                let ghosts = self.ghosts_in(channel, &people);
                self.follow_ghosts(channel, &ghosts, cx);
                // All of them in their order: what's large goes back to its place.
                let mut others = self.standing(channel, true, people, shared, ghosts, cx);
                others.retain(|tile| tile.id() != large);
                others
            }
            false => Vec::new(),
        };
        let folded = self.stage_folded == Some(channel);
        let drawn = container_query(cx.processor(move |this: &mut Self, room, window, cx| {
            this.large_in(room, large, (!folded).then_some(&others[..]), window, cx)
        }));
        let place = div()
            .id("large-stage")
            .debug_selector(|| "large-stage".into())
            .child(drawn.absolute().inset_0())
            .children(self.render_said());
        let place = self.chat_place_by_right_click(place, cx);
        let place = self.over_the_chat(place, over_the_chat, window, cx);
        Some(place.into_any_element())
    }

    /// `large` in `room`, with `others` along it if they fit and aren't folded away.
    fn large_in(
        &mut self,
        room: Size<Pixels>,
        large: TileId,
        others: Option<&[OnStage]>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let for_tiles = size(room.width, room.height - px(BUTTONS));
        let others = others.filter(|others| !others.is_empty());
        let strip =
            others.and_then(|others| Some((Strip::in_room(for_tiles, others.len())?, others)));
        let shown = strip.is_some();
        let along = strip.map(|(strip, others)| {
            let scrolled = self.stage_look.strip_scroll.offset();
            let seen = others[strip.in_sight(for_tiles, scrolled, others.len())].iter();
            let person = |tile: &OnStage| match tile.id() {
                TileId::Person(user) => Some(user),
                TileId::Share(_) | TileId::Terminal(_) | TileId::Game(_) => None,
            };
            seen.filter_map(person).collect::<Vec<_>>()
        });
        if std::mem::replace(&mut self.stage_look.strip, along.clone()) != along {
            self.follow_cameras(window);
            self.follow_your_preview(window);
        }
        let ids: Vec<TileId> = (others.into_iter().flatten().map(OnStage::id))
            .chain([large])
            .collect();
        // Along the large one they're too small to say much.
        let along = ids.len() - 1;
        let lay = |room| {
            let picture = picture_in(room, along);
            let picture = (picture.width >= ROOM_FOR_BUTTONS).then_some(picture);
            std::iter::repeat_n(None, along).chain([picture]).collect()
        };
        self.tiles_laid_out(&ids, for_tiles, lay, window, cx);
        let picture = self.render_large_picture(large, cx);
        let beside = matches!(strip, Some((Strip::Beside(_), _)));
        let strip = strip.map(|(strip, others)| self.render_strip(strip, others, window, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(!beside, |d| d.flex_col())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(picture),
                    )
                    .children(strip),
            )
            .children(self.render_call_strip(!shown, cx))
            .into_any_element()
    }

    /// `others` in a row or a column of tiles. More than there's room for scroll.
    fn render_strip(
        &mut self,
        strip: Strip,
        others: &[OnStage],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tile = strip.tile();
        let row = matches!(strip, Strip::Under(_));
        let ids: Vec<TileId> = others.iter().map(OnStage::id).collect();
        let along = LaidOut::Along {
            row,
            tile,
            gap: GAP,
        };
        self.stage_look.is_laid_out(along, &ids);
        self.tiles_are(tile, vec![], window, cx);
        let drawn = self.render_tiles(others, &vec![tile; others.len()], true, cx);
        let drawn = others.iter().zip(drawn).map(|(other, tile)| {
            let part = in_view(other.id().part("along"), tile);
            div().flex_none().child(part)
        });
        let scroll = self.stage_look.strip_scroll.clone();
        // In the middle while they fit, and from the first on when they don't.
        let tiles = div().flex_none().m_auto().flex().gap(px(GAP));
        let tiles = self.takes_tiles(tiles, cx);
        let list = match strip {
            Strip::Beside(_) => div().on_children_prepainted(follow(&scroll)),
            Strip::Under(_) => div().on_children_prepainted(follow_sideways(&scroll)),
        };
        let list = list
            .id("large-strip")
            .debug_selector(|| "large-strip".into())
            .role(Role::List)
            .aria_label("In the call")
            .flex_none()
            .flex()
            .bg(self.theme.colors.bg);
        match strip {
            Strip::Beside(_) => list
                .h_full()
                .py(px(AROUND))
                .pr(px(AROUND))
                .flex_col()
                .child(tiles.flex_col().children(drawn))
                .scrolls_with(&scroll, &self.theme)
                .into_any_element(),
            Strip::Under(_) => list
                .w_full()
                .px(px(AROUND))
                .pb(px(AROUND))
                .overflow_x_scroll()
                .track_scroll(&scroll)
                .child(tiles.children(drawn))
                .into_any_element(),
        }
    }
}

#[cfg(test)]
mod shell_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(wide: f32, high: f32) -> Option<Strip> {
        Strip::in_room(size(px(wide), px(high)), 3)
    }

    #[test]
    fn the_others_stand_beside_a_wide_picture_and_under_a_high_one() {
        assert!(matches!(strip(1200.0, 700.0), Some(Strip::Beside(_))));
        assert!(matches!(strip(700.0, 700.0), Some(Strip::Under(_))));
        assert_eq!(strip(300.0, 700.0), None, "the picture needs it all");
        assert_eq!(strip(900.0, 200.0), None);
    }

    #[test]
    fn all_of_them_are_seen_while_they_have_their_names() {
        let room = size(px(581.0), px(700.0));
        let Some(Strip::Under(few)) = Strip::in_room(room, 2) else {
            panic!("under");
        };
        let Some(Strip::Under(some)) = Strip::in_room(room, 4) else {
            panic!("under");
        };
        assert!(some.width < few.width);
        assert!(4.0 * some.width + 3.0 * GAP + 2.0 * AROUND <= 581.0);
        let many = Strip::in_room(room, 20).expect("a strip").tile();
        assert!(many.width >= NARROWEST, "the rest scroll");
    }

    /// The end of the row cuts through a tile, so it's seen that there are more.
    #[test]
    fn a_strip_that_scrolls_ends_in_half_a_tile() {
        for wide in (360..900).step_by(4) {
            let wide = wide as f32;
            let strip = Strip::in_room(size(px(wide), px(900.0)), 30);
            let tile = strip.expect("a strip").tile();
            let on = (wide - AROUND) % (tile.width + GAP) / tile.width;
            assert!((0.3..0.7).contains(&on), "{wide}: {on} of a tile {tile:?}");
        }
    }

    #[test]
    fn the_picture_stays_much_larger_and_every_tile_has_its_name() {
        use super::super::Detail;
        for wide in (360..2600).step_by(40) {
            for high in (260..1500).step_by(40) {
                let (wide, high) = (wide as f32, high as f32);
                let strip = strip(wide, high).expect("room for one");
                let tile = strip.tile();
                assert!(tile.detail() >= Detail::Label, "{wide} x {high}: {tile:?}");
                let left = match strip {
                    Strip::Beside(tile) => (wide - tile.width) / wide,
                    Strip::Under(tile) => (high - tile.height) / high,
                };
                assert!(left >= 0.68, "{wide} x {high}: {left} left");
            }
        }
    }
}
