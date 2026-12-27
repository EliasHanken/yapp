//! How you arranged the tiles of a room's call: their order and which are bigger, by person
//! and kind. Kept on this device for the rooms you arranged last; the others see nothing
//! of it.

use serde::{Deserialize, Serialize};
use yapp_domain::{ChannelId, UserId};

/// For so many rooms it's kept: those arranged last.
const ROOMS: usize = 50;
/// So many tiles of each: whoever is away longest makes way for the others, and stands where
/// newcomers do when they're back.
const TILES: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TileKind {
    Person,
    Share,
    /// The second of two they share.
    SecondShare,
    Terminal,
}

/// One tile, whether it's there now or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrangedTile {
    pub kind: TileKind,
    pub user: UserId,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bigger: bool,
    /// How long it's away, against the others: the higher, the longer. 0 while it's there.
    #[serde(default, skip_serializing_if = "is_there")]
    pub away: u32,
}

fn is_there(away: &u32) -> bool {
    *away == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Room {
    id: ChannelId,
    tiles: Vec<ArrangedTile>,
}

/// The rooms you arranged, the last one first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ArrangedRooms(Vec<Room>);

impl ArrangedRooms {
    /// The tiles of `room` in your order, if you arranged them.
    pub fn of(&self, room: ChannelId) -> Option<&[ArrangedTile]> {
        let mut rooms = self.0.iter();
        rooms.find(|r| r.id == room).map(|r| &r.tiles[..])
    }

    /// `room` is arranged like this now, or no longer.
    pub fn keep(&mut self, room: ChannelId, tiles: Option<Vec<ArrangedTile>>) {
        self.0.retain(|r| r.id != room);
        if let Some(mut tiles) = tiles {
            while tiles.len() > TILES {
                // Of those who are as long away, or are there, the last.
                let longest = (0..tiles.len()).max_by_key(|at| tiles[*at].away);
                tiles.remove(longest.expect("there are some"));
            }
            self.0.insert(0, Room { id: room, tiles });
            self.0.truncate(ROOMS);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile() -> ArrangedTile {
        ArrangedTile {
            kind: TileKind::Person,
            user: UserId::new(),
            bigger: false,
            away: 0,
        }
    }

    #[test]
    fn in_a_full_room_whoever_is_away_longest_makes_way_for_who_is_new() {
        let mut tiles: Vec<ArrangedTile> = (0..TILES + 2).map(|_| tile()).collect();
        (tiles[3].away, tiles[7].away, tiles[9].away) = (1, 3, 2);
        let (there, longest, long) = (tiles[3], tiles[7], tiles[9]);
        let newest = *tiles.last().expect("some");
        let room = ChannelId::new();
        let mut rooms = ArrangedRooms::default();
        rooms.keep(room, Some(tiles));
        let kept = rooms.of(room).expect("kept");
        assert_eq!(kept.len(), TILES);
        assert!(kept.contains(&newest) && kept.contains(&there));
        assert!(!kept.contains(&longest) && !kept.contains(&long));
    }

    #[test]
    fn each_room_has_its_own_until_its_tidied() {
        let (lounge, studio) = (ChannelId::new(), ChannelId::new());
        let (first, second) = (vec![tile(), tile()], vec![tile()]);
        let mut rooms = ArrangedRooms::default();
        rooms.keep(lounge, Some(first.clone()));
        rooms.keep(studio, Some(first));
        rooms.keep(lounge, Some(second.clone()));
        assert_eq!(rooms.of(lounge), Some(&second[..]));
        assert_eq!(rooms.of(studio).map(<[_]>::len), Some(2));
        rooms.keep(lounge, None);
        assert_eq!(rooms.of(lounge), None);
        assert!(rooms.of(studio).is_some());
    }

    #[test]
    fn the_rooms_arranged_last_are_kept_and_no_more() {
        let ids: Vec<ChannelId> = (0..ROOMS + 1).map(|_| ChannelId::new()).collect();
        let mut rooms = ArrangedRooms::default();
        for id in &ids[..ROOMS] {
            rooms.keep(*id, Some(vec![tile()]));
        }
        // The oldest is arranged again, so the next oldest makes room.
        rooms.keep(ids[0], Some(vec![tile()]));
        rooms.keep(ids[ROOMS], Some(vec![tile(); TILES + 20]));
        assert!(rooms.of(ids[0]).is_some());
        assert_eq!(rooms.of(ids[1]), None);
        assert!(rooms.of(ids[2]).is_some());
        assert_eq!(rooms.of(ids[ROOMS]).map(<[_]>::len), Some(TILES));
    }
}
