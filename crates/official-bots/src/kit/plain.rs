//! People's own words in a bot's message: they stand under the Official badge, so they
//! must name nobody and format nothing.

/// `typed` as one line of plain text: an `@` pings nobody, and stars, underscores and
/// backticks stay what they are. Links aren't looked for.
pub fn plain(typed: &str) -> String {
    let chars: Vec<char> = typed.chars().collect();
    let in_a_word = |at: usize| {
        let word = |at: Option<usize>| {
            at.and_then(|at| chars.get(at))
                .is_some_and(|c| c.is_alphanumeric())
        };
        word(at.checked_sub(1)) && word(Some(at + 1))
    };
    let plain: String = (chars.iter().enumerate())
        .map(|(at, c)| match c {
            // These look the same, and name nobody and format nothing.
            '@' => '＠',
            '*' => '＊',
            '_' if !in_a_word(at) => '＿',
            '`' => '\'',
            c => *c,
        })
        .collect();
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}
