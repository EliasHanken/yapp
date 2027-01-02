//! Sitting down at a game in a channel (`games.together.v1`,
//! docs/plans/2026-12-25-play-together.md): who may, and keeping the hub's seats
//! ([`crate::hub`]) in step with that. The answer to "may they?" is one function here, asked
//! before someone sits, again once they do, whenever anything they may do has changed, and now and
//! then for every seat.

use std::collections::HashMap;
use std::time::Duration;

use sqlx::PgConnection;
use uuid::Uuid;
use yapp_domain::{
    ChannelId, ChannelMedium, ChannelUse, ChannelUses, GameId, GameLabel, SessionId, UserId,
};
use yapp_protocol::game_seats::{
    GameSeatDto, SeatGameDto, SetGameScoreRequest, TakeGameSeatRequest,
};
use yapp_protocol::games::GameKind;
use yapp_protocol::http::RateLimitKind;

use super::shipped;
use crate::app::AppState;
use crate::apps::live::installation_live;
use crate::authz;
use crate::blocks;
use crate::error::AppError;
use crate::hub::{GameSeatRefused, HeldGameSeat, WantedTable};
use crate::peace::Gate;
use crate::word_filter;

/// Whether the game whose program is app `$app` is paused in the community of channel `$channel`:
/// whoever runs that switched the app off there.
macro_rules! paused_in {
    ($app:literal, $channel:literal) => {
        concat!(
            "EXISTS (SELECT 1 FROM app_installations p JOIN channels pc \
             ON pc.workspace_id = p.workspace_id \
             WHERE NOT p.enabled AND p.app_id = ",
            $app,
            " AND pc.id = ",
            $channel,
            ")"
        )
    };
}

/// How long a seat is held after its device's last connection drops.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(30);

/// What the app that sits somebody down knows of.
#[derive(Debug, Clone, Copy)]
pub struct Knows {
    pub tables: bool,
    /// Without it a game that has a program isn't there for it ([`super::http::list`]).
    pub programs: bool,
}

/// `user` sits down from `session`, asked for in `turn`, leaving the seat they had. To be done
/// to its end, whether or not they still wait for the answer: once they sit, it's looked at
/// again.
pub async fn sit(
    state: &AppState,
    user: UserId,
    session: SessionId,
    turn: u64,
    req: TakeGameSeatRequest,
    knows: Knows,
) -> Result<GameSeatDto, AppError> {
    let wanted = match knows.tables {
        true => WantedTable::One(req.table),
        false => WantedTable::None,
    };
    state.limit(RateLimitKind::Games, user)?;
    let channel = req.channel_id;
    let mut conn = state.pool.acquire().await?;
    ensure_may_sit(&mut conn, user, channel).await?;
    let game = game(&mut conn, req.game_id, channel, knows.programs).await?;
    let hub = &state.hub;
    let seat = hub.sit_at_table(user, session, channel, game, turn, wanted);
    let seat = seat.map_err(refused)?;
    // What they may do can have changed since it was read, with the recheck that follows a
    // change done before there was a seat to end. So can the game have been paused.
    let still = match ensure_may_sit(&mut conn, user, channel).await {
        Ok(()) => ensure_goes_on(&mut conn, seat.game.id, channel).await,
        no => no,
    };
    if let Err(e) = still {
        let taken = HeldGameSeat {
            user,
            channel,
            game: seat.game.id,
            turn,
        };
        state.hub.end_held_games(&[taken]);
        return Err(e);
    }
    drop(conn);
    super::play_cards::sat_down(state, channel, seat.table).await;
    Ok(seat)
}

/// `user`'s game, on the device `session`, says how it goes. Everyone who reads the channel sees
/// it, so the word filter holds as for a message: what it stops leaves nothing there. Whether
/// they may be seen there at all is the seat's to say, which ends as soon as they may not.
pub async fn say_how_it_goes(
    state: &AppState,
    user: UserId,
    session: SessionId,
    req: SetGameScoreRequest,
) -> Result<(), AppError> {
    let hub = &state.hub;
    let seat = hub.held_game(user, session, req.game_id, req.table);
    let seat = seat.ok_or(AppError::NotFound)?;
    if let Some(score) = &req.score {
        let mut conn = state.pool.acquire().await?;
        let texts = [score.as_str()];
        let stopped = word_filter::screen(&mut conn, user, seat.channel, &texts, false).await;
        if let Err(e) = stopped {
            hub.say_how_it_goes(seat, None);
            return Err(e);
        }
    }
    let said = hub.say_how_it_goes(seat, req.score);
    said.then_some(()).ok_or(AppError::NotFound)
}

/// What `users` may do, or read, has changed: whoever may not sit where they do gets up now.
/// `users` may be a whole workspace: nothing is read for those without a seat, and what's read
/// for the others is read for all of them at once.
pub async fn recheck(state: &AppState, users: &[UserId]) {
    let seats = state.hub.at_games(users);
    let over = who_may_not(state, &seats).await.unwrap_or_else(|e| {
        // Failing closed: those we can't vouch for get up too. Not said who.
        tracing::warn!(error = %e, "looking again at seats at games failed");
        seats
    });
    state.hub.end_held_games(&over);
}

/// Hold every seat to what the database says now, for a change nobody told us of and a look
/// that never came to its end. A failed read changes nothing: the next one is soon
/// ([`crate::voice::rights::spawn_clock`]).
pub async fn read_all_again(state: &AppState) -> Result<(), AppError> {
    let seats = state.hub.all_at_games();
    let over = who_may_not(state, &seats).await?;
    let gone = whose_game_is_gone(state, &seats).await?;
    state.hub.end_held_games(&over);
    gone.end(state);
    Ok(())
}

/// An app was removed or switched off somewhere: whoever sits at a game that isn't played there
/// without it, or that's paused there with it, gets up now, and until then hears no names. A
/// failed read is made good by [`read_all_again`].
pub async fn leave_gone(state: &AppState) {
    super::players::recheck_names(state).await;
    match whose_game_is_gone(state, &state.hub.all_at_games()).await {
        Ok(gone) => gone.end(state),
        Err(e) => tracing::warn!(error = %e, "looking for seats at games that are gone failed"),
    }
}

/// Those of `seats` whose person may not sit there any more.
async fn who_may_not(
    state: &AppState,
    seats: &[HeldGameSeat],
) -> Result<Vec<HeldGameSeat>, AppError> {
    if seats.is_empty() {
        return Ok(Vec::new());
    }
    let who: Vec<_> = seats.iter().map(|s| (s.user, s.channel)).collect();
    let may = each_may_sit(&mut *state.pool.acquire().await?, &who).await?;
    let answers = seats.iter().zip(may);
    Ok(answers
        .filter(|(_, may)| may.is_err())
        .map(|(seat, _)| *seat)
        .collect())
}

/// Seats at games that aren't played where they are any more.
#[derive(Default)]
struct Gone {
    /// The game isn't on the server's list any more, or not for that channel.
    removed: Vec<HeldGameSeat>,
    /// It's paused there.
    paused: Vec<HeldGameSeat>,
}

impl Gone {
    /// Whoever sits there gets up, and is told if it's for a pause.
    fn end(self, state: &AppState) {
        state.hub.end_held_games(&self.removed);
        state.hub.end_paused_games(&self.paused);
    }
}

/// Those of `seats` whose game is gone from there.
async fn whose_game_is_gone(state: &AppState, seats: &[HeldGameSeat]) -> Result<Gone, AppError> {
    if seats.is_empty() {
        return Ok(Gone::default());
    }
    // One whose bot is official is played only where that was added and runs ([`shipped`]).
    const SQL: &str = concat!(
        "SELECT DISTINCT s.game_id, s.channel_id, ",
        paused_in!("g.app_id", "s.channel_id"),
        " AS paused \
         FROM unnest($1::uuid[], $2::uuid[]) AS s(game_id, channel_id) \
         JOIN games g ON g.id = s.game_id \
         LEFT JOIN apps a ON a.id = g.app_id AND a.official \
         WHERE a.id IS NULL OR EXISTS ( \
             SELECT 1 FROM app_installations i JOIN channels c ON c.workspace_id = i.workspace_id \
             WHERE i.app_id = a.id AND c.id = s.channel_id AND ",
        installation_live!(),
        ") OR ",
        paused_in!("g.app_id", "s.channel_id"),
    );
    let (games, channels): (Vec<_>, Vec<_>) = (seats
        .iter()
        .map(|s| (s.game.as_uuid(), s.channel.as_uuid())))
    .unzip();
    let there: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(SQL)
        .bind(games)
        .bind(channels)
        .fetch_all(&state.pool)
        .await?;
    let there = there
        .into_iter()
        .map(|(game, channel, paused)| ((game, channel), paused));
    let there: HashMap<_, _> = there.collect();
    let mut gone = Gone::default();
    for seat in seats {
        match there.get(&(seat.game.as_uuid(), seat.channel.as_uuid())) {
            None => gone.removed.push(*seat),
            Some(true) => gone.paused.push(*seat),
            Some(false) => {}
        }
    }
    Ok(gone)
}

/// A connection of `session`, which is signed in until `ends_at`, ended: if its device held
/// `user`'s seat and has no other connection, the seat ends after a moment unless it comes
/// back, or as soon as it can't.
pub fn device_gone(
    state: &AppState,
    user: UserId,
    session: SessionId,
    ends_at: time::OffsetDateTime,
) {
    let Some(drop_id) = state.hub.game_device_gone(user, session) else {
        return;
    };
    let hub = state.hub.clone();
    let left = Duration::try_from(ends_at - time::OffsetDateTime::now_utc()).unwrap_or_default();
    let grace = state.config.game_seat_grace.min(left);
    tokio::spawn(async move {
        tokio::time::sleep(grace).await;
        hub.expire_game_seat(drop_id);
    });
}

/// `user` may sit at a game in `channel` now ([`each_may_sit`]).
pub(super) async fn ensure_may_sit(
    conn: &mut PgConnection,
    user: UserId,
    channel: ChannelId,
) -> Result<(), AppError> {
    let answer = each_may_sit(conn, &[(user, channel)]).await?.pop();
    match answer.unwrap_or(Err(AppError::NotFound)) {
        Err(AppError::NotFound) => Err(authz::refusal(conn, user, channel).await),
        answer => answer,
    }
}

/// Whether each of `who` may sit at a game in that channel now, in their order: whoever may
/// write there, unless its community turned games off. Everyone who reads the channel sees
/// that they play, as with a message; it isn't one, so slow mode doesn't count. As many
/// queries for a whole community as for one person.
async fn each_may_sit(
    conn: &mut PgConnection,
    who: &[(UserId, ChannelId)],
) -> Result<Vec<Result<(), AppError>>, AppError> {
    let uses = authz::uses_of_each(conn, who).await?;
    let places = Place::of_each(conn, who).await?;
    let gates = Gate::of_each(conn, who).await?;
    let answers = uses.into_iter().zip(places).zip(gates);
    let answer = |((uses, place), gate): ((Option<ChannelUses>, Place), Gate)| {
        let uses = uses.ok_or(AppError::NotFound)?;
        if !uses.has(ChannelUse::Post) {
            return Err(AppError::LimitedHere(ChannelUse::Post));
        }
        place.ensure_open()?;
        gate.may_act()?;
        match place.blocked {
            true => Err(AppError::Forbidden),
            false => Ok(()),
        }
    };
    Ok(answers.map(answer).collect())
}

/// What a channel says about playing in it.
#[derive(sqlx::FromRow)]
struct Place {
    medium: Option<String>,
    /// The community's switch; a conversation has no community, and no switch.
    games: Option<bool>,
    /// It's a one-to-one conversation with a block in it.
    blocked: bool,
}

impl Place {
    /// The channel each of `who` is asked about, in their order.
    async fn of_each(
        conn: &mut PgConnection,
        who: &[(UserId, ChannelId)],
    ) -> Result<Vec<Place>, AppError> {
        const SQL: &str = concat!(
            "SELECT c.medium, w.games, coalesce(",
            blocks::blocks_direct_predicate!("s.user_id"),
            ", false) AS blocked \
             FROM unnest($1::uuid[], $2::uuid[]) WITH ORDINALITY AS s(user_id, channel_id, n) \
             LEFT JOIN channels c ON c.id = s.channel_id \
             LEFT JOIN workspaces w ON w.id = c.workspace_id ORDER BY s.n"
        );
        let (users, channels): (Vec<_>, Vec<_>) =
            (who.iter().map(|(u, c)| (u.as_uuid(), c.as_uuid()))).unzip();
        let places = sqlx::query_as(SQL).bind(users).bind(channels);
        Ok(places.fetch_all(conn).await?)
    }

    fn ensure_open(&self) -> Result<(), AppError> {
        let medium = self.medium.as_deref().ok_or(AppError::NotFound)?;
        if medium == ChannelMedium::Forum.as_str() {
            return Err(AppError::InvalidRequest(
                "a forum has no place to play in".into(),
            ));
        }
        match self.games {
            Some(false) => Err(AppError::GamesOff),
            _ => Ok(()),
        }
    }
}

/// `game` isn't paused in the community of `channel`.
pub(super) async fn ensure_goes_on(
    conn: &mut PgConnection,
    game: GameId,
    channel: ChannelId,
) -> Result<(), AppError> {
    const SQL: &str = concat!(
        "SELECT EXISTS (SELECT 1 FROM games g WHERE g.id = $1 AND ",
        paused_in!("g.app_id", "$2"),
        ")",
    );
    let paused: bool = sqlx::query_scalar(SQL)
        .bind(game.as_uuid())
        .bind(channel.as_uuid())
        .fetch_one(conn)
        .await?;
    match paused {
        true => Err(AppError::GamePaused),
        false => Ok(()),
    }
}

/// The game `id` to play in `channel`, as the server's own list has it for an app that
/// `knows_programs` or doesn't.
pub(super) async fn game(
    conn: &mut PgConnection,
    id: GameId,
    channel: ChannelId,
    knows_programs: bool,
) -> Result<SeatGameDto, AppError> {
    const SQL: &str = "SELECT g.name, g.places, a.id FROM games g \
         LEFT JOIN apps a ON a.id = g.app_id AND a.official \
         WHERE g.id = $1 AND ($2 OR g.app_id IS NULL)";
    let game: Option<(String, Option<i16>, Option<Uuid>)> = sqlx::query_as(SQL)
        .bind(id.as_uuid())
        .bind(knows_programs)
        .fetch_optional(&mut *conn)
        .await?;
    let (name, places, official) = game.ok_or(AppError::NotFound)?;
    ensure_goes_on(conn, id, channel).await?;
    if let Some(app) = official
        && !shipped::is_added(conn, app, channel).await?
    {
        return Err(AppError::NotFound);
    }
    let name = GameLabel::parse(&name)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("stored game: {e}")))?;
    Ok(SeatGameDto {
        id,
        name,
        kind: GameKind::Web,
        places: super::read_places(places)?,
    })
}

pub(super) fn refused(why: GameSeatRefused) -> AppError {
    match why {
        GameSeatRefused::NotConnected => {
            AppError::InvalidRequest("connect to the gateway before you play with others".into())
        }
        GameSeatRefused::Overtaken => {
            AppError::InvalidRequest("you got up, or sat down again, since asking for this".into())
        }
        GameSeatRefused::NoSuchTable => AppError::NotFound,
        GameSeatRefused::TableFull => AppError::Conflict("as many sit at this table as can"),
        GameSeatRefused::Full => AppError::Conflict("as many play in this channel as can"),
    }
}
