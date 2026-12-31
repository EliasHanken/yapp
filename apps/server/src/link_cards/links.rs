//! Links to GitHub, and to YouTube's videos ([`Video`]), in a message's text. Only checked
//! parts come out of here: whose repository, its name, and a number or a name in plain
//! characters. Every request and address is built from those, so nothing someone writes ever
//! picks where this server calls (T89).

use std::ops::Range;

use yapp_domain::{GITHUB, Repository, address_spans};
use yapp_protocol::link_cards::MAX_LINK_CARDS;

use super::youtube::{Video, may_hold_videos};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ItemKind {
    Pull,
    Issue,
    Run,
    Commit,
    Release,
    /// Lines of a file.
    File,
}

/// The longest a name in an address gets here; one that's longer has no card.
const MAX_NAME: usize = 200;

impl ItemKind {
    const ALL: [ItemKind; 6] = [
        ItemKind::Pull,
        ItemKind::Issue,
        ItemKind::Run,
        ItemKind::Commit,
        ItemKind::Release,
        ItemKind::File,
    ];

    /// As stored.
    pub(super) fn as_str(self) -> &'static str {
        match self {
            ItemKind::Pull => "pull",
            ItemKind::Issue => "issue",
            ItemKind::Run => "run",
            ItemKind::Commit => "commit",
            ItemKind::Release => "release",
            ItemKind::File => "file",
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
            ItemKind::Commit => "commit",
            ItemKind::Release => "releases/tag",
            ItemKind::File => "blob",
        }
    }

    /// Its part of a request to GitHub's API.
    pub(super) fn in_api(self) -> &'static str {
        match self {
            ItemKind::Pull => "pulls",
            ItemKind::Issue => "issues",
            ItemKind::Run => "actions/runs",
            ItemKind::Commit => "commits",
            ItemKind::Release => "releases/tags",
            ItemKind::File => "contents",
        }
    }
}

/// An item on GitHub, by the checked parts of its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) kind: ItemKind,
    pub(super) owner: String,
    pub(super) repo: String,
    /// `0` for what goes by a `name`.
    pub(super) number: i64,
    /// A commit's id, a release's tag, or a file as `branch/path#L3-L4` ([`FileLines`]):
    /// letters, digits and `._-+@/#` only. Empty for what goes by a number.
    pub(super) name: String,
}

/// Which lines of which file an item of [`ItemKind::File`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileLines<'a> {
    /// The branch, tag or commit; none with a slash in it, as nothing says where it ends.
    pub(super) at: &'a str,
    pub(super) path: &'a str,
    pub(super) first: u32,
    pub(super) last: u32,
}

impl Item {
    /// Its page: an address with nothing in it but the checked parts.
    pub(super) fn page(&self) -> String {
        let (owner, repo, kind) = (&self.owner, &self.repo, self.kind.in_page());
        match self.name.as_str() {
            "" => format!("{GITHUB}{owner}/{repo}/{kind}/{}", self.number),
            name => format!("{GITHUB}{owner}/{repo}/{kind}/{name}"),
        }
    }

    /// What a request asks its repository for.
    pub(super) fn in_api(&self) -> String {
        let kind = self.kind.in_api();
        match (self.kind, self.file()) {
            // A commit's files come in pages: the shortest, as none of them is read.
            (ItemKind::Commit, _) => format!("{kind}/{}?per_page=1", self.name),
            (_, Some(file)) => {
                let at = file.at.replace('+', "%2B");
                format!("{kind}/{}?ref={at}", file.path)
            }
            _ if self.name.is_empty() => format!("{kind}/{}", self.number),
            _ => format!("{kind}/{}", self.name),
        }
    }

    /// The lines it is, if it's a file's.
    pub(super) fn file(&self) -> Option<FileLines<'_>> {
        if self.kind != ItemKind::File {
            return None;
        }
        let (file, lines) = self.name.rsplit_once("#L")?;
        let (at, path) = file.split_once('/')?;
        let (first, last) = lines.split_once("-L").unwrap_or((lines, lines));
        Some(FileLines {
            at,
            path,
            first: first.parse().ok()?,
            last: last.parse().ok()?,
        })
    }

    /// The same item as GitHub compares names: in lower case.
    fn key(&self) -> Item {
        Item {
            owner: self.owner.to_ascii_lowercase(),
            repo: self.repo.to_ascii_lowercase(),
            ..self.clone()
        }
    }

    /// What `#number` in a channel with `repository` means: GitHub counts issues and pull
    /// requests together, and answers for either as an issue.
    pub(super) fn numbered(repository: &Repository, number: u32) -> Item {
        Item {
            kind: ItemKind::Issue,
            owner: repository.owner().to_owned(),
            repo: repository.name().to_owned(),
            number: number.into(),
            name: String::new(),
        }
        .key()
    }

    /// The item an address starting with [`GITHUB`] leads to, if it's one we know. What
    /// may follow a number is the rest of its page (`/files`, `#issuecomment-1`).
    pub(super) fn at(address: &str) -> Option<Item> {
        let (owner, rest) = address.strip_prefix(GITHUB)?.split_once('/')?;
        let (repo, rest) = rest.split_once('/')?;
        let repository = Repository::of(owner, repo)?;
        let (kind, rest) = ItemKind::ALL.into_iter().find_map(|kind| {
            let rest = rest.strip_prefix(kind.in_page())?.strip_prefix('/')?;
            Some((kind, rest))
        })?;
        let (number, name) = match kind {
            ItemKind::Pull | ItemKind::Issue | ItemKind::Run => (numbered(rest)?, String::new()),
            ItemKind::Commit => (0, commit(rest)?),
            ItemKind::Release => (0, tag(rest)?),
            ItemKind::File => (0, file_lines(rest)?),
        };
        Some(Item {
            kind,
            owner: repository.owner().to_owned(),
            repo: repository.name().to_owned(),
            number,
            name,
        })
    }
}

/// `text` where the characters `is` says end.
fn split_after(text: &str, is: impl Fn(char) -> bool) -> (&str, &str) {
    text.split_at(text.len() - text.trim_start_matches(is).len())
}

/// The number `rest` of an address starts with.
fn numbered(rest: &str) -> Option<i64> {
    let (number, rest) = split_after(rest, |c| c.is_ascii_digit());
    let whole = !number.starts_with('0') && ends_a_number(rest);
    whole.then(|| number.parse().ok()).flatten()
}

/// The commit `rest` of an address starts with: its id, or enough of it, in lower case.
fn commit(rest: &str) -> Option<String> {
    let (id, rest) = split_after(rest, |c| c.is_ascii_hexdigit());
    let whole = (7..=40).contains(&id.len()) && ends_a_number(rest);
    whole.then(|| id.to_ascii_lowercase())
}

/// The release's tag `rest` of an address starts with. A full stop or slash after it isn't
/// its own.
fn tag(rest: &str) -> Option<String> {
    let (name, _) = named(rest)?;
    let name = name.strip_suffix(['.', '/']).unwrap_or(&name);
    is_name(name).then(|| name.to_owned())
}

/// The lines of a file `rest` of an address starts with (`main/src/a.rs#L3-L4`, also with
/// GitHub's columns, `#L3C1-L4C9`), written one way. Without lines it's only a link.
fn file_lines(rest: &str) -> Option<String> {
    let (file, rest) = named(rest)?;
    let (first, rest) = line_number(rest.strip_prefix('#')?)?;
    let (last, rest) = match rest.strip_prefix('-') {
        Some(rest) => line_number(rest)?,
        None => (first, rest),
    };
    if !is_name(&file) || !file.contains('/') || !ends_a_number(rest) {
        return None;
    }
    Some(match (first.min(last), first.max(last)) {
        (first, last) if first == last => format!("{file}#L{first}"),
        (first, last) => format!("{file}#L{first}-L{last}"),
    })
}

/// The line in `L12` or `L12C3`, and what comes after it.
fn line_number(text: &str) -> Option<(u32, &str)> {
    let digits = |text| split_after(text, |c: char| c.is_ascii_digit());
    let (line, rest) = digits(text.strip_prefix('L')?);
    let rest = rest
        .strip_prefix('C')
        .map_or(rest, |column| digits(column).1);
    let line = line.parse().ok().filter(|line| *line > 0)?;
    Some((line, rest))
}

/// The names between slashes that `rest` of an address starts with, their escapes read, and
/// what comes after. None if one goes on in characters that aren't taken here.
fn named(mut rest: &str) -> Option<(String, &str)> {
    const ESCAPED: [(&str, char); 3] = [("%2F", '/'), ("%2B", '+'), ("%40", '@')];
    let mut name = String::new();
    while let Some(c) = rest.chars().next() {
        let start = rest.get(..3).unwrap_or_default();
        let escaped = ESCAPED.iter().find(|(e, _)| e.eq_ignore_ascii_case(start));
        let (c, length) = match escaped {
            Some((_, c)) => (*c, 3),
            None if c.is_ascii_alphanumeric() || "._-+@/".contains(c) => (c, 1),
            None if c == '%' || c.is_alphanumeric() => return None,
            None => break,
        };
        name.push(c);
        rest = &rest[length..];
    }
    Some((name, rest))
}

/// Whether `name` is names between slashes, none of them empty or a step to elsewhere.
fn is_name(name: &str) -> bool {
    name.len() <= MAX_NAME && (name.split('/')).all(|part| !["", ".", ".."].contains(&part))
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
    text.contains(GITHUB) || may_hold_videos(text)
}

/// Something a message links to that can have a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Link {
    /// An item on GitHub, in lower case.
    GitHub(Item),
    Video(Video),
}

impl Link {
    /// What the address at `span` of `prose` leads to, if it's something we know.
    fn at(prose: &str, span: Range<usize>) -> Option<Link> {
        let address = &prose[span.clone()];
        if let Some(item) = Item::at(address) {
            return Some(Link::GitHub(item.key()));
        }
        // An address leaves out what looks like the sentence's own marks after it, but a
        // video's id may end in `_`: one that's too short without them has them.
        let marks = prose[span.end..].bytes().take_while(|b| *b == b'_').count();
        let ends = span.end..=span.end + marks;
        let video = ends.map(|end| Video::at(&prose[span.start..end]));
        video.flatten().next().map(Link::Video)
    }

    /// Whether both lead to the same card.
    fn is(&self, other: &Link) -> bool {
        match (self, other) {
            (Link::GitHub(a), Link::GitHub(b)) => a == b,
            (Link::Video(a), Link::Video(b)) => a.is(b),
            _ => false,
        }
    }
}

/// The first things `text` links to, each once. Links inside code aren't links, and neither
/// is one that's part of another address.
pub(super) fn links(text: &str) -> Vec<Link> {
    let mut found: Vec<Link> = Vec::new();
    for prose in outside_code(text) {
        for address in address_spans(prose) {
            let Some(link) = Link::at(prose, address) else {
                continue;
            };
            if !found.iter().any(|f| f.is(&link)) {
                found.push(link);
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
        (links(text).iter())
            .map(|link| match link {
                Link::GitHub(item) => item.page().strip_prefix(GITHUB).unwrap().to_owned(),
                Link::Video(video) => format!("{video:?}"),
            })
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
    fn links_with_only_a_comma_between_them_are_all_found() {
        assert_eq!(
            pages("https://github.com/acme/app/pull/1,https://github.com/acme/app/pull/2"),
            ["acme/app/pull/1", "acme/app/pull/2"]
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
            "https://github.com/acme/app/commit/1a2b3c",
            "https://github.com/acme/app/commit/1a2b3c4z",
            "https://github.com/acme/app/commit/1a2b3c4.patch",
            "https://github.com/acme/app/commit/main",
            "https://github.com/acme/app/releases",
            "https://github.com/acme/app/releases/tag/",
            "https://github.com/acme/app/releases/tag/../../../../user",
            "https://github.com/acme/app/releases/tag/a%2F..%2F..",
            "https://github.com/acme/app/releases/tag/v1%3Fx=1",
            "https://github.com/acme/app/releases/tag/vé",
            "https://github.com/acme/app/blob/main/src/a.rs",
            "https://github.com/acme/app/blob/main/src/a.rs#L0",
            "https://github.com/acme/app/blob/main/src/a.rs#L3x",
            "https://github.com/acme/app/blob/main/src/a.rs?x=1#L3",
            "https://github.com/acme/app/blob/main/../../x/a.rs#L3",
            "https://github.com/acme/app/blob/main//a.rs#L3",
            "https://github.com/acme/app/blob/main#L3",
            "https://github.com/acme/app/blob/main/my%20file.rs#L3",
        ] {
            assert_eq!(pages(text), Vec::<String>::new(), "{text}");
        }
        let long = format!("https://github.com/{}/app/pull/1", "a".repeat(40));
        assert!(pages(&long).is_empty());
        let long = format!("https://github.com/acme/{}/pull/1", "a".repeat(101));
        assert!(pages(&long).is_empty());
        let long = "a".repeat(MAX_NAME + 1);
        assert!(pages(&format!("https://github.com/acme/app/releases/tag/{long}")).is_empty());
    }

    #[test]
    fn commits_releases_and_lines_of_files_are_found_and_written_one_way() {
        for (link, page) in [
            ("commit/1A2B3C4", "commit/1a2b3c4"),
            ("commit/1a2b3c4#diff-1", "commit/1a2b3c4"),
            ("releases/tag/v1.2.0.", "releases/tag/v1.2.0"),
            (
                "releases/tag/%40acme%2Fcli%401.0",
                "releases/tag/@acme/cli@1.0",
            ),
            ("blob/main/src/a.rs#L3", "blob/main/src/a.rs#L3"),
            ("blob/main/src/a.rs#L3-L9)", "blob/main/src/a.rs#L3-L9"),
            ("blob/main/a.rs#L9C2-L3C1", "blob/main/a.rs#L3-L9"),
            ("blob/main/a.rs#L3-L3", "blob/main/a.rs#L3"),
        ] {
            let text = format!("(https://github.com/Acme/App/{link}");
            assert_eq!(pages(&text), [format!("acme/app/{page}")], "{link}");
        }
    }

    #[test]
    fn a_request_is_made_of_the_checked_parts() {
        let asks = |link: &str| {
            Item::at(&format!("{GITHUB}acme/app/{link}"))
                .unwrap()
                .in_api()
        };
        assert_eq!(asks("pull/7"), "pulls/7");
        assert_eq!(asks("commit/1a2b3c4"), "commits/1a2b3c4?per_page=1");
        assert_eq!(asks("releases/tag/v1"), "releases/tags/v1");
        assert_eq!(
            asks("blob/v1+x/src/a.rs#L3-L4"),
            "contents/src/a.rs?ref=v1%2Bx"
        );
    }

    #[test]
    fn a_video_is_one_of_the_three_wherever_it_stands() {
        let found = |text: &str| -> Vec<char> {
            (links(text).iter())
                .map(|link| match link {
                    Link::GitHub(_) => 'g',
                    Link::Video(_) => 'v',
                })
                .collect()
        };
        let (pull, video) = (
            "https://github.com/acme/app/pull",
            "https://youtu.be/dQw-_9WgXc",
        );
        let text = format!("{video}Q {pull}/1 {video}Q?t=9 {video}R {pull}/2");
        assert_eq!(found(&text), ['v', 'g', 'v'], "the same one twice is one");
        assert!(may_hold_links(&text) && may_hold_links("https://m.youtube.com/shorts/x"));
        assert!(found(&format!("`{video}Q`")).is_empty());
        assert!(found(&format!("https://evil.example/?to={video}Q")).is_empty());
        assert_eq!(found(&format!("[this]({video}Q), or that")), ['v']);
        // An id may end in what else would be a mark of the sentence.
        for whole in ["abcdefghij_", "abcdefghi__", "_________-_"] {
            for text in [
                format!("https://youtu.be/{whole}"),
                format!("_https://youtu.be/{whole}_ and"),
                format!("(https://www.youtube.com/watch?v={whole})."),
            ] {
                let Some(Link::Video(found)) = links(&text).pop() else {
                    panic!("{text}");
                };
                let page = format!("https://youtu.be/{whole}");
                assert!(found.is(&Video::at(&page).unwrap()), "{text}");
            }
        }
        assert_eq!(found(&format!("_{video}Q_")), ['v'], "in italics");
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
