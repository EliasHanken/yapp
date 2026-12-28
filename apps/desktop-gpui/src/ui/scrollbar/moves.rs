//! What a scrollbar moves: something that scrolls by its pixels, or a list of rows whose heights
//! are known only once they're drawn.

use gpui::{ListOffset, ListState, Pixels, ScrollHandle, UniformListScrollHandle, point, px};

use super::extent::Extent;

/// A row's height until it's been drawn: about a message of two lines.
const GUESS: f32 = 48.0;

/// What scrolls.
#[derive(Clone)]
pub(crate) enum Moves {
    Area(ScrollHandle),
    /// With how many more rows there are before the first one in the list, not loaded yet.
    Rows(ListState, f32),
}

impl From<&ScrollHandle> for Moves {
    fn from(scroll: &ScrollHandle) -> Moves {
        Moves::Area(scroll.clone())
    }
}

impl From<&UniformListScrollHandle> for Moves {
    fn from(scroll: &UniformListScrollHandle) -> Moves {
        Moves::Area(scroll.0.borrow().base_handle.clone())
    }
}

impl From<&ListState> for Moves {
    fn from(rows: &ListState) -> Moves {
        Moves::Rows(rows.clone(), 0.0)
    }
}

/// How high a list's rows are on average, from when that was last known.
#[derive(Default, Clone, Copy)]
pub(super) struct Average(Option<f32>);

impl Moves {
    /// Before it's laid out: rows GPUI knows nothing of count as no height at all, so a long
    /// list would be as long as what's been drawn of it, and one hard push of the wheel past
    /// that would end up at its newest row.
    pub(super) fn guess_heights(&self, average: Average) {
        let Moves::Rows(rows, _) = self else { return };
        let new = rows.viewport_bounds().size.height <= px(0.0);
        let more_than_fits = rows.max_offset_for_scrollbar().y > px(0.0);
        if (new || more_than_fits) && rows.is_scrolled_to_end().is_none() {
            let guess = px(average.0.unwrap_or(GUESS));
            let _ = rows.clone().with_uniform_item_height(guess);
        }
    }

    /// How much there is before and after what's seen, or `None` when all of it fits. Asked
    /// once it's laid out.
    pub(super) fn extent(&self, average: &mut Average) -> Option<Extent> {
        match self {
            Moves::Area(scroll) => {
                let most = f32::from(scroll.max_offset().y);
                let seen = f32::from(scroll.bounds().size.height);
                if most < 1.0 || seen <= 0.0 {
                    return None;
                }
                let before = f32::from(-scroll.offset().y).clamp(0.0, most);
                Some(Extent {
                    before,
                    after: most - before,
                    share: seen / (seen + most),
                })
            }
            Moves::Rows(rows, unloaded) => rows_extent(rows, *unloaded, average),
        }
    }

    /// Scroll so that `before` is before what's seen, in `now`'s unit.
    pub(super) fn go_to(&self, before: f32, now: &Extent) {
        match self {
            Moves::Area(scroll) => {
                scroll.set_offset(point(scroll.offset().x, px(-before)));
            }
            Moves::Rows(rows, _) if before >= now.before + now.after - 0.001 => {
                rows.scroll_to_end();
            }
            Moves::Rows(rows, unloaded) => {
                let row = (before - unloaded).max(0.0);
                let item_ix = row as usize;
                let height = rows.bounds_for_item(item_ix).map(|b| b.size.height);
                rows.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item: height.unwrap_or(px(GUESS)) * row.fract(),
                });
            }
        }
    }

    /// Most of a screen up or down.
    pub(super) fn page(&self, down: bool, seen: Pixels) {
        self.further(seen * if down { 0.9 } else { -0.9 });
    }

    /// This much further down after the wheel moved it. It ends where what scrolls does.
    pub(super) fn further(&self, by: Pixels) {
        match self {
            Moves::Area(scroll) => {
                let mut at = scroll.offset();
                at.y = (at.y - by).clamp(-scroll.max_offset().y, px(0.0));
                scroll.set_offset(at);
            }
            // At its newest row there's no further.
            Moves::Rows(rows, _) if rows.logical_scroll_top().item_ix >= rows.item_count() => {}
            Moves::Rows(rows, _) => rows.scroll_by(by),
        }
    }

    /// How many rows there are, if it's a list of them.
    pub(super) fn count(&self) -> usize {
        match self {
            Moves::Area(_) => 0,
            Moves::Rows(rows, _) => rows.item_count(),
        }
    }

    /// Whether it's as far up as what's loaded goes, though there's more.
    pub(super) fn waits_for_more(&self, now: &Extent) -> bool {
        matches!(self, Moves::Rows(_, unloaded) if *unloaded > 0.0 && now.before <= *unloaded)
    }
}

/// Counted in rows, not in pixels: a row that turns out higher than guessed changes no row's
/// number, so nothing jumps when it's first drawn.
fn rows_extent(rows: &ListState, unloaded: f32, average: &mut Average) -> Option<Extent> {
    let (count, view) = (rows.item_count(), rows.viewport_bounds());
    let seen = f32::from(view.size.height);
    let past = f32::from(rows.max_offset_for_scrollbar().y);
    if count == 0 || seen <= 0.0 || past <= 0.0 {
        return None;
    }
    // While some heights aren't even guessed (it's new, or the width changed just now), the
    // last one holds.
    if rows.is_scrolled_to_end().is_some() {
        average.0 = Some((past + seen) / count as f32);
    }
    let all = unloaded + count as f32;
    let share = (seen / average.0.unwrap_or(GUESS).max(1.0) / all).min(1.0);
    let top = rows.logical_scroll_top();
    // Resting at its newest row it counts from under that one.
    let at_end = Extent {
        before: all * (1.0 - share),
        after: 0.0,
        share,
    };
    if top.item_ix >= count {
        return Some(at_end);
    }
    let into = |ix: usize, y: f32| {
        let height = rows.bounds_for_item(ix).map(|b| f32::from(b.size.height));
        height.map(|height| (y / height.max(1.0)).clamp(0.0, 1.0))
    };
    let before = top.item_ix as f32 + into(top.item_ix, top.offset_in_item.into()).unwrap_or(0.0);
    let last = (top.item_ix..count).find_map(|ix| match rows.bounds_for_item(ix) {
        Some(row) if row.bottom() <= view.bottom() => None,
        Some(row) => {
            let shown = into(ix, f32::from(view.bottom() - row.top())).unwrap_or(0.0);
            Some(ix as f32 + shown)
        }
        None => Some(ix as f32),
    });
    Some(match last {
        Some(last) => Extent {
            before: unloaded + before,
            after: count as f32 - last,
            share,
        },
        None => Extent {
            before: unloaded + before,
            ..at_end
        },
    })
}
