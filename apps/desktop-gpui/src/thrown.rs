//! Reactions thrown at a spot in your call (`voice.react.v1`): from the menu of a person's or a
//! shared screen's tile, at where the menu was opened, or the middle of it by the keys. Everyone
//! in the call sees it there, on the tile or where that is large.
//!
//! The place is one in the picture, so each picture being drawn notes where in the window it is
//! ([`Shell::over_picture`]), its bars and what is cut off it counted. Where none is drawn, as
//! for the small faces of a folded call, there's nothing to throw at. As one rises, the whole
//! window is drawn again for each frame: a view that asks for one takes those around it along.
//! With less motion it's there and then gone.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Window,
    canvas, div, ease_out_quint, point, px, size,
};
use yapp_client_core::call::ShareId;
use yapp_domain::ReactionEmoji;
use yapp_protocol::share::ShareSlot;
use yapp_protocol::thrown::{FAR, ReactionThrownDto, Spot, ThrowReactionRequest, ThrownAt};

use crate::errors;
use crate::reactions::QUICK;
use crate::share_video::Fit;
use crate::shell::Shell;
use crate::stage::TileId;
use crate::theme::Theme;
use crate::ui::menu::Opener;

#[cfg(test)]
mod shell_tests;

/// How long one is there.
const THERE: Duration = Duration::from_millis(1_800);
/// It fades in the last of that.
const FADES: Duration = Duration::from_millis(500);
/// How far up it goes.
const RISES: f32 = 36.0;
/// What one and the name under it have room for.
const ROOM: (f32, f32) = (112.0, 56.0);
const EMOJI: f32 = 32.0;
/// More at once than this can't be told from each other: the oldest go.
const MOST_AT_ONCE: usize = 40;

/// What each of [`QUICK`] is called in the menu.
const NAMES: [&str; QUICK.len()] = [
    "Thumbs up",
    "Heart",
    "Laugh",
    "Party",
    "Wow",
    "Sad",
    "Thanks",
    "Eyes",
];

/// The emoji a menu offers to throw: the glyph and its name.
pub(crate) fn offered() -> impl Iterator<Item = (&'static str, &'static str)> {
    QUICK.into_iter().zip(NAMES)
}

/// Where a tile's picture was last drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Picture {
    /// What of the window it may cover.
    place: Bounds<Pixels>,
    /// All of it, with what is cut off, or without the bars beside it.
    whole: Bounds<Pixels>,
    /// Shown as in a mirror, for you alone.
    mirrored: bool,
}

impl Picture {
    /// A picture `of` so many pixels that fills `place` as `fit` says. One without is as large
    /// as its place.
    fn drawn(place: Bounds<Pixels>, of: Option<(u32, u32)>, fit: Fit, mirrored: bool) -> Picture {
        let of = of.filter(|(width, height)| *width > 0 && *height > 0);
        let whole = of.map_or(place, |(width, height)| {
            let (width, height) = (width as f32, height as f32);
            let wide = f32::from(place.size.width) / width;
            let high = f32::from(place.size.height) / height;
            let scale = match fit {
                Fit::Whole => wide.min(high),
                Fit::Filled => wide.max(high),
            };
            let drawn = size(px(width * scale), px(height * scale));
            let middle = place.center();
            Bounds::new(middle - point(drawn.width / 2.0, drawn.height / 2.0), drawn)
        });
        Picture {
            place,
            whole,
            mirrored,
        }
    }

    /// Which spot of it a press at `at` in the window is on. `None` off its place, as on their
    /// small face while their picture is large.
    fn pressed(&self, at: Point<Pixels>) -> Option<Spot> {
        // The tile's own edge is around it.
        let place = self.place.dilate(px(2.0));
        place.contains(&at).then(|| self.spot(at))
    }

    /// Which spot of it is at `at` in the window: the nearest, beside it.
    fn spot(&self, at: Point<Pixels>) -> Spot {
        let share = |from: Pixels, long: Pixels| match f32::from(long) > 0.0 {
            true => (f32::from(from) / f32::from(long)).clamp(0.0, 1.0),
            false => 0.5,
        };
        let x = share(at.x - self.whole.origin.x, self.whole.size.width);
        let y = share(at.y - self.whole.origin.y, self.whole.size.height);
        let x = if self.mirrored { 1.0 - x } else { x };
        let of_all = |share: f32| (share * f32::from(FAR)).round() as u16;
        Spot {
            x: of_all(x),
            y: of_all(y),
        }
    }

    /// Where `spot` is in the window, or the nearest that shows if it's cut off.
    fn at(&self, spot: Spot) -> Point<Pixels> {
        let share = |of_all: u16| f32::from(of_all.min(FAR)) / f32::from(FAR);
        let x = share(spot.x);
        let x = if self.mirrored { 1.0 - x } else { x };
        let whole = self.whole.size;
        let at = self.whole.origin + point(whole.width * x, whole.height * share(spot.y));
        let (from, to) = (self.place.origin, self.place.bottom_right());
        point(at.x.clamp(from.x, to.x), at.y.clamp(from.y, to.y))
    }
}

/// The reactions there now, and where the pictures are they're thrown at.
#[derive(Default)]
pub(crate) struct Thrown {
    there: Vec<There>,
    /// Those of the frame that was drawn last, or is being drawn.
    pictures: Rc<RefCell<HashMap<TileId, Picture>>>,
    /// What had one in the frame before the one being drawn: a menu in it is made before the
    /// pictures are placed.
    before: HashSet<TileId>,
}

impl Thrown {
    /// The window is being drawn again: where its pictures were no longer counts.
    pub(crate) fn begin(&mut self) {
        self.before = self
            .pictures
            .borrow_mut()
            .drain()
            .map(|(id, _)| id)
            .collect();
    }
}

struct There {
    on: TileId,
    spot: Spot,
    one: Entity<One>,
}

/// One on its way.
struct One {
    emoji: SharedString,
    by: SharedString,
    since: Instant,
    /// How far up there is room for it: over the tile's edge it would be cut off.
    above: Pixels,
    theme: Theme,
}

/// How far up one is that has been there for `gone`, and how much of it shows.
fn on_its_way(gone: Duration) -> (f32, f32) {
    let share = (gone.as_secs_f32() / THERE.as_secs_f32()).min(1.0);
    let left = THERE.saturating_sub(gone).as_secs_f32() / FADES.as_secs_f32();
    (RISES * ease_out_quint()(share), left.min(1.0))
}

impl Render for One {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (up, shows) = match cx.reduce_motion() {
            true => (0.0, 1.0),
            false => {
                window.request_animation_frame();
                let now = cx.background_executor().now();
                on_its_way(now.saturating_duration_since(self.since))
            }
        };
        let (t, c) = (self.theme, self.theme.colors);
        div()
            .debug_selector(|| "thrown".into())
            .relative()
            .top(-px(up).min(self.above))
            .opacity(shows)
            .w(px(ROOM.0))
            .h(px(ROOM.1))
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .h(px(EMOJI + 4.0))
                    .line_height(px(EMOJI + 4.0))
                    .text_size(px(EMOJI))
                    .child(self.emoji.clone()),
            )
            .child(
                div()
                    .max_w_full()
                    .px(Theme::space(1))
                    .rounded(px(t.radius.sm))
                    .bg(c.rail)
                    .text_size(px(t.size.caption))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c.text)
                    .truncate()
                    .child(self.by.clone()),
            )
    }
}

/// The tile `thrown` is on.
fn tile_of(thrown: &ReactionThrownDto) -> Option<TileId> {
    match thrown.at {
        ThrownAt::Person => Some(TileId::Person(thrown.user_id)),
        ThrownAt::Screen => Some(TileId::Share(thrown.user_id.into())),
        ThrownAt::SecondScreen => {
            let share = ShareId::new(thrown.user_id, ShareSlot::Second);
            Some(TileId::Share(share))
        }
        ThrownAt::Unknown => None,
    }
}

impl Shell {
    /// Over the picture of the tile `id`, which fills what this is put in as `fit` says: it
    /// notes where that is, and draws what is thrown there.
    pub(crate) fn over_picture(&self, id: TileId, fit: Fit, cx: &App) -> AnyElement {
        let (of, mirrored) = match id {
            TileId::Person(user) => {
                let yours = user == self.client.user_id();
                let camera = self.camera_videos.size(user, cx);
                let mirrored = yours && camera.is_some() && self.client.camera_settings().mirror;
                (camera, mirrored)
            }
            TileId::Share(share) => (self.share_videos.size(share, cx), false),
            TileId::Terminal(_) | TileId::Game(_) => (None, false),
        };
        let here = self.thrown.there.iter().filter(|one| one.on == id);
        let here: Vec<_> = here.map(|one| (one.spot, one.one.clone())).collect();
        let pictures = self.thrown.pictures.clone();
        // At one that only goes back into the strip nothing is thrown any more.
        let stays = !self.stage_look.goes_back();
        let closer = match id {
            TileId::Share(share) => self.closer.enlarged(share),
            _ => None,
        };
        canvas(
            move |place, window, cx| {
                let all = closer.map_or(place, |closer| closer.of(place));
                let picture = Picture {
                    place,
                    ..Picture::drawn(all, of, fit, mirrored)
                };
                if stays {
                    pictures.borrow_mut().insert(id, picture);
                }
                let draw = |(spot, one): (Spot, Entity<One>)| {
                    let room = size(px(ROOM.0), px(ROOM.1));
                    let from = picture.at(spot) - point(room.width / 2.0, px(EMOJI / 2.0));
                    one.update(cx, |one, _| one.above = (from.y - place.top()).max(px(0.0)));
                    let mut one = one.into_any_element();
                    one.prepaint_as_root(from, room.into(), window, cx);
                    one
                };
                here.into_iter().map(draw).collect::<Vec<AnyElement>>()
            },
            |_, here, window, cx| {
                for mut one in here {
                    one.paint(window, cx);
                }
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    /// Whether reactions can be thrown at the tile `id` of your call: only at one that's drawn.
    pub(crate) fn can_throw_at(&self, id: TileId) -> bool {
        let user = id.whose();
        let here = |room| self.client.voice_in(room).iter().any(|s| s.user_id == user);
        matches!(id, TileId::Person(_) | TileId::Share(_))
            && self.thrown.before.contains(&id)
            && self.client.server_has_thrown_reactions()
            && self.client.voice_here().is_some_and(here)
    }

    /// Throw the `nth` of [`offered`] at the tile `id`, whose menu is open: where that was
    /// opened with the pointer, else in the middle. Nowhere if it isn't drawn any more.
    pub(crate) fn throw_from_menu(&mut self, id: TileId, nth: usize, cx: &mut Context<Self>) {
        let opener = match id {
            TileId::Person(_) => self.person_menu.opener(),
            _ => self.tile_menu.opener(),
        };
        let pointed = match opener {
            Some(Opener::Pointer(at)) => Some(at),
            _ => None,
        };
        let Some(picture) = self.thrown.pictures.borrow().get(&id).copied() else {
            return;
        };
        let spot = pointed.and_then(|at| picture.pressed(at));
        let at = match id {
            TileId::Person(_) => ThrownAt::Person,
            TileId::Share(share) if share.slot.is_second() => ThrownAt::SecondScreen,
            _ => ThrownAt::Screen,
        };
        let emoji = QUICK.get(nth).and_then(|e| ReactionEmoji::parse(e).ok());
        let Some(emoji) = emoji else {
            return;
        };
        self.throw(
            ThrowReactionRequest {
                user_id: id.whose(),
                at,
                spot: spot.unwrap_or(Spot::MIDDLE),
                emoji,
            },
            cx,
        );
    }

    fn throw(&mut self, req: ThrowReactionRequest, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.threw.push(req.clone());
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.throw_reaction(req).await });
        cx.spawn(async move |this, cx| {
            // Too many at once aren't worth a word: they just don't come.
            if let Ok(Err(e)) = job.await {
                let words = errors::user_message(&e, "the server");
                let _ = this.update(cx, |this, cx| this.show_toast(words, None, cx));
            }
        })
        .detach();
    }

    /// Someone in your call threw one, maybe you: it's there from now on, for a moment.
    pub(crate) fn reaction_came(&mut self, thrown: ReactionThrownDto, cx: &mut Context<Self>) {
        let Some(on) = tile_of(&thrown) else {
            return;
        };
        let by = match thrown.by == self.client.user_id() {
            true => "You".to_owned(),
            false => self.name_in_call(thrown.by),
        };
        let one = One {
            emoji: thrown.emoji.as_str().to_owned().into(),
            by: by.into(),
            since: cx.background_executor().now(),
            above: px(RISES),
            theme: self.theme,
        };
        let one = cx.new(|_| one);
        let gone = one.entity_id();
        self.thrown.there.push(There {
            on,
            spot: thrown.spot,
            one,
        });
        let too_many = self.thrown.there.len().saturating_sub(MOST_AT_ONCE);
        self.thrown.there.drain(..too_many);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(THERE).await;
            let _ = this.update(cx, |this, cx| {
                this.thrown.there.retain(|one| one.one.entity_id() != gone);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(x: f32, y: f32, wide: f32, high: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(wide), px(high)))
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn a_spot_is_the_same_place_in_the_picture_whatever_its_size_and_edges() {
        let video = Some((1600, 900));
        // Bars above and under it, bars beside it, its sides cut off, and none of that.
        let drawn = [
            Picture::drawn(place(10.0, 20.0, 320.0, 320.0), video, Fit::Whole, false),
            Picture::drawn(place(0.0, 0.0, 900.0, 90.0), video, Fit::Whole, false),
            Picture::drawn(place(5.0, 5.0, 300.0, 200.0), video, Fit::Filled, false),
            Picture::drawn(place(0.0, 0.0, 1600.0, 900.0), video, Fit::Filled, false),
        ];
        let spot = Spot { x: 2_500, y: 7_500 };
        assert_eq!(drawn[0].at(spot), at(10.0 + 80.0, 20.0 + 70.0 + 135.0));
        assert_eq!(drawn[1].at(spot), at(370.0 + 40.0, 67.5));
        assert_eq!(drawn[3].at(spot), at(400.0, 675.0));
        for picture in drawn {
            let back = picture.spot(picture.at(spot));
            assert!(back.x.abs_diff(spot.x) <= 1 && back.y.abs_diff(spot.y) <= 1);
        }
    }

    #[test]
    fn beside_the_picture_it_is_the_nearest_spot_that_shows() {
        let whole = Picture::drawn(
            place(0.0, 0.0, 100.0, 300.0),
            Some((100, 100)),
            Fit::Whole,
            false,
        );
        assert_eq!(whole.spot(at(50.0, 10.0)), Spot { x: 5_000, y: 0 });
        assert_eq!(whole.spot(at(999.0, 299.0)), Spot { x: FAR, y: FAR });
        let cut = Picture::drawn(
            place(0.0, 0.0, 100.0, 100.0),
            Some((300, 100)),
            Fit::Filled,
            false,
        );
        assert_eq!(cut.at(Spot { x: 0, y: 5_000 }), at(0.0, 50.0));
        assert_eq!(cut.at(Spot { x: FAR, y: FAR }), at(100.0, 100.0));
    }

    #[test]
    fn a_press_somewhere_else_is_on_no_spot_of_it() {
        let drawn = Picture::drawn(
            place(100.0, 100.0, 200.0, 100.0),
            Some((100, 100)),
            Fit::Whole,
            false,
        );
        assert_eq!(drawn.pressed(at(200.0, 150.0)), Some(Spot::MIDDLE));
        let bar = drawn.pressed(at(110.0, 150.0));
        assert_eq!(bar, Some(Spot { x: 0, y: 5_000 }), "beside the picture");
        assert!(drawn.pressed(at(99.0, 150.0)).is_some(), "on its edge");
        assert_eq!(drawn.pressed(at(20.0, 400.0)), None);
    }

    #[test]
    fn in_your_mirror_it_is_on_the_other_side_and_the_same_for_others() {
        let place = place(0.0, 0.0, 200.0, 100.0);
        let [mirror, seen] = [true, false]
            .map(|mirrored| Picture::drawn(place, Some((200, 100)), Fit::Whole, mirrored));
        let spot = mirror.spot(at(50.0, 20.0));
        assert_eq!(spot, Spot { x: 7_500, y: 2_000 });
        assert_eq!(mirror.at(spot), at(50.0, 20.0));
        assert_eq!(seen.at(spot), at(150.0, 20.0));
    }

    #[test]
    fn it_rises_and_then_fades() {
        assert_eq!(on_its_way(Duration::ZERO), (0.0, 1.0));
        let (up, shows) = on_its_way(THERE / 2);
        assert!(up > RISES / 2.0 && shows == 1.0);
        assert_eq!(on_its_way(THERE), (RISES, 0.0));
    }

    #[test]
    fn whatever_is_offered_can_be_thrown() {
        for (emoji, name) in offered() {
            let parsed = ReactionEmoji::parse(emoji).expect("an emoji");
            assert!(parsed.custom_name().is_none(), "{name}");
        }
    }
}
