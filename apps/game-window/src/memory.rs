//! How much memory a game may take: the page, what the web view keeps for it in processes of
//! its own, and this window. An engine's game needs more than a small page does, and a small
//! computer can't give what a large one can.

const GB: u64 = 1 << 30;

/// The most on any computer, and the least on the smallest.
pub const MOST: u64 = 2 * GB;
pub const LEAST: u64 = GB;

/// A sixth of the computer's memory, between [`LEAST`] and [`MOST`]. The least where nobody
/// can tell how much the computer has.
pub fn limit(of_the_computer: Option<u64>) -> u64 {
    of_the_computer.map_or(LEAST, |all| (all / 6).clamp(LEAST, MOST))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_gets_a_sixth_of_the_computers_memory_and_never_over_2_gb_or_under_1() {
        assert_eq!(limit(Some(12 * GB)), 2 * GB);
        assert_eq!(limit(Some(16 * GB)), 2 * GB);
        assert_eq!(limit(Some(128 * GB)), 2 * GB);
        // Just enough for the largest game we tried.
        assert_eq!(limit(Some(8 * GB)), 8 * GB / 6);
        assert!(limit(Some(8 * GB)) > 13 * GB / 10);
        assert_eq!(limit(Some(4 * GB)), GB);
        assert_eq!(limit(Some(0)), GB);
        assert_eq!(limit(Some(u64::MAX)), 2 * GB);
        assert_eq!(limit(None), GB);
    }
}
