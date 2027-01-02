//! Playing together, pretended for a picture: no game runs here, and nobody has to sit at
//! one. The people are the server's, so they have their names and faces.

use gpui::{App, Context};
use time::OffsetDateTime;
use yapp_client_core::{GameNow, GamePlace, GameStop};
use yapp_domain::{GameId, GameLabel, GameScore, GameTableId, UserId};
use yapp_protocol::game_seats::{GameSeatDto, SeatGameDto};
use yapp_protocol::games::{GameDto, GameKind};
use yapp_protocol::play_cards::PlayCardDto;

use super::steps::{Card, Playing, Stands, Table};
use crate::games;
use crate::shell::Shell;

/// The game called `name`, on the list from now on.
fn game(shell: &Shell, name: &str) -> Result<GameDto, String> {
    let mut list: Vec<GameDto> = shell.client.games().to_vec();
    if let Some(game) = list.iter().find(|g| g.name.as_str() == name) {
        return Ok(game.clone());
    }
    let label = |text: &str| GameLabel::parse(text).map_err(|e| format!("{text}: {e}"));
    let digest = "0".repeat(64);
    let game = GameDto {
        id: GameId::new(),
        kind: GameKind::Web,
        name: label(name)?,
        maker: label("Somebody")?,
        version: label("1.0")?,
        licence: label("MIT")?,
        by_keyboard: true,
        places: None,
        size: 1,
        digest: yapp_domain::GameDigest::parse(&digest).map_err(|e| e.to_string())?,
        program: None,
        only_in: None,
        comes_with_server: false,
    };
    list.push(game.clone());
    shell.client.pretend_games(list);
    Ok(game)
}

fn user(shell: &Shell, who: &str) -> Result<UserId, String> {
    if who == "you" {
        return Ok(shell.client.user_id());
    }
    let known = shell.client.known_user_named(who);
    known
        .map(|user| user.id)
        .ok_or_else(|| format!("nobody here is called {who}"))
}

/// So it stands with the open channel's messages that ask people to a game. Each person sits at
/// one table: the last that names them.
pub(super) fn cards(shell: &mut Shell, cards: &[Card], cx: &mut App) -> Result<(), String> {
    games::pretend_window(cx);
    let channel = shell.channel.ok_or("no channel is open")?;
    let list = shell.list.as_mut().ok_or("no messages yet")?;
    let rows: Vec<_> = (0..list.len()).filter_map(|ix| list.row(ix)).collect();
    let asking: Vec<_> = (rows.into_iter())
        .filter_map(|row| Some((row.id?, row.play?)))
        .collect();
    if asking.len() < cards.len() {
        let there = asking.len();
        return Err(format!("only {there} messages here ask people to a game"));
    }
    let now = OffsetDateTime::now_utc();
    let mut seats = Vec::new();
    for ((message, card), Card { stands, people }) in asking.into_iter().zip(cards) {
        let table = GameTableId::new();
        for who in people {
            seats.push(GameSeatDto {
                user_id: user(shell, who)?,
                channel_id: channel,
                game: card.game.clone(),
                since: now + time::Duration::seconds(seats.len() as i64),
                table: Some(table),
                score: None,
            });
        }
        let late = *stands == Stands::Late;
        let card = PlayCardDto {
            table: Some(table),
            until: now + time::Duration::minutes(if late { -5 } else { 40 }),
            began: matches!(stands, Stands::Plays | Stands::Over),
            ..card
        };
        shell.client.pretend_play_card(message, card);
    }
    shell.client.pretend_game_seats(seats);
    Ok(())
}

/// These people play these games in the open channel, and nobody else. `bob=4_of_6_tries`: his
/// game says so, with spaces for the lines.
pub(super) fn seat(shell: &mut Shell, tables: &[Table], cx: &mut App) -> Result<(), String> {
    games::pretend_window(cx);
    let channel = shell.channel.ok_or("no channel is open")?;
    let mut seats = Vec::new();
    for Table { game: name, people } in tables {
        let game = game(shell, name)?;
        for who in people {
            let (who, score) = match who.split_once('=') {
                Some((who, score)) => (who, Some(score.replace('_', " "))),
                None => (who.as_str(), None),
            };
            let user = user(shell, who)?;
            let score = score.map(|s| GameScore::parse(&s).map_err(|e| format!("{s}: {e}")));
            seats.push(GameSeatDto {
                user_id: user,
                channel_id: channel,
                game: SeatGameDto {
                    id: game.id,
                    name: game.name.clone(),
                    kind: game.kind,
                    places: None,
                },
                since: OffsetDateTime::now_utc() + time::Duration::seconds(seats.len() as i64),
                table: None,
                score: score.transpose()?,
            });
        }
    }
    shell.client.pretend_game_seats(seats);
    Ok(())
}

/// It goes so with your own, shown in the open channel.
pub(super) fn yours(
    shell: &mut Shell,
    name: &str,
    how: Playing,
    cx: &mut Context<Shell>,
) -> Result<(), String> {
    games::pretend_window(cx);
    let channel = shell.channel.ok_or("no channel is open")?;
    let game = game(shell, name)?.id;
    let now = match how {
        Playing::Getting => GameNow::Fetching,
        Playing::Open => GameNow::Open,
        Playing::Stopped => GameNow::Stopped(GameStop::Crashed),
        Playing::Closed => GameNow::Closed,
    };
    let place = (now != GameNow::Closed).then_some(GamePlace { game, channel });
    shell.client.pretend_shown_game(place);
    shell.client.pretend_game_now(game, now);
    // Where games stand in the window (`games-inside`), this one does.
    if let Some(place) = place {
        shell.game_begins(place, cx);
    }
    Ok(())
}
