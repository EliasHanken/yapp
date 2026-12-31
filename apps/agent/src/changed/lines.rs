//! How many lines of a file are new and how many are gone. Of each line only a number is kept, never
//! what's in it.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};

/// From here on the shortest way from one to the other isn't looked for any more: a file that changed
/// that much counts by which lines it has.
const FAR: usize = 1500;

/// The lines of a file, each by its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines(Vec<u64>);

/// So many came and so many went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    pub new: usize,
    pub gone: usize,
}

impl Lines {
    /// Nothing if it's no text.
    pub fn of(bytes: &[u8], numbers: &RandomState) -> Option<Lines> {
        if bytes.contains(&0) {
            return None;
        }
        let whole = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        if bytes.is_empty() {
            return Some(Lines(Vec::new()));
        }
        let lines = whole.split(|byte| *byte == b'\n');
        Some(Lines(lines.map(|line| numbers.hash_one(line)).collect()))
    }

    pub fn since(&self, before: &Lines) -> Moved {
        let (mut old, mut new) = (&before.0[..], &self.0[..]);
        while let ([a, rest_a @ ..], [b, rest_b @ ..]) = (old, new)
            && a == b
        {
            (old, new) = (rest_a, rest_b);
        }
        while let ([rest_a @ .., a], [rest_b @ .., b]) = (old, new)
            && a == b
        {
            (old, new) = (rest_a, rest_b);
        }
        match steps(old, new) {
            // Each step is a line that came or went, and the two lengths say how many of each.
            Some(steps) => Moved {
                new: (steps + new.len() - old.len()) / 2,
                gone: (steps + old.len() - new.len()) / 2,
            },
            None => by_which(old, new),
        }
    }
}

/// The fewest lines that have to come and go to make `new` of `old` (Myers, 1986), if that's not
/// [`FAR`].
fn steps(old: &[u64], new: &[u64]) -> Option<usize> {
    let most = (old.len() + new.len()).min(FAR);
    // How far each diagonal got in `old`. The diagonal `k` is at `k + most + 1`.
    let mut far = vec![0_usize; 2 * most + 3];
    let zero = most + 1;
    for steps in 0..=most {
        // Those from `-steps` to `steps`, every other one.
        for k in (zero - steps..=zero + steps).step_by(2) {
            let down = k == zero - steps || (k != zero + steps && far[k - 1] < far[k + 1]);
            let mut x = if down { far[k + 1] } else { far[k - 1] + 1 };
            // `y = x - k`, which is never below nothing on a way that counts.
            let Some(mut y) = (x + zero).checked_sub(k) else {
                continue;
            };
            while let (Some(a), Some(b)) = (old.get(x), new.get(y))
                && a == b
            {
                x += 1;
                y += 1;
            }
            far[k] = x;
            if x >= old.len() && y >= new.len() {
                return Some(steps);
            }
        }
    }
    None
}

/// Lines that are in one and not in the other, wherever they stand.
fn by_which(old: &[u64], new: &[u64]) -> Moved {
    let mut left: HashMap<u64, usize> = HashMap::new();
    for line in old {
        *left.entry(*line).or_default() += 1;
    }
    let mut stayed = 0;
    for line in new {
        if let Some(many) = left.get_mut(line).filter(|many| **many > 0) {
            *many -= 1;
            stayed += 1;
        }
    }
    Moved {
        new: new.len() - stayed,
        gone: old.len() - stayed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(old: &str, new: &str) -> (usize, usize) {
        let numbers = RandomState::new();
        let lines = |text: &str| Lines::of(text.as_bytes(), &numbers).unwrap();
        let moved = lines(new).since(&lines(old));
        (moved.new, moved.gone)
    }

    #[test]
    fn it_counts_as_git_does() {
        for (old, new, is) in [
            ("", "", (0, 0)),
            ("", "a\nb\n", (2, 0)),
            ("a\nb\n", "", (0, 2)),
            ("a\nb\nc\n", "a\nb\nc\n", (0, 0)),
            ("a\nb\nc\n", "a\nx\nc\n", (1, 1)),
            ("a\nb\nc\n", "x\na\nb\nc\ny\n", (2, 0)),
            ("a\nb\nc\nd\n", "a\nd\n", (0, 2)),
            // One that moved came and went.
            ("a\nb\nc\n", "b\nc\na\n", (1, 1)),
            ("a\nb\nc\na\nb\nb\na\n", "c\nb\na\nb\na\nc\n", (2, 3)),
            // The last line's end is no line.
            ("a\nb", "a\nb\n", (0, 0)),
            ("a", "b", (1, 1)),
        ] {
            assert_eq!(moved(old, new), is, "{old:?} {new:?}");
        }
        assert_eq!(Lines::of(b"a\0b", &RandomState::new()), None);
    }

    #[test]
    fn a_file_that_has_nothing_left_of_it_counts_too() {
        let lines = |from: usize| (from..from + 4000).map(|n| format!("{n}\n"));
        let (old, new): (String, String) = (lines(0).collect(), lines(4000).collect());
        assert_eq!(moved(&old, &new), (4000, 4000));
        let half: String = lines(2000).collect();
        assert_eq!(moved(&old, &half), (2000, 2000));
    }
}
