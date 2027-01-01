//! What just changed in the reactions under a message, and how it's shown: one that's new comes up
//! into its place, one that's gone fades where it was, the others slide to theirs, and the
//! message grows or shrinks by their line, also where the quick emoji under them close. Of a number only the digits that change roll.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    AnimationExt as _, AnyElement, App, AvailableSpace, Bounds, ContentMask, Display, Element,
    ElementId, FlexDirection, FlexWrap, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    ParentElement as _, Pixels, Point, Style, Styled as _, Window, div, px, relative, size,
};
use yapp_domain::ReactionEmoji;
use yapp_protocol::http::ReactionDto;

use super::glide::Gliding;
use super::{JUST_NOW, JustNow, MOST_SETTLING, SETTLE_FROM};
use crate::motion::{LEAVING, Moving, NUMBER, SMALL};

#[cfg(test)]
mod tests;

/// A reaction on a message, by the message's local id.
type Which = (i64, ReactionEmoji);

/// What just happened to the reactions in a list of messages.
#[derive(Debug, Default)]
pub(crate) struct Reactions {
    /// Each row's as they were last read.
    last: HashMap<i64, Vec<ReactionDto>>,
    came: JustNow<Which>,
    /// Those that are gone, as they were.
    gone: HashMap<Which, (ReactionDto, Instant)>,
    rolling: HashMap<Which, (Roll, Instant)>,
}

impl Reactions {
    /// `rows` were read again at `now`, each by its local id.
    pub(super) fn read<'a>(
        &mut self,
        rows: impl Iterator<Item = (i64, &'a [ReactionDto])>,
        now: Instant,
    ) {
        let just = |at: Instant| now.saturating_duration_since(at) < JUST_NOW;
        self.gone.retain(|_, (_, at)| just(*at));
        self.rolling.retain(|_, (_, at)| just(*at));
        let mut changed = Vec::new();
        for (row, reactions) in rows {
            match self.last.get(&row) {
                Some(last) if last == reactions => {}
                _ => {
                    let was = self.last.insert(row, reactions.to_vec());
                    changed.extend(was.map(|was| (row, was)));
                }
            }
        }
        // More at once is catching up: they stand still.
        if changed.len() > MOST_SETTLING {
            return;
        }
        for (row, was) in changed {
            self.changed(row, was, now);
        }
    }

    fn changed(&mut self, row: i64, was: Vec<ReactionDto>, now: Instant) {
        let reactions = self.last.get(&row).map_or(&[][..], Vec::as_slice);
        for reaction in reactions {
            let which = (row, reaction.emoji.clone());
            let before = was.iter().find(|r| r.emoji == reaction.emoji);
            match before.map(|before| before.count) {
                None => {
                    self.gone.remove(&which);
                    self.came.note(which, now);
                }
                Some(count) if count != reaction.count => {
                    let roll = match self.rolling.get(&which) {
                        Some((roll, _)) => roll.on_to(count, reaction.count),
                        None => Roll::new(count, reaction.count),
                    };
                    self.rolling.insert(which, (roll, now));
                }
                Some(_) => {}
            }
        }
        for gone in was {
            if !reactions.iter().any(|r| r.emoji == gone.emoji) {
                let which = (row, gone.emoji.clone());
                self.rolling.remove(&which);
                self.gone.insert(which, (gone, now));
            }
        }
    }

    pub(super) fn forget(&mut self) {
        self.last.clear();
    }

    pub(crate) fn came(&self, row: i64, emoji: &ReactionEmoji, now: Instant) -> bool {
        self.came.has(&(row, emoji.clone()), now)
    }

    /// Those that `row` had until just now.
    pub(crate) fn gone(&self, row: i64, now: Instant) -> impl Iterator<Item = &ReactionDto> {
        let just = move |at: Instant| now.saturating_duration_since(at) < JUST_NOW;
        (self.gone.iter())
            .filter(move |((of, _), (_, at))| *of == row && just(*at))
            .map(|(_, (was, _))| was)
    }

    /// How the number of `emoji` on `row` rolls, if it just changed.
    pub(crate) fn roll(&self, row: i64, emoji: &ReactionEmoji, now: Instant) -> Option<Roll> {
        let (roll, at) = self.rolling.get(&(row, emoji.clone()))?;
        (now.saturating_duration_since(*at) < JUST_NOW).then_some(*roll)
    }
}

/// A number on its way from one to another, or back again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Roll {
    ends: [u32; 2],
    back: bool,
}

impl Roll {
    fn new(from: u32, to: u32) -> Self {
        Roll {
            ends: [from, to],
            back: false,
        }
    }

    /// It goes on `to` another. Back where it came from it turns round where it is.
    fn on_to(self, from: u32, to: u32) -> Self {
        match to == self.from() {
            true => Roll {
                back: !self.back,
                ..self
            },
            false => Roll::new(from, to),
        }
    }

    pub(crate) fn from(&self) -> u32 {
        self.ends[usize::from(self.back)]
    }

    fn to(&self) -> u32 {
        self.ends[usize::from(!self.back)]
    }

    /// Drawn with lines `line` high: upward where it grows.
    pub(crate) fn render(self, line: Pixels) -> AnyElement {
        let [first, second] = self.ends;
        let way = if second > first { line } else { -line };
        let digit = |of: u32, place: usize| of.to_string().chars().rev().nth(place);
        let places = (0..self.to().to_string().len()).rev().map(|place| {
            let [a, b] = [first, second].map(|of| digit(of, place));
            if a == b {
                return div().children(a.map(String::from)).into_any_element();
            }
            let id = format!("rolls-{first}-{second}-{place}");
            // What it becomes is as wide as the place; the other lies over it.
            let face = move |digit: Option<char>, is_goal: bool| {
                let face = match is_goal {
                    true => div().relative(),
                    false => div().absolute().left_0(),
                };
                face.children(digit.map(String::from))
            };
            (div().relative().h(line).overflow_hidden())
                .with_spring(
                    ElementId::Name(id.into()),
                    NUMBER.to(!self.back).from(false),
                    move |place, at| {
                        let at = at.0;
                        place
                            .child(face(a, self.back).top(-way * at).opacity(1.0 - at))
                            .child(face(b, !self.back).top(way * (1.0 - at)).opacity(at))
                    },
                )
                .into_any_element()
        });
        div().flex().h(line).children(places).into_any_element()
    }
}

/// A reaction in its place, which comes up into it if it's new.
fn coming(chip: AnyElement, is_new: bool) -> impl IntoElement {
    let by = match is_new {
        true => SMALL.once(),
        // There already, with the same id round it, so that what's inside keeps the keys.
        false => SMALL.to(true),
    };
    (div().relative().child(chip)).with_spring("comes", by, |chip, at| match at.0 == 1.0 {
        true => chip,
        false => chip
            .top(SETTLE_FROM * (1.0 - at.0))
            .opacity(at.0.clamp(0.0, 1.0)),
    })
}

/// The reactions under a message, drawn anew each time. `id` is the message's.
pub(crate) struct Strip {
    id: ElementId,
    gap: Pixels,
    gliding: Gliding,
    chips: Vec<(ReactionEmoji, AnyElement)>,
    gone: Vec<(ReactionEmoji, AnyElement)>,
    /// What's open under them for now: there at once, and its room closes up as it goes.
    pub(crate) under: Option<AnyElement>,
    all_new: bool,
}

impl Strip {
    pub(crate) fn new(id: impl Into<ElementId>, gap: Pixels) -> Self {
        Strip {
            id: id.into(),
            gap,
            gliding: Gliding::default(),
            chips: Vec::new(),
            gone: Vec::new(),
            under: None,
            all_new: true,
        }
    }

    pub(crate) fn chip(&mut self, of: ReactionEmoji, chip: AnyElement, is_new: bool) {
        self.all_new &= is_new;
        let id = ElementId::Name(of.to_string().into());
        let chip = (self.gliding).pushed(id, self.chips.len(), coming(chip, is_new));
        self.chips.push((of, chip.into_any_element()));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chips.is_empty() && self.gone.is_empty() && self.under.is_none()
    }

    /// One that went, as it looked.
    pub(crate) fn gone(&mut self, of: ReactionEmoji, chip: AnyElement) {
        let id = ElementId::Name(format!("{of} goes").into());
        let chip = (div().child(chip)).with_spring(id, LEAVING.once(), |chip, at| {
            chip.opacity((1.0 - at.0).clamp(0.0, 1.0))
        });
        self.gone.push((of, chip.into_any_element()));
    }
}

/// A strip from one draw to the next.
struct Stood {
    here: Vec<ReactionEmoji>,
    /// Where each was, also of those on their way out, from where the strip begins.
    places: Vec<(ReactionEmoji, Point<Pixels>)>,
    /// Something was open under them.
    under: bool,
    /// What it takes of the message's height.
    high: Moving,
}

/// What's known of it before it's measured.
pub(crate) struct Laid {
    mark: AnyElement,
    chips: Vec<LayoutId>,
    line: LayoutId,
    under: Option<LayoutId>,
    /// Others are in it than before, so its height is on its way to another.
    changed: bool,
}

impl Element for Strip {
    type RequestLayoutState = Laid;
    /// It cuts off what has no room yet, while it has less than it will.
    type PrepaintState = Option<ContentMask<Pixels>>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Laid) {
        let (now, still) = (cx.background_executor().now(), cx.reduce_motion());
        let here = || self.chips.iter().map(|(of, _)| of);
        let all_new = self.all_new && !self.chips.is_empty();
        // As high as it is now, where that isn't simply what's in it.
        let (high, changed) = id.map_or((None, false), |id| {
            window.with_element_state(id, |was: Option<Stood>, _| {
                let was = was.unwrap_or_else(|| Stood {
                    here: if all_new {
                        Vec::new()
                    } else {
                        here().cloned().collect()
                    },
                    places: Vec::new(),
                    under: false,
                    high: Moving::points(0.0, now),
                });
                let still = still || self.under.is_some();
                let changed = !still && (was.under || !was.here.iter().eq(here()));
                let moves = !still && was.high.moves(now);
                let high = (changed || moves).then(|| px(was.high.at(now).max(0.0)));
                ((high, changed), was)
            })
        });
        let mut mark = self.gliding.top_mark().into_any_element();
        let chips = self.chips.iter_mut();
        let chips: Vec<_> = (chips.map(|(_, chip)| chip.request_layout(window, cx))).collect();
        let mut wraps = Style {
            display: Display::Flex,
            flex_wrap: FlexWrap::Wrap,
            flex_shrink: 0.0,
            ..Style::default()
        };
        wraps.size.width = relative(1.0).into();
        wraps.gap = size(self.gap.into(), self.gap.into());
        if !chips.is_empty() {
            wraps.padding.top = self.gap.into();
        }
        let in_line = [mark.request_layout(window, cx)].into_iter();
        let line = window.request_layout(wraps, in_line.chain(chips.iter().copied()), cx);
        let under = (self.under.as_mut()).map(|under| under.request_layout(window, cx));
        let mut all = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        };
        all.size.width = relative(1.0).into();
        if let Some(high) = high {
            all.size.height = high.into();
        }
        let laid = Laid {
            mark,
            chips,
            line,
            under,
            changed,
        };
        (
            window.request_layout(all, [line].into_iter().chain(under), cx),
            laid,
        )
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        at: Bounds<Pixels>,
        laid: &mut Laid,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<ContentMask<Pixels>> {
        let (now, still) = (cx.background_executor().now(), cx.reduce_motion());
        let ends = laid.under.unwrap_or(laid.line);
        let needs = f32::from(window.layout_bounds(ends).bottom() - at.top());
        let still = still || laid.under.is_some();
        let places = self.chips.iter().zip(&laid.chips);
        let mut places: Vec<_> = places
            .map(|((of, _), chip)| {
                let chip = window.layout_bounds(*chip);
                (of.clone(), chip.origin - at.origin)
            })
            .collect();
        let here: Vec<_> = places.iter().map(|(of, _)| of.clone()).collect();
        let gone = &self.gone;
        let (places, moves) = id.map_or((Vec::new(), false), |id| {
            window.with_element_state(id, |was: Option<Stood>, _| {
                let mut high = was
                    .as_ref()
                    .map_or_else(|| Moving::points(needs, now), |w| w.high);
                let moving = !still && (laid.changed || high.moves(now));
                if !moving {
                    high.stand(needs, now);
                } else if high.goal() != needs {
                    let by = if needs > high.goal() { SMALL } else { LEAVING };
                    high.go(needs, by, now);
                }
                let were = was.into_iter().flat_map(|was| was.places);
                places.extend(were.filter(|(of, _)| {
                    !here.contains(of) && gone.iter().any(|(gone, _)| gone == of)
                }));
                let stood = Stood {
                    here,
                    places: places.clone(),
                    under: laid.under.is_some(),
                    high,
                };
                ((places, high.moves(now)), stood)
            })
        });
        let mask = moves.then(|| {
            window.request_animation_frame();
            let mut mask = window.content_mask();
            // As far as the next message's words, no further.
            let high = at.size.height + self.gap;
            (mask.bounds.origin.y, mask.bounds.size.height) = (at.top(), high);
            mask
        });
        window.with_content_mask(mask, |window| {
            laid.mark.prepaint(window, cx);
            for (_, chip) in &mut self.chips {
                chip.prepaint(window, cx);
            }
            if let Some(under) = &mut self.under {
                under.prepaint(window, cx);
            }
            // One whose place isn't known was never seen here.
            self.gone.retain_mut(|(of, chip)| {
                let place = places.iter().find(|(at, _)| at == of);
                if let Some((_, place)) = place {
                    let any = AvailableSpace::min_size();
                    chip.prepaint_as_root(at.origin + *place, any, window, cx);
                }
                place.is_some()
            });
        });
        mask
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        laid: &mut Laid,
        mask: &mut Option<ContentMask<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(*mask, |window| {
            laid.mark.paint(window, cx);
            for (_, chip) in self.gone.iter_mut().chain(&mut self.chips) {
                chip.paint(window, cx);
            }
            if let Some(under) = &mut self.under {
                under.paint(window, cx);
            }
        });
    }
}
