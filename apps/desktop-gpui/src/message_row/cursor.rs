//! The keyboard's place in a message list (#238): which row ↑ ↓ Home End have reached,
//! decided without GPUI. Focus stays on the list; the row here is shown as if hovered
//! (its bar out) and reported to screen readers as the focused item.

use crate::composer::ComposeTarget;

/// The row the keyboard is on, in the channel's list or the open thread's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowCursor {
    pub pane: ComposeTarget,
    pub local_id: i64,
}

/// A key that moves through the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    /// The oldest row held.
    First,
    /// The newest.
    Last,
}

/// Where `step` lands in a list of `count` rows, from row `at` (or from outside the
/// list, where every key lands on the newest row: that's where you come from, the
/// composer under it). Moves stop at either end. `None` when the list is empty.
pub fn moved(at: Option<usize>, count: usize, step: Move) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let Some(at) = at.map(|a| a.min(last)) else {
        return Some(last);
    };
    Some(match step {
        Move::Up => at.saturating_sub(1),
        Move::Down => (at + 1).min(last),
        Move::First => 0,
        Move::Last => last,
    })
}

/// Whether ↑ at row `at` should fetch older messages: it's at the top of what's held.
pub fn wants_older(at: Option<usize>, step: Move) -> bool {
    at == Some(0) && step == Move::Up
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entering_lands_on_the_newest_row() {
        for step in [Move::Up, Move::Down, Move::First, Move::Last] {
            assert_eq!(moved(None, 5, step), Some(4), "{step:?}");
        }
        assert_eq!(moved(None, 0, Move::Up), None, "nothing to land on");
    }

    #[test]
    fn the_keys_move_one_row_or_to_either_end_and_stop_there() {
        assert_eq!(moved(Some(3), 5, Move::Up), Some(2));
        assert_eq!(moved(Some(3), 5, Move::Down), Some(4));
        assert_eq!(moved(Some(0), 5, Move::Up), Some(0), "the top stops");
        assert_eq!(moved(Some(4), 5, Move::Down), Some(4), "the bottom stops");
        assert_eq!(moved(Some(3), 5, Move::First), Some(0));
        assert_eq!(moved(Some(1), 5, Move::Last), Some(4));
        assert_eq!(
            moved(Some(9), 5, Move::Up),
            Some(3),
            "a row past the end (rows went) counts from the newest"
        );
    }

    #[test]
    fn up_at_the_top_asks_for_older_messages() {
        assert!(wants_older(Some(0), Move::Up));
        assert!(!wants_older(Some(1), Move::Up));
        assert!(!wants_older(Some(0), Move::First));
        assert!(!wants_older(None, Move::Up));
    }
}
