//! The duel's board: five columns, since a message holds five buttons, and six high. A
//! disc falls to the lowest free place in its column.

pub const COLUMNS: usize = 5;
pub const ROWS: usize = 6;
/// How many in a row win.
const FOUR: usize = 4;

/// Whose disc: who moved first, or second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    First,
    Second,
}

impl Side {
    /// Who makes move `n`, counted from 0.
    pub fn of_move(n: usize) -> Side {
        [Side::First, Side::Second][n % 2]
    }

    pub fn other(self) -> Side {
        match self {
            Side::First => Side::Second,
            Side::Second => Side::First,
        }
    }

    /// Told apart by shape as well as colour.
    pub fn disc(self) -> char {
        match self {
            Side::First => '🔵',
            Side::Second => '🔶',
        }
    }
}

const EMPTY: char = '⚪';
/// The four that won.
const WINNING: char = '🌟';
const NUMBERS: &str = "1️⃣2️⃣3️⃣4️⃣5️⃣";

/// A place: its row from the bottom, and its column.
type Place = (usize, usize);

#[derive(Debug, Default)]
pub struct Board([[Option<Side>; COLUMNS]; ROWS]);

impl Board {
    /// The board after `moves`, each a column from 0. One that can't be made is left out.
    pub fn after(moves: &[u8]) -> Board {
        let mut board = Board::default();
        for (n, column) in moves.iter().enumerate() {
            let column = usize::from(*column);
            if let Some(row) = board.landing(column) {
                board.0[row][column] = Some(Side::of_move(n));
            }
        }
        board
    }

    /// The row a disc in `column` would fall to; none if it's full or no column.
    fn landing(&self, column: usize) -> Option<usize> {
        (0..ROWS).find(|row| matches!(self.0[*row].get(column), Some(None)))
    }

    pub fn has_room(&self, column: usize) -> bool {
        self.landing(column).is_some()
    }

    pub fn is_full(&self) -> bool {
        (0..COLUMNS).all(|column| !self.has_room(column))
    }

    fn at(&self, (row, column): Place) -> Option<Side> {
        *self.0.get(row)?.get(column)?
    }

    /// Every place that is part of four in a row; empty while nobody has won. One move can
    /// finish more than one four.
    pub fn winning(&self) -> Vec<Place> {
        let mut winning = Vec::new();
        for from in places() {
            let Some(side) = self.at(from) else { continue };
            for (up, right) in [(0, 1), (1, 0), (1, 1), (1, -1)] {
                let four: Vec<Place> = (0..FOUR as isize)
                    .filter_map(|n| {
                        let row = from.0.checked_add_signed(n * up)?;
                        let column = from.1.checked_add_signed(n * right)?;
                        (self.at((row, column)) == Some(side)).then_some((row, column))
                    })
                    .collect();
                if four.len() == FOUR {
                    winning.extend(four);
                }
            }
        }
        winning
    }

    /// The board as lines of text, the numbers of its columns below it.
    pub fn draw(&self) -> String {
        let winning = self.winning();
        let mut drawn = String::new();
        for row in (0..ROWS).rev() {
            for column in 0..COLUMNS {
                drawn.push(match self.at((row, column)) {
                    _ if winning.contains(&(row, column)) => WINNING,
                    Some(side) => side.disc(),
                    None => EMPTY,
                });
            }
            drawn.push('\n');
        }
        drawn + NUMBERS
    }
}

fn places() -> impl Iterator<Item = Place> {
    (0..ROWS).flat_map(|row| (0..COLUMNS).map(move |column| (row, column)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wins(moves: &[u8]) -> bool {
        !Board::after(moves).winning().is_empty()
    }

    #[test]
    fn four_across_up_and_both_diagonals_win_and_three_dont() {
        for (moves, how) in [
            (&[0, 0, 1, 1, 2, 2, 3][..], "across"),
            (&[4, 0, 4, 0, 4, 0, 4], "up"),
            (&[0, 1, 1, 2, 2, 3, 2, 3, 3, 0, 3], "up to the right"),
            (&[4, 3, 3, 2, 2, 1, 2, 1, 1, 4, 1], "up to the left"),
        ] {
            assert!(wins(moves), "{how}");
            assert!(!wins(&moves[..moves.len() - 1]), "{how}, one short");
        }
    }

    #[test]
    fn a_row_doesnt_go_on_around_the_edge() {
        // First has 3 and 4 in the bottom row, and 0 and 1 in the one above.
        assert!(!wins(&[3, 0, 4, 1, 0, 2, 1]));
    }

    #[test]
    fn a_column_takes_six_and_a_full_board_has_no_room() {
        let mut moves = vec![2; ROWS];
        let board = Board::after(&moves);
        assert!(!board.has_room(2) && board.has_room(1));
        assert!(!board.has_room(COLUMNS), "no such column");
        // One too many changes nothing.
        moves.push(2);
        assert_eq!(Board::after(&moves).draw(), board.draw());
        let all: Vec<u8> = (0..COLUMNS as u8).flat_map(|c| [c; ROWS]).collect();
        assert!(Board::after(&all).is_full());
    }

    #[test]
    fn it_draws_upright_and_marks_the_four() {
        assert_eq!(
            Board::after(&[0, 1, 1]).draw(),
            "⚪⚪⚪⚪⚪\n⚪⚪⚪⚪⚪\n⚪⚪⚪⚪⚪\n⚪⚪⚪⚪⚪\n⚪🔵⚪⚪⚪\n🔵🔶⚪⚪⚪\n1️⃣2️⃣3️⃣4️⃣5️⃣"
        );
        let won = Board::after(&[0, 0, 1, 1, 2, 2, 3]).draw();
        assert!(won.contains("🔶🔶🔶⚪⚪\n🌟🌟🌟🌟⚪"), "{won}");
    }
}
