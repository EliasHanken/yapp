//! Links to GitHub in a message's text. Only checked parts come out of here: whose
//! repository, its name and a number. Every request and address is built from those, so
//! nothing someone writes ever picks where this server calls (T89).

use yapp_protocol::link_cards::MAX_LINK_CARDS;

/// How a link on GitHub starts. Nothing else is looked at.
pub(super) const GITHUB: &str = "https://github.com/";
/// The longest a GitHub account's and a repository's name get.
const MAX_OWNER: usize = 39;
const MAX_REPO: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ItemKind {
    Pull,
    Issue,
    Run,
}

impl ItemKind {
    const ALL: [ItemKind; 3] = [ItemKind::Pull, ItemKind::Issue, ItemKind::Run];

    /// As stored.
    pub(super) fn as_str(self) -> &'static str {
        match self {
            ItemKind::Pull => "pull",
            ItemKind::Issue => "issue",
            ItemKind::Run => "run",
        }
    }

    pub(super) fn parse(stored: &str) -> Option<ItemKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == stored)
    }

    /// Its part of a page's address on github.com.
    fn in_page(self) -> &'static str {
        match self {
            ItemKind::Pull => "pull",
            ItemKind::Issue => "issues",
            ItemKind::Run => "actions/runs",
        }
    }

    /// Its part of a request to GitHub's API.
    pub(super) fn in_api(self) -> &'static str {
        match self {
            ItemKind::Pull => "pulls",
            ItemKind::Issue => "issues",
            ItemKind::Run => "actions/runs",
        }
    }
}

/// An item on GitHub, by the checked parts of its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) kind: ItemKind,
    pub(super) owner: String,
    pub(super) repo: String,
    pub(super) number: i64,
}

impl Item {
    /// Its page: an address with nothing in it but the checked parts.
    pub(super) fn page(&self) -> String {
        format!(
            "{GITHUB}{}/{}/{}/{}",
            self.owner,
            self.repo,
            self.kind.in_page(),
            self.number
        )
    }

    /// The same item as GitHub compares names: in lower case.
    fn key(&self) -> Item {
        Item {
            owner: self.owner.to_ascii_lowercase(),
            repo: self.repo.to_ascii_lowercase(),
            ..self.clone()
        }
    }

    /// The item an address starting with [`GITHUB`] leads to, if it's one we know. What
    /// may follow the number is the rest of its page (`/files`, `#issuecomment-1`).
    pub(super) fn at(address: &str) -> Option<Item> {
        let (owner, rest) = address.strip_prefix(GITHUB)?.split_once('/')?;
        let (repo, rest) = rest.split_once('/')?;
        let owner_ok = (1..=MAX_OWNER).contains(&owner.len())
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let repo_ok = (1..=MAX_REPO).contains(&repo.len())
            && ![".", ".."].contains(&repo)
            && (repo.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if !owner_ok || !repo_ok {
            return None;
        }
        let (kind, rest) = ItemKind::ALL.into_iter().find_map(|kind| {
            let rest = rest.strip_prefix(kind.in_page())?.strip_prefix('/')?;
            Some((kind, rest))
        })?;
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (number, rest) = rest.split_at(digits);
        if number.starts_with('0') || !ends_a_number(rest) {
            return None;
        }
        Some(Item {
            kind,
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            number: number.parse().ok()?,
        })
    }
}

/// Whether a number may stop before `rest`: not in the middle of a word (`12abc`), nor
/// before an ending (`12.diff`, another page). A full stop after it is the sentence's.
fn ends_a_number(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        Some('.') => !chars.next().is_some_and(char::is_alphanumeric),
        Some(c) => !c.is_alphanumeric() && c != '-' && c != '_',
        None => true,
    }
}

/// Whether `text` could hold a link at all: cheap, for every message.
pub(super) fn may_hold_links(text: &str) -> bool {
    text.contains(GITHUB)
}

/// The first items `text` links to, each once, in lower case. Links inside code aren't
/// links, and neither is one that's part of another address.
pub(super) fn links(text: &str) -> Vec<Item> {
    let mut found: Vec<Item> = Vec::new();
    for prose in outside_code(text) {
        for (start, _) in prose.match_indices(GITHUB) {
            let inside_another = (prose[..start].chars().next_back())
                .is_some_and(|c| c.is_alphanumeric() || "/=?&%#+@-.:~".contains(c));
            if inside_another {
                continue;
            }
            let Some(item) = Item::at(&prose[start..]).map(|i| i.key()) else {
                continue;
            };
            if !found.contains(&item) {
                found.push(item);
            }
            if found.len() == MAX_LINK_CARDS {
                return found;
            }
        }
    }
    found
}

/// The parts of `text` between code spans and blocks: a run of backticks opens one, and
/// the next run as long closes it. One that's never closed is only backticks.
fn outside_code(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text;
    let mut from = 0;
    while let Some(at) = rest[from..].find('`').map(|i| i + from) {
        let run = ticks(&rest[at..]);
        let inside = &rest[at + run..];
        match closing(inside, run) {
            Some(end) => {
                parts.push(&rest[..at]);
                rest = &inside[end..];
                from = 0;
            }
            None => from = at + run,
        }
    }
    parts.push(rest);
    parts
}

/// How many backticks `text` starts with.
fn ticks(text: &str) -> usize {
    text.len() - text.trim_start_matches('`').len()
}

/// Where the text after the first run of exactly `run` backticks in `text` starts.
fn closing(text: &str, run: usize) -> Option<usize> {
    let mut from = 0;
    while let Some(at) = text[from..].find('`').map(|i| i + from) {
        let found = ticks(&text[at..]);
        if found == run {
            return Some(at + run);
        }
        from = at + found;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `text` links to, as short pages.
    fn pages(text: &str) -> Vec<String> {
        links(text)
            .iter()
            .map(|i| i.page().strip_prefix(GITHUB).unwrap().to_owned())
            .collect()
    }

    #[test]
    fn pull_requests_issues_and_runs_are_found_in_the_order_theyre_written() {
        assert_eq!(
            pages(
                "see https://github.com/acme/app/pull/412, then \
                 (https://github.com/acme/app/issues/7) and \
                 https://github.com/acme/app/actions/runs/50963213819/job/1"
            ),
            [
                "acme/app/pull/412",
                "acme/app/issues/7",
                "acme/app/actions/runs/50963213819"
            ]
        );
        assert_eq!(
            pages("[mine](https://github.com/acme/app/pull/412/files#diff-1). done"),
            ["acme/app/pull/412"]
        );
        assert_eq!(
            pages("Look at https://github.com/acme/my.app_2/pull/412."),
            ["acme/my.app_2/pull/412"]
        );
    }

    #[test]
    fn at_most_three_and_each_once_whatever_its_case() {
        assert_eq!(
            pages(
                "https://github.com/Acme/App/pull/1 https://github.com/acme/app/pull/1 \
                 https://github.com/acme/app/pull/2 https://github.com/acme/app/pull/3 \
                 https://github.com/acme/app/pull/4"
            ),
            ["acme/app/pull/1", "acme/app/pull/2", "acme/app/pull/3"]
        );
    }

    /// Nothing but GitHub's own pages, spelled as they are, is ever asked about.
    #[test]
    fn everything_else_is_only_text() {
        for text in [
            "http://github.com/acme/app/pull/1",
            "https://github.com.evil.example/acme/app/pull/1",
            "https://github.com@evil.example/acme/app/pull/1",
            "https://evil.example/https://github.com/acme/app/pull/1",
            "https://evil.example/?to=https://github.com/acme/app/pull/1",
            "https://gist.github.com/acme/app/pull/1",
            "https://github.com:8443/acme/app/pull/1",
            "https://github.com/acme/app",
            "https://github.com/acme/app/pulls",
            "https://github.com/acme/app/pull/",
            "https://github.com/acme/app/pull/0",
            "https://github.com/acme/app/pull/012",
            "https://github.com/acme/app/pull/12abc",
            "https://github.com/acme/app/pull/12.diff",
            "https://github.com/acme/app/pull/-1",
            "https://github.com/acme/app/pull/99999999999999999999",
            "https://github.com/acme/../pull/1",
            "https://github.com/../app/pull/1",
            "https://github.com/ac%2fme/app/pull/1",
            "https://github.com/acme/app?x=/pull/1",
            "https://github.com/acme/app\\/pull/1",
            "https://github.com/acme/äpp/pull/1",
            "https://github.com//app/pull/1",
            "https://github.com/acme/app/actions/workflows/1",
        ] {
            assert_eq!(pages(text), Vec::<String>::new(), "{text}");
        }
        let long = format!("https://github.com/{}/app/pull/1", "a".repeat(40));
        assert!(pages(&long).is_empty());
        let long = format!("https://github.com/acme/{}/pull/1", "a".repeat(101));
        assert!(pages(&long).is_empty());
    }

    #[test]
    fn a_link_in_code_isnt_one() {
        let link = "https://github.com/acme/app/pull/1";
        assert!(pages(&format!("`{link}`")).is_empty());
        assert!(pages(&format!("``a ` {link}``")).is_empty());
        assert!(pages(&format!("```\n{link}\n```")).is_empty());
        assert_eq!(pages(&format!("`x` {link} `y`")), ["acme/app/pull/1"]);
        assert_eq!(pages(&format!("it`s {link}")), ["acme/app/pull/1"]);
        assert_eq!(pages(&format!("`` {link} `")), ["acme/app/pull/1"]);
        assert!(!may_hold_links("nothing here"));
    }
}
