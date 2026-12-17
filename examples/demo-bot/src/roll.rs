//! `/roll`: roll dice for everyone to see, with two buttons under the result: **Roll
//! again** (a new roll, in the channel) and **Only me** (a roll only the one who pressed
//! it sees). The buttons carry the dice in their `custom_id` (`roll-again:2d6`), so the
//! bot keeps no state for them.

use yapp_bot::{Interaction, Message, Result};

use crate::dice::{Dice, NotDice};

/// Button routes.
pub const AGAIN: &str = "roll-again";
pub const ONLY_ME: &str = "roll-me";

/// `/roll [dice]`: its `dice` option, or (from an older app) the text after it.
pub async fn command(i: Interaction) -> Result<()> {
    roll_in_channel(i, |i| i.text_option("dice").unwrap_or(i.text())).await
}

/// **Roll again**.
pub async fn again(i: Interaction) -> Result<()> {
    roll_in_channel(i, |i| i.custom_data()).await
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

/// What the person who rolled sees, and everyone else: the roll and its buttons.
pub fn result_message(who: &str, dice: Dice, roll: &crate::dice::Roll) -> Message {
    Message::text(format!("{who} rolled {roll}"))
        .primary(format!("{AGAIN}:{dice}"), "Roll again")
        .button(format!("{ONLY_ME}:{dice}"), "Only me")
}

async fn roll_in_channel(i: Interaction, spec: impl Fn(&Interaction) -> &str) -> Result<()> {
    match Dice::parse(spec(&i)) {
        Ok(dice) => {
            let roll = dice.roll(face);
            let message = result_message(&i.user().display_name, dice, &roll);
            i.reply(message).await.map(drop)
        }
        Err(NotDice) => i.reply_private(NotDice.to_string()).await,
    }
}

/// A fair face from 1 to `sides`.
fn face(sides: u32) -> u32 {
    fastrand::u32(1..=sides)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_bot::types::ComponentDto;

    #[test]
    fn the_result_names_the_roller_and_carries_the_dice_in_its_buttons() {
        let dice = Dice { count: 2, sides: 6 };
        let m = result_message("Alice", dice, &dice.roll(|_| 4));
        assert_eq!(m.body, "Alice rolled 2d6: 4 + 4 = 8");
        let ids: Vec<&str> = m
            .components
            .iter()
            .map(|c| match c {
                ComponentDto::Button(b) => b.custom_id.as_str(),
                _ => "",
            })
            .collect();
        assert_eq!(ids, ["roll-again:2d6", "roll-me:2d6"]);
    }
}
