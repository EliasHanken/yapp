//! Arranging the tiles, as plain functions of where they stand: which is next to one, which
//! is under the pointer, and which two change places so that one goes the way you want.
//! What's kept of it is their order and sizes (`order.rs`), never where they were.

use gpui::{Pixels, Size};

use super::kinds::TileId;
use super::tile_size::{Grid, TileSize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Left,
    Right,
    Up,
    Down,
}

impl Way {
    /// In the order they're declared, which is that of their keys (`keys::STAGE_MOVE`).
    pub(crate) const ALL: [Way; 4] = [Way::Left, Way::Right, Way::Up, Way::Down];

    /// In words, after "further".
    pub(crate) fn said(self) -> &'static str {
        match self {
            Way::Left => "left",
            Way::Right => "right",
            Way::Up => "up",
            Way::Down => "down",
        }
    }

    /// How far this way it is from `one` to `other`.
    fn by(self, one: (f32, f32), other: (f32, f32)) -> f32 {
        match self {
            Way::Left => one.0 - other.0,
            Way::Right => other.0 - one.0,
            Way::Up => one.1 - other.1,
            Way::Down => other.1 - one.1,
        }
    }
}

/// Where a tile stands, from the left and top of what holds them all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spot {
    pub left: f32,
    pub top: f32,
    pub size: TileSize,
}

impl Spot {
    fn right(&self) -> f32 {
        self.left + self.size.width
    }

    fn bottom(&self) -> f32 {
        self.top + self.size.height
    }

    fn middle(&self) -> (f32, f32) {
        (
            self.left + self.size.width / 2.0,
            self.top + self.size.height / 2.0,
        )
    }

    /// How far `other` is from it `way`: how much room is between them. None if it isn't
    /// all on that side.
    fn to(&self, other: &Spot, way: Way) -> Option<f32> {
        let between = match way {
            Way::Left => self.left - other.right(),
            Way::Right => other.left - self.right(),
            Way::Up => self.top - other.bottom(),
            Way::Down => other.top - self.bottom(),
        };
        (between > -1.0).then_some(between)
    }

    /// Whether they're beside each other, for one that goes `way`.
    fn level(&self, other: &Spot, way: Way) -> bool {
        let (mine, theirs) = match way {
            Way::Left | Way::Right => ((self.top, self.bottom()), (other.top, other.bottom())),
            Way::Up | Way::Down => ((self.left, self.right()), (other.left, other.right())),
        };
        mine.0 < theirs.1 - 1.0 && theirs.0 < mine.1 - 1.0
    }

    fn has(&self, (x, y): (f32, f32)) -> bool {
        (self.left..self.right()).contains(&x) && (self.top..self.bottom()).contains(&y)
    }
}

/// The tiles as they stand.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Placed(Vec<(TileId, Spot)>);

/// How the tiles are laid out where they're drawn now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LaidOut {
    /// On the stage, in `columns` until others are clearly better.
    Stage {
        room: Size<Pixels>,
        columns: Option<usize>,
    },
    /// Along something large, all of one size: in a row, or in a column.
    Along { row: bool, tile: TileSize, gap: f32 },
}

impl LaidOut {
    /// Where `tiles` stand, each with whether it's bigger.
    pub(crate) fn place(self, tiles: &[(TileId, bool)]) -> Placed {
        let ids = tiles.iter().map(|(id, _)| *id);
        Placed(match self {
            LaidOut::Stage { room, columns } => {
                let bigger: Vec<bool> = tiles.iter().map(|(_, bigger)| *bigger).collect();
                let grid = Grid::fitting(room, &bigger, columns);
                ids.enumerate()
                    .map(|(nth, id)| (id, grid.spot(nth)))
                    .collect()
            }
            LaidOut::Along { row, tile, gap } => ids
                .enumerate()
                .map(|(nth, id)| {
                    let nth = nth as f32;
                    let (left, top) = match row {
                        true => (nth * (tile.width + gap), 0.0),
                        false => (0.0, nth * (tile.height + gap)),
                    };
                    let size = tile;
                    (id, Spot { left, top, size })
                })
                .collect(),
        })
    }

    /// Which tile `id` changes places with to go `way`, as `tiles` stand now: the next one
    /// there, or, where bigger ones would close up so that it stays, one further on. None
    /// where no such change takes it that way: then it stays, rather than go another way or
    /// have others move than the two.
    pub(crate) fn step(self, tiles: &[(TileId, bool)], id: TileId, way: Way) -> Option<TileId> {
        let placed = self.place(tiles);
        let was = placed.spot(id)?;
        let goes = |other: &TileId| {
            let at = |id| tiles.iter().position(|(tile, _)| *tile == id);
            let (Some(one), Some(other)) = (at(id), at(*other)) else {
                return false;
            };
            let mut tiles = tiles.to_vec();
            tiles.swap(one, other);
            let is = self.place(&tiles).spot(id);
            is.is_some_and(|is| way.by(was.middle(), is.middle()) > 1.0)
        };
        placed.that_way(id, way).into_iter().find(goes)
    }
}

impl Placed {
    pub(crate) fn spot(&self, id: TileId) -> Option<Spot> {
        let mut tiles = self.0.iter();
        tiles.find(|(tile, _)| *tile == id).map(|(_, spot)| *spot)
    }

    /// Whether `id` is drawn larger than another: with all of them bigger, none is.
    pub(crate) fn is_larger(&self, id: TileId) -> bool {
        let size = self.spot(id).map(|spot| spot.size.width);
        let mut others = self.0.iter();
        size.is_some_and(|wide| others.any(|(_, spot)| spot.size.width < wide))
    }

    /// The tile under `at`.
    pub(crate) fn under(&self, at: (f32, f32)) -> Option<TileId> {
        let mut tiles = self.0.iter();
        tiles.find(|(_, spot)| spot.has(at)).map(|(id, _)| *id)
    }

    /// The tile next to `id` that `way`.
    pub(crate) fn next(&self, id: TileId, way: Way) -> Option<TileId> {
        self.that_way(id, way).into_iter().next()
    }

    /// The tiles `way` of `id`, the nearest first: to the sides only those on its lines, up
    /// and down any, as a row that isn't full stands in the middle.
    fn that_way(&self, id: TileId, way: Way) -> Vec<TileId> {
        let Some(from) = self.spot(id) else {
            return Vec::new();
        };
        let sideways = matches!(way, Way::Left | Way::Right);
        let mut there: Vec<(f32, f32, TileId)> = (self.0.iter())
            .filter(|(other, spot)| *other != id && (!sideways || from.level(spot, way)))
            .filter_map(|(other, spot)| {
                let (one, two) = (from.middle(), spot.middle());
                let aside = match sideways {
                    true => (one.1 - two.1).abs(),
                    false => (one.0 - two.0).abs(),
                };
                Some((from.to(spot, way)?.round(), aside.round(), *other))
            })
            .collect();
        // Stable: of two as near, the one that's first.
        there.sort_by(|one, two| one.0.total_cmp(&two.0).then(one.1.total_cmp(&two.1)));
        there.into_iter().map(|(_, _, id)| id).collect()
    }

    /// As they're read, line by line: which `id` is, from one, and of how many.
    pub(crate) fn number(&self, id: TileId) -> Option<(usize, usize)> {
        let at = self.read().iter().position(|tile| *tile == id)?;
        Some((at + 1, self.0.len()))
    }

    fn read(&self) -> Vec<TileId> {
        let mut tiles: Vec<&(TileId, Spot)> = self.0.iter().collect();
        tiles.sort_by(|(_, one), (_, two)| {
            (one.top.total_cmp(&two.top)).then(one.left.total_cmp(&two.left))
        });
        tiles.into_iter().map(|(id, _)| *id).collect()
    }

    /// The first and the last, as they're read.
    pub(crate) fn ends(&self) -> Option<(TileId, TileId)> {
        let tiles = self.read();
        Some((*tiles.first()?, *tiles.last()?))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui::{px, size};
    use yapp_domain::UserId;

    use super::*;

    fn tiles(bigger: &[bool]) -> Vec<(TileId, bool)> {
        let new = |bigger: &bool| (TileId::Person(UserId::new()), *bigger);
        bigger.iter().map(new).collect()
    }

    fn stage(wide: f32, high: f32) -> LaidOut {
        LaidOut::Stage {
            room: size(px(wide), px(high)),
            columns: None,
        }
    }

    fn swapped(tiles: &[(TileId, bool)], one: TileId, other: TileId) -> Vec<(TileId, bool)> {
        let mut tiles = tiles.to_vec();
        let at = |id| tiles.iter().position(|(tile, _)| *tile == id).unwrap();
        let (one, other) = (at(one), at(other));
        tiles.swap(one, other);
        tiles
    }

    /// Rooms and sizes a stage can have.
    fn stages() -> impl Iterator<Item = (LaidOut, Vec<(TileId, bool)>)> {
        let rooms = [(876.0, 360.0), (500.0, 900.0), (300.0, 160.0)];
        rooms.into_iter().flat_map(|(wide, high)| {
            (1..=7_usize).flat_map(move |count| {
                (0..1_u32 << count).map(move |bits| {
                    let bigger: Vec<bool> = (0..count).map(|nth| bits & (1 << nth) != 0).collect();
                    (stage(wide, high), tiles(&bigger))
                })
            })
        })
    }

    #[test]
    fn the_arrows_go_by_where_the_tiles_are() {
        // Three over two, which stand in the middle.
        let all = tiles(&[false; 5]);
        let ids: Vec<TileId> = all.iter().map(|(id, _)| *id).collect();
        let placed = stage(900.0, 400.0).place(&all);
        assert_eq!(placed.next(ids[0], Way::Right), Some(ids[1]));
        assert_eq!(placed.next(ids[1], Way::Left), Some(ids[0]));
        assert_eq!(placed.next(ids[2], Way::Right), None, "no further");
        assert_eq!(placed.next(ids[0], Way::Down), Some(ids[3]));
        assert_eq!(placed.next(ids[2], Way::Down), Some(ids[4]));
        assert_eq!(placed.next(ids[3], Way::Up), Some(ids[0]));
        assert_eq!(placed.next(ids[0], Way::Up), None);
        assert_eq!(placed.number(ids[3]), Some((4, 5)));
        assert_eq!(placed.ends(), Some((ids[0], ids[4])));
    }

    #[test]
    fn every_tile_is_reached_by_the_arrows() {
        for (laid_out, all) in stages() {
            let placed = laid_out.place(&all);
            let mut seen = HashSet::from([all[0].0]);
            let mut next = vec![all[0].0];
            while let Some(on) = next.pop() {
                let ways = Way::ALL.into_iter();
                next.extend(
                    ways.filter_map(|way| placed.next(on, way))
                        .filter(|id| seen.insert(*id)),
                );
            }
            assert_eq!(seen.len(), all.len(), "{placed:?}");
        }
    }

    /// Bigger ones close up, so sometimes nothing takes a tile further: it stays then, and
    /// never goes another way.
    #[test]
    fn a_tile_goes_the_way_you_move_it_or_stays() {
        let (mut stay, mut go) = (0, 0);
        for (laid_out, all) in stages() {
            let placed = laid_out.place(&all);
            let same = all.iter().all(|(_, bigger)| *bigger == all[0].1);
            for (id, _) in &all {
                let was = placed.spot(*id).unwrap().middle();
                let gone = |other: TileId, way: Way| {
                    let after = laid_out.place(&swapped(&all, *id, other));
                    way.by(was, after.spot(*id).unwrap().middle())
                };
                for way in Way::ALL {
                    let there = placed.that_way(*id, way);
                    match laid_out.step(&all, *id, way) {
                        Some(other) => {
                            go += 1;
                            assert!(gone(other, way) > 0.0, "{way:?} in {placed:?}");
                        }
                        None if there.is_empty() => {}
                        None => {
                            stay += 1;
                            assert!(!same, "{way:?} in {placed:?}");
                            let none = there.iter().all(|other| gone(*other, way) <= 1.0);
                            assert!(none, "{way:?} in {placed:?}");
                        }
                    }
                }
            }
        }
        assert!(stay * 15 < go, "seldom: {stay} stay and {go} go");
    }

    #[test]
    fn of_one_size_it_changes_places_with_the_next_one() {
        let all = tiles(&[false; 6]);
        let laid_out = stage(900.0, 400.0);
        let placed = laid_out.place(&all);
        for (id, _) in &all {
            for way in Way::ALL {
                assert_eq!(laid_out.step(&all, *id, way), placed.next(*id, way));
            }
        }
        assert_eq!(laid_out.step(&all, all[0].0, Way::Right), Some(all[1].0));
    }

    #[test]
    fn along_something_large_theres_one_way_to_go() {
        let all = tiles(&[false, true, false]);
        let tile = TileSize {
            width: 160.0,
            height: 90.0,
        };
        let along = |row| LaidOut::Along {
            row,
            tile,
            gap: 8.0,
        };
        let row = along(true).place(&all);
        assert_eq!(row.next(all[0].0, Way::Right), Some(all[1].0));
        assert_eq!(row.next(all[0].0, Way::Down), None);
        assert_eq!(along(false).step(&all, all[2].0, Way::Up), Some(all[1].0));
        assert_eq!(row.spot(all[1].0).map(|spot| spot.size), Some(tile));
    }

    #[test]
    fn whats_under_the_pointer_is_a_tile_or_nothing() {
        let all = tiles(&[true, false, false]);
        let placed = stage(900.0, 400.0).place(&all);
        for (id, _) in &all {
            let spot = placed.spot(*id).unwrap();
            assert_eq!(placed.under(spot.middle()), Some(*id));
        }
        assert_eq!(placed.under((-5.0, 10.0)), None);
    }
}
