//! A repository on GitHub by its checked name, and the `#123`s in a text that name one of
//! its issues or pull requests where the channel has a repository. Every address is built
//! from checked parts, so nothing someone writes ever picks where a link leads.

use std::fmt;
use std::ops::Range;

/// How a page on GitHub starts.
pub const GITHUB: &str = "https://github.com/";
/// The longest a GitHub account's and a repository's name get.
const MAX_OWNER: usize = 39;
const MAX_REPOSITORY: usize = 100;
/// The most digits of a number that's a link: more than any repository has.
const MAX_DIGITS: usize = 9;

/// `owner/name`, spelled as GitHub allows. Whether there is one of that name, nobody asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    owner: String,
    name: String,
}

impl Repository {
    /// The repository of these two parts, if GitHub allows them.
    pub fn of(owner: &str, name: &str) -> Option<Repository> {
        let owner_ok = (1..=MAX_OWNER).contains(&owner.len())
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let name_ok = (1..=MAX_REPOSITORY).contains(&name.len())
            && ![".", ".."].contains(&name)
            && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        (owner_ok && name_ok).then(|| Repository {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// Read `owner/name`, or the address of the repository's own page as copied from a
    /// browser or for `git clone`.
    pub fn parse(text: &str) -> Option<Repository> {
        let text = text.trim();
        let (owner, name) = match text.strip_prefix(GITHUB) {
            Some(page) => {
                let page = page.strip_suffix('/').unwrap_or(page);
                page.strip_suffix(".git").unwrap_or(page)
            }
            None => text,
        }
        .split_once('/')?;
        Repository::of(owner, name)
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The page of its issue or pull request `number`: GitHub counts both together, and
    /// leads on from an issue's address to the pull request's.
    pub fn page_of(&self, number: u32) -> String {
        format!("{GITHUB}{self}/issues/{number}")
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Each `#123` in `text` that stands by itself: its byte range and its number. Not one
/// that's part of a word (`word#123`, `acme/app#123`), an address (`…/#123`) or another
/// number (`#1.5`), nor `#0` and `#007`, which GitHub never counts. Whether it's in code or a
/// link already is the reader's to know.
pub fn number_spans(text: &str) -> impl Iterator<Item = (Range<usize>, u32)> {
    text.match_indices('#').filter_map(|(at, _)| {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || "#&/_-=?%@.~+$\\".contains(c)) {
            return None;
        }
        let rest = &text[at + 1..];
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (number, rest) = rest.split_at(digits);
        let whole = (1..=MAX_DIGITS).contains(&digits) && !number.starts_with('0');
        if !whole || !ends_a_number(rest) {
            return None;
        }
        Some((at..at + 1 + digits, number.parse().ok()?))
    })
}

/// Whether a number may stop before `rest`: not in the middle of a word (`12abc`) or of
/// something longer (`1.5`, `12-abc`), nor as a keycap emoji's. A full stop after it is the
/// sentence's.
fn ends_a_number(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        Some('.' | '-' | '/' | ':') => !chars.next().is_some_and(char::is_alphanumeric),
        Some(c) => !c.is_alphanumeric() && !['_', '\u{fe0f}', '\u{20e3}'].contains(&c),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Option<String> {
        Repository::parse(text).map(|r| r.to_string())
    }

    #[test]
    fn a_repository_is_read_from_its_name_or_its_page() {
        for text in [
            "Acme/my.app_2",
            " Acme/my.app_2 ",
            "https://github.com/Acme/my.app_2",
            "https://github.com/Acme/my.app_2/",
            "https://github.com/Acme/my.app_2.git",
        ] {
            assert_eq!(read(text).as_deref(), Some("Acme/my.app_2"), "{text}");
        }
        for text in [
            "",
            "acme",
            "acme/",
            "/app",
            "acme/app/pull/1",
            "acme/..",
            "ac me/app",
            "acme/äpp",
            "http://github.com/acme/app",
            "https://github.com.evil.example/acme/app",
            "https://evil.example/acme/app",
            "acme/app#1",
            "acme/app?x",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        assert_eq!(read(&format!("{}/app", "a".repeat(40))), None);
        assert_eq!(read(&format!("acme/{}", "a".repeat(101))), None);
    }

    #[test]
    fn a_numbers_page_is_on_github_and_in_the_repository() {
        let repository = Repository::parse("acme/app").unwrap();
        assert_eq!(
            repository.page_of(12),
            "https://github.com/acme/app/issues/12"
        );
    }

    fn numbers(text: &str) -> Vec<(&str, u32)> {
        number_spans(text).map(|(r, n)| (&text[r], n)).collect()
    }

    #[test]
    fn a_number_by_itself_is_found_wherever_a_sentence_puts_it() {
        assert_eq!(
            numbers("#1 (#22), fixes:#333. “#4” is #5's twin\n#6–#7? #8/"),
            [
                ("#1", 1),
                ("#22", 22),
                ("#333", 333),
                ("#4", 4),
                ("#5", 5),
                ("#6", 6),
                ("#7", 7),
                ("#8", 8)
            ]
        );
    }

    #[test]
    fn what_only_looks_like_a_number_is_text() {
        for text in [
            "word#123",
            "é#123",
            "acme/app#123",
            "##123",
            "https://x.example/#123",
            "https://x.example/a?b=#123",
            "&#123;",
            "#general",
            "# 123",
            "#",
            "#12a",
            "#12é",
            "#12_a",
            "#12-a",
            "#1.5",
            "#1/2",
            "#0",
            "#007",
            "#1234567890",
            "#1\u{fe0f}\u{20e3}",
            "#١٢",
        ] {
            assert_eq!(numbers(text), [], "{text}");
        }
    }
}
