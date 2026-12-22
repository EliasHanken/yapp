//! Asking GitHub's API about one item, and what its answer becomes on a card.
//!
//! This server calls out because of what people write, so (T89): the address is a constant
//! with checked parts behind it ([`super::links::Item`]); names resolve through the guard
//! that refuses private addresses; no redirect is followed but GitHub's own "this
//! repository has another name now", rebuilt from its number, once; an answer is cut off
//! at a size and a time. Everything in it is a stranger's: one bounded line, nothing
//! hidden, no mentions.

use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderMap, LOCATION, RETRY_AFTER, USER_AGENT};
use reqwest::{Response, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use yapp_protocol::link_cards::{LinkCardDto, LinkCardKind, LinkCardState};

use super::budget::Count;
use super::links::{Item, ItemKind};
use crate::apps::guard::GuardedResolver;
use crate::webhooks::github::line;

/// Where GitHub's API is.
pub const API_URL: &str = "https://api.github.com";
/// The whole of one request and its answer.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// The most of an answer that's read.
const MAX_ANSWER: usize = 1024 * 1024;
const MAX_TITLE: usize = 200;
const MAX_NAME: usize = 100;
const MAX_ASSIGNEES: usize = 10;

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
        let (kind, number) = (item.kind.in_api(), item.number);
        let path = format!("repos/{}/{}/{kind}/{number}", item.owner, item.repo);
        let mut response = self.get(&path).await;
        if let Ok(first) = &response
            && let Some(path) = self.moved_to(first, item.kind)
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

    /// The path GitHub says an item's repository moved to, rebuilt from the two numbers in
    /// it. Any other redirect is none.
    fn moved_to(&self, response: &Response, kind: ItemKind) -> Option<String> {
        if !matches!(response.status().as_u16(), 301 | 302 | 307 | 308) {
            return None;
        }
        let to = response.headers().get(LOCATION)?.to_str().ok()?;
        let to = to.strip_prefix(&self.api)?.strip_prefix("/repositories/")?;
        let (repository, rest) = to.split_once('/')?;
        let number = rest.strip_prefix(kind.in_api())?.strip_prefix('/')?;
        let repository: u64 = plain_number(repository)?;
        let number: u64 = plain_number(number)?;
        let kind = kind.in_api();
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
    let Some(body) = read_bounded(response).await else {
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
    let body = read_bounded(response).await.unwrap_or_default();
    String::from_utf8_lossy(&body)
        .to_ascii_lowercase()
        .contains("rate limit")
}

/// An answer's body, if it's whole within [`MAX_ANSWER`].
async fn read_bounded(mut response: Response) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > MAX_ANSWER {
            tracing::debug!("GitHub's answer is too long");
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
    })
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
        }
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
