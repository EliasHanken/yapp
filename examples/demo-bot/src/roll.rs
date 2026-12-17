//! `/roll`: roll dice for everyone to see, with two buttons under the result: **Roll
//! again** (rolls once more and changes this message in place, with a quiet line of the
//! rolls before) and **Only me** (a roll only the one who pressed it sees). The buttons
//! carry what they need in their `custom_id` (`roll-again:2d6/3/7,12,2`: the dice, how
//! many rolls so far, and the latest totals, newest first), so the bot keeps no state.

use yapp_bot::{Interaction, Message, Result};

use crate::dice::{Dice, NotDice, Roll};

/// Button routes.
pub const AGAIN: &str = "roll-again";
pub const ONLY_ME: &str = "roll-me";

/// Earlier totals the note shows.
const EARLIER_SHOWN: usize = 3;

/// `/roll [dice]`: its `dice` option, or (from an older app) the text after it.
pub async fn command(i: Interaction) -> Result<()> {
    let spec = i.text_option("dice").unwrap_or(i.text()).to_owned();
    match Dice::parse(&spec) {
        Ok(dice) => {
            let rolls = Rolls::first(dice.roll(face));
            let message = result_message(&i.user().display_name, &rolls);
            i.reply(message).await.map(drop)
        }
        Err(NotDice) => i.reply_private(NotDice.to_string()).await,
    }
}

/// **Roll again**: the same message, rolled once more by whoever pressed it.
pub async fn again(i: Interaction) -> Result<()> {
    let Some(before) = Before::parse(i.custom_data()) else {
        return i.reply_private(NotDice.to_string()).await;
    };
    let roll = before.dice.roll(face);
    let rolls = before.then(roll);
    let message = result_message(&i.user().display_name, &rolls);
    i.update(message).await.map(drop)
}

/// **Only me**.
pub async fn only_me(i: Interaction) -> Result<()> {
    match Dice::parse(i.custom_data()) {
        Ok(dice) => {
            let roll = dice.roll(face);
            i.reply_private(format!("You rolled {roll}")).await
        }
        Err(NotDice) => i.reply_private(NotDice.to_string()).await,
    }
}

/// A message's rolls: the dice, how many so far, and the latest totals (newest first;
/// the first is the roll the message shows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rolls {
    pub roll: Roll,
    pub count: u32,
    pub earlier: Vec<u32>,
}

impl Rolls {
    fn first(roll: Roll) -> Rolls {
        Rolls {
            roll,
            count: 1,
            earlier: Vec::new(),
        }
    }

    /// The button's data for the next roll.
    fn data(&self) -> String {
        let totals: Vec<String> = std::iter::once(self.roll.total())
            .chain(self.earlier.iter().copied())
            .take(EARLIER_SHOWN + 1)
            .map(|t| t.to_string())
            .collect();
        format!("{}/{}/{}", self.roll.dice, self.count, totals.join(","))
    }

    /// The quiet line: how many rolls and the ones before, once there are some.
    fn note(&self) -> Option<String> {
        if self.count < 2 || self.earlier.is_empty() {
            return None;
        }
        let earlier: Vec<String> = (self.earlier.iter().take(EARLIER_SHOWN))
            .map(u32::to_string)
            .collect();
        Some(format!(
            "Rolled {} times · earlier {}",
            self.count,
            earlier.join(", ")
        ))
    }
}

/// The rolls a Roll again button carried.
struct Before {
    dice: Dice,
    count: u32,
    totals: Vec<u32>,
}

impl Before {
    /// What a Roll again button carried: `2d6`, or `2d6/3/7,12,2`.
    fn parse(data: &str) -> Option<Before> {
        let mut parts = data.splitn(3, '/');
        let dice = Dice::parse(parts.next()?).ok()?;
        let count = parts.next().map_or(Some(1), |c| c.parse().ok())?;
        let totals = match parts.next() {
            Some(t) => t
                .split(',')
                .map(str::parse)
                .collect::<Result<Vec<u32>, _>>()
                .ok()?,
            None => Vec::new(),
        };
        Some(Before {
            dice,
            count,
            totals,
        })
    }

    fn then(self, roll: Roll) -> Rolls {
        Rolls {
            roll,
            count: self.count.saturating_add(1),
            earlier: self.totals,
        }
    }
}

/// What everyone sees: the latest roll, a quiet line of the ones before, its buttons.
pub fn result_message(who: &str, rolls: &Rolls) -> Message {
    let message = Message::text(format!("{who} rolled {}", rolls.roll));
    let message = match rolls.note() {
        Some(note) => message.note(note),
        None => message,
    };
    message
        .primary(format!("{AGAIN}:{}", rolls.data()), "Roll again")
        .button(format!("{ONLY_ME}:{}", rolls.roll.dice), "Only me")
}

/// A fair face from 1 to `sides`.
fn face(sides: u32) -> u32 {
    fastrand::u32(1..=sides)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_bot::types::ComponentDto;

    const TWO_D6: Dice = Dice { count: 2, sides: 6 };

    fn parts(m: &Message) -> (Vec<&str>, Option<&str>) {
        let mut ids = Vec::new();
        let mut note = None;
        for c in &m.components {
            match c {
                ComponentDto::Button(b) => ids.push(b.custom_id.as_str()),
                ComponentDto::Note(n) => note = Some(n.text.as_str()),
                _ => {}
            }
        }
        (ids, note)
    }

    #[test]
    fn the_first_roll_names_the_roller_and_carries_the_dice_in_its_buttons() {
        let rolls = Rolls::first(TWO_D6.roll(|_| 4));
        let m = result_message("Alice", &rolls);
        assert_eq!(m.body, "Alice rolled 2d6: 4 + 4 = 8");
        let (ids, note) = parts(&m);
        assert_eq!(ids, ["roll-again:2d6/1/8", "roll-me:2d6"]);
        assert_eq!(note, None, "nothing before it yet");
    }

    #[test]
    fn rolling_again_keeps_count_and_the_latest_totals() {
        let before = Before::parse("2d6/2/12,2").unwrap();
        let mut faces = [4, 3].into_iter();
        let rolls = before.then(TWO_D6.roll(|_| faces.next().unwrap()));
        let m = result_message("Elias", &rolls);
        assert_eq!(m.body, "Elias rolled 2d6: 4 + 3 = 7");
        let (ids, note) = parts(&m);
        assert_eq!(note, Some("Rolled 3 times · earlier 12, 2"));
        assert_eq!(ids, ["roll-again:2d6/3/7,12,2", "roll-me:2d6"]);
    }

    #[test]
    fn the_button_carries_only_a_few_totals_and_reads_old_ones() {
        let before = Before::parse("1d6/9/1,2,3,4").unwrap();
        let rolls = before.then(Dice { count: 1, sides: 6 }.roll(|_| 6));
        assert_eq!(rolls.data(), "1d6/10/6,1,2,3");
        assert_eq!(rolls.note().unwrap(), "Rolled 10 times · earlier 1, 2, 3");
        // A button from before this version: just the dice.
        let old = Before::parse("2d6").unwrap();
        assert_eq!((old.count, old.totals.len()), (1, 0));
        for bad in ["lots", "2d6/x", "2d6/2/a,b", "2d6/2/"] {
            assert!(Before::parse(bad).is_none(), "{bad:?}");
        }
    }
}
