//! What people are told privately, and what the buttons are called.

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
