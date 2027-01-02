//! Who sits at a game in which channel (`games.together.v1`,
//! docs/plans/2026-12-25-play-together.md). Kept here and nowhere else, for as long as people
//! are connected: who plays what is never stored or logged.
//!
//! As in voice ([`super::voice`]): one seat for each account, held by the device (session) that
//! took it, and kept for a moment when that device's connection drops. Changes go to the
//! connections that can read the channel and negotiated the feature, queued under the hub's
//! lock, so they arrive in the order they were decided. Whether someone may sit there is asked
//! by [`crate::games::seats`].

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use time::OffsetDateTime;
use yapp_domain::{ChannelId, GameId, GameScore, GameTableId, MAX_GAME_SEATS, SessionId, UserId};
use yapp_protocol::game_seats::{GameSeatDto, SeatGameDto, TableWish};
use yapp_protocol::gateway::ServerFrame;

use super::game_tables::{GameTables, Place};
use super::voice::Outbox;
use super::{Conn, ConnId, EncodedFrame, Hub, Inner, encode};

struct GameSeat {
    channel: ChannelId,
    session: SessionId,
    game: SeatGameDto,
    since: OffsetDateTime,
    /// The turn ([`Hub::game_turn`]) of the request that took it, last.
    turn: u64,
    /// Set while the device has no connection: the timer that may end the seat carries this
    /// number, so one from an earlier drop does nothing.
    dropped: Option<u64>,
    /// Their place at a table, from an app that knows tables. Dropped, whoever talks there on
    /// the strength of it is out.
    place: Option<Place>,
    /// How it goes, as their game says it.
    score: Option<GameScore>,
}

impl GameSeat {
    fn shown(&self, user: UserId) -> GameSeatDto {
        GameSeatDto {
            user_id: user,
            channel_id: self.channel,
            game: self.game.clone(),
            since: self.since,
            table: self.table(),
            score: self.score.clone(),
        }
    }

    fn table(&self) -> Option<GameTableId> {
        self.place.as_ref().map(|place| place.table)
    }

    fn held(&self, user: UserId) -> HeldGameSeat {
        HeldGameSeat {
            user,
            channel: self.channel,
            game: self.game.id,
            turn: self.turn,
        }
    }
}

/// A seat as it was when it was looked at. It's still that one while its person has a seat of
/// the same `turn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldGameSeat {
    pub user: UserId,
    pub channel: ChannelId,
    pub game: GameId,
    pub turn: u64,
}

/// Why someone didn't get a seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSeatRefused {
    /// The device has no connection that shows who plays, so it couldn't hear about changes
    /// or be noticed leaving.
    NotConnected,
    /// [`MAX_GAME_SEATS`] people sit in the channel.
    Full,
    /// Since they asked, that device got up, or a later request of theirs got a seat.
    Overtaken,
    /// No table of that id, for that game in that channel.
    NoSuchTable,
    /// As many people as there can be sit at that table.
    TableFull,
}

/// What an app that sits somebody down says about tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WantedTable {
    /// It knows of none.
    None,
    /// Which one it wants, if it says.
    One(Option<TableWish>),
    /// The one a message asks people to.
    Asked(Asked),
}

/// The table a message asks people to ([`crate::games::play_cards`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    pub by: UserId,
    /// Where it led until now.
    pub table: Option<GameTableId>,
    /// How many may sit there by way of it.
    pub places: usize,
    /// With that table gone, another one will do: where whoever asks sits by now, if there is room, else a new one.
    pub anew: bool,
}

#[derive(Default)]
pub(super) struct GameSeats {
    by_user: HashMap<UserId, GameSeat>,
    next_drop: u64,
    /// The turn of the last request that got each person a seat, while they're connected.
    sat: HashMap<UserId, u64>,
    /// The turn in which each device last got up, with a seat or without, while it's
    /// connected. Behind its own lock, so that getting up without a seat holds up nobody.
    got_up: Mutex<HashMap<SessionId, u64>>,
    tables: GameTables,
}

impl GameSeats {
    pub(super) fn tables(&self) -> &GameTables {
        &self.tables
    }

    /// Where `user` sits.
    pub(super) fn table_of(&self, user: UserId) -> Option<GameTableId> {
        Some(self.by_user.get(&user)?.place.as_ref()?.table)
    }

    /// The place at a table `user`'s device `session` holds, and the table's channel and game.
    pub(super) fn place_of(
        &self,
        user: UserId,
        session: SessionId,
    ) -> Option<(&Place, (ChannelId, GameId))> {
        let seat = self.by_user.get(&user)?;
        let place = seat.place.as_ref().filter(|_| seat.session == session)?;
        Some((place, (seat.channel, seat.game.id)))
    }

    fn players_in(&self, channel: ChannelId) -> impl Iterator<Item = UserId> {
        let there = self
            .by_user
            .iter()
            .filter(move |(_, s)| s.channel == channel);
        there.map(|(user, _)| *user)
    }

    /// Whether a request of `turn` to sit `user` down from `session` comes too late.
    fn overtaken(&mut self, user: UserId, session: SessionId, turn: u64) -> bool {
        let got_up = self.got_up().get(&session).copied();
        let sat = self.sat.get(&user).copied();
        let held = self.by_user.get(&user).map(|seat| seat.turn);
        let since = [got_up, sat, held].into_iter().flatten();
        since.max().is_some_and(|last| last > turn)
    }

    /// `session` got up in `turn`.
    fn note_got_up(&self, session: SessionId, turn: u64) {
        let mut got_up = self.got_up.lock().unwrap_or_else(PoisonError::into_inner);
        let last = got_up.entry(session).or_default();
        *last = turn.max(*last);
    }

    /// `session` has no connection any more.
    pub(super) fn forget_device(&mut self, session: SessionId) {
        self.got_up().remove(&session);
    }

    /// Nobody else holds its lock while the hub's is held for a change.
    fn got_up(&mut self) -> &mut HashMap<SessionId, u64> {
        let got_up = self.got_up.get_mut();
        got_up.unwrap_or_else(PoisonError::into_inner)
    }

    /// `user` has no connection any more.
    pub(super) fn forget_person(&mut self, user: UserId) {
        self.sat.remove(&user);
    }

    /// Everyone's seat in `channels`: by channel, and there in the order they sat down.
    fn shown_in(&self, channels: &[ChannelId]) -> Vec<GameSeatDto> {
        let there = self.by_user.iter();
        let there = there.filter(|(_, s)| channels.contains(&s.channel));
        let mut seats: Vec<_> = there.map(|(user, s)| s.shown(*user)).collect();
        seats.sort_by_key(|s| (s.channel_id, s.since, s.user_id));
        seats
    }
}

impl Outbox {
    /// Queue `frame` for `channel`'s readers whose app shows who plays.
    fn tell_who_plays(&mut self, inner: &Inner, channel: ChannelId, frame: &ServerFrame) {
        let Some(text) = encode(frame) else { return };
        let readers = inner.by_channel.get(&channel).into_iter().flatten();
        self.deliver(readers.filter(|(_, c)| c.games_together), &text);
    }
}

impl Outbox {
    /// Queue `seat`, of which only the score is new, for those of its channel's readers whose
    /// app shows one.
    fn tell_how_it_goes(&mut self, inner: &Inner, seat: GameSeatDto) {
        let channel = seat.channel_id;
        let Some(text) = encode(&ServerFrame::GameJoined(seat)) else {
            return;
        };
        let readers = inner.by_channel.get(&channel).into_iter().flatten();
        self.deliver(readers.filter(|(_, c)| c.games_score), &text);
    }
}

impl Inner {
    /// Whether `user`'s device `session` has a connection that shows who plays.
    fn shows_games(&self, user: UserId, session: SessionId) -> bool {
        let mut conns = self.conns_of(user, session, |c| c.games_together);
        conns.next().is_some()
    }

    /// A connection of `session` that shows who plays registered: a seat that waited for it
    /// stays, and nobody hears of it.
    pub(super) fn game_device_back(&mut self, user: UserId, session: SessionId) {
        let seat = self.game_seats.by_user.get_mut(&user);
        if let Some(seat) = seat.filter(|s| s.session == session) {
            seat.dropped = None;
        }
    }

    /// `conns` were just subscribed to `gained`: queue for those that show it who plays in all
    /// they read now. Also when nobody plays there, as what they held of it may be old.
    pub(super) fn show_gained_games<'a>(
        &self,
        conns: impl Iterator<Item = (&'a ConnId, &'a Conn)>,
        gained: &[ChannelId],
        out: &mut Outbox,
    ) {
        if gained.is_empty() {
            return;
        }
        // Most of them are shown the same, often nothing.
        let mut texts: HashMap<Vec<UserId>, Option<EncodedFrame>> = HashMap::new();
        for (id, conn) in conns.filter(|(_, c)| c.games_together) {
            let Some(entry) = self.conns.get(id) else {
                continue;
            };
            let seats = self.game_seats.shown_in(&entry.channels);
            let who = seats.iter().map(|s| s.user_id).collect();
            let text = texts
                .entry(who)
                .or_insert_with(|| encode(&ServerFrame::GameSnapshot { seats }));
            if let Some(text) = text {
                out.deliver(std::iter::once((id, conn)), text);
            }
        }
    }
}

impl Hub {
    /// A turn for asking to sit down or to get up, taken as the request comes in, before
    /// anything is read for it: of two that cross, the later one decides.
    pub fn game_turn(&self) -> u64 {
        self.next_game_turn.fetch_add(1, Ordering::Relaxed)
    }

    /// Sit `user` down at `game` in `channel`, from their device `session`, asked for in
    /// `turn`; they leave the seat they had. The same game there again changes nothing and
    /// tells nobody, but the seat is this device's from now on. The caller checked that they
    /// may, and looks again after.
    pub fn sit_at_game(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        game: SeatGameDto,
        turn: u64,
    ) -> Result<GameSeatDto, GameSeatRefused> {
        self.sit_at_table(user, session, channel, game, turn, WantedTable::None)
    }

    /// [`Self::sit_at_game`], at the table `wanted` says.
    pub fn sit_at_table(
        &self,
        user: UserId,
        session: SessionId,
        channel: ChannelId,
        game: SeatGameDto,
        turn: u64,
        wanted: WantedTable,
    ) -> Result<GameSeatDto, GameSeatRefused> {
        let at = (channel, game.id);
        let mut out = Outbox::default();
        let shown = {
            let mut guard = self.write();
            let inner = &mut *guard;
            // Its connections close in a moment; until then they'd still count.
            let signed_out = inner.recently_revoked.contains_key(&session);
            if signed_out || !inner.shows_games(user, session) {
                return Err(GameSeatRefused::NotConnected);
            }
            let seats = &mut inner.game_seats;
            if seats.overtaken(user, session, turn) {
                return Err(GameSeatRefused::Overtaken);
            }
            let held = seats.by_user.get(&user);
            let before = held.map(|held| held.channel);
            let same = held.filter(|held| (held.channel, held.game.id) == at);
            let table = same.and_then(|held| Some(held.place.as_ref()?.table));
            let wanted = match wanted {
                WantedTable::None => None,
                WantedTable::One(wish) => Some(seats.tables.choose(at, table, wish)?),
                WantedTable::Asked(asked) => {
                    let theirs = seats.table_of(asked.by);
                    Some(seats.tables.choose_asked(at, table, asked, theirs)?)
                }
            };
            if same.is_some()
                && let Some(held) = seats.by_user.get_mut(&user)
            {
                let another_device = std::mem::replace(&mut held.session, session) != session;
                held.dropped = None;
                held.turn = turn;
                match (&mut held.place, wanted) {
                    // Where they were: the device that had it, if it's another, is out.
                    (Some(place), Some(Some(table))) if place.table == table => {
                        if another_device {
                            place.taken_over();
                        }
                    }
                    (place, wanted) => {
                        let next = wanted.map(|table| seats.tables.sit(table, at));
                        if let Some(was) = std::mem::replace(place, next) {
                            seats.tables.get_up(was);
                        }
                    }
                }
                // What the game on the other device said, or at the other table, is over.
                let moved = held.table() != table;
                let said = (another_device || moved) && held.score.take().is_some();
                let shown = held.shown(user);
                seats.sat.insert(user, turn);
                if shown.table != table {
                    out.tell_who_plays(inner, channel, &ServerFrame::GameJoined(shown.clone()));
                } else if said {
                    out.tell_how_it_goes(inner, shown.clone());
                }
                drop(guard);
                self.finish_voice(out);
                return Ok(shown);
            }
            if before != Some(channel) && seats.players_in(channel).count() >= MAX_GAME_SEATS {
                return Err(GameSeatRefused::Full);
            }
            let place = wanted.map(|table| seats.tables.sit(table, at));
            let seat = GameSeat {
                channel,
                session,
                game,
                since: OffsetDateTime::now_utc(),
                turn,
                dropped: None,
                place,
                score: None,
            };
            let shown = seat.shown(user);
            let before_it = seats.by_user.insert(user, seat);
            if let Some(place) = before_it.and_then(|seat| seat.place) {
                seats.tables.get_up(place);
            }
            seats.sat.insert(user, turn);
            if let Some(old) = before.filter(|old| *old != channel) {
                out.tell_who_plays(inner, old, &left(user, old, false));
            }
            out.tell_who_plays(inner, channel, &ServerFrame::GameJoined(shown.clone()));
            shown
        };
        self.finish_voice(out);
        Ok(shown)
    }

    /// `user` got up, on their device `session`, asked for in `turn`: also from a seat that
    /// device asked for before and has yet to get. A seat another device of theirs holds stays.
    pub fn leave_game(&self, user: UserId, session: SessionId, turn: u64) {
        let theirs = |who: UserId, seat: &GameSeat| {
            who == user && seat.session == session && seat.turn < turn
        };
        let sits = {
            let inner = self.read();
            // Without a connection it can't sit down either, and nothing would clear this.
            if inner.session_connected(user, session) {
                inner.game_seats.note_got_up(session, turn);
            }
            let seat = inner.game_seats.by_user.get(&user);
            seat.is_some_and(|seat| theirs(user, seat))
        };
        if sits {
            self.end_game_seats(theirs);
        }
    }

    /// `user`'s seat as everyone who reads its channel sees it.
    pub fn game_seat_of(&self, user: UserId) -> Option<GameSeatDto> {
        let inner = self.read();
        Some(inner.game_seats.by_user.get(&user)?.shown(user))
    }

    /// The seat `user`'s device `session` holds at `game`, and at `table` of it.
    pub fn held_game(
        &self,
        user: UserId,
        session: SessionId,
        game: GameId,
        table: Option<GameTableId>,
    ) -> Option<HeldGameSeat> {
        let inner = self.read();
        let seat = inner.game_seats.by_user.get(&user);
        let seat = seat.filter(|seat| seat.session == session && seat.game.id == game)?;
        (seat.table() == table).then(|| seat.held(user))
    }

    /// From now on `score` stands on `seat`, and whoever reads its channel with an app that shows
    /// it hears so. `false`: it isn't the same seat any more, and nothing changed.
    pub fn say_how_it_goes(&self, seat: HeldGameSeat, score: Option<GameScore>) -> bool {
        let mut out = Outbox::default();
        {
            let mut guard = self.write();
            let inner = &mut *guard;
            let held = inner.game_seats.by_user.get_mut(&seat.user);
            let Some(held) = held.filter(|held| held.turn == seat.turn) else {
                return false;
            };
            if held.score == score {
                return true;
            }
            held.score = score;
            let shown = held.shown(seat.user);
            out.tell_how_it_goes(inner, shown);
        }
        self.finish_voice(out);
        true
    }

    /// End each of `seats` that is still the same one: whoever sat down again since is asked
    /// about by that request.
    pub fn end_held_games(&self, seats: &[HeldGameSeat]) {
        self.end_held(seats, false);
    }

    /// The same, as their game was paused there: whoever reads the channel is told so.
    pub fn end_paused_games(&self, seats: &[HeldGameSeat]) {
        self.end_held(seats, true);
    }

    fn end_held(&self, seats: &[HeldGameSeat], paused: bool) {
        if seats.is_empty() {
            return;
        }
        let turns: HashMap<UserId, u64> = seats.iter().map(|s| (s.user, s.turn)).collect();
        self.end_seats(|who, seat| turns.get(&who) == Some(&seat.turn), paused);
    }

    /// `user` gets up if they sit at `game` in `channel`, whichever request got them that seat.
    pub fn get_up_from(&self, user: UserId, channel: ChannelId, game: GameId) {
        self.end_game_seats(|who, seat| {
            who == user && (seat.channel, seat.game.id) == (channel, game)
        });
    }

    /// `users` can't read `channels` any more.
    pub(super) fn leave_games_in(&self, users: &[UserId], channels: &[ChannelId]) {
        self.end_game_seats(|who, seat| users.contains(&who) && channels.contains(&seat.channel));
    }

    /// `channel` is gone, and every game in it.
    pub(super) fn end_games_in(&self, channel: ChannelId) {
        self.end_game_seats(|_, seat| seat.channel == channel);
    }

    /// `session` was signed out: its seat ends now, without waiting.
    pub(super) fn end_games_of(&self, session: SessionId) {
        self.end_game_seats(|_, seat| seat.session == session);
    }

    /// A connection of `session` ended. If that was the last one with which the device that
    /// holds `user`'s seat showed who plays, the seat waits for it: returns the number to pass
    /// to [`Hub::expire_game_seat`] when the wait is over.
    pub fn game_device_gone(&self, user: UserId, session: SessionId) -> Option<u64> {
        let mut inner = self.write();
        if inner.shows_games(user, session) {
            return None;
        }
        let drop_id = inner.game_seats.next_drop;
        let seat = inner.game_seats.by_user.get_mut(&user)?;
        if seat.session != session || seat.dropped.is_some() {
            return None;
        }
        seat.dropped = Some(drop_id);
        inner.game_seats.next_drop += 1;
        Some(drop_id)
    }

    /// The wait of drop `drop_id` is over: the seat ends, unless its device came back or its
    /// person sat down again meanwhile.
    pub fn expire_game_seat(&self, drop_id: u64) {
        self.end_game_seats(|_, seat| seat.dropped == Some(drop_id));
    }

    /// The seats of those of `users` who sit at a game.
    pub fn at_games(&self, users: &[UserId]) -> Vec<HeldGameSeat> {
        let inner = self.read();
        let seats = &inner.game_seats.by_user;
        let theirs = users
            .iter()
            .filter_map(|user| Some(seats.get(user)?.held(*user)));
        theirs.collect()
    }

    /// Every seat at a game.
    pub fn all_at_games(&self) -> Vec<HeldGameSeat> {
        let inner = self.read();
        let seats = inner.game_seats.by_user.iter();
        seats.map(|(user, seat)| seat.held(*user)).collect()
    }

    /// Everyone who sits at a game in `channel`.
    pub fn players_in(&self, channel: ChannelId) -> Vec<UserId> {
        self.read().game_seats.players_in(channel).collect()
    }

    /// Who plays in the channels `conn` is subscribed to now, for its snapshot; `None` once
    /// it's closed or its access changed.
    pub fn games_shown_to(&self, conn: ConnId) -> Option<Vec<GameSeatDto>> {
        let inner = self.read();
        let entry = inner.conns.get(&conn).filter(|e| !e.kill.is_killed())?;
        Some(inner.game_seats.shown_in(&entry.channels))
    }

    /// End every seat `over` takes, and tell those who can read its channel.
    fn end_game_seats(&self, over: impl Fn(UserId, &GameSeat) -> bool) {
        self.end_seats(over, false);
    }

    /// The same; `paused`: as their game was paused there.
    fn end_seats(&self, over: impl Fn(UserId, &GameSeat) -> bool, paused: bool) {
        let mut out = Outbox::default();
        {
            let mut guard = self.write();
            let inner = &mut *guard;
            let mut gone = Vec::new();
            inner.game_seats.by_user.retain(|user, seat| {
                let stays = !over(*user, seat);
                if !stays {
                    gone.push((*user, seat.channel, seat.place.take()));
                }
                stays
            });
            for (user, channel, place) in gone {
                if let Some(place) = place {
                    inner.game_seats.tables.get_up(place);
                }
                out.tell_who_plays(inner, channel, &left(user, channel, paused));
            }
        }
        self.finish_voice(out);
    }
}

fn left(user: UserId, channel: ChannelId, paused: bool) -> ServerFrame {
    ServerFrame::GameLeft {
        user_id: user,
        channel_id: channel,
        paused,
    }
}
