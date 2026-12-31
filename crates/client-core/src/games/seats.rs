//! Playing together in a channel (`games.together.v1`,
//! docs/plans/2026-12-25-play-together.md): who plays what where, as the server says, and
//! whether you're seen playing. A game you play is yours alone until you ask for it to be shown
//! in a channel. Then this device takes a seat there once the game's window is open, and gives
//! it up when it closes, while you're away, or when you say so: [`ask`] is all of that.
//!
//! A seat is known by when it was taken (`since`), as the server's frames and its answers come
//! over two connections, in any order. The server's word is final: a seat it ends without being
//! asked isn't taken again, and the game goes on, only yours.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::Method;
use time::OffsetDateTime;
use tokio::sync::{Notify, oneshot, watch};
use tokio::time::Instant;
use yapp_domain::{ChannelId, ChannelUse, GameId, GameTableId, MessageId, UserId, WorkspaceId};
use yapp_protocol::game_seats::{
    GameSeatDto, GameSeatResponse, SeatGameDto, SetGamesRequest, TakeGameSeatRequest,
};
use yapp_protocol::http::{ErrorCode, ListWorkspacesResponse};

use super::inside::Place;
use super::{GameNow, GameWindow};
use crate::api::ApiError;
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::{ClientError, Result};
use crate::play_cards;

const SEAT: &str = "/v1/games/seat";

/// After a restart of the server everyone connects again, and says what they show: at a random
/// moment within this.
const SPREAD: Duration = Duration::from_secs(3);
/// Snapshots that come within this of the first are answered together: one comes for each
/// channel you gain, and taking a seat is limited in how often.
const TOGETHER: Duration = Duration::from_millis(250);
/// Waits before asking again when no answer came, doubling up to the longest.
const AGAIN_FIRST: Duration = Duration::from_millis(500);
const AGAIN_LONGEST: Duration = Duration::from_secs(60);
/// How often in a row a request may be overtaken before it counts as refused.
const OVERTAKEN_MOST: u32 = 5;

/// A game, and the channel it's shown in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GamePlace {
    pub game: GameId,
    pub channel: ChannelId,
}

/// A game people play in a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameHere {
    pub game: SeatGameDto,
    /// In the order they sat down; you among them if you did, on any of your devices.
    pub players: Vec<UserId>,
}

/// Why the server doesn't show that you play in a channel. The game goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotShown {
    /// Only some roles may do this there.
    OnlySome(ChannelUse),
    /// You may not write there.
    MayNotWrite,
    TimedOut,
    /// The channel, or the game on the server, is gone.
    Gone,
    /// As many people play there as can.
    Full,
    /// There's no place at the table you were asked to: somebody was quicker, or it's over.
    NoPlace,
    TooFast {
        retry_after_s: u64,
    },
    /// The server didn't say, or nobody is connected to it.
    NoAnswer,
    /// Why, as the server says it.
    Other(String),
}

/// What this device asks of the server about its seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ask {
    Sit(GamePlace),
    GetUp,
}

/// The seat of yours the server has, as far as this device knows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Seat {
    #[default]
    None,
    /// Taken by this device.
    Here(GamePlace),
    /// You may have one this device doesn't know to be its own: another device of yours took
    /// it, or this one did before YAPP was closed or crashed, or with a request that got no
    /// answer. The server may carry that one out late, after all it was asked since.
    Unclear,
}

/// The table this device's seat is at: where the page of `game` may talk ([`super::table`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Seated {
    pub(super) game: GameId,
    pub(super) table: GameTableId,
    /// Which answer of the server's says so: a later one can let in who was turned away before.
    answer: u64,
}

/// The message whose Play led you to where you want to be seen playing
/// ([`crate::play_cards`]): the seat is asked for with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ByCard {
    message: MessageId,
    /// It gave you a place. From then on you're there whatever becomes of the message.
    sat: bool,
}

type PlaceAnswer = std::result::Result<PlaceGiven, NotShown>;

/// Play on `message`, pressed at another game: that one goes on until there's a place at
/// `place` ([`ClientHandle::ask_for_place`]).
struct First {
    place: GamePlace,
    message: MessageId,
    /// Dropped once something else is wanted.
    answer: oneshot::Sender<PlaceAnswer>,
}

/// The place you were given by [`ClientHandle::ask_for_place`], for
/// [`ClientHandle::begin_game_at`].
#[derive(Debug)]
pub struct PlaceGiven {
    pub place: GamePlace,
    /// It's open as one with a program, and closes before it begins there.
    afresh: bool,
    /// Which wish it became.
    wish: u64,
}

/// All that [`ask`] looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Situation {
    /// Where you want to be seen playing.
    shown: Option<GamePlace>,
    /// How it goes with that game.
    game: GameNow,
    /// You have your place already, and the game is on its way.
    early: bool,
    /// Nobody has touched this computer for a while.
    idle: bool,
    /// Connected, and told who plays.
    connected: bool,
    seat: Seat,
}

/// What to ask of the server now, if anything.
fn ask(now: Situation) -> Option<Ask> {
    if !now.connected {
        return None;
    }
    let playing = (now.game == GameNow::Open || now.early) && !now.idle;
    match (now.shown.filter(|_| playing), now.seat) {
        (Some(place), Seat::Here(seat)) if place == seat => None,
        (Some(place), _) => Some(Ask::Sit(place)),
        (None, Seat::None) => None,
        // A seat another device holds stays: the server sees to that.
        (None, Seat::Here(_) | Seat::Unclear) => Some(Ask::GetUp),
    }
}

/// Who plays where, and your part in it.
#[derive(Default)]
pub(crate) struct Seats {
    state: Mutex<State>,
    wake: Notify,
    seated: watch::Sender<Option<Seated>>,
    /// The game this device got up from only because nobody is at this computer.
    left_alone: watch::Sender<Option<GameId>>,
}

#[derive(Default)]
struct State {
    /// Whether the server has it.
    server: bool,
    /// The workspaces that turned it off.
    off: HashSet<WorkspaceId>,
    /// Told who plays on this connection.
    connected: bool,
    /// Everyone's seat, as the server's frames say.
    all: HashMap<UserId, GameSeatDto>,
    shown: Option<GamePlace>,
    /// The message that led there, if one did.
    card: Option<ByCard>,
    /// The place to ask for before all else, without leaving where you are.
    first: Option<First>,
    /// You got your place before the game there was open: it's kept while that opens.
    early: bool,
    /// How often that was said, by you or by a game that closed.
    wishes: u64,
    /// The game that closes to begin anew, while that's what you wished for last.
    anew: Option<GameId>,
    seat: Seat,
    /// Nobody has touched this computer for a while, or somebody has and the seat is being asked
    /// for: not any more once that failed.
    left_alone: bool,
    idle: bool,
    /// When this device last took a seat: what the frames say of an earlier one of yours is old.
    taken: Option<OffsetDateTime>,
    /// The last seat of yours the server ended: its answer to taking it may come later.
    ended: Option<OffsetDateTime>,
    /// What was asked and isn't answered yet: the next goes only after that.
    asking: Option<Ask>,
    /// How long to wait before the next one.
    wait: Option<Duration>,
    /// You don't want to be seen any more since the last request: that waits for nothing.
    hurry: bool,
    /// How many in a row got no answer.
    unanswered: u32,
    /// How many in a row were overtaken.
    overtaken: u32,
    /// A seat of yours was heard of while something was being asked.
    heard_meanwhile: bool,
    /// What the last answer that gave this device a seat said of its table, and where the seat
    /// was. How many such answers there were.
    table: Option<(GamePlace, Seated)>,
    answers: u64,
    /// An app's test says who plays, and there's no server.
    #[cfg(feature = "testing")]
    pretends: bool,
}

impl State {
    fn situation(&self, game: GameNow, idle: bool) -> Situation {
        Situation {
            shown: self.shown,
            game,
            early: self.early,
            idle,
            connected: self.connected,
            seat: self.seat,
        }
    }

    /// The table this device sits at, for as long as it's seen playing there. While the
    /// gateway's line is down too: the server holds the seat for a moment, and ends the table's
    /// line itself when it doesn't any more.
    fn seated(&self) -> Option<Seated> {
        // The page that closes to begin anew mustn't talk at the new table.
        let (place, seated) = self.table.filter(|_| self.anew.is_none())?;
        (self.shown == Some(place) && self.seat != Seat::None).then_some(seated)
    }

    /// The game whose seat is given up, or was, as nobody is at this computer: it's taken again
    /// by itself. Without the gateway nobody can say that this is why there's no table.
    fn left_alone(&self) -> Option<GameId> {
        let shown = self.shown.filter(|_| self.left_alone && self.connected);
        shown.map(|place| place.game)
    }

    /// Where you want to be seen playing from now on.
    fn wish(&mut self, place: Option<GamePlace>) {
        self.shown = place;
        self.card = None;
        self.first = None;
        self.early = false;
        self.wishes += 1;
        self.anew = None;
        self.overtaken = 0;
        self.hurry |= place.is_none();
        if place.is_some() {
            self.somebody_waits();
        }
    }

    /// Not for as long as the server was in trouble before.
    fn somebody_waits(&mut self) {
        if self.unanswered > 0 {
            self.unanswered = 0;
            self.wait = Some(AGAIN_FIRST);
        }
    }

    /// The same, led there by Play on `card` if there's one.
    fn wish_by(&mut self, place: GamePlace, card: Option<MessageId>) {
        self.wish(Some(place));
        self.card = card.map(|message| ByCard {
            message,
            sat: false,
        });
        // You're at that game already, and maybe at another table.
        if card.is_some() && self.seat == Seat::Here(place) {
            self.seat = Seat::Unclear;
        }
    }

    /// What `seat` of yours, heard of while nothing is being asked, says about this device's.
    /// `open`: the game you want to be seen at is.
    fn heard_of_yours(&mut self, seat: &GameSeatDto, open: bool) {
        let place = place_of(seat);
        // Older than the one this device has: the frames are behind.
        let old = self.taken.is_some_and(|taken| seat.since <= taken);
        let known = self.shown == Some(place) && self.seat != Seat::None;
        if old || known {
            return;
        }
        if open && self.shown != Some(place) {
            self.shown = None;
        }
        // Another device's, or one this device asked for once and doesn't want any more.
        self.seat = Seat::Unclear;
    }

    /// After each one the server is told again what this device shows: it doesn't say which
    /// device holds your seat, and one from before a crash would stay for as long as YAPP is
    /// open. Where there's no seat of yours, none on its way and none wanted, nothing is asked.
    fn snapshot(&mut self, me: UserId, seats: Vec<GameSeatDto>, open: bool) {
        let first = !std::mem::replace(&mut self.connected, true);
        self.ended = None;
        let known = self.all.get(&me).map(|s| s.since);
        self.all = seats.into_iter().map(|s| (s.user_id, s)).collect();
        let mine = self.all.get(&me).cloned();
        if self.asking.is_some() {
            self.heard_meanwhile |= mine.is_some_and(|s| Some(s.since) != known);
            return;
        }
        let nothing = mine.is_none() && self.seat == Seat::None && self.shown.is_none();
        if nothing {
            return;
        }
        if let Some(seat) = mine.filter(|s| Some(s.since) > self.taken) {
            self.taken = None;
            self.heard_of_yours(&seat, open);
        }
        self.seat = Seat::Unclear;
        self.wait = Some(match first {
            true => SPREAD.mul_f32(fastrand::f32()),
            false => TOGETHER,
        });
    }

    fn joined(&mut self, me: UserId, seat: GameSeatDto, open: bool) {
        if seat.user_id == me {
            match self.asking {
                None => self.heard_of_yours(&seat, open),
                Some(_) => self.heard_meanwhile = true,
            }
        }
        self.all.insert(seat.user_id, seat);
    }

    fn left(&mut self, me: UserId, user: UserId, channel: ChannelId) {
        let there = (self.all.get(&user)).is_some_and(|s| s.channel_id == channel);
        // From a channel they moved away from, the seat they have now stays.
        let Some(seat) = there.then(|| self.all.remove(&user)).flatten() else {
            return;
        };
        if user != me {
            return;
        }
        self.ended = Some(seat.since);
        // The server took you out: the game is only yours from here on.
        if self.asking.is_none() && self.taken == Some(seat.since) && self.seat != Seat::None {
            self.seat = Seat::None;
            self.shown = None;
        }
    }

    /// Whether the seat this device took last is at `place`, and still there.
    fn holds(&self, me: UserId, place: GamePlace) -> bool {
        let seat = self.all.get(&me);
        seat.is_some_and(|s| place_of(s) == place && Some(s.since) == self.taken)
    }

    /// The answer to asking for a seat at `place`: why you aren't shown there, if you still
    /// want to be.
    fn sat(
        &mut self,
        me: UserId,
        place: GamePlace,
        answer: std::result::Result<GameSeatDto, ApiError>,
    ) -> Option<NotShown> {
        let heard_meanwhile = std::mem::take(&mut self.heard_meanwhile);
        let refused = match answer {
            Ok(seat) => {
                (self.unanswered, self.overtaken) = (0, 0);
                self.seat = Seat::Here(place);
                self.taken = Some(seat.since);
                self.answers += 1;
                self.table = seat.table.map(|table| {
                    let (game, answer) = (place.game, self.answers);
                    let seated = Seated {
                        game,
                        table,
                        answer,
                    };
                    (place, seated)
                });
                // While this was on its way another device sat down, or it ended again.
                let newer = (self.all.get(&me)).is_some_and(|s| s.since > seat.since);
                if newer || self.ended == Some(seat.since) {
                    self.shown = None;
                    self.seat = if newer { Seat::Unclear } else { Seat::None };
                }
                return None;
            }
            Err(e) if !e.is_refusal() || self.may_be_overtaken_again(&e) => {
                self.overtaken += u32::from(overtaken(&e));
                self.no_answer();
                self.seat = Seat::Unclear;
                // Somebody's back, and that alone doesn't bring the seat back.
                self.left_alone &= self.idle;
                // Another device of yours that sat down meanwhile keeps its seat.
                let newer = self.all.get(&me).filter(|_| heard_meanwhile).cloned();
                if let Some(seat) = newer {
                    self.heard_of_yours(&seat, true);
                }
                return None;
            }
            // Said again too often: the seat is there all the same.
            Err(e) if too_often(&e) && self.holds(me, place) => {
                self.unanswered = 0;
                self.seat = Seat::Here(place);
                return None;
            }
            Err(e) => e,
        };
        (self.unanswered, self.overtaken) = (0, 0);
        if heard_meanwhile || overtaken(&refused) {
            self.seat = Seat::Unclear;
        }
        // Wanted somewhere else, or not at all, by now.
        if self.shown != Some(place) {
            return None;
        }
        self.shown = None;
        Some(NotShown::from(refused))
    }

    /// The answer to Play on `message`, at `place`; `Ok(None)`: there's no place to have.
    /// Returns what [`Self::sat`] does.
    fn sat_by(
        &mut self,
        me: UserId,
        place: GamePlace,
        message: MessageId,
        answer: std::result::Result<Option<GameSeatDto>, ApiError>,
    ) -> Option<NotShown> {
        // What you want by now, if it's still this.
        let card = self.card.filter(|card| card.message == message);
        let card = card.filter(|_| self.shown == Some(place));
        let sat = card.is_some_and(|card| card.sat);
        let none = match answer {
            Ok(Some(seat)) => {
                if let Some(card) = &mut self.card {
                    card.sat |= card.message == message;
                }
                return self.sat(me, place, Ok(seat));
            }
            Ok(None) => NotShown::NoPlace,
            // The message was deleted: whoever sat there plays on.
            Err(e) if sat && code(&e) == Some(&ErrorCode::NotFound) => NotShown::Gone,
            // The seat is there all the same, at the table it was.
            Err(e) if card.is_some() && !sat && too_often(&e) && self.holds(me, place) => {
                NotShown::from(e)
            }
            Err(e) => return self.sat(me, place, Err(e)),
        };
        (self.unanswered, self.overtaken) = (0, 0);
        let heard_meanwhile = std::mem::take(&mut self.heard_meanwhile);
        self.seat = Seat::Unclear;
        // Something else is wanted by now, and is asked for next.
        card?;
        self.card = None;
        if sat {
            // Asked for as any other seat is, from here on, unless you sat down on another
            // device meanwhile.
            let newer = self.all.get(&me).filter(|_| heard_meanwhile).cloned();
            if let Some(seat) = newer {
                self.heard_of_yours(&seat, true);
            }
            return None;
        }
        match self.holds(me, place) && !heard_meanwhile {
            true => self.seat = Seat::Here(place),
            false => self.shown = None,
        }
        Some(none)
    }

    /// The answer to asking for a place first ([`First`]). Only with one do you leave where you
    /// are. `afresh`: the game there is open, and has to begin anew.
    fn placed(
        &mut self,
        me: UserId,
        place: GamePlace,
        message: MessageId,
        afresh: bool,
        answer: std::result::Result<Option<GameSeatDto>, ApiError>,
    ) {
        let first = self.first.take_if(|first| first.message == message);
        let Some(first) = first else {
            // Something else is wanted by now, and is asked for next.
            self.heard_meanwhile = false;
            self.seat = Seat::Unclear;
            return;
        };
        let why = match answer {
            Ok(Some(seat)) => {
                self.wish(Some(place));
                self.card = Some(ByCard { message, sat: true });
                self.early = true;
                self.anew = afresh.then_some(place.game);
                self.sat(me, place, Ok(seat));
                let given = PlaceGiven {
                    place,
                    afresh,
                    wish: self.wishes,
                };
                // It ended again already, or nobody waits for it any more.
                if self.shown.is_none() || first.answer.send(Ok(given)).is_err() {
                    self.wish(None);
                }
                return;
            }
            Ok(None) => NotShown::NoPlace,
            Err(e) if e.is_refusal() && !overtaken(&e) => NotShown::from(e),
            // It may have given you the place all the same: where you are is said again.
            Err(_) => {
                self.no_answer();
                self.seat = Seat::Unclear;
                NotShown::NoAnswer
            }
        };
        let newer = self.all.get(&me).cloned();
        if std::mem::take(&mut self.heard_meanwhile)
            && let Some(seat) = newer
        {
            self.heard_of_yours(&seat, true);
        }
        // The server took you out where you were, meanwhile.
        if self.ended.is_some() && self.ended == self.taken && self.seat != Seat::Unclear {
            (self.seat, self.shown) = (Seat::None, None);
        }
        let _ = first.answer.send(Err(why));
    }

    /// Whether `e` says that a request was overtaken, and it's worth another one.
    fn may_be_overtaken_again(&self, e: &ApiError) -> bool {
        overtaken(e) && self.overtaken + 1 < OVERTAKEN_MOST
    }

    fn got_up(&mut self, answer: std::result::Result<(), ApiError>) {
        match answer {
            Err(e) if !e.is_refusal() => self.no_answer(),
            _ => {
                self.unanswered = 0;
                // One heard of meanwhile may be from after this was carried out.
                let again = std::mem::take(&mut self.heard_meanwhile);
                self.seat = if again { Seat::Unclear } else { Seat::None };
            }
        }
    }

    /// From here on it's made up: a real server, if there's one, isn't asked for any of it.
    #[cfg(feature = "testing")]
    fn pretended(&mut self) {
        self.connected = false;
        self.pretends = true;
        self.seat = Seat::None;
    }

    fn no_answer(&mut self) {
        let longer = AGAIN_FIRST.saturating_mul(1 << self.unanswered.min(8));
        self.wait = Some(longer.min(AGAIN_LONGEST));
        self.unanswered += 1;
    }
}

fn place_of(seat: &GameSeatDto) -> GamePlace {
    GamePlace {
        game: seat.game.id,
        channel: seat.channel_id,
    }
}

fn code(e: &ApiError) -> Option<&ErrorCode> {
    match e {
        ApiError::Status { code, .. } => Some(code),
        _ => None,
    }
}

/// Whether something came in between: you sat down on another device since asking, or the
/// server lost the connection before this device noticed. Nobody has to hear of it, unless it
/// goes on. A forum is refused the same way, and never asked for.
fn overtaken(e: &ApiError) -> bool {
    code(e) == Some(&ErrorCode::InvalidRequest)
}

fn too_often(e: &ApiError) -> bool {
    code(e) == Some(&ErrorCode::RateLimited)
}

impl From<ApiError> for NotShown {
    fn from(e: ApiError) -> NotShown {
        let ApiError::Status {
            code,
            message,
            retry_after_s,
            ..
        } = e
        else {
            return NotShown::Other(e.to_string());
        };
        match code {
            ErrorCode::Forbidden => {
                let limited = ChannelUse::ALL.into_iter().find(|u| u.refusal() == message);
                match limited {
                    Some(what) => NotShown::OnlySome(what),
                    // Its own words say which switch is off; "forbidden" alone says nothing.
                    None if message.contains(' ') => NotShown::Other(message),
                    None => NotShown::MayNotWrite,
                }
            }
            ErrorCode::NotFound => NotShown::Gone,
            ErrorCode::TimedOut => NotShown::TimedOut,
            ErrorCode::Conflict => NotShown::Full,
            ErrorCode::RateLimited => NotShown::TooFast {
                retry_after_s: retry_after_s.unwrap_or(60),
            },
            _ => NotShown::Other(message),
        }
    }
}

impl Seats {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Something [`ask`] looks at changed.
    pub(crate) fn look_again(&self) {
        {
            let mut state = self.lock();
            if matches!(state.seat, Seat::Here(_)) || state.shown.is_none() {
                state.left_alone &= state.idle;
            }
            self.left_alone.send_if_modified(|left| {
                let now = state.left_alone();
                std::mem::replace(left, now) != now
            });
            let now = state.seated();
            self.seated.send_if_modified(|seated| {
                let before = std::mem::replace(seated, now);
                before != now
            });
        }
        self.wake.notify_one();
    }

    /// Which table this device sits at, from now on.
    pub(super) fn seated(&self) -> watch::Receiver<Option<Seated>> {
        self.seated.subscribe()
    }

    /// The game this device got up from only because nobody is at this computer.
    pub(super) fn left_alone(&self) -> watch::Receiver<Option<GameId>> {
        self.left_alone.subscribe()
    }

    /// Whether this device has a seat at `game`, as the server's last answer says.
    pub(super) fn sits_at(&self, game: GameId) -> bool {
        matches!(self.lock().seat, Seat::Here(place) if place.game == game)
    }

    /// Whether somebody is at this computer changed. Whoever is away isn't seen playing.
    pub(crate) fn idle_is(&self, idle: bool) {
        {
            let mut state = self.lock();
            state.idle = idle;
            state.left_alone |= idle;
        }
        self.look_again();
    }

    /// The server said whether it has it, on connecting.
    pub(crate) fn server_has(&self, has: bool) {
        self.lock().server = has;
    }

    /// Take what the workspace list says.
    pub(crate) fn take_directory(&self, dir: &ListWorkspacesResponse) {
        let off = dir.workspaces.iter().filter(|w| w.games_off);
        self.lock().off = off.map(|w| w.id).collect();
    }

    /// Off the gateway nobody is known to play. Returns whether anyone was.
    pub(crate) fn forget(&self) -> bool {
        let mut state = self.lock();
        state.connected = false;
        if let Some(first) = state.first.take() {
            let _ = first.answer.send(Err(NotShown::NoAnswer));
        }
        #[cfg(feature = "testing")]
        {
            state.pretends = false;
        }
        let anyone = !state.all.is_empty();
        state.all.clear();
        self.left_alone.send_replace(None);
        anyone
    }

    /// Everyone's seats, as `game.snapshot`, `game.joined` and `game.left` say.
    pub(crate) fn hear(sh: &Shared, heard: Heard) {
        let open = shown_now(sh) == GameNow::Open;
        let me = sh.user.id;
        {
            let mut state = sh.game_seats.lock();
            match heard {
                Heard::Snapshot(seats) => state.snapshot(me, seats, open),
                Heard::Joined(seat) => state.joined(me, seat, open),
                Heard::Left(user, channel) => state.left(me, user, channel),
            }
        }
        changed(sh);
    }

    /// How it goes with `game` changed: closed, it isn't shown anywhere any more.
    pub(super) fn game_is(&self, game: GameId, now: GameNow) {
        let mut state = self.lock();
        // The one that closes to begin anew says nothing about the place it begins at.
        if state.shown.is_some_and(|p| p.game == game) && state.anew != Some(game) {
            match now {
                GameNow::Closed => {
                    // Play that was pressed somewhere else meanwhile still counts.
                    let first = state.first.take();
                    state.wish(None);
                    state.first = first;
                }
                GameNow::Stopped(_) => (state.hurry, state.early) = (true, false),
                GameNow::Open => state.early = false,
                GameNow::Fetching | GameNow::Opening => {}
            }
        }
        drop(state);
        self.look_again();
    }

    fn show(&self, place: Option<GamePlace>) {
        self.lock().wish(place);
    }

    /// Show `place`, led there by Play on `card` if there's one.
    fn show_by(&self, place: GamePlace, card: Option<MessageId>) {
        self.lock().wish_by(place, card);
    }

    /// `game` closes, to be shown once it begins anew. Returns which wish this was
    /// ([`Self::show_after`]).
    fn show_anew(&self, game: GameId) -> u64 {
        let mut state = self.lock();
        state.wish(None);
        state.anew = Some(game);
        state.wishes
    }

    /// Ask for a place at `place` with Play on `message`, before you leave where you are.
    fn ask_first(&self, place: GamePlace, message: MessageId) -> oneshot::Receiver<PlaceAnswer> {
        let (answer, answered) = oneshot::channel();
        let mut state = self.lock();
        if !state.connected {
            let _ = answer.send(Err(NotShown::NoAnswer));
            return answered;
        }
        state.somebody_waits();
        state.first = Some(First {
            place,
            message,
            answer,
        });
        answered
    }

    /// The game that began anew has closed: from here on it's the one that opens at its place.
    /// Not if something else was wished for since `wish`.
    fn begins(&self, wish: u64) -> bool {
        let mut state = self.lock();
        let still = state.wishes == wish;
        if still {
            state.anew = None;
        }
        still
    }

    /// Whether `game` closes to begin anew.
    pub(super) fn is_anew(&self, game: GameId) -> bool {
        self.lock().anew == Some(game)
    }

    /// Where you want to be seen playing.
    pub(super) fn shown(&self) -> Option<GamePlace> {
        self.lock().shown
    }

    /// `game` isn't to begin anew any more, if it was.
    pub(super) fn not_anew(&self, game: GameId) {
        let mut state = self.lock();
        if state.anew == Some(game) {
            state.wish(None);
        }
    }

    /// [`Self::show_by`], unless something else was wished for since `wish`. Whether it does.
    fn show_after(&self, wish: u64, place: GamePlace, card: Option<MessageId>) -> bool {
        let mut state = self.lock();
        let still = state.wishes == wish;
        if still {
            state.wish_by(place, card);
        }
        still
    }
}

/// What came of [`ClientHandle::ask_for_place`].
pub type PlaceAsked = std::result::Result<Option<PlaceGiven>, NotShown>;

/// What the server said about seats.
pub(crate) enum Heard {
    Snapshot(Vec<GameSeatDto>),
    Joined(GameSeatDto),
    Left(UserId, ChannelId),
}

fn changed(sh: &Shared) {
    sh.game_seats.look_again();
    let _ = sh.events.send(ClientEvent::GameSeatsChanged);
}

/// How it goes with the game you want to be seen at.
fn shown_now(sh: &Shared) -> GameNow {
    let shown = sh.game_seats.lock().shown;
    let held = sh.games.lock();
    let playing = shown.and_then(|p| held.plays.get(&p.game));
    playing.map(|p| p.now).unwrap_or_default()
}

fn is_open_with_a_program(sh: &Shared, game: GameId) -> bool {
    let held = sh.games.lock();
    (held.plays.get(&game)).is_some_and(|p| p.has_program && p.now.is_on())
}

/// Keeps the server in step with what [`ask`] says, one request after the other.
pub(crate) async fn run(sh: Arc<Shared>) {
    loop {
        tokio::select! {
            () = step(&sh) => {}
            () = sh.cancel.cancelled() => return,
        }
    }
}

/// Wait for as long as [`State::wait`] says: no longer than what comes meanwhile says, and no
/// more once you don't want to be seen.
async fn pause(sh: &Shared) {
    let mut until: Option<Instant> = None;
    loop {
        let (now, idle) = (shown_now(sh), sh.presence.idle());
        {
            let mut state = sh.game_seats.lock();
            if let Some(wait) = state.wait.take() {
                let then = Instant::now() + wait;
                until = Some(until.map_or(then, |until| until.min(then)));
            }
            if state.hurry && ask(state.situation(now, idle)) == Some(Ask::GetUp) {
                return;
            }
        }
        let Some(until) = until else {
            return;
        };
        tokio::select! {
            () = tokio::time::sleep_until(until) => return,
            () = sh.game_seats.wake.notified() => {}
        }
    }
}

async fn step(sh: &Shared) {
    pause(sh).await;
    let (now, idle) = (shown_now(sh), sh.presence.idle());
    let (next, by) = {
        let mut state = sh.game_seats.lock();
        let first = state.first.as_ref().filter(|_| state.connected);
        let first = first.map(|first| (first.place, first.message));
        let by = match first {
            Some((_, message)) => Some((message, true)),
            None => state.card.map(|card| (card.message, false)),
        };
        let next = match first {
            Some((place, _)) => Some(Ask::Sit(place)),
            None => ask(state.situation(now, idle)),
        };
        state.asking = next;
        state.hurry = false;
        (next, by)
    };
    let why = match next {
        None => return sh.game_seats.wake.notified().await,
        Some(Ask::Sit(place)) if let Some((message, first)) = by => {
            sit_by(sh, place, message, first).await
        }
        Some(Ask::Sit(place)) => {
            let req = TakeGameSeatRequest {
                channel_id: place.channel,
                game_id: place.game,
                table: None,
            };
            let answer = sh.api.ask_json(Method::PUT, SEAT, &req).await;
            let answer = answer.map(|r: GameSeatResponse| r.seat);
            let mut state = sh.game_seats.lock();
            state.asking = None;
            let why = state.sat(sh.user.id, place, answer);
            // Play was pressed there meanwhile, on a message.
            if state.card.is_some() && state.seat == Seat::Here(place) {
                state.seat = Seat::Unclear;
            }
            why.map(|why| (place, why))
        }
        Some(Ask::GetUp) => {
            let answer = sh.api.send(Method::DELETE, SEAT).await;
            let mut state = sh.game_seats.lock();
            state.asking = None;
            state.got_up(answer);
            None
        }
    };
    changed(sh);
    if let Some((place, why)) = why {
        let _ = sh.events.send(ClientEvent::GameNotShown { place, why });
    }
}

/// Ask for the seat at `place` with Play on `message`; `first`: before you leave where you are.
async fn sit_by(
    sh: &Shared,
    place: GamePlace,
    message: MessageId,
    first: bool,
) -> Option<(GamePlace, NotShown)> {
    let (seat, answer) = match play_cards::press(sh, place.channel, message).await {
        Ok(answer) => (Ok(answer.seat.clone()), Some(answer)),
        Err(e) => (Err(e), None),
    };
    let why = if first {
        let afresh = is_open_with_a_program(sh, place.game);
        let mut state = sh.game_seats.lock();
        state.asking = None;
        state.placed(sh.user.id, place, message, afresh, seat);
        None
    } else {
        let mut state = sh.game_seats.lock();
        state.asking = None;
        let why = state.sat_by(sh.user.id, place, message, seat);
        // Another one was pressed there meanwhile.
        let other = state.card.is_some_and(|card| card.message != message);
        if other && state.seat == Seat::Here(place) {
            state.seat = Seat::Unclear;
        }
        why
    };
    if let Some(answer) = answer {
        play_cards::answered(sh, place.channel, message, answer).await;
    }
    why.map(|why| (place, why))
}

impl ClientHandle {
    /// Whether the server shows who plays in a channel (`games.together.v1`): offer it only
    /// then.
    pub fn server_has_games_together(&self) -> bool {
        self.shared.game_seats.lock().server
    }

    /// Whether people play together in `workspace`'s channels: not where it turned that off.
    pub fn games_on_in(&self, workspace: WorkspaceId) -> bool {
        !self.shared.game_seats.lock().off.contains(&workspace)
    }

    /// The games people play in `channel`, the first to start first; without people you've
    /// blocked. Empty while not connected. [`ClientEvent::GameSeatsChanged`] says when it
    /// changes.
    pub fn games_played_in(&self, channel: ChannelId) -> Vec<GameHere> {
        let mut seats: Vec<GameSeatDto> = {
            let state = self.shared.game_seats.lock();
            let there = state.all.values().filter(|s| s.channel_id == channel);
            there.cloned().collect()
        };
        seats.retain(|s| !self.shared.blocks.contains(s.user_id));
        seats.sort_by_key(|s| (s.since, s.user_id));
        let mut games: Vec<GameHere> = Vec::new();
        for seat in seats {
            match games.iter_mut().find(|g| g.game.id == seat.game.id) {
                Some(game) => game.players.push(seat.user_id),
                None => games.push(GameHere {
                    game: seat.game,
                    players: vec![seat.user_id],
                }),
            }
        }
        games
    }

    /// Everyone's seats in `channel`. `None`: not connected, so nobody is known to play.
    pub(crate) fn seats_in(&self, channel: ChannelId) -> Option<Vec<GameSeatDto>> {
        let state = self.shared.game_seats.lock();
        let known = state.connected;
        #[cfg(feature = "testing")]
        let known = known || state.pretends;
        let there = state.all.values().filter(|s| s.channel_id == channel);
        known.then(|| there.cloned().collect())
    }

    /// What `user` plays, in a channel you read; not for people you've blocked.
    pub fn game_of(&self, user: UserId) -> Option<GameSeatDto> {
        let seat = self.shared.game_seats.lock().all.get(&user).cloned();
        seat.filter(|_| !self.shared.blocks.contains(user))
    }

    /// Whether you're seen playing by what another of your devices does. Not while this one
    /// gives its seat up, which the server says a moment later.
    pub fn plays_on_another_device(&self) -> bool {
        let state = self.shared.game_seats.lock();
        let yours = state.all.get(&self.shared.user.id);
        let own = match state.asking {
            Some(Ask::Sit(_)) => true,
            Some(Ask::GetUp) => matches!(state.seat, Seat::Here(_)),
            None => false,
        };
        !own && yours.is_some_and(|seat| state.taken != Some(seat.since))
    }

    /// The game this device plays, or is about to, where others see it, and that channel.
    /// Still there once it stopped by itself, until [`Self::keep_game_to_yourself`].
    pub fn shown_game(&self) -> Option<GamePlace> {
        self.shared.game_seats.lock().shown
    }

    /// The message whose Play this device follows ([`Self::begin_game_by_card`],
    /// [`Self::ask_for_place`]), until you have a place and the game is open.
    pub fn play_pressed_on(&self) -> Option<MessageId> {
        let state = self.shared.game_seats.lock();
        if let Some(first) = &state.first {
            return Some(first.message);
        }
        let on_its_way = |card: &ByCard| (!card.sat || state.early) && state.shown.is_some();
        let card = state.card.filter(on_its_way);
        card.map(|card| card.message)
    }

    /// Whether a game is open here that's shown in a channel: its seat is given up while nobody
    /// is at this computer, and taken again once somebody is.
    pub fn seat_goes_while_away(&self) -> bool {
        shown_now(&self.shared) == GameNow::Open
    }

    /// Play `place`'s game as [`Self::play_game`] does, and have those who read its channel see
    /// it once it's open. One game is shown at a time: another one stays open, only yours. If
    /// the server refuses, [`ClientEvent::GameNotShown`] says why. As with [`Self::play_game`],
    /// the last call is what counts, whichever is awaited first. A game that has a program and is
    /// open, but not seen in that channel, closes first and starts afresh.
    pub fn play_game_in(
        &self,
        place: GamePlace,
        window: GameWindow,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        self.begin_game(place.game, Some(place.channel), None, window)
    }

    /// Play `game` where the readers of `seen_in` see it ([`Self::play_game_in`]), or else by
    /// yourself ([`Self::play_game`]); in `inside` of the app if there's a place for it, as with
    /// [`Self::play_game_inside`].
    pub fn begin_game(
        &self,
        game: GameId,
        seen_in: Option<ChannelId>,
        inside: Option<Place>,
        window: GameWindow,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        self.begin(game, seen_in, None, inside, window)
    }

    /// Play `place`'s game there as [`Self::begin_game`] does, at the table that Play on
    /// `message` gives a place at. If there's none, [`ClientEvent::GameNotShown`] says
    /// [`NotShown::NoPlace`], and the card shows why. If that would cost you another game,
    /// [`Self::ask_for_place`] comes first.
    pub fn begin_game_by_card(
        &self,
        place: GamePlace,
        message: MessageId,
        inside: Option<Place>,
        window: GameWindow,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let GamePlace { game, channel } = place;
        self.begin(game, Some(channel), Some(message), inside, window)
    }

    /// Play on `message` at `place` while you're at a game that this would take you from, or
    /// close: ask for the place first. `None`: there's nothing to lose, so
    /// [`Self::begin_game_by_card`] does. What it gives back is the place, for
    /// [`Self::begin_game_at`], or why there's none: then all is as it was. `Ok(None)`: you
    /// wanted something else meanwhile.
    pub fn ask_for_place(
        &self,
        place: GamePlace,
        message: MessageId,
        window: &GameWindow,
    ) -> Result<Option<impl Future<Output = PlaceAsked> + Send + use<>>> {
        let there = self.shown_game().filter(|there| *there != place);
        let leaves = there.is_some_and(|there| self.game_now(there.game).is_on());
        if !leaves && !self.starts_afresh_at(place) {
            return Ok(None);
        }
        if window.may_open.web_views().is_none() {
            return Err(ClientError::GamesOff);
        }
        if !self.server_has_play_cards() {
            return Err(ClientError::ServerOutdated);
        }
        self.ready_to_show(place.game)?;
        let answered = self.shared.game_seats.ask_first(place, message);
        changed(&self.shared);
        Ok(Some(async move { answered.await.ok().transpose() }))
    }

    /// Play the game at the place you were `given`, in `inside` of the app if there's a place
    /// for it.
    pub fn begin_game_at(
        &self,
        given: PlaceGiven,
        inside: Option<Place>,
        window: GameWindow,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let client = self.clone();
        async move {
            let game = given.place.game;
            if given.afresh {
                client.shared.games.close(|id| *id == game).await;
            }
            if !client.shared.game_seats.begins(given.wish) {
                return Ok(());
            }
            changed(&client.shared);
            let playing = client.open_game(game, window, inside);
            if playing.is_err() {
                client.hide_game(game);
            }
            playing
        }
    }

    fn begin(
        &self,
        game: GameId,
        seen_in: Option<ChannelId>,
        card: Option<MessageId>,
        inside: Option<Place>,
        window: GameWindow,
    ) -> impl Future<Output = Result<()>> + Send + use<> {
        let place = seen_in.map(|channel| GamePlace { game, channel });
        let afresh = place.filter(|place| self.starts_afresh_at(*place));
        let opens = afresh.is_some() || !self.game_now(game).is_on();
        let ready = match place {
            // Before anything closes to begin anew.
            _ if opens && window.may_open.web_views().is_none() => Err(ClientError::GamesOff),
            Some(_) if card.is_some() && !self.server_has_play_cards() => {
                Err(ClientError::ServerOutdated)
            }
            Some(_) => self.ready_to_show(game),
            None => Ok(()),
        };
        let mut wish = 0;
        match place {
            Some(place) if ready.is_ok() => {
                match afresh {
                    Some(_) => wish = self.shared.game_seats.show_anew(game),
                    None => self.shared.game_seats.show_by(place, card),
                }
                changed(&self.shared);
            }
            None if ready.is_ok() => self.hide_game(game),
            _ => {}
        }
        let client = self.clone();
        async move {
            ready?;
            if let Some(place) = afresh {
                client.shared.games.close(|id| *id == game).await;
                if !client.shared.game_seats.show_after(wish, place, card) {
                    return Ok(());
                }
                changed(&client.shared);
            }
            let playing = client.open_game(game, window, inside);
            if playing.is_err() && place.is_some() {
                client.hide_game(game);
            }
            playing
        }
    }

    fn ready_to_show(&self, game: GameId) -> Result<()> {
        if !self.server_has_games_together() {
            return Err(ClientError::ServerOutdated);
        }
        // Taking the seat goes out by itself later, so it's refused here.
        if self.shared.api.trying_out().is_on() {
            return Err(crate::trying_out::refusal());
        }
        let there = self.game_now(game).is_on() || self.games().iter().any(|g| g.id == game);
        there.then_some(()).ok_or(ClientError::NotFound)
    }

    /// Nobody sees any more that you play `game`, if they did.
    pub(super) fn hide_game(&self, game: GameId) {
        if self.shown_game().is_some_and(|p| p.game == game) {
            self.keep_game_to_yourself();
        }
    }

    /// Nobody sees any more that you play: your game goes on.
    pub fn keep_game_to_yourself(&self) {
        self.shared.game_seats.show(None);
        changed(&self.shared);
    }

    /// Turn playing together on or off in `workspace`'s channels, for whoever may change its
    /// settings. Off ends it there at once; everyone still plays by themselves.
    pub async fn set_games(&self, workspace: WorkspaceId, enabled: bool) -> Result<()> {
        let path = format!("/v1/workspaces/{workspace}/games");
        let req = SetGamesRequest { enabled };
        self.shared.api.send_json(Method::PUT, &path, &req).await?;
        self.refresh_workspaces().await
    }

    /// Pretend a server that shows who plays said that these people sit at games, and nobody
    /// else, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_game_seats(&self, seats: Vec<GameSeatDto>) {
        {
            let mut state = self.shared.game_seats.lock();
            state.server = true;
            state.pretended();
            state.all = seats.into_iter().map(|s| (s.user_id, s)).collect();
        }
        changed(&self.shared);
    }

    /// Pretend the connection is gone, and with it who plays.
    #[cfg(feature = "testing")]
    pub fn pretend_nobody_known(&self) {
        self.shared.game_seats.forget();
        changed(&self.shared);
    }

    /// Pretend the server said that someone sat down.
    #[cfg(feature = "testing")]
    pub fn pretend_game_joined(&self, seat: GameSeatDto) {
        Seats::hear(&self.shared, Heard::Joined(seat));
    }

    /// Pretend `workspace` turned playing together off, and no other did.
    #[cfg(feature = "testing")]
    pub fn pretend_games_off(&self, workspace: Option<WorkspaceId>) {
        self.shared.game_seats.lock().off = workspace.into_iter().collect();
    }

    /// Pretend you play `place`'s game there, or are about to, without a window.
    #[cfg(feature = "testing")]
    pub fn pretend_shown_game(&self, place: Option<GamePlace>) {
        {
            let mut state = self.shared.game_seats.lock();
            state.pretended();
            state.shown = place;
        }
        changed(&self.shared);
    }
}

#[cfg(test)]
mod tests;
