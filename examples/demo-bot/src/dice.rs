//! Dice: reading `2d6` and rolling it. Pure, with the random numbers passed in, so it's
//! tested without luck.

use std::fmt;

/// The most dice in one roll, and the fewest and most sides a die may have.
pub const MAX_DICE: u32 = 20;
pub const MIN_SIDES: u32 = 2;
pub const MAX_SIDES: u32 = 1000;

/// What `/roll` rolls when given nothing.
pub const DEFAULT: Dice = Dice { count: 1, sides: 6 };

/// How many dice of how many sides: `2d6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dice {
    pub count: u32,
    pub sides: u32,
}

/// What a person types that isn't dice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotDice;

impl fmt::Display for NotDice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "I roll dice written like 2d6 or d20: up to {MAX_DICE} dice of \
             {MIN_SIDES} to {MAX_SIDES} sides."
        )
    }
}

impl Dice {
    /// `2d6`, `d20` (one die) or nothing (one six-sided die); case and surrounding space
    /// don't matter.
    pub fn parse(text: &str) -> Result<Dice, NotDice> {
        let text = text.trim().to_ascii_lowercase();
        if text.is_empty() {
            return Ok(DEFAULT);
        }
        let (count, sides) = text.split_once('d').ok_or(NotDice)?;
        let count = if count.is_empty() {
            1
        } else {
            count.parse().map_err(|_| NotDice)?
        };
        let sides = sides.parse().map_err(|_| NotDice)?;
        let dice = Dice { count, sides };
        let fits = (1..=MAX_DICE).contains(&count) && (MIN_SIDES..=MAX_SIDES).contains(&sides);
        fits.then_some(dice).ok_or(NotDice)
    }

    /// Roll, taking each die's face from `face(sides)`, which returns 1 to `sides`.
    pub fn roll(self, mut face: impl FnMut(u32) -> u32) -> Roll {
        Roll {
            dice: self,
            faces: (0..self.count).map(|_| face(self.sides)).collect(),
        }
    }
}

impl fmt::Display for Dice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}d{}", self.count, self.sides)
    }
}

/// The dice, and the face each came up with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roll {
    pub dice: Dice,
    pub faces: Vec<u32>,
}

impl Roll {
    pub fn total(&self) -> u32 {
        self.faces.iter().sum()
    }
}

impl fmt::Display for Roll {
    /// `2d6: 3 + 5 = 8`, or `1d20: 17` for one die.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.dice)?;
        if let [only] = self.faces[..] {
            return write!(f, "{only}");
        }
        let faces: Vec<String> = self.faces.iter().map(u32::to_string).collect();
        write!(f, "{} = {}", faces.join(" + "), self.total())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dice_are_read_the_usual_way() {
        assert_eq!(Dice::parse("2d6"), Ok(Dice { count: 2, sides: 6 }));
        assert_eq!(
            Dice::parse(" D20 "),
            Ok(Dice {
                count: 1,
                sides: 20
            })
        );
        assert_eq!(Dice::parse(""), Ok(DEFAULT));
        assert_eq!(
            Dice::parse("20d1000"),
            Ok(Dice {
                count: 20,
                sides: 1000
            })
        );
    }

    #[test]
    fn anything_else_is_not_dice() {
        for text in [
            "0d6", "21d6", "2d1", "2d1001", "2x6", "d", "2d", "-1d6", "lots", "2d6+1",
        ] {
            assert_eq!(Dice::parse(text), Err(NotDice), "{text:?}");
        }
    }

    #[test]
    fn a_roll_sums_its_faces_and_says_them() {
        let mut faces = [3, 5].into_iter();
        let roll = Dice { count: 2, sides: 6 }.roll(|_| faces.next().unwrap_or(1));
        assert_eq!(roll.total(), 8);
        assert_eq!(roll.to_string(), "2d6: 3 + 5 = 8");
        let one = Dice {
            count: 1,
            sides: 20,
        }
        .roll(|_| 17);
        assert_eq!(one.to_string(), "1d20: 17");
    }

    #[test]
    fn faces_are_asked_for_with_the_number_of_sides() {
        let roll = Dice {
            count: 3,
            sides: 12,
        }
        .roll(|sides| sides);
        assert_eq!(roll.faces, vec![12, 12, 12]);
    }
}
