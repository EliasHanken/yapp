//! What two rows of things have in common, in order: the lines of two texts, or their words.
//!
//! The answer is the shortest way from one to the other (Myers, "An O(ND) Difference Algorithm")
//! as long as they aren't too different. If they are, what's in both only once is held to be the
//! same, and what's between that is looked at by itself. All of it together takes no more than
//! [`Work`] allows: what's left then counts as different, which is never wrong, only less exact.

use std::collections::HashMap;

/// How many steps one comparison may take. A step is a few nanoseconds.
const MOST_STEPS: usize = 12_000_000;
/// How many things may differ before the shortest way isn't looked for any more.
const MOST_DIFFERENT: usize = 1_200;
/// How often what's between two things that are the same is parted again.
const DEEPEST: usize = 6;
/// How many blocks beside each other are weighed against how many others.
const MOST_WEIGHED: usize = 10_000;
/// How far ahead a block is looked for when there are more than that.
const AHEAD: usize = 12;
/// How much of two blocks must be the same words for them to be one that was changed.
const ALIKE: f32 = 0.3;

/// What a comparison may still do.
pub(super) struct Work {
    left: usize,
    is_rough: bool,
}

impl Work {
    pub(super) fn new() -> Work {
        Work::of(MOST_STEPS)
    }

    pub(super) fn of(left: usize) -> Work {
        Work {
            left,
            is_rough: false,
        }
    }

    /// There was too much of something to show all of it.
    pub(super) fn is_too_much(&mut self) {
        self.is_rough = true;
    }

    /// Whether `steps` more may be taken. Once they may not, nothing may.
    fn may(&mut self, steps: usize) -> bool {
        match self.left.checked_sub(steps) {
            Some(left) => self.left = left,
            None => self.left = 0,
        }
        self.left > 0
    }

    /// Some things weren't looked at any more, or not shown.
    pub(super) fn ran_out(&self) -> bool {
        self.left == 0 || self.is_rough
    }
}

/// Which of `old` are which of `new`, both in their order.
pub(super) fn same(old: &[u32], new: &[u32], work: &mut Work) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    between(old, new, (0, 0), 0, work, &mut found);
    found
}

/// [`same`] of a part of them, which starts at `at`.
fn between(
    old: &[u32],
    new: &[u32],
    at: (usize, usize),
    depth: usize,
    work: &mut Work,
    found: &mut Vec<(usize, usize)>,
) {
    let before = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    found.extend((0..before).map(|n| (at.0 + n, at.1 + n)));
    let (old, new) = (&old[before..], &new[before..]);
    let at = (at.0 + before, at.1 + before);
    let ends = old.iter().rev().zip(new.iter().rev());
    let after = ends.take_while(|(a, b)| a == b).count();
    let end = (old.len() - after, new.len() - after);
    let (old, new) = (&old[..end.0], &new[..end.1]);
    if !old.is_empty() && !new.is_empty() && work.may(before + after + old.len() + new.len()) {
        if let Some(ways) = shortest(old, new, work) {
            found.extend(ways.into_iter().map(|(a, b)| (at.0 + a, at.1 + b)));
        } else if depth < DEEPEST {
            let mut from = (0, 0);
            let known = only_once(old, new);
            let has_any = !known.is_empty();
            for (a, b) in known.into_iter().chain([end]) {
                if has_any {
                    let part = (at.0 + from.0, at.1 + from.1);
                    let (old, new) = (&old[from.0..a], &new[from.1..b]);
                    between(old, new, part, depth + 1, work, found);
                }
                if (a, b) != end {
                    found.push((at.0 + a, at.1 + b));
                }
                from = (a + 1, b + 1);
            }
        }
    }
    found.extend((0..after).map(|n| (at.0 + end.0 + n, at.1 + end.1 + n)));
}

/// No place in the first of the two.
const NOWHERE: i32 = -1;

/// How far one is in `old` and what's added to get there, one difference after `last`: on the
/// diagonal `k`, which is the `i`th then. Nowhere if that's past the end of either.
fn step(last: Option<&Vec<i32>>, i: usize, k: i32, (n, m): (i32, i32)) -> (i32, bool) {
    let Some(last) = last else { return (0, false) };
    let added = last.get(i).copied().filter(|x| x - k <= m);
    let taken = i.checked_sub(1).map(|i| last[i]);
    let taken = taken.filter(|x| *x != NOWHERE && *x < n);
    let (added, taken) = (added.unwrap_or(NOWHERE), taken.map_or(NOWHERE, |x| x + 1));
    (added.max(taken), added >= taken)
}

/// The most that's the same in the same order. `None` if they're too different to say.
fn shortest(old: &[u32], new: &[u32], work: &mut Work) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (
        i32::try_from(old.len()).ok()?,
        i32::try_from(new.len()).ok()?,
    );
    // For each number of differences, how far in `old` one gets on each diagonal.
    let mut reached: Vec<Vec<i32>> = Vec::new();
    let most = (old.len() + new.len()).min(MOST_DIFFERENT);
    for d in 0..=most {
        let mut row = Vec::with_capacity(d + 1);
        let mut steps = d + 1;
        for i in 0..=d {
            let k = 2 * i as i32 - d as i32;
            let (from, _) = step(reached.last(), i, k, (n, m));
            let mut x = from;
            if x != NOWHERE {
                while x < n && x - k < m && old[x as usize] == new[(x - k) as usize] {
                    x += 1;
                }
                steps += (x - from) as usize;
                if x == n && x - k == m {
                    return Some(way_back(&reached, k, (n, m)));
                }
            }
            row.push(x);
        }
        reached.push(row);
        if !work.may(steps) {
            return None;
        }
    }
    None
}

/// The way that [`shortest`] found, back from both ends, which are on the diagonal `k`.
fn way_back(reached: &[Vec<i32>], mut k: i32, ends: (i32, i32)) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut x = ends.0;
    for d in (0..=reached.len()).rev() {
        let last = d.checked_sub(1).map(|d| &reached[d]);
        let i = ((k + d as i32) / 2) as usize;
        let (from, is_added) = step(last, i, k, ends);
        found.extend((from..x).rev().map(|x| (x as usize, (x - k) as usize)));
        (x, k) = match is_added {
            true => (from, k + 1),
            false => (from - 1, k - 1),
        };
    }
    found.reverse();
    found
}

/// Those that are in each of the two once, as far as they come in the same order.
fn only_once(old: &[u32], new: &[u32]) -> Vec<(usize, usize)> {
    let count = |all: &[u32]| {
        let mut seen: HashMap<u32, (usize, usize)> = HashMap::new();
        for (at, one) in all.iter().enumerate() {
            seen.entry(*one).or_insert((at, 0)).1 += 1;
        }
        seen
    };
    let (a, b) = (count(old), count(new));
    let mut both: Vec<(usize, usize)> = (a.iter())
        .filter(|(_, (_, times))| *times == 1)
        .filter_map(|(one, (at, _))| {
            let (there, times) = b.get(one)?;
            (*times == 1).then_some((*at, *there))
        })
        .collect();
    both.sort_unstable();
    // The longest of them that goes up in both.
    let mut tails: Vec<usize> = Vec::new();
    let mut before: Vec<Option<usize>> = Vec::with_capacity(both.len());
    for (ix, (_, there)) in both.iter().enumerate() {
        let place = tails.partition_point(|t| both[*t].1 < *there);
        before.push(place.checked_sub(1).map(|p| tails[p]));
        match tails.get_mut(place) {
            Some(tail) => *tail = ix,
            None => tails.push(ix),
        }
    }
    let mut at = tails.last().copied();
    let mut known = Vec::with_capacity(tails.len());
    while let Some(ix) = at {
        known.push(both[ix]);
        at = before[ix];
    }
    known.reverse();
    known
}

/// Something to line up with others: a block, or a table's row.
pub(super) struct Piece {
    /// The same number means it's the same.
    pub(super) is: u32,
    /// Only those of one sort can be the same one changed.
    pub(super) sort: u8,
    /// Its words, by number and in order of that, and how long each is.
    pub(super) words: Vec<(u32, u32)>,
}

impl Piece {
    /// How much of the words of both is in both, from 0 to 1.
    fn alike(&self, other: &Piece) -> f32 {
        if self.sort != other.sort {
            return 0.0;
        }
        let long = |piece: &Piece| piece.words.iter().map(|(_, long)| *long).sum::<u32>();
        let all = long(self) + long(other);
        let (mut a, mut b) = (self.words.iter().peekable(), other.words.iter().peekable());
        let mut both = 0;
        while let (Some((x, long)), Some((y, _))) = (a.peek(), b.peek()) {
            match x.cmp(y) {
                std::cmp::Ordering::Less => drop(a.next()),
                std::cmp::Ordering::Greater => drop(b.next()),
                std::cmp::Ordering::Equal => {
                    both += 2 * long;
                    a.next();
                    b.next();
                }
            }
        }
        match all {
            0 => 0.0,
            all => both as f32 / all as f32,
        }
    }
}

/// What became of a piece, by its place in the old ones and in the new ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fate {
    Same(usize, usize),
    Changed(usize, usize),
    Gone(usize),
    New(usize),
}

/// What became of all of `old` and where all of `new` is from, in the order to show it: what's
/// gone stands before what came in its place.
pub(super) fn line_up(old: &[Piece], new: &[Piece], work: &mut Work) -> Vec<Fate> {
    let numbers = |all: &[Piece]| all.iter().map(|piece| piece.is).collect::<Vec<_>>();
    let mut stays = same(&numbers(old), &numbers(new), work);
    stays.push((old.len(), new.len()));
    let mut fates = Vec::with_capacity(old.len() + new.len());
    let mut from = (0, 0);
    for (a, b) in stays {
        let mut at = from;
        let changed = changed(&old[from.0..a], &new[from.1..b], work);
        let changed = changed.into_iter().map(|(x, y)| (from.0 + x, from.1 + y));
        for (x, y) in changed.chain([(a, b)]) {
            fates.extend((at.0..x).map(Fate::Gone));
            fates.extend((at.1..y).map(Fate::New));
            if (x, y) != (a, b) {
                fates.push(Fate::Changed(x, y));
            }
            at = (x + 1, y + 1);
        }
        if a < old.len() {
            fates.push(Fate::Same(a, b));
        }
        from = (a + 1, b + 1);
    }
    fates
}

/// Which of `old` is which of `new` with other words, in order: those that are most alike.
fn changed(old: &[Piece], new: &[Piece], work: &mut Work) -> Vec<(usize, usize)> {
    let (n, m) = (old.len(), new.len());
    if n == 0 || m == 0 {
        return Vec::new();
    }
    if n * m > MOST_WEIGHED {
        return next_alike(old, new, work);
    }
    let words = |all: &[Piece]| all.iter().map(|piece| piece.words.len() + 1).sum::<usize>();
    if !work.may(words(old) * m + words(new) * n) {
        return Vec::new();
    }
    let alike: Vec<f32> = (old.iter())
        .flat_map(|a| new.iter().map(|b| a.alike(b)))
        .map(|alike| if alike < ALIKE { 0.0 } else { alike })
        .collect();
    // The most that the rest of both can have in common, from each place on.
    let wide = m + 1;
    let mut best = vec![0.0f32; (n + 1) * wide];
    for a in (0..n).rev() {
        for b in (0..m).rev() {
            let skip = best[(a + 1) * wide + b].max(best[a * wide + b + 1]);
            let both = match alike[a * m + b] {
                0.0 => 0.0,
                alike => alike + best[(a + 1) * wide + b + 1],
            };
            best[a * wide + b] = skip.max(both);
        }
    }
    let (mut a, mut b) = (0, 0);
    let mut pairs = Vec::new();
    while a < n && b < m {
        let here = best[a * wide + b];
        let alike = alike[a * m + b];
        if alike > 0.0 && here == alike + best[(a + 1) * wide + b + 1] {
            pairs.push((a, b));
            (a, b) = (a + 1, b + 1);
        } else if here == best[(a + 1) * wide + b] {
            a += 1;
        } else {
            b += 1;
        }
    }
    pairs
}

/// [`changed`] where there are too many to weigh each against each: the first few after the last.
fn next_alike(old: &[Piece], new: &[Piece], work: &mut Work) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let mut from = 0;
    for (b, piece) in new.iter().enumerate() {
        let ahead = old.iter().enumerate().skip(from).take(AHEAD);
        let mut steps = 0;
        let found = ahead.into_iter().find(|(_, a)| {
            steps += a.words.len() + piece.words.len();
            a.alike(piece) >= 0.5
        });
        if let Some((a, _)) = found {
            pairs.push((a, b));
            from = a + 1;
        }
        if !work.may(steps) {
            break;
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters(text: &str) -> Vec<u32> {
        text.chars().map(u32::from).collect()
    }

    /// The letters that are the same, checked to be so and in order.
    fn common(old: &str, new: &str, work: &mut Work) -> String {
        let (a, b) = (letters(old), letters(new));
        let found = same(&a, &b, work);
        assert!(found.iter().all(|(x, y)| a[*x] == b[*y]), "{found:?}");
        let goes_up = |w: &[(usize, usize)]| w[0].0 < w[1].0 && w[0].1 < w[1].1;
        assert!(found.windows(2).all(goes_up), "{found:?}");
        let letters = found.iter().filter_map(|(x, _)| char::from_u32(a[*x]));
        letters.collect()
    }

    /// The length of the longest common part, worked out the slow way.
    fn longest(old: &str, new: &str) -> usize {
        let (a, b) = (letters(old), letters(new));
        let mut best = vec![vec![0; b.len() + 1]; a.len() + 1];
        for x in 0..a.len() {
            for y in 0..b.len() {
                best[x + 1][y + 1] = match a[x] == b[y] {
                    true => best[x][y] + 1,
                    false => best[x][y + 1].max(best[x + 1][y]),
                };
            }
        }
        best[a.len()][b.len()]
    }

    #[test]
    fn as_much_as_can_be_is_the_same() {
        assert_eq!(common("abcabba", "cbabac", &mut Work::new()).len(), 4);
        assert_eq!(common("", "abc", &mut Work::new()), "");
        assert_eq!(common("abc", "xyz", &mut Work::new()), "");
        // All kinds of short texts, made from a number.
        let mut seed = 7u32;
        let mut next = |most: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % most
        };
        for _ in 0..3_000 {
            let mut text = || {
                let long = next(14);
                let letters = (0..long).map(|_| char::from(b'a' + next(4) as u8));
                letters.collect::<String>()
            };
            let (old, new) = (text(), text());
            let common = common(&old, &new, &mut Work::new());
            assert_eq!(common.len(), longest(&old, &new), "{old} {new}: {common}");
        }
    }

    #[test]
    fn those_that_are_too_different_are_held_by_whats_in_both_once() {
        // Far more differs than is looked for, and each marker is in both once.
        let text = |from: u32| -> Vec<u32> {
            let part = |n: u32| (0..600).map(move |i| from + n * 1_000 + i).chain([n]);
            (0..6).flat_map(part).collect()
        };
        let (old, new) = (text(100_000), text(900_000));
        let found = same(&old, &new, &mut Work::new());
        let numbers: Vec<u32> = found.iter().map(|(x, _)| old[*x]).collect();
        assert_eq!(numbers, [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn it_stops_when_it_may_do_no_more() {
        let old: Vec<u32> = (0..20_000).map(|n| n % 97).collect();
        let new: Vec<u32> = (0..20_000).map(|n| n % 89).collect();
        let mut work = Work::of(50_000);
        let found = same(&old, &new, &mut work);
        assert!(work.ran_out());
        assert!(found.iter().all(|(x, y)| old[*x] == new[*y]));
    }

    fn piece(is: u32, words: &[u32]) -> Piece {
        let words = words.iter().map(|word| (*word, 4)).collect();
        Piece { is, sort: 0, words }
    }

    #[test]
    fn a_piece_with_some_other_words_is_the_same_one_changed() {
        let old = [piece(1, &[1, 2, 3]), piece(2, &[4, 5, 6]), piece(3, &[7])];
        let new = [
            piece(1, &[1, 2, 3]),
            piece(8, &[20, 21]),
            piece(9, &[4, 5, 9]),
        ];
        let fates = line_up(&old, &new, &mut Work::new());
        use Fate::*;
        assert_eq!(fates, [Same(0, 0), New(1), Changed(1, 2), Gone(2)]);
    }

    #[test]
    fn many_pieces_that_all_changed_a_little_are_still_paired() {
        let all = |last: u32| -> Vec<Piece> {
            let one = |n: u32| piece(n + last, &[n * 3, n * 3 + 1, n * 3 + 2, last]);
            (0..400).map(one).collect()
        };
        let fates = line_up(&all(10_000), &all(20_000), &mut Work::new());
        assert_eq!(fates.len(), 400);
        assert!(
            fates
                .iter()
                .all(|f| matches!(f, Fate::Changed(a, b) if a == b))
        );
    }
}
