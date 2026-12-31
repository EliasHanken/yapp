//! Asking GitHub's API about one item, and what its answer becomes on a card.
//!
//! This server calls out because of what people write, so (T89): the address is a constant
//! with checked parts behind it ([`super::links::Item`]); names resolve through the guard
//! that refuses private addresses; no redirect is followed but GitHub's own "this
//! repository has another name now", rebuilt from its number, once; an answer is cut off
//! at a size and a time. Everything in it is a stranger's: one bounded line, nothing
//! hidden, no mentions. A file's lines are a few such lines, their indentation kept.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::{ACCEPT, HeaderMap, LOCATION, RETRY_AFTER, USER_AGENT};
use reqwest::{Response, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use yapp_protocol::link_cards::{
    FileLinesDto, LinkCardDto, LinkCardKind, LinkCardState, MAX_FILE_LINES,
};

use super::budget::Count;
use super::links::{FileLines, Item, ItemKind};
use crate::apps::guard::GuardedResolver;
use crate::webhooks::github::line;

/// Where GitHub's API is.
pub const API_URL: &str = "https://api.github.com";
/// The whole of one request and its answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The most of an answer that's read.
const MAX_ANSWER: usize = 1024 * 1024;
/// And of one with a file in it: GitHub sends those up to 1 MB, a third longer as base64.
const MAX_FILE_ANSWER: usize = 1536 * 1024;
const MAX_TITLE: usize = 200;
const MAX_NAME: usize = 100;
const MAX_ASSIGNEES: usize = 10;
/// The most characters of a line of a file.
const MAX_LINE: usize = 160;

/// What GitHub said about an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Said {
    Shows(Box<LinkCardDto>),
    /// It doesn't have it, or not for everyone: the two look the same.
    Nothing,
    /// It didn't say: unreachable, broken, or an answer that isn't one.
    NoAnswer,
    /// This server asked too much; until then, if it said.
    TooMuch(Option<OffsetDateTime>),
}

/// Asks GitHub's API, without credentials: it sees this server and which item, never who
/// linked it or where.
#[derive(Debug, Clone)]
pub(super) struct GitHub {
    api: String,
    http: reqwest::Client,
}

/// One answer, and GitHub's count of our requests if it gave one.
pub(super) struct Answer {
    pub(super) said: Said,
    pub(super) count: Option<Count>,
}

impl GitHub {
    /// For the API at `api`: [`API_URL`], or a stand-in on this machine.
    pub(super) fn new(api: &str) -> anyhow::Result<Self> {
        let http = crate::tls::service_client_builder(CALL_TIMEOUT)?
            .dns_resolver(std::sync::Arc::new(GuardedResolver { development: false }))
            .https_only(api.starts_with("https://"))
            .build()?;
        Ok(GitHub {
            api: api.trim_end_matches('/').to_owned(),
            http,
        })
    }

    /// Ask about `item`. Finding a repository that moved takes a second request, if
    /// `once_more` allows it.
    pub(super) async fn look(
        &self,
        item: &Item,
        now: OffsetDateTime,
        once_more: impl FnOnce() -> bool,
    ) -> Answer {
        let path = format!("repos/{}/{}/{}", item.owner, item.repo, item.in_api());
        let mut response = self.get(&path).await;
        if let Ok(first) = &response
            && let Some(path) = self.moved_to(first, item)
        {
            if !once_more() {
                return Answer {
                    said: Said::NoAnswer,
                    count: count(first.headers()),
                };
            }
            response = self.get(&path).await;
        }
        match response {
            Ok(response) => {
                let count = count(response.headers());
                Answer {
                    said: said(response, item, now).await,
                    count,
                }
            }
            Err(e) => {
                tracing::debug!(error = %e.without_url(), "asking GitHub failed");
                Answer {
                    said: Said::NoAnswer,
                    count: None,
                }
            }
        }
    }

    async fn get(&self, path: &str) -> reqwest::Result<Response> {
        self.http
            .get(format!("{}/{path}", self.api))
            .header(ACCEPT, "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            // GitHub refuses requests that don't say what sent them.
            .header(USER_AGENT, "yapp-server")
            .send()
            .await
    }

    /// The path GitHub says `item`'s repository moved to, rebuilt from the repository's
    /// number and the item's: its number there, or the name we asked for. Any other redirect
    /// is none.
    fn moved_to(&self, response: &Response, item: &Item) -> Option<String> {
        if !matches!(response.status().as_u16(), 301 | 302 | 307 | 308) {
            return None;
        }
        let to = response.headers().get(LOCATION)?.to_str().ok()?;
        let to = to.strip_prefix(&self.api)?.strip_prefix("/repositories/")?;
        let (repository, rest) = to.split_once('/')?;
        let repository: u64 = plain_number(repository)?;
        if !item.name.is_empty() {
            let asked = item.in_api();
            return (rest == asked).then(|| format!("repositories/{repository}/{asked}"));
        }
        let kind = item.kind.in_api();
        let number = rest.strip_prefix(kind)?.strip_prefix('/')?;
        let number: u64 = plain_number(number)?;
        Some(format!("repositories/{repository}/{kind}/{number}"))
    }
}

/// `text` as a number if it's digits and nothing else.
fn plain_number(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

fn header(headers: &HeaderMap, name: &str) -> Option<i64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

/// GitHub's count of this address's requests, in an answer's headers.
fn count(headers: &HeaderMap) -> Option<Count> {
    let left = header(headers, "x-ratelimit-remaining")?;
    let renews_at = header(headers, "x-ratelimit-reset")?;
    Some(Count {
        left: u32::try_from(left).ok()?,
        renews_at: OffsetDateTime::from_unix_timestamp(renews_at).ok()?,
    })
}

async fn said(response: Response, item: &Item, now: OffsetDateTime) -> Said {
    let headers = response.headers();
    match response.status() {
        StatusCode::OK => {}
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            let after = header(headers, RETRY_AFTER.as_str())
                .filter(|s| (0..=86_400).contains(s))
                .map(|s| now + time::Duration::seconds(s));
            let used_up = count(headers).filter(|c| c.left == 0).map(|c| c.renews_at);
            let until = after.or(used_up);
            let too_much = until.is_some()
                || response.status() == StatusCode::TOO_MANY_REQUESTS
                || names_a_limit(response).await;
            // Refused for something else (a repository GitHub blocked): nothing to show.
            return match too_much {
                true => Said::TooMuch(until),
                false => Said::Nothing,
            };
        }
        StatusCode::NOT_FOUND | StatusCode::GONE | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => {
            return Said::Nothing;
        }
        // Moved in a way that isn't followed: as good as gone.
        status if status.is_redirection() => return Said::Nothing,
        status => {
            tracing::debug!(%status, "GitHub didn't answer about an item");
            return Said::NoAnswer;
        }
    }
    let most = match item.kind {
        ItemKind::File => MAX_FILE_ANSWER,
        _ => MAX_ANSWER,
    };
    let Some(body) = read_bounded(response, most).await else {
        return Said::NoAnswer;
    };
    match card(item, &body, now) {
        Ok(Some(card)) => Said::Shows(Box::new(card)),
        Ok(None) => Said::Nothing,
        Err(e) => {
            tracing::debug!(error = %e, "GitHub's answer isn't one we know");
            Said::NoAnswer
        }
    }
}

/// Whether a refusal is for asking too much: GitHub's second limit may say so only in
/// words.
async fn names_a_limit(response: Response) -> bool {
    let body = read_bounded(response, MAX_ANSWER).await.unwrap_or_default();
    String::from_utf8_lossy(&body)
        .to_ascii_lowercase()
        .contains("rate limit")
}

/// An answer's body, if it's whole within `most` bytes.
pub(super) async fn read_bounded(mut response: Response, most: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > most {
            tracing::debug!("an answer about a link is too long");
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

#[derive(Deserialize)]
struct Repository {
    #[serde(default)]
    private: bool,
}

#[derive(Deserialize)]
struct Account {
    /// GitHub knows some commits' authors only as `{}`.
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
struct Base {
    repo: Repository,
}

#[derive(Deserialize)]
struct PullRequest {
    number: u64,
    title: String,
    state: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    assignees: Vec<Account>,
    base: Base,
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    state: String,
    html_url: String,
    #[serde(default)]
    state_reason: Option<String>,
    #[serde(default)]
    assignees: Vec<Account>,
    /// Set when the "issue" is a pull request: GitHub counts both together.
    #[serde(default)]
    pull_request: Option<IssuesPull>,
    #[serde(default)]
    draft: bool,
}

#[derive(Deserialize)]
struct IssuesPull {
    #[serde(default)]
    merged_at: Option<String>,
}

#[derive(Deserialize)]
struct Run {
    run_number: u64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    display_title: Option<String>,
    #[serde(default)]
    head_branch: Option<String>,
    status: Option<String>,
    conclusion: Option<String>,
    html_url: String,
    repository: Repository,
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
    html_url: String,
    commit: Written,
    /// The account it's from, if GitHub knows one.
    #[serde(default)]
    author: Option<Account>,
}

/// A commit as its author wrote it. Their address isn't read.
#[derive(Deserialize)]
struct Written {
    message: String,
    #[serde(default)]
    author: Option<Signed>,
}

#[derive(Deserialize)]
struct Signed {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    author: Option<Account>,
}

#[derive(Deserialize)]
struct File {
    html_url: String,
    /// In base64, in lines; empty for one that's too big.
    #[serde(default)]
    content: String,
}

/// The card an answer about `item` makes; none for one not everyone may see.
fn card(
    item: &Item,
    body: &[u8],
    now: OffsetDateTime,
) -> Result<Option<LinkCardDto>, serde_json::Error> {
    Ok(match item.kind {
        ItemKind::Pull => {
            let p: PullRequest = read(body)?;
            let state = pull_state(&p.state, p.draft, p.merged_at.is_some());
            let card = blank(item, &p.html_url, now);
            (!p.base.repo.private).then(|| LinkCardDto {
                kind: LinkCardKind::PullRequest,
                number: p.number,
                title: title(&p.title),
                state,
                assignees: names(&p.assignees),
                ..card
            })
        }
        ItemKind::Issue => {
            let i: Issue = read(body)?;
            let (kind, state) = match &i.pull_request {
                Some(pull) => (
                    LinkCardKind::PullRequest,
                    pull_state(&i.state, i.draft, pull.merged_at.is_some()),
                ),
                None => (
                    LinkCardKind::Issue,
                    match (i.state.as_str(), i.state_reason.as_deref()) {
                        ("open", _) => LinkCardState::Open,
                        (_, Some("not_planned")) => LinkCardState::NotPlanned,
                        _ => LinkCardState::Closed,
                    },
                ),
            };
            Some(LinkCardDto {
                kind,
                number: i.number,
                title: title(&i.title),
                state,
                assignees: names(&i.assignees),
                ..blank(item, &i.html_url, now)
            })
        }
        ItemKind::Run => {
            let r: Run = read(body)?;
            let workflow = r.name.as_deref().map(name).filter(|n| !n.is_empty());
            let branch = r.head_branch.as_deref().map(name);
            (!r.repository.private).then(|| LinkCardDto {
                kind: LinkCardKind::Run,
                number: r.run_number,
                title: title(r.display_title.as_deref().unwrap_or_default()),
                state: run_state(r.status.as_deref(), r.conclusion.as_deref()),
                workflow,
                branch: branch.filter(|b| !b.is_empty()),
                ..blank(item, &r.html_url, now)
            })
        }
        ItemKind::Commit => {
            let c: Commit = read(body)?;
            let account = c.author.map(|a| a.login).filter(|login| !login.is_empty());
            let signed = c.commit.author.map(|a| a.name);
            Some(LinkCardDto {
                kind: LinkCardKind::Commit,
                title: title(&c.commit.message),
                state: LinkCardState::Plain,
                name: some_name(short(&c.sha)),
                author: account.or(signed).and_then(|a| some_name(&a)),
                ..blank(item, &c.html_url, now)
            })
        }
        ItemKind::Release => {
            let r: Release = read(body)?;
            let called = r.name.filter(|n| !name(n).is_empty());
            (!r.draft).then(|| LinkCardDto {
                kind: LinkCardKind::Release,
                title: title(called.as_deref().unwrap_or(&r.tag_name)),
                state: match r.prerelease {
                    true => LinkCardState::PreRelease,
                    false => LinkCardState::Released,
                },
                name: some_name(&r.tag_name),
                author: r.author.and_then(|a| some_name(&a.login)),
                ..blank(item, &r.html_url, now)
            })
        }
        ItemKind::File => {
            let f: File = read(body)?;
            item.file().and_then(|file| {
                let lines = file_lines(&f.content, &file)?;
                // GitHub's address for a file says nothing of lines.
                let anchor = item.name.rsplit_once('#').map_or("", |(_, lines)| lines);
                Some(LinkCardDto {
                    kind: LinkCardKind::File,
                    title: title(file.path),
                    state: LinkCardState::Plain,
                    name: some_name(short(file.at)),
                    lines: Some(lines),
                    ..blank(item, &format!("{}#{anchor}", f.html_url), now)
                })
            })
        }
    })
}

/// A commit's id as people write it; any other name as it is.
fn short(id: &str) -> &str {
    let whole = id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
    if whole { &id[..7] } else { id }
}

fn some_name(text: &str) -> Option<String> {
    Some(name(text)).filter(|n| !n.is_empty())
}

/// The lines `file` names of what's in `content`; none if they aren't there or it isn't text.
fn file_lines(content: &str, file: &FileLines<'_>) -> Option<FileLinesDto> {
    let content: String = content.split_ascii_whitespace().collect();
    let text = String::from_utf8(STANDARD.decode(content).ok()?).ok()?;
    let before = usize::try_from(file.first).ok()?.checked_sub(1)?;
    let wanted = usize::try_from(file.last).ok()?.checked_sub(before)?;
    let there = text.lines().skip(before).take(wanted).count();
    let last = u32::try_from(before + there).ok()?;
    (there > 0).then(|| FileLinesDto {
        first: file.first,
        last,
        text: (text.lines().skip(before))
            .take(there.min(MAX_FILE_LINES))
            .map(code_line)
            .collect(),
    })
}

/// A line of a file: as it is, but bounded and with nothing hidden in it. A card is drawn as
/// plain text, so an `@` in it mentions nobody.
fn code_line(line: &str) -> String {
    let spaced = line.replace('\t', "    ");
    let hidden = |c: char| c.is_control() || yapp_domain::has_hidden_characters(&c.to_string());
    let mut shown = spaced.chars().filter(|c| !hidden(*c));
    let mut out: String = shown.by_ref().take(MAX_LINE).collect();
    if shown.next().is_some() {
        out.push('…');
    }
    out
}

fn read<T: DeserializeOwned>(body: &[u8]) -> Result<T, serde_json::Error> {
    serde_json::from_slice(body)
}

/// A card for `item` with only what its address says. A repository that has another name
/// now shows that one: its page as GitHub gives it, if it's a page we'd read as a link.
fn blank(item: &Item, page: &str, now: OffsetDateTime) -> LinkCardDto {
    let shown = Item::at(page).unwrap_or_else(|| item.clone());
    LinkCardDto {
        url: shown.page(),
        kind: LinkCardKind::Unknown,
        repo: format!("{}/{}", shown.owner, shown.repo),
        number: 0,
        title: String::new(),
        state: LinkCardState::Unknown,
        assignees: Vec::new(),
        workflow: None,
        branch: None,
        name: None,
        author: None,
        lines: None,
        picture: None,
        as_of: now,
    }
}

fn title(text: &str) -> String {
    match line(text, MAX_TITLE) {
        t if t.is_empty() => "Untitled".to_owned(),
        t => t,
    }
}

fn name(text: &str) -> String {
    line(text, MAX_NAME)
}

fn names(accounts: &[Account]) -> Vec<String> {
    let names = accounts.iter().map(|a| name(&a.login));
    names
        .filter(|n| !n.is_empty())
        .take(MAX_ASSIGNEES)
        .collect()
}

fn pull_state(state: &str, draft: bool, merged: bool) -> LinkCardState {
    match (state, merged) {
        (_, true) => LinkCardState::Merged,
        ("open", _) if draft => LinkCardState::Draft,
        ("open", _) => LinkCardState::Open,
        _ => LinkCardState::Closed,
    }
}

/// A run's state. Only GitHub's own "success" is passed: a way of ending we don't know
/// says only that it ended.
fn run_state(status: Option<&str>, conclusion: Option<&str>) -> LinkCardState {
    match (status, conclusion) {
        (Some("completed"), Some("success")) => LinkCardState::Passed,
        (Some("completed"), Some("failure" | "startup_failure")) => LinkCardState::Failed,
        (Some("completed"), Some("timed_out")) => LinkCardState::TimedOut,
        (Some("completed"), Some("cancelled")) => LinkCardState::Cancelled,
        (Some("completed"), Some("skipped")) => LinkCardState::Skipped,
        (Some("completed"), _) => LinkCardState::Finished,
        (Some("in_progress"), _) => LinkCardState::Running,
        _ => LinkCardState::Waiting,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

    fn item(kind: ItemKind) -> Item {
        Item {
            kind,
            owner: "acme".into(),
            repo: "app".into(),
            number: 7,
            name: String::new(),
        }
    }

    /// The card for what `link` leads to in `acme/app`.
    fn named(link: &str, answer: &Value) -> Option<LinkCardDto> {
        let item = Item::at(&format!("https://github.com/acme/app/{link}")).unwrap();
        card(&item, answer.to_string().as_bytes(), NOW).unwrap()
    }

    fn shown(kind: ItemKind, answer: &Value) -> Option<LinkCardDto> {
        card(&item(kind), answer.to_string().as_bytes(), NOW).unwrap()
    }

    /// As GitHub's API answers (looked at on 2026-12-22), with the fields read here.
    fn pull() -> Value {
        json!({
            "number": 7, "title": "Make the login faster", "state": "open", "draft": false,
            "merged": false, "merged_at": null,
            "html_url": "https://github.com/Acme/App/pull/7",
            "assignees": [{"login": "ada"}],
            "base": {"repo": {"full_name": "Acme/App", "private": false}},
        })
    }

    fn run() -> Value {
        json!({
            "id": 50963213819u64, "run_number": 1201, "name": "CI",
            "display_title": "Make the login faster", "status": "completed",
            "conclusion": "success", "head_branch": "faster-login",
            "html_url": "https://github.com/acme/app/actions/runs/50963213819",
            "repository": {"private": false},
        })
    }

    fn with(mut answer: Value, changes: Value) -> Value {
        for (key, value) in changes.as_object().unwrap() {
            answer[key] = value.clone();
        }
        answer
    }

    #[test]
    fn a_pull_request_shows_its_title_and_state() {
        let card = shown(ItemKind::Pull, &pull()).unwrap();
        assert_eq!(card.url, "https://github.com/Acme/App/pull/7");
        assert_eq!((card.repo.as_str(), card.number), ("Acme/App", 7));
        assert_eq!(card.title, "Make the login faster");
        assert_eq!(card.assignees, ["ada"]);
        let state = |changes| shown(ItemKind::Pull, &with(pull(), changes)).unwrap().state;
        assert_eq!(state(json!({})), LinkCardState::Open);
        assert_eq!(state(json!({"draft": true})), LinkCardState::Draft);
        assert_eq!(state(json!({"state": "closed"})), LinkCardState::Closed);
        assert_eq!(
            state(json!({"state": "closed", "merged_at": "2026-12-22T14:00:00Z"})),
            LinkCardState::Merged
        );
    }

    #[test]
    fn an_issues_number_can_be_a_pull_requests() {
        let issue = json!({
            "number": 7, "title": "Slow", "state": "closed", "state_reason": "not_planned",
            "html_url": "https://github.com/acme/app/issues/7", "assignees": [],
        });
        let card = shown(ItemKind::Issue, &issue).unwrap();
        assert_eq!(
            (card.kind, card.state),
            (LinkCardKind::Issue, LinkCardState::NotPlanned)
        );
        let pull = with(
            issue,
            json!({
                "state_reason": null,
                "html_url": "https://github.com/acme/app/pull/7",
                "pull_request": {"merged_at": "2026-12-22T14:00:00Z"},
            }),
        );
        let card = shown(ItemKind::Issue, &pull).unwrap();
        assert_eq!(
            (card.kind, card.state),
            (LinkCardKind::PullRequest, LinkCardState::Merged)
        );
        assert_eq!(card.url, "https://github.com/acme/app/pull/7");
    }

    #[test]
    fn a_run_says_passed_only_when_it_did() {
        let card = shown(ItemKind::Run, &run()).unwrap();
        assert_eq!(card.number, 1201);
        assert_eq!(card.workflow.as_deref(), Some("CI"));
        assert_eq!(card.branch.as_deref(), Some("faster-login"));
        let state = |status: &str, conclusion: Value| {
            let changes = json!({"status": status, "conclusion": conclusion});
            shown(ItemKind::Run, &with(run(), changes)).unwrap().state
        };
        assert_eq!(state("completed", "success".into()), LinkCardState::Passed);
        assert_eq!(state("completed", "failure".into()), LinkCardState::Failed);
        for other in ["neutral", "stale", "action_required", "something_new"] {
            assert_eq!(state("completed", other.into()), LinkCardState::Finished);
        }
        assert_eq!(state("completed", Value::Null), LinkCardState::Finished);
        assert_eq!(state("in_progress", Value::Null), LinkCardState::Running);
        assert_eq!(state("queued", Value::Null), LinkCardState::Waiting);
        // Not done yet, whatever else it says.
        assert_eq!(
            state("in_progress", "success".into()),
            LinkCardState::Running
        );
    }

    #[test]
    fn a_commit_shows_its_first_line_and_who_wrote_it() {
        let answer = json!({
            "sha": "1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d",
            "html_url": "https://github.com/Acme/App/commit/1a2b3c4d5e6f7a8b9c0d1a2b3c4d5e6f7a8b9c0d",
            "commit": {
                "message": "Make the login faster\n\nIt was slow.",
                "author": {"name": "Ada L", "email": "ada@example.com"},
            },
            "author": {"login": "ada"},
        });
        let card = named("commit/1a2b3c4", &answer).unwrap();
        assert_eq!(card.title, "Make the login faster");
        assert_eq!(card.name.as_deref(), Some("1a2b3c4"));
        assert_eq!(card.author.as_deref(), Some("ada"));
        assert_eq!((card.repo.as_str(), card.number), ("Acme/App", 0));
        assert!(card.state.is_settled(), "a commit never changes");
        for nobody in [Value::Null, json!({})] {
            let answer = with(answer.clone(), json!({ "author": nobody }));
            let card = named("commit/1a2b3c4", &answer).unwrap();
            assert_eq!(card.author.as_deref(), Some("Ada L"), "no account");
        }
    }

    #[test]
    fn a_release_shows_its_name_and_whether_its_ready() {
        let answer = json!({
            "tag_name": "v1.2.0", "name": "Faster login", "draft": false, "prerelease": false,
            "html_url": "https://github.com/acme/app/releases/tag/v1.2.0",
            "author": {"login": "ada"},
        });
        let shown = |changes| named("releases/tag/v1.2.0", &with(answer.clone(), changes));
        let card = shown(json!({})).unwrap();
        assert_eq!(card.title, "Faster login");
        assert_eq!(card.name.as_deref(), Some("v1.2.0"));
        assert_eq!(card.state, LinkCardState::Released);
        let card = shown(json!({"name": "", "prerelease": true})).unwrap();
        assert_eq!(
            (card.title.as_str(), card.state),
            ("v1.2.0", LinkCardState::PreRelease)
        );
        assert_eq!(shown(json!({"draft": true})), None);
    }

    fn file(text: &str) -> Value {
        // In lines, as GitHub sends it.
        let mut content = STANDARD.encode(text);
        content.insert(4, '\n');
        json!({
            "html_url": "https://github.com/Acme/App/blob/main/src/a.rs", "content": content,
            "encoding": "base64", "type": "file",
        })
    }

    #[test]
    fn a_file_shows_the_lines_linked_to() {
        let text = "one\r\n\ttwo\nth\u{202e}ree @all\nfour";
        let card = named("blob/main/src/a.rs#L2-L3", &file(text)).unwrap();
        assert_eq!(
            card.url,
            "https://github.com/Acme/App/blob/main/src/a.rs#L2-L3"
        );
        assert_eq!(card.title, "src/a.rs");
        assert_eq!(card.name.as_deref(), Some("main"));
        let lines = card.lines.unwrap();
        assert_eq!((lines.first, lines.last), (2, 3));
        assert_eq!(lines.text, ["    two", "three @all"]);
        let past = named("blob/main/src/a.rs#L4-L99", &file(text)).unwrap();
        assert_eq!(past.lines.unwrap().last, 4, "the file ends there");
        assert_eq!(named("blob/main/src/a.rs#L5", &file(text)), None);
        let long = file(&format!("{}\n", "x".repeat(500)).repeat(50));
        let lines = named("blob/main/src/a.rs#L1-L40", &long).unwrap().lines;
        let lines = lines.unwrap();
        assert_eq!((lines.last, lines.text.len()), (40, MAX_FILE_LINES));
        assert_eq!(lines.text[0].chars().count(), MAX_LINE + 1);
    }

    #[test]
    fn what_isnt_text_or_too_big_shows_nothing() {
        let picture = json!({"content": STANDARD.encode([0xff, 0xd8, 0xff, 0xe0])});
        let too_big = json!({"content": "", "encoding": "none"});
        for changes in [picture, too_big] {
            let answer = with(file("text"), changes);
            assert_eq!(named("blob/main/src/a.rs#L1", &answer), None);
        }
    }

    #[test]
    fn what_isnt_public_shows_nothing() {
        let private = json!({"base": {"repo": {"private": true}}});
        assert_eq!(shown(ItemKind::Pull, &with(pull(), private)), None);
        let private = json!({"repository": {"private": true}});
        assert_eq!(shown(ItemKind::Run, &with(run(), private)), None);
    }

    #[test]
    fn a_strangers_text_is_one_bounded_line_with_nothing_hidden() {
        let title = |t: &str| {
            let answer = with(pull(), json!({ "title": t }));
            shown(ItemKind::Pull, &answer).unwrap().title
        };
        assert_eq!(title("a\u{202e}b\u{200b}c\u{2066}d\u{7}"), "abcd");
        assert_eq!(title("first\nsecond"), "first");
        assert_eq!(title("hi @everyone"), "hi ＠everyone");
        assert_eq!(title("\u{200b}\u{202e}"), "Untitled");
        assert_eq!(title(&"x".repeat(500)).chars().count(), MAX_TITLE + 1);
        let many: Vec<Value> = (0..50).map(|n| json!({"login": format!("a{n}")})).collect();
        let answer = with(pull(), json!({ "assignees": many }));
        let card = shown(ItemKind::Pull, &answer).unwrap();
        assert_eq!(card.assignees.len(), MAX_ASSIGNEES);
    }

    /// The page it names is used only if it's one of GitHub's.
    #[test]
    fn a_card_never_leads_anywhere_but_github() {
        for page in [
            "https://evil.example/acme/app/pull/7",
            "javascript:alert(1)",
            "https://github.com/login?return_to=x",
            "",
        ] {
            let answer = with(pull(), json!({ "html_url": page }));
            let card = shown(ItemKind::Pull, &answer).unwrap();
            assert_eq!(card.url, "https://github.com/acme/app/pull/7", "{page}");
        }
    }

    #[test]
    fn an_answer_that_isnt_one_is_no_card() {
        for body in ["", "[]", "{}", "<html>", r#"{"number": "seven"}"#] {
            assert!(card(&item(ItemKind::Pull), body.as_bytes(), NOW).is_err());
        }
    }
}
