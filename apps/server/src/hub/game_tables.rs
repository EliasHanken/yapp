//! Which table each person at a game sits at (`games.table.v1`,
//! docs/plans/2026-12-25-networked-games.md): part of their seat ([`super::game_seats`]), so it
//! ends with the seat, whatever ended that. What people say at a table never comes here:
//! that's [`crate::games::tables`], with locks of its own.

use std::collections::{BTreeSet, HashMap};

use time::OffsetDateTime;
use tokio_util::sync::{CancellationToken, DropGuard};
use yapp_domain::{ChannelId, GameId, GameTableId, SessionId, UserId};
use yapp_protocol::game_seats::TableWish;
use yapp_protocol::game_tables::MOST_AT_A_TABLE;

use super::{Asked, GameSeatRefused, Hub};

/// A seat at a table, as the connection that talks there is let in by it.
#[derive(Debug, Clone)]
pub struct TableSeat {
    /// The number the others know them by.
    pub number: u8,
    pub channel: ChannelId,
    pub game: GameId,
    /// When they sat down at this table, from whichever device.
    pub since: OffsetDateTime,
    /// Cancelled as the seat ends, or as another device of theirs takes it over.
    pub over: CancellationToken,
}

/// Somebody's place at a table, for as long as this is held.
pub(super) struct Place {
    pub(super) table: GameTableId,
    number: u8,
    since: OffsetDateTime,
    over: DropGuard,
}

impl Place {
    fn at(table: GameTableId, number: u8, since: OffsetDateTime) -> Place {
        let over = CancellationToken::new().drop_guard();
        Place {
            table,
            number,
            since,
            over,
        }
    }

    /// The same place, from another device: the one that had it is out.
    pub(super) fn taken_over(&mut self) {
        *self = Place::at(self.table, self.number, self.since);
    }

    fn seat(&self, (channel, game): (ChannelId, GameId)) -> TableSeat {
        TableSeat {
            number: self.number,
            channel,
            game,
            since: self.since,
            over: self.over.token().clone(),
        }
    }
}

struct Table {
    channel: ChannelId,
    game: GameId,
    taken: BTreeSet<u8>,
    /// The number given last.
    last: u8,
}

/// The tables somebody sits at.
#[derive(Default)]
pub(super) struct GameTables(HashMap<GameTableId, Table>);

impl GameTables {
    /// The table `wish` means for somebody who plays `game` in `channel` and may have a place
    /// at one there already (`held`). `None`: one that isn't there yet.
    pub(super) fn choose(
        &self,
        (channel, game): (ChannelId, GameId),
        held: Option<GameTableId>,
        wish: Option<TableWish>,
    ) -> Result<Option<GameTableId>, GameSeatRefused> {
        let there = |table: &Table| (table.channel, table.game) == (channel, game);
        let has_room = |table: &Table| table.taken.len() < MOST_AT_A_TABLE;
        match wish {
            None if held.is_some() => Ok(held),
            None => {
                let open = self.0.iter().filter(|(_, t)| there(t) && has_room(t));
                Ok(open.map(|(id, _)| *id).min())
            }
            Some(TableWish::New) => {
                let alone = |id: &GameTableId| self.0.get(id).is_some_and(|t| t.taken.len() == 1);
                Ok(held.filter(alone))
            }
            Some(TableWish::This(id)) => match self.0.get(&id).filter(|table| there(table)) {
                None => Err(GameSeatRefused::NoSuchTable),
                Some(table) if held != Some(id) && !has_room(table) => {
                    Err(GameSeatRefused::TableFull)
                }
                Some(_) => Ok(Some(id)),
            },
        }
    }

    /// The table a message leads to now, and how many sit there. Whoever asks sits at `theirs`.
    pub(super) fn asked(
        &self,
        at: (ChannelId, GameId),
        asked: Asked,
        theirs: Option<GameTableId>,
    ) -> Option<(GameTableId, usize)> {
        let find = |id: GameTableId| {
            let table = self.0.get(&id)?;
            ((table.channel, table.game) == at).then_some((id, table.taken.len()))
        };
        let there = asked.table.and_then(find);
        // Playing with others already, whoever asks wants somebody else for this one.
        let theirs = theirs.filter(|_| asked.anew).and_then(find);
        there.or(theirs.filter(|(_, sit)| *sit < asked.places))
    }

    /// [`Self::choose`], for whoever presses Play on a message.
    pub(super) fn choose_asked(
        &self,
        at: (ChannelId, GameId),
        held: Option<GameTableId>,
        asked: Asked,
        theirs: Option<GameTableId>,
    ) -> Result<Option<GameTableId>, GameSeatRefused> {
        match self.asked(at, asked, theirs) {
            Some((id, _)) if held == Some(id) => Ok(held),
            Some((id, sit)) if sit < asked.places.min(MOST_AT_A_TABLE) => Ok(Some(id)),
            Some(_) => Err(GameSeatRefused::TableFull),
            None if asked.anew => self.choose(at, held, Some(TableWish::New)),
            None => Err(GameSeatRefused::NoSuchTable),
        }
    }

    /// A place at `table`, or at a new one, which [`Self::choose`] just said has room.
    pub(super) fn sit(
        &mut self,
        table: Option<GameTableId>,
        (channel, game): (ChannelId, GameId),
    ) -> Place {
        let id = table.unwrap_or_else(GameTableId::new);
        let table = self.0.entry(id).or_insert_with(|| Table {
            channel,
            game,
            taken: BTreeSet::new(),
            last: 0,
        });
        // Not the lowest free one: a page that looks away for a moment would take whoever
        // comes for whoever left. From 255 it starts over, with far fewer than that taken.
        let mut number = table.last;
        loop {
            number = number.checked_add(1).unwrap_or(1);
            if table.taken.insert(number) {
                break;
            }
        }
        table.last = number;
        Place::at(id, number, OffsetDateTime::now_utc())
    }

    /// Somebody got up from `place`. A table without anybody is gone.
    pub(super) fn get_up(&mut self, place: Place) {
        if let Some(table) = self.0.get_mut(&place.table) {
            table.taken.remove(&place.number);
            if table.taken.is_empty() {
                self.0.remove(&place.table);
            }
        }
    }
}

impl Hub {
    /// How many sit at `table`.
    pub fn sit_at(&self, table: GameTableId) -> usize {
        let inner = self.read();
        let table = inner.game_seats.tables().0.get(&table);
        table.map_or(0, |table| table.taken.len())
    }

    /// The table that somebody who presses Play on a message is led to now, and how many sit
    /// there.
    pub fn asked_table(
        &self,
        channel: ChannelId,
        game: GameId,
        asked: Asked,
    ) -> Option<(GameTableId, usize)> {
        let inner = self.read();
        let seats = &inner.game_seats;
        let theirs = seats.table_of(asked.by);
        seats.tables().asked((channel, game), asked, theirs)
    }

    /// The seat `user`'s device `session` holds at `table`. `None` also when another device of
    /// theirs holds it, and for a table that isn't there: whoever asks isn't told which.
    pub fn seat_at_table(
        &self,
        user: UserId,
        session: SessionId,
        table: GameTableId,
    ) -> Option<TableSeat> {
        let inner = self.read();
        let (place, of) = inner.game_seats.place_of(user, session)?;
        (place.table == table).then(|| place.seat(of))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn somewhere() -> (ChannelId, GameId) {
        (ChannelId::new(), GameId::new())
    }

    #[test]
    fn a_table_holds_sixteen_and_the_next_one_opens_another() {
        let (mut tables, at) = (GameTables::default(), somewhere());
        let first = tables.sit(None, at);
        for _ in 1..MOST_AT_A_TABLE {
            let table = tables.choose(at, None, None).unwrap();
            assert_eq!(table, Some(first.table));
            tables.sit(table, at);
        }
        let this = Some(TableWish::This(first.table));
        let full = Err(GameSeatRefused::TableFull);
        assert_eq!(tables.choose(at, None, None), Ok(None), "just above");
        assert_eq!(tables.choose(at, None, this), full);
        // Whoever sits there may say so again.
        assert_eq!(
            tables.choose(at, Some(first.table), this),
            Ok(Some(first.table))
        );
        tables.get_up(first);
        assert!(tables.choose(at, None, None).unwrap().is_some());
    }

    #[test]
    fn a_table_is_of_one_game_in_one_channel() {
        let (mut tables, at) = (GameTables::default(), somewhere());
        let place = tables.sit(None, at);
        let elsewhere = (ChannelId::new(), at.1);
        let another_game = (at.0, GameId::new());
        for other in [elsewhere, another_game] {
            assert_eq!(tables.choose(other, None, None), Ok(None));
            let this = Some(TableWish::This(place.table));
            let refused = tables.choose(other, None, this);
            assert_eq!(refused, Err(GameSeatRefused::NoSuchTable));
        }
    }

    #[test]
    fn a_new_one_is_asked_for_once() {
        let (mut tables, at) = (GameTables::default(), somewhere());
        let place = tables.sit(None, at);
        let (held, new) = (Some(place.table), Some(TableWish::New));
        // Alone at one already: also when the answer got lost and it's asked again.
        assert_eq!(tables.choose(at, held, new), Ok(held));
        let _other = tables.sit(held, at);
        assert_eq!(tables.choose(at, held, new), Ok(None));
    }

    #[test]
    fn a_number_isnt_given_again_soon_and_an_empty_table_is_gone() {
        let (mut tables, at) = (GameTables::default(), somewhere());
        let first = tables.sit(None, at);
        let table = Some(first.table);
        assert_eq!(first.number, 1);
        let mut given = Vec::new();
        for _ in 0..255 {
            let place = tables.sit(table, at);
            given.push(place.number);
            tables.get_up(place);
        }
        let after: Vec<u8> = (2..=255).chain([2]).collect();
        assert_eq!(given, after, "and never the one that's taken");
        let over = first.seat(at).over;
        tables.get_up(first);
        assert!(over.is_cancelled() && tables.0.is_empty());
    }
}
