#![allow(clippy::unwrap_used)]

use std::sync::atomic::{AtomicU16, Ordering};

use tokio::time::{Instant, timeout};
use yapp_domain::GameLabel;
use yapp_protocol::games::GameKind;
use yapp_protocol::version::GAMES_TOGETHER;

use super::*;
use crate::client::ClientConfig;
use crate::games::GameStop;
use crate::inbox::testing::FakeServer;

fn at(second: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_766_000_000 + second).unwrap()
}

fn place() -> GamePlace {
    GamePlace {
        game: GameId::new(),
        channel: ChannelId::new(),
    }
}

/// `user` at `place`'s game there since `second`.
fn seat(user: UserId, place: GamePlace, second: i64) -> GameSeatDto {
    GameSeatDto {
        user_id: user,
        channel_id: place.channel,
        game: SeatGameDto {
            id: place.game,
            name: GameLabel::parse("Lantern").unwrap(),
            kind: GameKind::Web,
            places: None,
        },
        since: at(second),
        table: None,
        score: None,
    }
}

// ---- what to ask -----------------------------------------------------------------------

const PLAYING: Situation = Situation {
    shown: None,
    game: GameNow::Open,
    early: false,
    idle: false,
    connected: true,
    seat: Seat::None,
};

#[test]
fn a_seat_is_taken_once_the_game_is_open_and_not_before() {
    let place = place();
    let wanted = Situation {
        shown: Some(place),
        ..PLAYING
    };
    for game in [GameNow::Closed, GameNow::Fetching, GameNow::Opening] {
        assert_eq!(ask(Situation { game, ..wanted }), None, "{game:?}");
    }
    assert_eq!(ask(wanted), Some(Ask::Sit(place)));
    let sits = Situation {
        seat: Seat::Here(place),
        ..wanted
    };
    assert_eq!(ask(sits), None, "once");
}

#[test]
fn a_game_only_you_know_of_asks_for_nothing() {
    assert_eq!(ask(PLAYING), None);
}

#[test]
fn the_seat_goes_with_the_game_and_when_you_say_so() {
    let place = place();
    let sits = Situation {
        shown: Some(place),
        seat: Seat::Here(place),
        ..PLAYING
    };
    let stopped = GameNow::Stopped(GameStop::Crashed);
    for game in [GameNow::Closed, stopped, GameNow::Fetching] {
        assert_eq!(ask(Situation { game, ..sits }), Some(Ask::GetUp));
    }
    let kept_to_yourself = Situation {
        shown: None,
        ..sits
    };
    assert_eq!(ask(kept_to_yourself), Some(Ask::GetUp));
}

#[test]
fn another_game_or_channel_moves_you() {
    let (here, there) = (place(), place());
    let moved = Situation {
        shown: Some(there),
        seat: Seat::Here(here),
        ..PLAYING
    };
    assert_eq!(ask(moved), Some(Ask::Sit(there)));
}

#[test]
fn whoever_is_away_gets_up_and_sits_down_again_when_back() {
    let place = place();
    let away = Situation {
        shown: Some(place),
        seat: Seat::Here(place),
        idle: true,
        ..PLAYING
    };
    assert_eq!(ask(away), Some(Ask::GetUp));
    let up = Situation {
        seat: Seat::None,
        ..away
    };
    assert_eq!(ask(up), None);
    assert_eq!(ask(Situation { idle: false, ..up }), Some(Ask::Sit(place)));
}

#[test]
fn nothing_is_asked_without_a_connection() {
    let place = place();
    for (shown, seat) in [(Some(place), Seat::None), (None, Seat::Here(place))] {
        let away = Situation {
            shown,
            seat,
            connected: false,
            ..PLAYING
        };
        assert_eq!(ask(away), None);
    }
}

#[test]
fn a_seat_from_before_a_crash_is_given_up() {
    let left_behind = Situation {
        seat: Seat::Unclear,
        game: GameNow::Closed,
        ..PLAYING
    };
    assert_eq!(ask(left_behind), Some(Ask::GetUp));
}

// ---- frames and answers, in any order --------------------------------------------------

/// You, at an open game shown at `place`, with the seat taken at second 10.
fn sitting(me: UserId, place: GamePlace) -> State {
    let mut state = State {
        shown: Some(place),
        ..State::default()
    };
    state.snapshot(me, Vec::new(), true);
    assert_eq!(state.next(), Some(Ask::Sit(place)));
    assert_eq!(state.sat(me, place, Ok(seat(me, place, 10))), None);
    state.joined(me, seat(me, place, 10), true);
    assert_eq!(state.next(), None);
    state
}

impl State {
    /// What's asked with the game open and you there.
    fn next(&self) -> Option<Ask> {
        ask(self.situation(GameNow::Open, false))
    }
}

fn status(code: ErrorCode, status: u16, message: &str) -> ApiError {
    ApiError::Status {
        status,
        code,
        message: message.into(),
        retry_after_s: None,
        limit: None,
        user_id: None,
    }
}

#[test]
fn after_a_restart_of_the_server_the_seat_is_taken_again_a_moment_later() {
    let (me, place) = (UserId::new(), place());
    let mut state = sitting(me, place);
    state.connected = false;
    assert_eq!(state.next(), None);
    state.snapshot(me, Vec::new(), true);
    assert!(state.wait.is_some_and(|w| w <= SPREAD), "not all at once");
    assert_eq!(state.next(), Some(Ask::Sit(place)));
}

#[test]
fn a_seat_the_server_kept_is_said_again_after_a_snapshot() {
    let (me, place) = (UserId::new(), place());
    let mut state = sitting(me, place);
    state.connected = false;
    state.snapshot(me, vec![seat(me, place, 10)], true);
    assert_eq!(state.next(), Some(Ask::Sit(place)), "said again, no more");
    assert_eq!(state.sat(me, place, Ok(seat(me, place, 10))), None);
    assert_eq!((state.next(), state.shown), (None, Some(place)));
}

/// As many snapshots come as channels are gained, and seats are limited in how often.
#[test]
fn too_often_said_again_doesnt_end_a_seat_thats_there() {
    let (me, place) = (UserId::new(), place());
    let mut state = sitting(me, place);
    state.snapshot(me, vec![seat(me, place, 10)], true);
    let often = || Err(status(ErrorCode::RateLimited, 429, "slow down"));
    assert_eq!(state.sat(me, place, often()), None);
    assert_eq!((state.next(), state.shown), (None, Some(place)));
    // One that isn't there yet is refused, and why is said.
    let elsewhere = self::place();
    state.shown = Some(elsewhere);
    let why = state.sat(me, elsewhere, often());
    assert_eq!(why, Some(NotShown::TooFast { retry_after_s: 60 }));
}

#[test]
fn a_seat_the_server_ends_unasked_is_never_taken_again() {
    let (me, place) = (UserId::new(), place());
    let mut state = sitting(me, place);
    state.left(me, me, place.channel);
    assert_eq!((state.next(), state.shown), (None, None));
    state.snapshot(me, Vec::new(), true);
    assert_eq!(state.next(), None, "nor after a snapshot");
}

/// Nobody is asked about a seat that isn't there: most people play nothing.
#[test]
fn a_snapshot_is_answered_only_where_theres_something_to_say() {
    let (me, place) = (UserId::new(), place());
    let others = || vec![seat(UserId::new(), place, 1)];
    let mut state = State::default();
    state.snapshot(me, others(), false);
    assert_eq!((state.next(), state.wait), (None, None));
    // Yours is there, from before a crash or on another device.
    state.snapshot(me, vec![seat(me, place, 2)], false);
    assert_eq!(state.next(), Some(Ask::GetUp));
    assert!(state.wait.is_some());
    // One may be, as the last request got no answer.
    let mut state = State {
        shown: Some(place),
        ..State::default()
    };
    state.snapshot(me, others(), true);
    assert_eq!(state.next(), Some(Ask::Sit(place)), "you want to be seen");
    state.sat(me, place, Err(ApiError::Transport("gone".into())));
    state.shown = None;
    state.snapshot(me, others(), true);
    assert_eq!(state.next(), Some(Ask::GetUp));

    // It came while the seat was being given up: that isn't said twice.
    let mut state = sitting(me, place);
    state.shown = None;
    state.asking = Some(Ask::GetUp);
    state.snapshot(me, vec![seat(me, place, 10)], true);
    state.got_up(Ok(()));
    assert_eq!(state.next(), None);
}

#[test]
fn a_seat_that_ended_before_the_answer_came_stays_ended() {
    let (me, place) = (UserId::new(), place());
    let mut state = State {
        shown: Some(place),
        ..State::default()
    };
    state.snapshot(me, Vec::new(), true);
    state.asking = Some(Ask::Sit(place));
    state.joined(me, seat(me, place, 10), true);
    state.left(me, me, place.channel);
    assert_eq!(state.sat(me, place, Ok(seat(me, place, 10))), None);
    assert_eq!((state.next(), state.shown), (None, None));
}

#[test]
fn what_the_frames_say_late_of_an_earlier_seat_is_old() {
    let (me, first, second) = (UserId::new(), place(), place());
    let mut state = sitting(me, first);
    state.shown = Some(second);
    assert_eq!(state.sat(me, second, Ok(seat(me, second, 20))), None);
    // Only now does it hear of the first, and that it left it.
    state.joined(me, seat(me, first, 10), true);
    assert_eq!(state.shown, Some(second));
    state.left(me, me, first.channel);
    state.joined(me, seat(me, second, 20), true);
    assert_eq!((state.next(), state.shown), (None, Some(second)));
    // And a snapshot made before it sat down.
    state.snapshot(me, vec![seat(me, first, 10)], true);
    assert_eq!(state.next(), Some(Ask::Sit(second)));
}

#[test]
fn getting_up_and_sitting_down_again_in_the_same_channel_holds() {
    let (me, place) = (UserId::new(), place());
    let mut state = sitting(me, place);
    state.got_up(Ok(()));
    assert_eq!(state.sat(me, place, Ok(seat(me, place, 30))), None);
    state.left(me, me, place.channel);
    state.joined(me, seat(me, place, 30), true);
    assert_eq!((state.next(), state.shown), (None, Some(place)));
}

#[test]
fn another_device_of_yours_that_sits_down_wins() {
    let (me, here, there) = (UserId::new(), place(), place());
    let mut state = sitting(me, here);
    state.left(me, me, here.channel);
    state.joined(me, seat(me, there, 20), true);
    assert_eq!(state.shown, None);
    // Harmless: a seat another device holds stays.
    assert_eq!(state.next(), Some(Ask::GetUp));

    // Also when this one was away meanwhile.
    let mut state = sitting(me, here);
    state.connected = false;
    state.snapshot(me, vec![seat(me, there, 20)], true);
    assert_eq!((state.next(), state.shown), (Some(Ask::GetUp), None));

    // Or gave its seat up, as nobody was there.
    let mut state = sitting(me, here);
    state.got_up(Ok(()));
    state.left(me, me, here.channel);
    state.joined(me, seat(me, there, 20), true);
    assert_eq!((state.next(), state.shown), (Some(Ask::GetUp), None));
}

/// Without an answer the server may still sit you down, later than all it's asked since.
#[test]
fn a_seat_that_may_have_been_given_is_given_up_when_its_not_wanted_any_more() {
    let (me, place) = (UserId::new(), place());
    let no_answer = || Err(ApiError::Transport("gone".into()));
    let mut state = State {
        shown: Some(place),
        ..State::default()
    };
    state.snapshot(me, Vec::new(), true);
    state.sat(me, place, no_answer());
    state.shown = None;
    assert_eq!(state.next(), Some(Ask::GetUp), "just me, by now");
    state.got_up(Ok(()));
    assert_eq!(state.next(), None);
    // The server got to it only now.
    state.joined(me, seat(me, place, 10), false);
    assert_eq!(state.next(), Some(Ask::GetUp));

    // Or while it's asked to give it up.
    state.asking = Some(Ask::GetUp);
    state.joined(me, seat(me, place, 12), false);
    state.got_up(Ok(()));
    assert_eq!(state.next(), Some(Ask::GetUp), "it may have come after");
    state.got_up(Ok(()));
    assert_eq!(state.next(), None, "once");
}

#[test]
fn a_refusal_ends_it_and_says_why() {
    let (me, first, second) = (UserId::new(), place(), place());
    let mut state = sitting(me, first);
    state.shown = Some(second);
    let refused = || {
        let words = ChannelUse::Post.refusal();
        Err(status(ErrorCode::Forbidden, 403, &words))
    };
    let why = state.sat(me, second, refused());
    assert_eq!(why, Some(NotShown::OnlySome(ChannelUse::Post)));
    assert_eq!(state.next(), Some(Ask::GetUp), "nor at the first");

    let mut state = sitting(me, first);
    state.shown = None;
    assert_eq!(
        state.sat(me, second, refused()),
        None,
        "not wanted any more"
    );
}

#[test]
fn without_an_answer_it_asks_again_later_and_less_often() {
    let (me, place) = (UserId::new(), place());
    let mut state = State {
        shown: Some(place),
        ..State::default()
    };
    state.snapshot(me, Vec::new(), true);
    let mut waits = Vec::new();
    for _ in 0..9 {
        let gone = ApiError::Transport("gone".into());
        assert_eq!(state.sat(me, place, Err(gone)), None);
        waits.push(state.wait.take().unwrap());
        assert_eq!(state.next(), Some(Ask::Sit(place)));
    }
    assert!(waits.is_sorted() && waits[0] < waits[1], "{waits:?}");
    assert_eq!(waits[8], Duration::from_secs(60));
}

/// It lost the connection before this device noticed, or you sat down on another device since.
#[test]
fn an_overtaken_request_is_no_refusal_and_what_you_want_now_is_asked() {
    let (me, place) = (UserId::new(), place());
    let overtaken = || Err(status(ErrorCode::InvalidRequest, 400, "since asking"));
    let mut state = State {
        shown: Some(place),
        ..State::default()
    };
    state.snapshot(me, Vec::new(), true);
    assert_eq!(state.sat(me, place, overtaken()), None, "nothing is said");
    assert!(state.wait.is_some(), "not at once");
    assert_eq!(state.next(), Some(Ask::Sit(place)));
    state.shown = None;
    assert_eq!(state.next(), Some(Ask::GetUp));
}

#[test]
fn whats_overtaken_time_after_time_is_given_up_and_said() {
    let (me, place) = (UserId::new(), place());
    let words = "connect to the gateway before you play with others";
    let mut state = State {
        shown: Some(place),
        ..State::default()
    };
    state.snapshot(me, Vec::new(), true);
    let said: Vec<_> = (0..5)
        .map(|_| {
            let overtaken = status(ErrorCode::InvalidRequest, 400, words);
            state.sat(me, place, Err(overtaken))
        })
        .collect();
    assert_eq!(said[..4], [None, None, None, None]);
    assert_eq!(said[4], Some(NotShown::Other(words.into())));
    assert_eq!((state.next(), state.shown), (Some(Ask::GetUp), None));
}

/// Your phone sat down while the laptop's request was on its way. It isn't taken back.
#[test]
fn a_request_overtaken_by_another_device_of_yours_isnt_made_again() {
    let (me, here, wanted, phone) = (UserId::new(), place(), place(), place());
    let overtaken = || Err(status(ErrorCode::InvalidRequest, 400, "since asking"));
    let mut state = sitting(me, here);
    state.shown = Some(wanted);
    state.asking = Some(Ask::Sit(wanted));
    state.joined(me, seat(me, phone, 20), true);
    state.asking = None;
    assert_eq!(state.sat(me, wanted, overtaken()), None);
    assert_eq!(state.shown, None);
    assert_eq!(state.next(), Some(Ask::GetUp), "harmless: it's the phone's");

    // Asked for after hearing of the phone, it's wanted here, also as a snapshot says the
    // same of the phone once more.
    let mut state = sitting(me, here);
    state.joined(me, seat(me, phone, 20), true);
    state.shown = Some(wanted);
    state.asking = Some(Ask::Sit(wanted));
    state.snapshot(me, vec![seat(me, phone, 20)], true);
    state.asking = None;
    assert_eq!(state.sat(me, wanted, overtaken()), None);
    assert_eq!(state.next(), Some(Ask::Sit(wanted)));
}

#[test]
fn a_refusal_in_words_keeps_them() {
    let why = |code, message: &str| NotShown::from(status(code, 403, message));
    let off = "games are turned off in this community's channels";
    let paused = "this game is paused here";
    for words in [off, paused] {
        let said = why(ErrorCode::Forbidden, words);
        assert_eq!(said, NotShown::Other(words.into()));
    }
    assert_eq!(
        why(ErrorCode::Forbidden, "forbidden"),
        NotShown::MayNotWrite
    );
    assert_eq!(why(ErrorCode::TimedOut, "until"), NotShown::TimedOut);
    assert_eq!(why(ErrorCode::Conflict, "full"), NotShown::Full);
}

// ---- by Play on a message --------------------------------------------------------------

/// You, connected and about to sit down at `place` by `message`.
fn pressed(me: UserId, place: GamePlace, message: MessageId) -> State {
    let mut state = State::default();
    state.snapshot(me, Vec::new(), true);
    state.wish_by(place, Some(message));
    assert_eq!(state.next(), Some(Ask::Sit(place)));
    state
}

#[test]
fn play_gives_a_place_and_you_stay_there_whatever_becomes_of_the_message() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let mut state = pressed(me, place, message);
    let taken = seat(me, place, 10);
    assert_eq!(
        state.sat_by(me, place, message, Ok(Some(taken.clone()))),
        None
    );
    state.joined(me, taken, true);
    assert_eq!((state.next(), state.shown), (None, Some(place)));
    // The connection dropped. By now the game counts as over, or the message is gone.
    let gone = || Err(status(ErrorCode::NotFound, 404, "not found"));
    for answer in [Ok(None), gone()] {
        let mut state = pressed(me, place, message);
        state.sat_by(me, place, message, Ok(Some(seat(me, place, 10))));
        state.snapshot(me, Vec::new(), true);
        assert_eq!(state.next(), Some(Ask::Sit(place)));
        assert!(state.card.is_some(), "the same table first");
        assert_eq!(state.sat_by(me, place, message, answer), None, "not said");
        assert_eq!(state.next(), Some(Ask::Sit(place)));
        assert_eq!(state.card, None, "as any other seat now");
    }
}

#[test]
fn whoever_was_too_late_is_told_and_isnt_seen_playing() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let mut state = pressed(me, place, message);
    let why = state.sat_by(me, place, message, Ok(None));
    assert_eq!(why, Some(NotShown::NoPlace));
    assert_eq!((state.shown, state.card), (None, None));
}

/// The server moves nobody to a table that has no place.
#[test]
fn whoever_was_too_late_stays_at_the_table_they_had() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    for full in [true, false] {
        let mut state = sitting(me, place);
        state.wish_by(place, Some(message));
        assert_eq!(state.next(), Some(Ask::Sit(place)), "at another table");
        let answer = match full {
            true => Ok(None),
            false => Err(status(ErrorCode::RateLimited, 429, "slow down")),
        };
        let why = state.sat_by(me, place, message, answer);
        let said = match full {
            true => NotShown::NoPlace,
            false => NotShown::TooFast { retry_after_s: 60 },
        };
        assert_eq!(why, Some(said));
        assert_eq!((state.next(), state.shown), (None, Some(place)));
        assert_eq!(state.card, None);
    }
}

#[test]
fn an_answer_to_a_press_thats_not_wanted_any_more_changes_no_wish() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let elsewhere = self::place();
    let mut state = pressed(me, place, message);
    state.wish(Some(elsewhere));
    assert_eq!(state.sat_by(me, place, message, Ok(None)), None);
    assert_eq!(state.next(), Some(Ask::Sit(elsewhere)));
    // Or another message of the same game.
    let mut state = pressed(me, place, message);
    let other = MessageId::new();
    state.wish_by(place, Some(other));
    assert_eq!(state.sat_by(me, place, message, Ok(None)), None);
    assert_eq!(state.next(), Some(Ask::Sit(place)));
    assert_eq!(state.card.map(|card| card.message), Some(other));
}

#[test]
fn playing_otherwise_forgets_the_message() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let mut state = pressed(me, place, message);
    state.wish(Some(place));
    assert_eq!(state.card, None);
}

/// A stand-in that has a card at `place`, and a place at its table while `room` says 200. With
/// 500 it doesn't say. It answers whoever sits down some other way too.
async fn with_a_card(place: GamePlace, room: Arc<AtomicU16>) -> Here {
    let me = UserId::new();
    let server = FakeServer::start(move |asked| {
        if asked.what.starts_with("DELETE") {
            return (204, String::new());
        }
        let seat = seat(me, place, 1);
        if asked.what.starts_with("PUT") {
            return (
                200,
                serde_json::to_string(&GameSeatResponse { seat }).unwrap(),
            );
        }
        let room = room.load(Ordering::Relaxed);
        if room == 500 {
            return (500, String::new());
        }
        let room = room == 200;
        let answer = yapp_protocol::play_cards::PlayResponse {
            card: yapp_protocol::play_cards::PlayCardDto {
                game: seat.game.clone(),
                table: Some(GameTableId::new()),
                until: at(3600),
                began: true,
            },
            rev: 4,
            seat: room.then_some(seat),
        };
        (200, serde_json::to_string(&answer).unwrap())
    })
    .await;
    let here = here_at(server, me);
    here.client.shared.play_cards.connected(true);
    here
}

#[tokio::test]
async fn play_on_a_message_asks_there_once_the_game_is_open() {
    let (place, message) = (place(), MessageId::new());
    let here = with_a_card(place, Arc::new(AtomicU16::new(200))).await;
    here.connected().await;
    here.game_is(place.game, GameNow::Open);
    let playing = (here.client).begin_game_by_card(place, message, None, no_window());
    playing.await.unwrap();
    assert_eq!(here.asked(1).await, ["POST"]);
    let asked = here.server.asked().remove(0).what;
    let path = format!("/v1/channels/{}/messages/{message}/play", place.channel);
    assert!(asked.contains(&path), "{asked}");
    assert_eq!(here.client.shown_game(), Some(place));
    here.client.keep_game_to_yourself();
    assert_eq!(here.asked(2).await, ["POST", "DELETE"]);
}

#[tokio::test]
async fn play_without_a_place_says_so_and_the_card_shows_why() {
    let (place, message) = (place(), MessageId::new());
    let mut here = with_a_card(place, Arc::new(AtomicU16::new(409))).await;
    here.connected().await;
    here.game_is(place.game, GameNow::Open);
    let playing = (here.client).begin_game_by_card(place, message, None, no_window());
    playing.await.unwrap();
    let said = async {
        loop {
            if let ClientEvent::GameNotShown { why, .. } = here.events.recv().await.unwrap() {
                return why;
            }
        }
    };
    assert_eq!(timeout(T, said).await.unwrap(), NotShown::NoPlace);
    assert_eq!(here.client.shown_game(), None);
    let held = crate::play_cards::testing::a_card("Lantern", Some(2));
    let at = crate::play_cards::CardAt {
        channel: place.channel,
        message,
        asker: UserId::new(),
    };
    let now = here.client.play_card_now(at, &held);
    assert_eq!(now.state, crate::play_cards::CardState::Over);
}

/// You play Lantern where others see it, and press Play on `place`'s card as `room` says.
/// Returns where Lantern is, too.
async fn pressed_at_another_game(
    place: GamePlace,
    message: MessageId,
    room: u16,
) -> (Here, GamePlace, PlaceAsked) {
    let here = with_a_card(place, Arc::new(AtomicU16::new(room))).await;
    here.connected().await;
    here.offers(place.game);
    let lantern = self::place();
    here.show(Some(lantern));
    here.game_is(lantern.game, GameNow::Open);
    assert_eq!(here.asked(1).await, ["PUT"]);
    let asked = here.client.ask_for_place(place, message, &no_window());
    let asked = asked.unwrap().expect("there's a game to lose");
    assert_eq!(here.client.play_pressed_on(), Some(message));
    assert_eq!(here.client.shown_game(), Some(lantern), "until there's one");
    let answer = timeout(T, asked).await.unwrap();
    (here, lantern, answer)
}

#[tokio::test]
async fn being_refused_a_place_leaves_you_at_the_game_you_are_in() {
    let (place, message) = (place(), MessageId::new());
    let (here, lantern, answer) = pressed_at_another_game(place, message, 409).await;
    assert_eq!(answer.unwrap_err(), NotShown::NoPlace);
    assert_eq!(here.client.shown_game(), Some(lantern));
    assert_eq!(here.client.game_now(lantern.game), GameNow::Open);
    assert_eq!(here.client.play_pressed_on(), None);
    assert_eq!(
        here.asked(2).await,
        ["PUT", "POST"],
        "your seat is as it was"
    );
}

/// It may have given you the place all the same: the server hears again where you are.
#[tokio::test]
async fn without_an_answer_you_stay_at_the_game_you_are_in() {
    let (place, message) = (place(), MessageId::new());
    let (here, lantern, answer) = pressed_at_another_game(place, message, 500).await;
    assert_eq!(answer.unwrap_err(), NotShown::NoAnswer);
    assert_eq!(here.client.shown_game(), Some(lantern));
    assert_eq!(here.client.game_now(lantern.game), GameNow::Open);
    assert_eq!(here.asked(3).await, ["PUT", "POST", "PUT"]);
}

#[tokio::test]
async fn a_place_moves_you_and_is_kept_while_its_game_opens() {
    let (place, message) = (place(), MessageId::new());
    let (here, lantern, answer) = pressed_at_another_game(place, message, 200).await;
    let given = answer.unwrap().expect("a place");
    assert_eq!((given.place, given.afresh), (place, false));
    assert_eq!(here.client.shown_game(), Some(place));
    assert_eq!(here.client.play_pressed_on(), Some(message), "on its way");
    for now in [GameNow::Fetching, GameNow::Opening, GameNow::Open] {
        here.game_is(place.game, now);
        assert_eq!(here.asked(2).await, ["PUT", "POST"], "{now:?}");
    }
    assert_eq!(here.client.play_pressed_on(), None);
    assert_eq!(here.client.game_now(lantern.game), GameNow::Open, "yours");
    here.game_is(place.game, GameNow::Closed);
    assert_eq!(here.asked(3).await, ["PUT", "POST", "DELETE"]);
}

/// One with a program begins anew for another channel, and only once there's a place there.
#[tokio::test]
async fn a_running_game_closes_only_once_theres_a_place() {
    let (place, message) = (place(), MessageId::new());
    for (room, given) in [(409, false), (200, true)] {
        let mut here = with_a_card(place, Arc::new(AtomicU16::new(room))).await;
        here.connected().await;
        here.game_is(place.game, GameNow::Open);
        here.client.pretend_game_has_a_program(place.game);
        let asked = here.client.ask_for_place(place, message, &no_window());
        let answer = timeout(T, asked.unwrap().expect("it would close")).await;
        assert_eq!(here.client.game_now(place.game), GameNow::Open, "{room}");
        let Some(at) = answer.unwrap().unwrap_or_default() else {
            assert!(!given);
            assert_eq!(here.client.shown_game(), None, "only yours, as before");
            assert_eq!(here.asked(1).await, ["POST"]);
            continue;
        };
        assert!(given && at.afresh);
        assert!(here.client.starts_afresh_at(place), "it closes first");
        assert_eq!(here.client.shared.game_seats.lock().seated(), None);
        // It closed, and the seat is still there for the one that opens.
        here.game_is(place.game, GameNow::Closed);
        assert_eq!(here.asked(1).await, ["POST"]);
        assert_eq!(here.client.shown_game(), Some(place));
        assert!(here.client.shared.game_seats.begins(at.wish));
        here.game_is(place.game, GameNow::Closed);
        assert_eq!(
            here.asked(2).await,
            ["POST", "DELETE"],
            "then it's as any other"
        );
        while here.events.try_recv().is_ok() {}
    }
}

#[tokio::test]
async fn without_a_game_to_lose_nothing_is_asked_first() {
    let (place, message) = (place(), MessageId::new());
    let here = with_a_card(place, Arc::new(AtomicU16::new(200))).await;
    here.connected().await;
    here.offers(place.game);
    let first = || here.client.ask_for_place(place, message, &no_window());
    assert!(first().unwrap().is_none());
    here.game_is(place.game, GameNow::Open);
    assert!(first().unwrap().is_none(), "open, and without a program");
}

/// You, at Lantern, with Play pressed on `message` at `place`.
fn asks_first(
    me: UserId,
    place: GamePlace,
    message: MessageId,
) -> (Seats, GamePlace, oneshot::Receiver<PlaceAnswer>) {
    let lantern = self::place();
    let seats = Seats::default();
    *seats.lock() = sitting(me, lantern);
    let answer = seats.ask_first(place, message);
    (seats, lantern, answer)
}

#[test]
fn a_place_thats_not_wanted_any_more_is_given_back() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    // Back to your own game: the server moved you, and hears again where you are.
    for back in [false, true] {
        let (seats, lantern, mut answer) = asks_first(me, place, message);
        seats.show(back.then_some(lantern));
        assert!(answer.try_recv().is_err(), "nothing begins");
        let yes = Ok(Some(seat(me, place, 11)));
        seats.lock().placed(me, place, message, NOT_OPEN, yes);
        let next = if back { Ask::Sit(lantern) } else { Ask::GetUp };
        assert_eq!(seats.lock().next(), Some(next));
    }
    // Nobody waits for the answer.
    let (seats, lantern, answer) = asks_first(me, place, message);
    drop(answer);
    let yes = Ok(Some(seat(me, place, 11)));
    seats.lock().placed(me, place, message, NOT_OPEN, yes);
    assert_eq!(seats.lock().next(), Some(Ask::Sit(lantern)));
}

#[test]
fn closing_your_game_meanwhile_doesnt_undo_the_press() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let (seats, lantern, mut answer) = asks_first(me, place, message);
    seats.game_is(lantern.game, GameNow::Closed);
    let yes = Ok(Some(seat(me, place, 11)));
    seats.lock().placed(me, place, message, NOT_OPEN, yes);
    assert_eq!(answer.try_recv().unwrap().unwrap().place, place);
    assert_eq!(seats.lock().shown, Some(place));
}

#[test]
fn a_connection_that_drops_is_no_answer() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let (seats, lantern, mut answer) = asks_first(me, place, message);
    seats.forget();
    assert_eq!(answer.try_recv().unwrap().unwrap_err(), NotShown::NoAnswer);
    assert_eq!(seats.lock().shown, Some(lantern));
    let mut again = seats.ask_first(place, message);
    assert_eq!(again.try_recv().unwrap().unwrap_err(), NotShown::NoAnswer);
}

/// Refused, while the server took you out where you were.
#[test]
fn whoever_was_taken_out_meanwhile_isnt_back_by_being_refused() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let (seats, lantern, _answer) = asks_first(me, place, message);
    let mut state = seats.lock();
    state.asking = Some(Ask::Sit(place));
    state.left(me, me, lantern.channel);
    state.asking = None;
    state.placed(me, place, message, NOT_OPEN, Ok(None));
    assert_eq!((state.shown, state.next()), (None, None));
}

const NOT_OPEN: (GameNow, bool) = (GameNow::Closed, false);

fn lost() -> std::result::Result<Option<GameSeatDto>, ApiError> {
    Err(ApiError::Transport("gone".into()))
}

/// The server gave the place, and only its answer is lost.
#[test]
fn a_place_whose_answer_is_lost_isnt_another_devices() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let moved = seat(me, place, 11);
    // The frames before the answer, after it, or in a snapshot once you're connected again.
    for how in ["before", "after", "snapshot"] {
        let (seats, lantern, _answer) = asks_first(me, place, message);
        let frames = |state: &mut State| {
            state.left(me, me, lantern.channel);
            state.joined(me, moved.clone(), true);
        };
        seats.lock().asking = Some(Ask::Sit(place));
        match how {
            "before" => frames(&mut seats.lock()),
            "snapshot" => _ = seats.forget(),
            _ => {}
        }
        let mut state = seats.lock();
        state.asking = None;
        state.placed(me, place, message, NOT_OPEN, lost());
        match how {
            "after" => frames(&mut state),
            "snapshot" => state.snapshot(me, vec![moved.clone()], true),
            _ => {}
        }
        assert_eq!(state.shown, Some(lantern), "{how}");
        assert_eq!(state.next(), Some(Ask::Sit(lantern)), "{how}");
    }
}

#[test]
fn a_frame_that_comes_after_you_went_back_doesnt_end_your_game() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let (seats, lantern, _answer) = asks_first(me, place, message);
    seats.show(Some(lantern));
    let mut state = seats.lock();
    let moved = seat(me, place, 11);
    state.placed(me, place, message, NOT_OPEN, Ok(Some(moved.clone())));
    state.left(me, me, lantern.channel);
    state.joined(me, moved, true);
    assert_eq!(state.shown, Some(lantern));
    assert_eq!(state.next(), Some(Ask::Sit(lantern)));
}

#[test]
fn of_two_cards_the_first_gave_a_place_and_the_second_has_none() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let (other, second) = (self::place(), MessageId::new());
    let (seats, lantern, _first) = asks_first(me, place, message);
    let mut answer = seats.ask_first(other, second);
    let mut state = seats.lock();
    let moved = seat(me, place, 11);
    state.placed(me, place, message, NOT_OPEN, Ok(Some(moved.clone())));
    state.left(me, me, lantern.channel);
    state.joined(me, moved, true);
    state.placed(me, other, second, NOT_OPEN, Ok(None));
    assert_eq!(answer.try_recv().unwrap().unwrap_err(), NotShown::NoPlace);
    assert_eq!(state.shown, Some(lantern));
    assert_eq!(state.next(), Some(Ask::Sit(lantern)));
}

/// What you may do is looked at again once you sit.
#[test]
fn refused_after_sitting_there_for_a_moment_you_go_back() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let refused = || Err(status(ErrorCode::Forbidden, 403, "forbidden"));
    for before in [true, false] {
        let (seats, lantern, _answer) = asks_first(me, place, message);
        let mut state = seats.lock();
        let frames = |state: &mut State| {
            state.left(me, me, lantern.channel);
            state.joined(me, seat(me, place, 11), true);
            state.left(me, me, place.channel);
        };
        if before {
            state.asking = Some(Ask::Sit(place));
            frames(&mut state);
            state.asking = None;
        }
        state.placed(me, place, message, NOT_OPEN, refused());
        if !before {
            frames(&mut state);
        }
        assert_eq!(state.shown, Some(lantern), "{before}");
        assert_eq!(state.next(), Some(Ask::Sit(lantern)), "{before}");
    }
}

/// The same with a seat asked for as any other is.
#[test]
fn a_seat_you_went_back_from_doesnt_end_your_game_when_it_turns_up() {
    let (me, lantern, other) = (UserId::new(), place(), place());
    let refused = || status(ErrorCode::Forbidden, 403, "forbidden");
    for (answer, seated) in [
        (ApiError::Transport("gone".into()), true),
        (refused(), false),
    ] {
        let mut state = sitting(me, lantern);
        state.wish(Some(other));
        assert_eq!(state.next(), Some(Ask::Sit(other)));
        state.wish(Some(lantern));
        assert_eq!(state.sat(me, other, Err(answer)), None);
        state.left(me, me, lantern.channel);
        state.joined(me, seat(me, other, 11), true);
        if !seated {
            state.left(me, me, other.channel);
        }
        assert_eq!(state.shown, Some(lantern), "{seated}");
        assert_eq!(state.next(), Some(Ask::Sit(lantern)), "{seated}");
    }
}

/// The server gave the place and took it back, and its answer comes last.
#[test]
fn a_place_that_ended_before_its_answer_came_is_none() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let (seats, lantern, mut answer) = asks_first(me, place, message);
    let mut state = seats.lock();
    let given = seat(me, place, 11);
    state.asking = Some(Ask::Sit(place));
    state.left(me, me, lantern.channel);
    state.joined(me, given.clone(), true);
    state.left(me, me, place.channel);
    state.asking = None;
    state.placed(me, place, message, NOT_OPEN, Ok(Some(given)));
    assert_eq!(answer.try_recv().unwrap().unwrap_err(), NotShown::NoPlace);
    assert_eq!(state.shown, Some(lantern));
    assert_eq!(state.next(), Some(Ask::Sit(lantern)));
}

/// Play on a card gets no answer, you press another one's, and the server carries out the first
/// after the second. It's all in one channel, where only the new seat is told.
#[test]
fn an_earlier_request_carried_out_after_the_place_you_got_doesnt_end_it() {
    let (me, first, message) = (UserId::new(), place(), MessageId::new());
    let (seats, _, _answer) = asks_first(me, first, message);
    seats.lock().placed(me, first, message, NOT_OPEN, lost());
    let (second, message) = (
        GamePlace {
            game: GameId::new(),
            ..first
        },
        MessageId::new(),
    );
    let mut answer = seats.ask_first(second, message);
    let mut state = seats.lock();
    let late = seat(me, first, 12);
    state.asking = Some(Ask::Sit(second));
    state.joined(me, seat(me, second, 11), true);
    state.joined(me, late.clone(), true);
    state.asking = None;
    let yes = Ok(Some(seat(me, second, 11)));
    state.placed(me, second, message, NOT_OPEN, yes);
    assert_eq!(answer.try_recv().unwrap().unwrap().place, second);
    assert_eq!(state.shown, Some(second));
    assert_eq!(state.next(), Some(Ask::Sit(second)), "said again");
    // The same seat, heard of once more.
    state.snapshot(me, vec![late], false);
    assert_eq!(state.shown, Some(second));
    assert_eq!(state.next(), Some(Ask::Sit(second)));
}

/// The server doesn't say which device a seat is from.
#[test]
fn another_device_at_the_same_place_is_taken_for_this_one_once_and_not_for_long() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    let (seats, lantern, _answer) = asks_first(me, place, message);
    let mut state = seats.lock();
    state.placed(me, place, message, NOT_OPEN, lost());
    state.joined(me, seat(me, place, 11), true);
    assert_eq!(state.next(), Some(Ask::Sit(lantern)));
    assert_eq!(state.sat(me, lantern, Ok(seat(me, lantern, 12))), None);
    state.joined(me, seat(me, place, 13), true);
    assert_eq!(state.shown, None, "the second time it wins");
    drop(state);

    let (seats, _, _answer) = asks_first(me, place, message);
    let mut state = seats.lock();
    state.placed(me, place, message, NOT_OPEN, lost());
    state.unsure[0].1 = Instant::now().checked_sub(UNSURE).unwrap();
    state.joined(me, seat(me, place, 11), true);
    assert_eq!(state.shown, None, "it can't be from that request any more");
}

/// Its window is there: no other one comes that would say that it's open.
#[test]
fn a_game_that_was_open_isnt_on_its_way() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    for (now, has_program, early) in [
        (GameNow::Open, false, false),
        (GameNow::Open, true, true),
        (GameNow::Opening, false, true),
        (GameNow::Closed, true, true),
    ] {
        let (seats, _, mut answer) = asks_first(me, place, message);
        let yes = Ok(Some(seat(me, place, 11)));
        let mut state = seats.lock();
        state.placed(me, place, message, (now, has_program), yes);
        assert_eq!(state.early, early, "{now:?}, {has_program}");
        let given = answer.try_recv().unwrap().unwrap();
        assert_eq!(given.afresh, has_program && now.is_on());
        assert_eq!((state.shown, state.next()), (Some(place), None));
    }
}

/// You're at Chess, and press Play on another table's card before the frame of your seat came.
#[test]
fn being_refused_another_table_keeps_you_at_the_one_you_have() {
    let (me, place, message) = (UserId::new(), place(), MessageId::new());
    for answer in [Ok(None), Err(status(ErrorCode::NotFound, 404, "gone"))] {
        let mut state = State::default();
        state.wish(Some(place));
        state.snapshot(me, Vec::new(), true);
        state.sat(me, place, Ok(seat(me, place, 10)));
        state.wish_by(place, Some(message));
        assert!(state.sat_by(me, place, message, answer).is_some());
        assert_eq!(state.shown, Some(place));
        assert_eq!(state.next(), Some(Ask::Sit(place)), "asked for again");
    }
}

/// A device: this one, or another one of yours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    This,
    Phone,
}

#[derive(Debug, Clone, Copy)]
enum Frame {
    Joined(GamePlace, i64),
    Left(ChannelId),
}

type Request = (Ask, Option<(MessageId, bool)>);

/// The server's part of it, and all that's on its way: each frame after the one before, and
/// answers whenever they come.
struct World {
    me: UserId,
    seats: Seats,
    /// The seat you have, on which device.
    held: Option<(GamePlace, i64, Device)>,
    second: i64,
    frames: std::collections::VecDeque<Frame>,
    /// Asked and not carried out, by requests this device doesn't wait for any more.
    late: Vec<Ask>,
    asked: Option<Request>,
    waiting: Vec<(GamePlace, oneshot::Receiver<PlaceAnswer>)>,
    /// Where you may be shown: where you went by yourself, or were given a place.
    given: Vec<GamePlace>,
    phone_sat: bool,
    done: Vec<String>,
}

impl World {
    fn sit(&mut self, place: GamePlace, device: Device) -> i64 {
        match self.held {
            Some((there, since, _)) if there == place => {
                self.held = Some((place, since, device));
                return since;
            }
            // Within a channel only the new seat is told.
            Some((there, ..)) if there.channel != place.channel => {
                self.frames.push_back(Frame::Left(there.channel));
            }
            _ => {}
        }
        self.second += 1;
        self.held = Some((place, self.second, device));
        self.frames.push_back(Frame::Joined(place, self.second));
        self.second
    }

    fn get_up(&mut self) {
        if let Some((there, _, Device::This)) = self.held {
            self.held = None;
            self.frames.push_back(Frame::Left(there.channel));
        }
    }

    fn carry_out(&mut self, ask: Ask) -> Option<i64> {
        match ask {
            Ask::Sit(place) => Some(self.sit(place, Device::This)),
            Ask::GetUp => {
                self.get_up();
                None
            }
        }
    }

    fn carry_out_late(&mut self) {
        if let Some(ask) = self.late.pop() {
            self.done.push(format!("late: {ask:?}"));
            self.carry_out(ask);
        }
    }

    fn connected(&self) -> bool {
        self.seats.lock().connected
    }

    fn hear(&mut self) {
        let Some(frame) = self.frames.pop_front().filter(|_| self.connected()) else {
            return;
        };
        self.done.push(format!("heard {frame:?}"));
        let (me, mut state) = (self.me, self.seats.lock());
        match frame {
            Frame::Joined(place, since) => state.joined(me, seat(me, place, since), true),
            Frame::Left(channel) => state.left(me, me, channel),
        }
    }

    fn connect(&mut self) {
        if self.connected() {
            return;
        }
        self.done.push("connected".into());
        self.frames.clear();
        let mine = self.held.map(|(at, since, _)| seat(self.me, at, since));
        (self.seats.lock()).snapshot(self.me, mine.into_iter().collect(), true);
    }

    /// What this device asks next, if it isn't waiting for an answer.
    fn ask(&mut self) -> bool {
        let mut state = self.seats.lock();
        if self.asked.is_some() {
            return false;
        }
        let (next, by) = state.request(GameNow::Open, false);
        state.asking = next;
        self.asked = next.map(|next| (next, by));
        drop(state);
        self.asked.is_some()
    }

    /// The end of what's being asked: `how` says yes, no, or what gets lost.
    fn answer(&mut self, how: u8) {
        let Some((ask, by)) = self.asked.take() else {
            return;
        };
        self.done.push(format!("{ask:?} ended {how}"));
        let first = by.is_some_and(|(_, first)| first);
        let mut late = false;
        let since = match how {
            // Refused, before you sat there and after. Only a place on a card is.
            0 | 1 if first => {
                if how == 1 {
                    self.carry_out(ask);
                    self.get_up();
                }
                None
            }
            // The request gets lost, or is carried out later.
            2 => {
                self.late.push(ask);
                late = true;
                None
            }
            _ => self.carry_out(ask),
        };
        // An earlier request may get there while the answer is on its way.
        if !late && fastrand::bool() {
            self.carry_out_late();
        }
        // Some of the frames are quicker than the answer.
        for _ in 0..fastrand::usize(0..4) {
            self.hear();
        }
        let gone = || ApiError::Transport("gone".into());
        let lost = late || how == 3;
        let (me, mut state) = (self.me, self.seats.lock());
        state.asking = None;
        let Ask::Sit(place) = ask else {
            return state.got_up(if lost { Err(gone()) } else { Ok(()) });
        };
        let answer = match (lost, since, how) {
            (true, ..) => Err(gone()),
            (_, Some(since), _) => Ok(Some(seat(me, place, since))),
            (_, None, 1) => Err(status(ErrorCode::Forbidden, 403, "forbidden")),
            _ => Ok(None),
        };
        match by {
            Some((message, true)) => state.placed(me, place, message, NOT_OPEN, answer),
            Some((message, false)) => _ = state.sat_by(me, place, message, answer),
            None => _ = state.sat(me, place, answer.map(Option::unwrap)),
        }
    }

    /// The two rules, whatever came so far.
    fn holds(&mut self) {
        for (place, answer) in &mut self.waiting {
            if matches!(answer.try_recv(), Ok(Ok(_))) {
                self.given.push(*place);
            }
        }
        let shown = self.seats.lock().shown;
        match shown {
            Some(place) => assert!(self.given.contains(&place), "no place: {:#?}", self.done),
            None => assert!(self.phone_sat, "a game was lost: {:#?}", self.done),
        }
    }
}

/// You're at a game and press Play on cards for others, go back, lose answers, requests and the
/// connection, and sit down on your phone, in any order.
#[test]
fn whatever_order_it_comes_in_no_game_is_lost_and_none_is_shown_without_a_place() {
    for seed in 0..20_000 {
        fastrand::seed(seed);
        let (me, lantern, mut cards) = (UserId::new(), place(), [place(), place()]);
        let phone = place();
        // Half of the time it's all in one channel.
        if seed % 8 < 4 {
            cards = cards.map(|card| GamePlace {
                channel: lantern.channel,
                ..card
            });
        }
        let seats = Seats::default();
        *seats.lock() = sitting(me, lantern);
        let mut world = World {
            me,
            seats,
            held: Some((lantern, 10, Device::This)),
            second: 10,
            frames: Default::default(),
            late: Vec::new(),
            asked: None,
            waiting: Vec::new(),
            given: vec![lantern],
            phone_sat: false,
            done: vec![format!("seed {seed}")],
        };
        let with_phone = seed % 4 == 0;
        for _ in 0..14 {
            // What's pressed is mostly asked for next, and what's asked mostly ends: the orders
            // that matter are of several requests.
            let pressed = world.seats.lock().first.is_some();
            let step = match (world.asked.is_some(), pressed) {
                (true, _) if fastrand::bool() => 5,
                (false, true) if fastrand::bool() => 3,
                _ => fastrand::u8(0..12),
            };
            match step {
                0 | 1 => {
                    let place = cards[fastrand::usize(0..2)];
                    // A card at your own game is pressed another way.
                    if world.seats.lock().shown != Some(place) {
                        world.done.push(format!("pressed {place:?}"));
                        let answer = world.seats.ask_first(place, MessageId::new());
                        world.waiting.push((place, answer));
                    }
                }
                2 => {
                    world.done.push("back".into());
                    world.holds();
                    world.seats.show(Some(lantern));
                }
                3 | 4 => _ = world.ask(),
                5 | 6 => world.answer(*fastrand::choice(&[0, 1, 2, 2, 3, 4, 5, 5]).unwrap()),
                7 | 8 => world.hear(),
                9 => {
                    world.done.push("cut off".into());
                    world.seats.forget();
                    world.frames.clear();
                }
                10 => world.connect(),
                _ if with_phone && fastrand::bool() => {
                    world.done.push("on the phone".into());
                    world.sit(phone, Device::Phone);
                    world.phone_sat = true;
                }
                _ => world.carry_out_late(),
            }
            world.holds();
        }
        // It all comes to an end, and nothing gets lost any more.
        while let Some(ask) = world.late.pop() {
            world.carry_out(ask);
        }
        world.connect();
        for round in 0.. {
            assert!(round < 20, "it goes on and on: {:#?}", world.done);
            while !world.frames.is_empty() {
                world.hear();
                world.holds();
            }
            world.ask();
            if world.asked.is_none() {
                break;
            }
            world.answer(5);
            world.holds();
        }
        let shown = world.seats.lock().shown;
        let this = world.held.filter(|(.., device)| *device == Device::This);
        assert_eq!(this.map(|(at, ..)| at), shown, "{:#?}", world.done);
    }
}

#[tokio::test]
async fn a_server_without_cards_isnt_asked() {
    let place = place();
    let here = with_a_card(place, Arc::new(AtomicU16::new(200))).await;
    here.client.shared.play_cards.connected(false);
    here.game_is(place.game, GameNow::Open);
    let playing = (here.client).begin_game_by_card(place, MessageId::new(), None, no_window());
    let failed = playing.await;
    assert!(
        matches!(failed, Err(ClientError::ServerOutdated)),
        "{failed:?}"
    );
    assert_eq!(here.client.shown_game(), None);
}

// ---- against a server that answers -----------------------------------------------------

struct Here {
    client: ClientHandle,
    server: FakeServer,
    events: tokio::sync::broadcast::Receiver<ClientEvent>,
    _dir: tempfile::TempDir,
}

/// A client whose seats are kept in step with a stand-in, which gives a seat to whoever asks
/// while `answer` is 200, each a second after the one before.
async fn here(answer: Arc<AtomicU16>) -> Here {
    here_after(Duration::ZERO, answer).await
}

/// The same with a stand-in that answers only after `wait`.
async fn here_after(wait: Duration, answer: Arc<AtomicU16>) -> Here {
    let me = UserId::new();
    let taken = std::sync::Mutex::new(0);
    let server = FakeServer::start_slow(wait, move |asked| {
        let answer = answer.load(Ordering::Relaxed);
        if answer != 200 {
            let body = r#"{"error":{"code":"timed_out","message":"until later"}}"#;
            return (answer, body.into());
        }
        if asked.what.starts_with("DELETE") {
            return (204, String::new());
        }
        let req: TakeGameSeatRequest = serde_json::from_str(&asked.body).unwrap();
        let mut second = taken.lock().unwrap();
        *second += 1;
        let place = GamePlace {
            game: req.game_id,
            channel: req.channel_id,
        };
        let seat = seat(me, place, *second);
        let body = serde_json::to_string(&GameSeatResponse { seat }).unwrap();
        (200, body)
    })
    .await;
    here_at(server, me)
}

fn here_at(server: FakeServer, me: UserId) -> Here {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.db");
    let client = ClientHandle::without_tasks(&path, me, server.origin.clone()).unwrap();
    client.shared.game_seats.server_has(true);
    tokio::spawn(run(client.shared.clone()));
    let events = client.events();
    Here {
        client,
        server,
        events,
        _dir: dir,
    }
}

const T: Duration = Duration::from_secs(10);

impl Here {
    /// What was asked, once there were `n`, by its method.
    async fn asked(&self, n: usize) -> Vec<String> {
        let all = || async {
            while self.server.asked().len() < n {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let came = timeout(T, all()).await;
        assert!(came.is_ok(), "{:?}", self.server.asked());
        // Whatever comes after them isn't meant to.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let method = |what: String| what.split(' ').next().unwrap_or_default().to_owned();
        (self.server.asked().into_iter())
            .map(|a| method(a.what))
            .collect()
    }

    /// The server said on connecting that nobody plays: there's nothing to say back.
    async fn connected(&self) {
        self.hear(Heard::Snapshot(Vec::new()));
        assert_eq!(self.asked(0).await, [""; 0]);
    }

    /// What's asked next goes without an answer, and the pause after it is a long one.
    fn in_trouble(&self, answer: &AtomicU16) {
        self.client.shared.game_seats.lock().unanswered = 6;
        answer.store(500, Ordering::Relaxed);
    }

    /// How it goes with `game` now, without a window.
    fn game_is(&self, game: GameId, now: GameNow) {
        let (asks, _) = crate::games::window::asks();
        let playing = crate::games::Playing {
            has_program: false,
            came_with_server: None,
            keeps: None,
            afresh: false,
            place: None,
            now,
            wanted_inside: false,
            picture: None,
            busy: false,
            no_room: false,
            asks,
            ended: tokio::sync::watch::channel(()).1,
            #[cfg(feature = "testing")]
            asked: None,
        };
        self.client.shared.games.lock().plays.insert(game, playing);
        super::super::now(&self.client.shared, game, now);
    }

    /// The server has `game`, and it isn't open.
    fn offers(&self, game: GameId) {
        let label = |text| GameLabel::parse(text).unwrap();
        self.client
            .pretend_games(vec![yapp_protocol::games::GameDto {
                id: game,
                kind: GameKind::Web,
                name: label("Chess"),
                maker: label("Somebody"),
                version: label("1.0"),
                licence: label("MIT"),
                by_keyboard: true,
                places: Some(2),
                size: 1,
                digest: yapp_domain::GameDigest::parse(&"0".repeat(64)).unwrap(),
                program: None,
                only_in: None,
                comes_with_server: false,
            }]);
    }

    fn show(&self, place: Option<GamePlace>) {
        self.client.shared.game_seats.show(place);
        changed(&self.client.shared);
    }

    fn hear(&self, heard: Heard) {
        Seats::hear(&self.client.shared, heard);
    }
}

#[tokio::test]
async fn a_shown_game_takes_a_seat_when_it_opens_and_gives_it_up_when_it_closes() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let place = place();
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Fetching);
    here.game_is(place.game, GameNow::Opening);
    assert_eq!(here.asked(0).await, [""; 0], "not before it's open");
    here.game_is(place.game, GameNow::Open);
    assert_eq!(here.asked(1).await, ["PUT"]);
    here.game_is(place.game, GameNow::Closed);
    assert_eq!(here.asked(2).await, ["PUT", "DELETE"]);
    assert_eq!(here.client.shown_game(), None);
}

#[tokio::test]
async fn a_seat_being_given_up_isnt_another_devices() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let (me, place) = (here.client.user_id(), place());
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    here.asked(1).await;
    // The first the stand-in gave: the frame comes with it, and stays a moment longer.
    here.hear(Heard::Joined(seat(me, place, 1)));
    here.show(None);
    assert_eq!(here.asked(2).await, ["PUT", "DELETE"]);
    assert!(!here.client.plays_on_another_device());
    here.hear(Heard::Left(me, place.channel));
    here.hear(Heard::Joined(seat(me, place, 5)));
    assert!(here.client.plays_on_another_device());
}

#[tokio::test]
async fn an_idle_computer_gives_the_seat_up_until_somebodys_back() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let place = place();
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    here.asked(1).await;
    here.client.set_idle(true).await.unwrap();
    assert_eq!(here.asked(2).await, ["PUT", "DELETE"]);
    here.client.set_idle(false).await.unwrap();
    assert_eq!(here.asked(3).await, ["PUT", "DELETE", "PUT"]);
}

/// Only then does the app look more often whether somebody's back.
#[tokio::test]
async fn a_seat_goes_while_away_only_with_a_game_open_in_a_channel() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let place = place();
    here.connected().await;
    let goes = || here.client.seat_goes_while_away();
    assert!(!goes(), "no game");
    here.game_is(place.game, GameNow::Open);
    assert!(!goes(), "one that's only yours has no seat");
    here.show(Some(place));
    assert!(goes());
    here.game_is(place.game, GameNow::Stopped(GameStop::Crashed));
    assert!(!goes(), "one that stopped takes no seat");
}

/// Then a key or the mouse doesn't bring it back, whatever the page says.
#[tokio::test]
async fn a_seat_that_cant_be_taken_again_isnt_left_alone_any_more() {
    let answer = Arc::new(AtomicU16::new(200));
    let here = here(answer.clone()).await;
    let place = place();
    let left = here.client.shared.game_seats.left_alone();
    let left = || *left.borrow();
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    here.asked(1).await;
    here.client.set_idle(true).await.unwrap();
    here.asked(2).await;
    assert_eq!(left(), Some(place.game));
    here.in_trouble(&answer);
    here.client.set_idle(false).await.unwrap();
    here.asked(3).await;
    assert_eq!(left(), None, "it was asked for, in vain");
    here.client.set_idle(true).await.unwrap();
    assert_eq!(left(), Some(place.game), "away again");
}

#[tokio::test]
async fn one_request_goes_at_a_time_and_only_the_last_wish_counts() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let (first, last) = (place(), place());
    here.connected().await;
    here.game_is(first.game, GameNow::Open);
    here.game_is(last.game, GameNow::Open);
    // Pressed faster than the server can answer, on one thread: none has begun yet.
    here.show(Some(first));
    here.show(None);
    here.show(Some(last));
    assert_eq!(here.asked(1).await, ["PUT"]);
    let body = &here.server.bodies("PUT")[0];
    assert!(body.contains(&last.channel.to_string()), "{body}");
}

/// YAPP crashed or was updated and is back before the server gave up on it.
#[tokio::test]
async fn a_seat_left_from_before_a_crash_is_given_up_on_connecting() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let (me, place) = (here.client.user_id(), place());
    here.hear(Heard::Snapshot(vec![seat(me, place, 1)]));
    assert_eq!(here.asked(1).await, ["DELETE"]);
}

#[tokio::test]
async fn snapshots_that_come_together_are_answered_once_with_what_is_shown() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let (me, place) = (here.client.user_id(), place());
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    here.asked(1).await;
    // Let into three channels.
    for _ in 0..3 {
        here.hear(Heard::Snapshot(vec![seat(me, place, 1)]));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(here.asked(2).await, ["PUT", "PUT"]);
    tokio::time::sleep(TOGETHER * 2).await;
    assert_eq!(here.asked(2).await.len(), 2, "and no more");
    assert_eq!(here.client.shown_game(), Some(place));
}

/// The stand-in takes its time to answer, and the wish changes meanwhile.
#[tokio::test]
async fn whoever_goes_back_to_just_me_before_the_answer_isnt_left_shown() {
    let slow = Duration::from_millis(400);
    let here = here_after(slow, Arc::new(AtomicU16::new(200))).await;
    let (first, last) = (place(), place());
    here.connected().await;
    here.game_is(first.game, GameNow::Open);
    here.game_is(last.game, GameNow::Open);
    here.show(Some(first));
    here.asked(1).await;
    here.show(None);
    here.show(Some(last));
    here.show(None);
    assert_eq!(here.asked(1).await, ["PUT"], "it waits for the answer");
    assert_eq!(here.asked(2).await, ["PUT", "DELETE"], "and never `last`");
    tokio::time::sleep(slow * 2).await;
    assert_eq!(here.asked(2).await.len(), 2);
    assert_eq!(here.client.shown_game(), None);
}

/// The frame can come before the answer that gave the seat, and after it.
#[tokio::test]
async fn whoever_sat_at_a_game_that_was_paused_is_told_once() {
    for late in [false, true] {
        let slow = Duration::from_millis(300);
        let mut here = here_after(slow, Arc::new(AtomicU16::new(200))).await;
        let (me, place) = (here.client.user_id(), place());
        here.connected().await;
        here.show(Some(place));
        here.game_is(place.game, GameNow::Open);
        here.asked(1).await;
        if late {
            tokio::time::sleep(slow * 2).await;
        }
        here.hear(Heard::Joined(seat(me, place, 1)));
        here.hear(Heard::Paused(me, place.channel));
        let mut told = Vec::new();
        let _ = timeout(slow * 4, async {
            loop {
                if let ClientEvent::GameNotShown { place, why } = here.events.recv().await.unwrap()
                {
                    told.push((place, why));
                }
            }
        })
        .await;
        assert_eq!(told, [(place, NotShown::Paused)], "late: {late}");
        assert_eq!(here.client.shown_game(), None);
        assert_eq!(here.asked(1).await, ["PUT"], "nothing asks again");
    }
}

/// Somebody else, and a seat another device of yours has, say nothing here.
#[test]
fn a_pause_is_told_only_where_you_sat() {
    let (me, place) = (UserId::new(), place());
    let mut state = sitting(me, place);
    let ada = UserId::new();
    state.joined(me, seat(ada, place, 11), true);
    state.paused(me, ada, place.channel);
    assert_eq!((state.was_paused.take(), state.shown), (None, Some(place)));

    let mut state = State::default();
    state.joined(me, seat(me, place, 10), true);
    state.paused(me, me, place.channel);
    assert_eq!(state.was_paused.take(), None);
}

#[tokio::test]
async fn a_refusal_is_told_once_and_nothing_asks_again() {
    let mut here = here(Arc::new(AtomicU16::new(403))).await;
    let place = place();
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    let told = timeout(T, async {
        loop {
            if let ClientEvent::GameNotShown { place, why } = here.events.recv().await.unwrap() {
                return (place, why);
            }
        }
    });
    assert_eq!(told.await.unwrap(), (place, NotShown::TimedOut));
    assert_eq!(here.client.shown_game(), None);
    assert_eq!(here.client.game_now(place.game), GameNow::Open);
    here.hear(Heard::Snapshot(Vec::new()));
    tokio::time::sleep(TOGETHER * 2).await;
    assert_eq!(here.asked(1).await, ["PUT"]);
}

#[tokio::test]
async fn a_server_in_trouble_is_asked_again() {
    let answer = Arc::new(AtomicU16::new(500));
    let here = here(answer.clone()).await;
    let place = place();
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    here.asked(1).await;
    answer.store(200, Ordering::Relaxed);
    let from = Instant::now();
    assert_eq!(here.asked(2).await[..2], ["PUT", "PUT"]);
    assert!(from.elapsed() < T);
    assert_eq!(here.client.shown_game(), Some(place));
}

/// What ends being seen, and how.
type Ends = fn(&Here, GamePlace);

/// The server is in trouble, and the next time it's asked is a while away.
#[tokio::test]
async fn getting_up_doesnt_wait_out_a_pause() {
    let ways: [(&str, Ends); 3] = [
        ("kept to yourself", |here, _| {
            here.client.keep_game_to_yourself()
        }),
        ("closed", |here, place| {
            here.game_is(place.game, GameNow::Closed)
        }),
        ("broken", |here, place| {
            here.game_is(place.game, GameNow::Stopped(GameStop::Crashed))
        }),
    ];
    for (way, ends) in ways {
        let answer = Arc::new(AtomicU16::new(200));
        let here = here(answer.clone()).await;
        let place = place();
        here.connected().await;
        here.show(Some(place));
        here.in_trouble(&answer);
        here.game_is(place.game, GameNow::Open);
        assert_eq!(here.asked(1).await, ["PUT"], "{way}");
        answer.store(200, Ordering::Relaxed);
        ends(&here, place);
        let from = Instant::now();
        assert_eq!(here.asked(2).await, ["PUT", "DELETE"], "{way}");
        assert!(from.elapsed() < Duration::from_secs(2), "{way}");
    }
}

/// But one that isn't answered isn't asked over and over.
#[tokio::test]
async fn getting_up_is_asked_again_less_often_too() {
    let answer = Arc::new(AtomicU16::new(200));
    let here = here(answer.clone()).await;
    let place = place();
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    here.asked(1).await;
    here.in_trouble(&answer);
    here.show(None);
    here.asked(2).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(here.asked(2).await, ["PUT", "DELETE"]);
}

/// Nor does whoever connects again, or presses once more, wait for that long.
#[tokio::test]
async fn a_new_wish_or_connection_cuts_a_long_pause_short() {
    let news: [(&str, Ends); 2] = [
        ("connected again", |here, _| {
            here.client.shared.game_seats.forget();
            here.hear(Heard::Snapshot(Vec::new()));
        }),
        ("pressed again", |here, place| here.show(Some(place))),
    ];
    for (what, comes) in news {
        let answer = Arc::new(AtomicU16::new(200));
        let here = here(answer.clone()).await;
        let place = place();
        here.connected().await;
        here.show(Some(place));
        here.in_trouble(&answer);
        here.game_is(place.game, GameNow::Open);
        here.asked(1).await;
        answer.store(200, Ordering::Relaxed);
        comes(&here, place);
        assert_eq!(here.asked(2).await, ["PUT", "PUT"], "{what}");
        assert_eq!(here.client.shown_game(), Some(place), "{what}");
    }
}

/// The window's program isn't there: these games never open by themselves.
fn no_window() -> GameWindow {
    GameWindow {
        program: "/nowhere/yapp-game".into(),
        data_dir: "/nowhere".into(),
        may_open: crate::MayOpen::default(),
    }
}

#[tokio::test]
async fn just_me_wins_also_over_a_game_that_is_shown() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let place = place();
    here.connected().await;
    here.show(Some(place));
    here.game_is(place.game, GameNow::Open);
    here.asked(1).await;
    let alone = here.client.play_game(place.game, no_window());
    alone.await.unwrap();
    assert_eq!(here.client.shown_game(), None);
    assert_eq!(here.asked(2).await, ["PUT", "DELETE"]);
}

/// Each press runs as a job of its own, and they may pass each other.
#[tokio::test]
async fn what_was_pressed_last_counts_whichever_runs_first() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let place = place();
    here.game_is(place.game, GameNow::Open);
    let shown = here.client.play_game_in(place, no_window());
    let alone = here.client.play_game(place.game, no_window());
    alone.await.unwrap();
    shown.await.unwrap();
    assert_eq!(here.client.shown_game(), None);

    let alone = here.client.play_game(place.game, no_window());
    let shown = here.client.play_game_in(place, no_window());
    shown.await.unwrap();
    alone.await.unwrap();
    assert_eq!(here.client.shown_game(), Some(place));
}

/// One the server doesn't have changes nothing about the one you're seen at.
#[tokio::test]
async fn a_game_that_isnt_there_shows_nothing() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let (first, gone) = (place(), place());
    here.game_is(first.game, GameNow::Open);
    here.show(Some(first));
    let failed = here.client.play_game_in(gone, no_window()).await;
    assert!(matches!(failed, Err(ClientError::NotFound)), "{failed:?}");
    assert_eq!(here.client.shown_game(), Some(first));
}

/// Joining branches once left it out: then no server tells the app of any of this.
#[test]
fn the_app_names_playing_together() {
    let origin = url::Url::parse("http://127.0.0.1:1").unwrap();
    let config = ClientConfig::new(origin, "/nowhere".into());
    assert!(config.features.contains(&GAMES_TOGETHER));
}

// ---- who plays where -------------------------------------------------------------------

/// Who plays in a channel you were just let into may be told before the list has it.
#[tokio::test]
async fn a_seat_in_a_channel_the_list_doesnt_have_yet_is_kept() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let (ada, place) = (UserId::new(), place());
    here.hear(Heard::Snapshot(vec![seat(ada, place, 1)]));
    let before = ListWorkspacesResponse {
        workspaces: Vec::new(),
        direct: Vec::new(),
    };
    here.client.shared.store_directory(before).await.unwrap();
    let games = here.client.games_played_in(place.channel);
    assert_eq!(games[0].players, [ada]);
}

#[tokio::test]
async fn a_channels_games_are_told_by_game_in_the_order_people_sat_down() {
    let here = here(Arc::new(AtomicU16::new(200))).await;
    let (lantern, other_channel) = (place(), place());
    let pong = GamePlace {
        game: GameId::new(),
        ..lantern
    };
    let [ada, bo, mira, cy] = std::array::from_fn(|_| UserId::new());
    here.hear(Heard::Snapshot(vec![
        seat(bo, lantern, 3),
        seat(mira, pong, 2),
        seat(ada, lantern, 1),
        seat(cy, other_channel, 0),
    ]));
    let played = |here: &Here| -> Vec<_> {
        let games = here.client.games_played_in(lantern.channel);
        games.into_iter().map(|g| (g.game.id, g.players)).collect()
    };
    let both = [(lantern.game, vec![ada, bo]), (pong.game, vec![mira])];
    assert_eq!(played(&here), both);
    assert_eq!(here.client.game_of(cy).unwrap().game.id, other_channel.game);

    here.client.shared.set_blocked(ada, true);
    let without = [(pong.game, vec![mira]), (lantern.game, vec![bo])];
    assert_eq!(played(&here), without, "whom you blocked isn't there");
    assert_eq!(here.client.game_of(ada), None);

    here.hear(Heard::Left(mira, other_channel.channel));
    assert_eq!(played(&here), without, "not from there");
    here.hear(Heard::Left(mira, pong.channel));
    assert_eq!(played(&here), [(lantern.game, vec![bo])]);
    here.hear(Heard::Joined(seat(bo, pong, 9)));
    assert_eq!(played(&here), [(pong.game, vec![bo])], "one seat each");
    assert!(here.client.shared.game_seats.forget());
    assert_eq!(played(&here), []);
}

/// What a page says is for where it's seen then, and for nowhere else.
#[test]
fn a_page_is_heard_where_its_seen_and_on_the_way_there_only_if_it_just_opened() {
    let (me, den) = (UserId::new(), place());
    let general = GamePlace {
        channel: ChannelId::new(),
        ..den
    };
    let sits = |state: &mut State, place: GamePlace, second| {
        let table = Some(GameTableId::new());
        let seat = seat(me, place, second);
        state.sat(me, place, Ok(GameSeatDto { table, ..seat }));
        state.seated().unwrap()
    };
    let mut state = State::default();
    assert_eq!(state.stay_of(den.game), None, "played alone");
    state.wish(Some(den));
    let on_its_way = state.stay_of(den.game).unwrap();
    assert_eq!(state.stay_of(GameId::new()), None);
    let first = sits(&mut state, den, 1);
    assert!(on_its_way.is_at(first));
    let there = state.stay_of(den.game).unwrap();
    assert!(there.is_at(first));
    // Away and back, or a server that was away: another table, and you went nowhere.
    state.seat = Seat::None;
    let away = state.stay_of(den.game).unwrap();
    let back = sits(&mut state, den, 2);
    assert!(there.is_at(back) && away.is_at(back));
    // Play on a message in the same channel: maybe at another table.
    state.wish_by(den, Some(MessageId::new()));
    let other = sits(&mut state, den, 3);
    assert!(!there.is_at(other) && !away.is_at(other));

    let there = state.stay_of(den.game).unwrap();
    state.wish(Some(general));
    assert_eq!(
        state.stay_of(den.game),
        None,
        "it may still speak of the den"
    );
    let moved = sits(&mut state, general, 4);
    assert!(!there.is_at(moved));
    assert!(state.stay_of(den.game).unwrap().is_at(moved));
    state.wish(None);
    assert_eq!(state.stay_of(den.game), None, "kept to yourself");
    state.seat = Seat::None;
    state.wish(Some(general));
    assert_eq!(state.stay_of(den.game), None);

    // The answer about the den comes only after Play was pressed for #general.
    state.wish(Some(den));
    let late = Ok(GameSeatDto {
        table: Some(GameTableId::new()),
        ..seat(me, den, 5)
    });
    state.wish(Some(general));
    state.sat(me, den, late);
    assert_eq!(
        state.stay_of(den.game),
        None,
        "its page is still at the den"
    );

    // Closed and opened again it comes from nowhere.
    state.wish(None);
    state.forget_table(den.game);
    state.wish(Some(general));
    let opened = state.stay_of(den.game).unwrap();
    assert!(opened.is_at(sits(&mut state, general, 6)));
}

// ---- the table -------------------------------------------------------------------------

#[test]
fn a_page_may_talk_at_the_table_for_as_long_as_you_are_seen_there() {
    let (me, place) = (UserId::new(), place());
    let table = GameTableId::new();
    let answer = |second, table| {
        let seat = seat(me, place, second);
        Ok(GameSeatDto { table, ..seat })
    };
    let mut state = State::default();
    state.wish(Some(place));
    assert_eq!(state.seated(), None);
    state.sat(me, place, answer(1, Some(table)));
    let first = state.seated().unwrap();
    assert_eq!((first.game, first.table), (place.game, table));
    // The gateway's line dropped and came back: the same table all the while, and an answer
    // that lets in who was turned away meanwhile.
    state.connected = false;
    assert_eq!(state.seated(), Some(first));
    state.snapshot(me, vec![seat(me, place, 1)], true);
    assert_eq!(state.seated(), Some(first));
    state.sat(me, place, answer(1, Some(table)));
    let again = state.seated().unwrap();
    assert!(again.table == table && again != first);
    // Kept to yourself: at once, not only when the server answered.
    state.wish(None);
    assert_eq!(state.seated(), None);
    // The server ended it.
    state.wish(Some(place));
    state.sat(me, place, answer(2, Some(table)));
    state.joined(me, seat(me, place, 2), true);
    state.left(me, me, place.channel);
    assert_eq!(state.seated(), None);
    // One that knows no tables.
    state.wish(Some(place));
    state.sat(me, place, answer(3, None));
    assert_eq!(state.seated(), None);
}
