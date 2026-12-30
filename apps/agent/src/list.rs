//! The owner's list: commands that run without a question. It keeps the questions few. It's no
//! wall: whoever may run the tests may write any test.

use anyhow::{Result, bail};

/// Whether `command` can stand on the list: plain words, and at the end maybe `*`, for any
/// words after them. So nothing can hang on another command, and no star stands for the
/// program.
pub fn check(command: &str) -> Result<()> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:,".contains(c);
    let words: Vec<&str> = command.split(' ').collect();
    let named = match words.split_last() {
        Some((&"*", named)) => named,
        _ => &words[..],
    };
    let good = |word: &&str| !word.is_empty() && word.chars().all(plain);
    if named.is_empty() || !named.iter().all(good) {
        bail!(
            "“{command}” can't be on the list. Write a command in plain words, such as \
             cargo fmt, or with a star at the end for any words after it, such as cargo test *"
        );
    }
    // Claude Code reads this ending as another star.
    if command.ends_with(":*") || command.ends_with(':') {
        bail!("“{command}” can't be on the list: it ends with a colon.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_words_and_a_star_at_the_end() {
        for good in ["cargo fmt", "cargo test *", "make", "sh ./test.sh --all=1"] {
            check(good).unwrap();
        }
        for bad in [
            "",
            " ",
            "*",
            "* test",
            "cargo * test",
            "cargo test*",
            "cargo  test",
            "cargo test ",
            "cargo test; rm x",
            "a && b",
            "a | b",
            "a > b",
            "echo $HOME",
            "echo `id`",
            "a\nb",
            "echo \"a\"",
            "echo 'a'",
            "a)",
            "Bash(a",
            "npm run:*",
            "npm run:",
            "é",
        ] {
            assert!(check(bad).is_err(), "{bad:?}");
        }
    }
}
