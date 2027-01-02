//! How it goes for you at a game, as its page says it with `yapp.score`
//! (docs/plans/2026-12-25-networked-games.md, `games.score.v1`): the newest of it goes to the
//! server while this device has a seat there ([`super::seats`]), and stands on your line in that
//! channel. A game you play by yourself says it to nobody, and what it said in one channel, or
//! at one table, is never said again at the next ([`Stay`]).
//!
//! [`next`] says what the server hasn't heard yet. What a game said in between is never sent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use reqwest::Method;
use tokio::sync::Notify;
use tokio::time::sleep;
use yapp_domain::{GameId, GameScore};
use yapp_protocol::game_seats::SetGameScoreRequest;
use yapp_protocol::http::ErrorCode;
use yapp_web_game::link::talk::Score;

use super::seats::{Seated, Stay};
use crate::api::ApiError;
use crate::engine::Shared;

const SCORE: &str = "/v1/games/seat/score";
/// The first goes at once, and the next no sooner than this: everybody who reads the channel
/// is told of each, and the server takes 40 a minute.
const APART: Duration = Duration::from_secs(2);
/// Waits after no answer, doubling up to the longest.
const AGAIN_LONGEST: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct Scores {
    state: Mutex<State>,
    wake: Notify,
}

#[derive(Default)]
struct State {
    /// Whether the server has it.
    server: bool,
    /// What each open game said last.
    said: HashMap<GameId, SaidThere>,
}

/// What a game said last, and where you were seen playing it then.
struct SaidThere {
    score: GameScore,
    /// None: nowhere.
    stay: Option<Stay>,
}

/// What the server was told last, and of which seat.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Told {
    seat: Seated,
    score: Option<GameScore>,
}

/// What to tell the server now, of the seat it's about.
fn next(seat: Option<Seated>, said: Option<&GameScore>, told: Option<&Told>) -> Option<Told> {
    let seat = seat?;
    let news = match told {
        Some(told) if told.seat == seat => told.score.as_ref() != said,
        // The server's answer about a seat is newer than what it was told: it may have
        // forgotten that, or still have it.
        Some(told) => said.is_some() || told.score.is_some(),
        None => said.is_some(),
    };
    let score = said.cloned();
    news.then_some(Told { seat, score })
}

impl Scores {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The server said whether it has it, on connecting.
    pub(crate) fn server_has(&self, has: bool) {
        self.lock().server = has;
        self.wake.notify_one();
    }

    /// The page of `game` says how it goes. One that's too long, or has signs nobody sees, is
    /// passed over, and the one before stays.
    pub(super) fn says(&self, game: GameId, stay: Option<Stay>, score: &Score) {
        let text = score.text();
        let score = match text.is_empty() {
            true => None,
            false => match GameScore::parse(text) {
                Ok(score) => Some(score),
                Err(e) => return tracing::debug!(error = %e, "what a game says of how it goes"),
            },
        };
        {
            let mut state = self.lock();
            match score {
                Some(score) => state.said.insert(game, SaidThere { score, stay }),
                None => state.said.remove(&game),
            };
        }
        self.wake.notify_one();
    }

    /// `game` is over: the next time it says for itself how it goes. Its seat ends with it, and
    /// with the seat what stood there.
    pub(super) fn over(&self, game: GameId) {
        self.lock().said.remove(&game);
    }

    fn next(&self, seat: Option<Seated>, told: Option<&Told>) -> Option<Told> {
        let mut state = self.lock();
        let seat = seat.filter(|_| state.server)?;
        let said = state.said.get_mut(&seat.game);
        let said = said.filter(|said| said.stay.is_some_and(|stay| stay.is_at(seat)));
        let said = said.map(|said| {
            // From here on it goes along with this seat.
            said.stay = Some(Stay::at(seat));
            &said.score
        });
        next(Some(seat), said, told)
    }
}

/// Keeps the server told, one request after the other.
pub(crate) async fn run(sh: Arc<Shared>) {
    tokio::select! {
        () = tells(&sh) => {}
        () = sh.cancel.cancelled() => {}
    }
}

async fn tells(sh: &Shared) {
    let mut seated = sh.game_seats.seated();
    let mut told: Option<Told> = None;
    let mut wait = APART;
    loop {
        let seat = *seated.borrow_and_update();
        let Some(tell) = sh.game_scores.next(seat, told.as_ref()) else {
            tokio::select! {
                () = sh.game_scores.wake.notified() => continue,
                seats = seated.changed() => match seats {
                    Ok(()) => continue,
                    Err(_) => return,
                },
            }
        };
        let req = SetGameScoreRequest {
            game_id: tell.seat.game,
            // You may have gone somewhere else by the time this comes there.
            table: Some(tell.seat.table),
            score: tell.score.clone(),
        };
        match sh.api.send_json(Method::PUT, SCORE, &req).await {
            Err(e) if !e.is_refusal() || too_often(&e) => {
                // What the server has now isn't known. It's told the newest, a little later.
                wait = (wait * 2).min(AGAIN_LONGEST);
            }
            // Refused, it isn't asked again until there's something new to say.
            _ => (told, wait) = (Some(tell), APART),
        }
        sleep(wait).await;
    }
}

fn too_often(e: &ApiError) -> bool {
    matches!(e, ApiError::Status { code, .. } if *code == ErrorCode::RateLimited)
}

#[cfg(test)]
mod tests {
    use yapp_domain::{ChannelId, GameTableId};

    use super::*;

    fn score(text: &str) -> GameScore {
        GameScore::parse(text).unwrap()
    }

    fn told(seat: Seated, text: Option<&str>) -> Told {
        let score = text.map(score);
        Told { seat, score }
    }

    fn page_says(text: &str) -> Score {
        serde_json::from_value(text.into()).unwrap()
    }

    #[test]
    fn the_server_hears_only_what_it_doesnt_know() {
        let (game, table) = (GameId::new(), GameTableId::new());
        let seat = |answer| Seated::of(game, table, answer);
        let (first, second) = (seat(1), seat(2));
        let four = score("4 of 6");
        assert_eq!(next(None, Some(&four), None), None, "nobody sees it played");
        assert_eq!(next(Some(first), None, None), None, "it says nothing");
        let tell = next(Some(first), Some(&four), None).unwrap();
        assert_eq!(tell, told(first, Some("4 of 6")));
        assert_eq!(next(Some(first), Some(&four), Some(&tell)), None);
        let five = score("5 of 6");
        let newer = next(Some(first), Some(&five), Some(&tell));
        assert_eq!(newer, Some(told(first, Some("5 of 6"))));
        let over = next(Some(first), None, Some(&tell));
        assert_eq!(over, Some(told(first, None)));
        // A new answer about the seat: said again, and taken back if there's none any more.
        let again = next(Some(second), Some(&four), Some(&tell));
        assert_eq!(again, Some(told(second, Some("4 of 6"))));
        let gone = next(Some(second), None, Some(&tell));
        assert_eq!(gone, Some(told(second, None)));
        assert_eq!(next(Some(second), None, over.as_ref()), None);
    }

    #[test]
    fn what_a_page_says_wrongly_changes_nothing() {
        let (scores, game) = (Scores::default(), GameId::new());
        let seat = Seated::of(game, GameTableId::new(), 1);
        let (stay, seat) = (Some(Stay::at(seat)), Some(seat));
        scores.says(game, stay, &page_says("4 of 6 tries"));
        assert_eq!(scores.next(seat, None), None, "an older server");
        scores.server_has(true);
        let stands = |text| {
            let next = scores.next(seat, None).and_then(|tell| tell.score);
            assert_eq!(next, Option::map(text, score));
        };
        stands(Some("4 of 6 tries"));
        for odd in ["5\n6", "5\u{202e}6", " ", &"5".repeat(41)] {
            scores.says(game, stay, &page_says(odd));
            stands(Some("4 of 6 tries"));
        }
        // Another game's isn't this one's.
        scores.says(GameId::new(), stay, &page_says("9"));
        stands(Some("4 of 6 tries"));
        scores.says(game, stay, &page_says(""));
        stands(None);
        scores.says(game, stay, &page_says("1 of 6 tries"));
        scores.over(game);
        stands(None);
    }

    #[test]
    fn what_was_said_in_one_place_isnt_said_again_at_the_next() {
        let (scores, game) = (Scores::default(), GameId::new());
        scores.server_has(true);
        let tables = [(); 4].map(|()| GameTableId::new());
        let first = Seated::of(game, tables[0], 1);
        let goes_to = |seat: Seated| {
            let score = scores.next(Some(seat), None).and_then(|tell| tell.score);
            score.map(|score| score.as_str().to_owned())
        };
        scores.says(game, Some(Stay::at(first)), &page_says("3:1"));
        assert_eq!(goes_to(first).as_deref(), Some("3:1"));
        assert_eq!(goes_to(first.in_channel(ChannelId::new())), None);
        assert_eq!(goes_to(first.moved_to(tables[1], 2)), None, "another table");
        // The server was away, and the table is another one: you went nowhere.
        let back = first.moved_to(tables[2], 1);
        assert_eq!(goes_to(back).as_deref(), Some("3:1"));
        // Play again on the card of the table you're at, and the server is away once more.
        let pressed = back.moved_to(tables[2], 5);
        assert_eq!(goes_to(pressed).as_deref(), Some("3:1"));
        let back = pressed.moved_to(tables[3], 5);
        assert_eq!(goes_to(back).as_deref(), Some("3:1"));
        // Said while nobody saw it.
        scores.says(game, None, &page_says("alone"));
        assert_eq!(goes_to(back), None);
    }
}
