//! What people are told privately, and what the buttons are called.

use time::Date;
use yapp_bot::Interaction;

use super::game::Press;

/// Routes of the buttons. What follows one says which move or question it's for, never
/// anything people shouldn't know.
pub const JOIN: &str = "join";
pub const START: &str = "start";
pub const CANCEL: &str = "cancel";
pub const DROP: &str = "drop";
pub const ANSWER: &str = "answer";
pub const AGAIN: &str = "again";
pub const ROUTES: [&str; 6] = [JOIN, START, CANCEL, DROP, ANSWER, AGAIN];

/// The buttons of the panel. What follows [`PLAY`] is the game.
pub const PLAY: &str = "play";
pub const RULES: &str = "rules";

pub const THE_RULES: &str = "A duel won is 3 points, a draw 1. In a quiz the first three get 3, 2 and 1, if at least two play. Each channel has its own scores, and every month starts at nothing. Daily puzzles count by themselves: /daily shows who's ahead.";
pub const OVER: &str = "This one is over. Start another with /duel or /quiz.";
pub const YOUR_OWN_DUEL: &str = "This one is yours: someone else has to take it.";
pub const TAKEN: &str = "Someone was quicker. Start your own with /duel.";
pub const NOT_YOUR_DUEL: &str = "Only the person who asked can call it off.";
pub const NOT_PLAYING: &str = "This duel is between the two of them. Start your own with /duel.";
pub const NOT_YOUR_TURN: &str = "It's not your turn yet.";
pub const COLUMN_FULL: &str = "That column is full. Pick another.";
pub const NOT_YOUR_QUIZ: &str = "Only the person who started the quiz can do that.";
pub const TOO_LATE: &str = "Too late: time was up for that question.";
pub const QUIZ_FULL: &str = "This quiz is full. Join the next one.";
pub const STARTING: &str = "I'm just starting up. Try again in a moment.";
pub const ONE_QUIZ_HERE: &str = "There's a quiz on here already. Join that one.";
pub const TWO_DUELS_HERE: &str = "Two duels are on here already. Wait until one is over.";
pub const BUSY: &str = "A lot is being played in this workspace. Try again in a few minutes.";
pub const ONE_EACH: &str = "You have one open already. Finish it or call it off first.";
pub const STARTED_A_LOT: &str = "You've started a lot of games. Try again in a few minutes.";
pub const NO_SCORES: &str = "Nobody has scored here this month. Start with /duel or /quiz.";
pub const SCORES_ABOVE: &str = "The scores were posted here a moment ago. Look a bit further up.";

/// `/daily`. The example's game is made up: none is named here.
pub const NO_RESULT: &str = "I can't find a result in that. Paste it as the game gives it, with a line like: Somegame 123 4/6";
pub const ONE_AT_A_TIME: &str = "There's more than one result in that. Paste them one at a time.";
pub const ON_THE_CARD: &str = "Counted. It's on this puzzle's card, a bit further up.";
pub const NO_CARD_YET: &str =
    "Your result counts, but I can't post its card just now. Paste it again in a moment.";
pub const SAME_RESULT: &str = "That one is on the card already.";
pub const FIRST_STAYS: &str =
    "Your first result for this puzzle stays: it can be changed for ten minutes.";
pub const TOO_OLD: &str = "That puzzle is too old to count: only today's and yesterday's do.";
pub const ANOTHER_DAY: &str = "That isn't the puzzle people here are on, so it doesn't count yet. If it's today's, paste it again once someone else has it too.";
pub const PASTED_A_LOT: &str = "You've pasted a lot of results. Try again in an hour.";
pub const MANY_RESULTS: &str = "A lot of results came in just now. Try again in a few minutes.";
pub const STARTED_ENOUGH: &str = "You've started as many daily games as one person can. If someone else pastes this one first, you can join in.";
pub const NOT_KEPT: &str = "I couldn't keep that just now. Try again in a moment.";
pub const GAME_FULL: &str =
    "Fifty people have results for this game here, and that's all I can keep.";
pub const NO_ROOM_FOR_A_GAME: &str =
    "There are too many daily games here already. One that nobody plays any more makes room later.";
pub const NO_DAILY: &str =
    "No daily results here yet. Finish a puzzle, then send /daily and paste your result.";

/// A game that's hidden in a channel.
pub fn hidden(until: Date) -> String {
    let (day, month) = (until.day(), until.month());
    format!("This game's card was deleted here, so it's off in this channel until {day} {month}.")
}

/// The press `i` is, on `route`; none if its button is from another version.
pub fn press(route: &str, i: &Interaction) -> Option<Press> {
    read(route, i.custom_data())
}

fn read(route: &str, data: &str) -> Option<Press> {
    let mut numbers = data.split('-').map(str::parse::<usize>);
    let mut number = || numbers.next()?.ok();
    Some(match route {
        JOIN => Press::Join,
        START => Press::Start,
        CANCEL => Press::Cancel,
        AGAIN => Press::Again,
        DROP => Press::Drop {
            turn: number()?,
            column: number()?,
        },
        ANSWER => Press::Answer {
            round: u32::try_from(number()?).ok()?,
            question: number()?,
            place: number()?,
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_button_says_what_was_pressed_or_nothing() {
        let turn = Press::Drop {
            turn: 12,
            column: 4,
        };
        assert_eq!(read(DROP, "12-4"), Some(turn));
        let answer = Press::Answer {
            round: 2,
            question: 0,
            place: 3,
        };
        assert_eq!(read(ANSWER, "2-0-3"), Some(answer));
        for (route, data) in [(DROP, ""), (DROP, "3"), (ANSWER, "1-x-2"), ("other", "")] {
            assert_eq!(read(route, data), None, "{route}:{data}");
        }
    }
}
