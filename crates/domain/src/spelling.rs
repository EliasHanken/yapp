//! The name someone meant when they mistyped one: a command in the composer, a field in a
//! bot's page.

/// Longer names are never compared: nobody mistypes those, and comparing is quadratic.
const LONGEST: usize = 32;

/// The one of `names` closest to `typed`: a typo or two away (a short name, one), or one it
/// starts. The nearest wins; among equals the first.
pub fn closest<'a>(typed: &str, names: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let typed = typed.to_lowercase();
    let length = typed.chars().count();
    if length == 0 || length > LONGEST {
        return None;
    }
    let most = if length <= 3 { 1 } else { 2 };
    names
        .into_iter()
        .filter(|name| name.chars().count() <= LONGEST)
        .filter_map(|name| {
            let lower = name.to_lowercase();
            let apart = distance(&typed, &lower);
            // A name cut short is what was meant, however much is missing.
            let apart = match lower.starts_with(&typed) && length >= 2 {
                true => apart.min(1),
                false => apart,
            };
            (apart <= most).then_some((apart, name))
        })
        .min_by_key(|(apart, _)| *apart)
        .map(|(_, name)| name)
}

/// How many letters to add, drop, change or swap with their neighbour to turn `a`
/// into `b` (Damerau–Levenshtein, optimal string alignment).
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let width = b.len() + 1;
    let mut d = vec![0usize; (a.len() + 1) * width];
    let at = |i: usize, j: usize| i * width + j;
    for i in 0..=a.len() {
        d[at(i, 0)] = i;
    }
    for j in 0..=b.len() {
        d[at(0, j)] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (d[at(i - 1, j)] + 1)
                .min(d[at(i, j - 1)] + 1)
                .min(d[at(i - 1, j - 1)] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[at(i - 2, j - 2)] + 1);
            }
            d[at(i, j)] = best;
        }
    }
    d[at(a.len(), b.len())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_counts_typos() {
        assert_eq!(distance("rol", "roll"), 1);
        assert_eq!(distance("rlol", "roll"), 1, "two letters swapped");
        assert_eq!(distance("roll", "roll"), 0);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("kitten", "sitting"), 3);
    }

    #[test]
    fn the_nearest_name_wins_and_far_ones_never_do() {
        let names = ["tone", "title", "note", "value"];
        assert_eq!(closest("titel", names), Some("title"));
        assert_eq!(closest("val", names), Some("value"), "cut short");
        assert_eq!(closest("sparkline", names), None);
        assert_eq!(closest("", names), None);
    }
}
