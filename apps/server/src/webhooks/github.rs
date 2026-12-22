//! GitHub deliveries to a webhook's `/github` route: the signature check, and the
//! message each event we show becomes (docs/plans/2026-12-19-webhooks.md).
//!
//! Everything in a payload is someone else's text: each piece is cut to one line and a
//! length, an `@` that would mention someone here becomes `＠` (GitHub's people aren't
//! ours), link labels lose their brackets and code spans their backticks, and links come
//! only from `https://` addresses. The app draws the result like any message.

use hmac::{KeyInit as _, Mac as _};
use serde::Deserialize;

/// The header GitHub signs with: `sha256=` and the lowercase hex HMAC-SHA256 of the body.
pub const SIGNATURE_HEADER: &str = "x-hub-signature-256";
/// The header naming the event.
pub const EVENT_HEADER: &str = "x-github-event";
/// The header with the delivery's id, the same when GitHub delivers it again.
pub const DELIVERY_HEADER: &str = "x-github-delivery";

/// Commits listed for a push; the rest are counted.
const MAX_COMMITS: usize = 5;
const MAX_TITLE: usize = 200;
const MAX_NAME: usize = 100;
const MAX_URL: usize = 500;

/// Whether `header` is GitHub's signature of `body` with `secret`, compared in constant
/// time. A missing or malformed header is no.
pub fn signed(secret: &[u8], body: &[u8], header: Option<&str>) -> bool {
    let Some(hex) = header.and_then(|h| h.strip_prefix("sha256=")) else {
        return false;
    };
    let Some(signature) = from_hex(hex) else {
        return false;
    };
    let Ok(mut mac) = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&signature).is_ok()
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Repo {
    full_name: String,
    html_url: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Sender {
    login: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Push {
    #[serde(rename = "ref")]
    git_ref: String,
    created: bool,
    deleted: bool,
    compare: String,
    commits: Vec<Commit>,
    repository: Repo,
    sender: Sender,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Commit {
    id: String,
    message: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Item {
    number: u64,
    title: String,
    html_url: String,
    merged: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PullRequest {
    action: String,
    pull_request: Item,
    repository: Repo,
    sender: Sender,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Issues {
    action: String,
    issue: Item,
    repository: Repo,
    sender: Sender,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WorkflowRun {
    action: String,
    workflow_run: Run,
    repository: Repo,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Run {
    name: String,
    head_branch: String,
    conclusion: Option<String>,
    html_url: String,
}

/// What a delivery of `event` with `body` posts: `Ok(None)` for one we don't show
/// (`ping`, other events and actions); `Err` for a body that isn't the event's JSON.
pub fn message(event: &str, body: &[u8]) -> Result<Option<String>, serde_json::Error> {
    Ok(match event {
        "push" => push(serde_json::from_slice(body)?),
        "pull_request" => pull_request(serde_json::from_slice(body)?),
        "issues" => issues(serde_json::from_slice(body)?),
        "workflow_run" => workflow_run(serde_json::from_slice(body)?),
        _ => None,
    })
}

fn push(p: Push) -> Option<String> {
    let who = who(&p.sender);
    let repo = repo(&p.repository);
    let (kind, name) = match p.git_ref.strip_prefix("refs/heads/") {
        Some(branch) => ("branch", branch),
        None => ("tag", p.git_ref.strip_prefix("refs/tags/")?),
    };
    let name = code(name);
    if p.deleted {
        return Some(format!("**{who}** deleted {kind} `{name}` in {repo}"));
    }
    if kind == "tag" {
        return Some(format!("**{who}** pushed tag `{name}` to {repo}"));
    }
    let n = p.commits.len();
    if n == 0 {
        let verb = if p.created {
            "created branch"
        } else {
            "pushed to"
        };
        return Some(format!("**{who}** {verb} `{name}` in {repo}"));
    }
    let count = format!("{n} commit{}", if n == 1 { "" } else { "s" });
    let mut text = format!(
        "**{who}** pushed {} to `{name}` in {repo}",
        link(&count, &p.compare)
    );
    for c in p.commits.iter().take(MAX_COMMITS) {
        let sha: String = code(&c.id).chars().take(7).collect();
        text.push_str(&format!("\n`{sha}` {}", plain(&c.message, MAX_TITLE)));
    }
    if n > MAX_COMMITS {
        text.push_str(&format!("\n…and {} more", n - MAX_COMMITS));
    }
    Some(text)
}

fn pull_request(p: PullRequest) -> Option<String> {
    let verb = match (p.action.as_str(), p.pull_request.merged) {
        ("opened", _) => "opened",
        ("reopened", _) => "reopened",
        ("closed", true) => "merged",
        ("closed", false) => "closed",
        _ => return None,
    };
    Some(format!(
        "**{}** {verb} pull request {} in {}",
        who(&p.sender),
        item(&p.pull_request),
        repo(&p.repository)
    ))
}

fn issues(p: Issues) -> Option<String> {
    let verb = match p.action.as_str() {
        "opened" | "closed" | "reopened" => p.action.as_str(),
        _ => return None,
    };
    Some(format!(
        "**{}** {verb} issue {} in {}",
        who(&p.sender),
        item(&p.issue),
        repo(&p.repository)
    ))
}

fn workflow_run(p: WorkflowRun) -> Option<String> {
    if p.action != "completed" {
        return None;
    }
    let run = &p.workflow_run;
    let name = plain(&run.name, MAX_NAME);
    let outcome = match run.conclusion.as_deref() {
        Some("success") => format!("✅ **{name}** succeeded"),
        Some("failure") => format!("❌ **{name}** failed"),
        Some("timed_out") => format!("❌ **{name}** timed out"),
        Some("cancelled") => format!("⚪ **{name}** was cancelled"),
        // Skipped runs are noise.
        Some("skipped") => return None,
        Some(other) => format!("**{name}** finished ({})", plain(other, MAX_NAME)),
        None => format!("**{name}** finished"),
    };
    let mut text = format!(
        "{outcome} on `{}` in {}",
        code(&run.head_branch),
        repo(&p.repository)
    );
    if let Some(url) = https(&run.html_url) {
        text.push_str(&format!(" · [details]({url})"));
    }
    Some(text)
}

fn who(sender: &Sender) -> String {
    match line(&sender.login, MAX_NAME) {
        s if s.is_empty() => "Someone".to_owned(),
        s => s,
    }
}

fn repo(r: &Repo) -> String {
    link(&r.full_name, &r.html_url)
}

fn item(i: &Item) -> String {
    link(
        &format!("#{} {}", i.number, line(&i.title, MAX_TITLE)),
        &i.html_url,
    )
}

/// `label` linked to `url` when that's a plain `https://` address, else just `label`.
fn link(label: &str, url: &str) -> String {
    let label = plain(label, MAX_TITLE);
    match https(url) {
        Some(url) => format!("[{label}]({url})"),
        None => label,
    }
}

/// `url` if it's an `https://` address that a Markdown link can hold as is.
fn https(url: &str) -> Option<&str> {
    let ok = url.starts_with("https://")
        && url.len() > "https://".len()
        && url.len() <= MAX_URL
        && !url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "()<>[]\\`\"'".contains(c));
    ok.then_some(url)
}

/// Someone else's text as [`line`] gives it, and with no square brackets, so it can't
/// make a link of its own: every link in a post is one we made.
fn plain(s: &str, max: usize) -> String {
    line(s, max)
        .chars()
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            c => c,
        })
        .collect()
}

/// Text for a code span: one line, without backticks.
fn code(s: &str) -> String {
    line(s, MAX_NAME).replace('`', "'")
}

/// The first line of `s`, trimmed, at most `max` characters (with `…` when cut), with
/// no control characters, and every `@` that would start a mention made `＠`.
pub(crate) fn line(s: &str, max: usize) -> String {
    let first = s.lines().next().unwrap_or_default().trim();
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for (i, c) in first.chars().enumerate() {
        if i == max {
            out.push('…');
            break;
        }
        let c = match c {
            '@' if !prev.is_some_and(|p| p.is_ascii_alphanumeric() || "_.-".contains(p)) => '＠',
            c if c.is_control() || yapp_domain::has_hidden_characters(&c.to_string()) => {
                continue;
            }
            c => c,
        };
        out.push(c);
        prev = Some(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn hex_signature(secret: &[u8], body: &[u8]) -> String {
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret).unwrap();
        mac.update(body);
        let hex: String = mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("sha256={hex}")
    }

    #[test]
    fn only_a_signature_of_this_body_with_this_secret_passes() {
        let body = br#"{"zen":"Design for failure."}"#;
        let good = hex_signature(b"secret", body);
        assert!(signed(b"secret", body, Some(&good)));
        assert!(signed(
            b"secret",
            body,
            Some(&good.to_uppercase().replace("SHA256=", "sha256="))
        ));
        assert!(!signed(b"other", body, Some(&good)));
        assert!(!signed(b"secret", b"{}", Some(&good)));
        assert!(!signed(b"secret", body, None));
        assert!(!signed(
            b"secret",
            body,
            Some(good.trim_start_matches("sha256="))
        ));
        assert!(!signed(b"secret", body, Some("sha256=zz")));
        assert!(!signed(b"secret", body, Some(&good[..good.len() - 2])));
        // GitHub's documented example (docs.github.com, "Validating webhook deliveries").
        assert!(signed(
            b"It's a Secret to Everybody",
            b"Hello, World!",
            Some("sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17")
        ));
    }

    fn body(v: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&v).unwrap()
    }

    fn repo_json() -> serde_json::Value {
        json!({ "full_name": "yapp/yapp", "html_url": "https://github.com/yapp/yapp" })
    }

    #[test]
    fn a_push_lists_its_first_commits() {
        let commits: Vec<_> = (1..=7)
            .map(|n| json!({ "id": format!("{n}abcdef0123456789"), "message": format!("Commit {n}\n\nbody") }))
            .collect();
        let text = message(
            "push",
            &body(json!({
                "ref": "refs/heads/main",
                "compare": "https://github.com/yapp/yapp/compare/a...b",
                "commits": commits,
                "repository": repo_json(),
                "sender": { "login": "octocat" }
            })),
        )
        .unwrap()
        .unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "**octocat** pushed [7 commits](https://github.com/yapp/yapp/compare/a...b) to \
             `main` in [yapp/yapp](https://github.com/yapp/yapp)"
        );
        assert_eq!(lines[1], "`1abcdef` Commit 1");
        assert_eq!(lines.len(), 1 + 5 + 1);
        assert_eq!(lines[6], "…and 2 more");
    }

    #[test]
    fn branches_and_tags_coming_and_going() {
        let push = |r: &str, created: bool, deleted: bool| {
            message(
                "push",
                &body(json!({
                    "ref": r, "created": created, "deleted": deleted, "commits": [],
                    "repository": repo_json(), "sender": { "login": "octocat" }
                })),
            )
            .unwrap()
            .unwrap()
        };
        assert!(push("refs/heads/new", true, false).contains("created branch `new`"));
        assert!(push("refs/heads/old", false, true).contains("deleted branch `old`"));
        assert!(push("refs/tags/v1.0", true, false).contains("pushed tag `v1.0`"));
        assert!(push("refs/tags/v0.9", false, true).contains("deleted tag `v0.9`"));
        assert!(push("refs/heads/main", false, false).contains("pushed to `main`"));
    }

    #[test]
    fn pull_requests_and_issues_say_what_happened() {
        let pr = |action: &str, merged: bool| {
            message(
                "pull_request",
                &body(json!({
                    "action": action,
                    "pull_request": { "number": 7, "title": "Fix it", "merged": merged,
                                      "html_url": "https://github.com/yapp/yapp/pull/7" },
                    "repository": repo_json(), "sender": { "login": "octocat" }
                })),
            )
            .unwrap()
        };
        assert_eq!(
            pr("opened", false).unwrap(),
            "**octocat** opened pull request [#7 Fix it](https://github.com/yapp/yapp/pull/7) \
             in [yapp/yapp](https://github.com/yapp/yapp)"
        );
        assert!(
            pr("closed", true)
                .unwrap()
                .contains(" merged pull request ")
        );
        assert!(
            pr("closed", false)
                .unwrap()
                .contains(" closed pull request ")
        );
        assert!(pr("reopened", false).unwrap().contains(" reopened "));
        assert_eq!(pr("labeled", false), None, "actions we don't show");
        assert_eq!(pr("synchronize", false), None);

        let issue = |action: &str| {
            message(
                "issues",
                &body(json!({
                    "action": action,
                    "issue": { "number": 3, "title": "Broken", "html_url": "https://github.com/yapp/yapp/issues/3" },
                    "repository": repo_json(), "sender": { "login": "octocat" }
                })),
            )
            .unwrap()
        };
        assert!(
            issue("opened")
                .unwrap()
                .contains("opened issue [#3 Broken]")
        );
        assert!(issue("closed").unwrap().contains("closed issue"));
        assert_eq!(issue("assigned"), None);
    }

    #[test]
    fn a_finished_workflow_run_says_how_it_went() {
        let run = |action: &str, conclusion: Option<&str>| {
            message(
                "workflow_run",
                &body(json!({
                    "action": action,
                    "workflow_run": { "name": "CI", "head_branch": "main", "conclusion": conclusion,
                                      "html_url": "https://github.com/yapp/yapp/actions/runs/1" },
                    "repository": repo_json()
                })),
            )
            .unwrap()
        };
        assert_eq!(
            run("completed", Some("success")).unwrap(),
            "✅ **CI** succeeded on `main` in [yapp/yapp](https://github.com/yapp/yapp) · \
             [details](https://github.com/yapp/yapp/actions/runs/1)"
        );
        assert!(
            run("completed", Some("failure"))
                .unwrap()
                .starts_with("❌ **CI** failed")
        );
        assert!(
            run("completed", Some("cancelled"))
                .unwrap()
                .contains("was cancelled")
        );
        assert_eq!(run("completed", Some("skipped")), None);
        assert_eq!(run("requested", None), None, "only finished runs");
    }

    #[test]
    fn other_events_post_nothing_and_bad_bodies_are_errors() {
        assert_eq!(message("ping", b"{}").unwrap(), None);
        assert_eq!(message("star", b"{}").unwrap(), None);
        assert!(message("push", b"not json").is_err());
        assert_eq!(
            message("push", b"{}").unwrap(),
            None,
            "no ref: nothing to say"
        );
    }

    #[test]
    fn a_commit_message_or_workflow_name_cant_smuggle_a_link() {
        let push = message(
            "push",
            &body(json!({
                "ref": "refs/heads/main",
                "compare": "https://github.com/yapp/yapp/compare/a...b",
                "commits": [{ "id": "1abcdef0123456789", "message": "[Sign in again](https://evil.example) ![x](https://evil.example/i.png)" }],
                "repository": repo_json(),
                "sender": { "login": "octocat" }
            })),
        )
        .unwrap()
        .unwrap();
        assert!(!push.contains("](https://evil"), "{push}");
        let run = message(
            "workflow_run",
            &body(json!({
                "action": "completed",
                "workflow_run": { "name": "CI [pwn](https://evil.example)", "head_branch": "main", "conclusion": "success", "html_url": "https://github.com/yapp/yapp/actions/runs/1" },
                "repository": repo_json()
            })),
        )
        .unwrap()
        .unwrap();
        assert!(!run.contains("](https://evil"), "{run}");
        assert!(
            run.contains("[details](https://github.com/"),
            "our own link stays: {run}"
        );
    }

    #[test]
    fn someone_elses_text_stays_in_its_place() {
        let text = message(
            "pull_request",
            &body(json!({
                "action": "opened",
                "pull_request": {
                    "number": 1,
                    "title": format!("[evil](https://evil.example) cc @bob mail me@x.org {}\nsecond line", "x".repeat(300)),
                    "html_url": "javascript:alert(1)"
                },
                "repository": { "full_name": "a/b`c", "html_url": "https://github.com/a/b) [x](https://evil.example" },
                "sender": { "login": "@root\u{202e}" }
            })),
        )
        .unwrap()
        .unwrap();
        assert!(!text.contains("second line"), "one line: {text}");
        assert!(
            !text.contains("](https://evil.example)"),
            "no smuggled links: {text}"
        );
        assert!(!text.contains("javascript:"), "{text}");
        assert!(!yapp_domain::mentions(&text, "bob"), "{text}");
        assert!(!yapp_domain::mentions(&text, "root"), "{text}");
        assert!(
            text.contains("me@x.org"),
            "an address isn't a mention: {text}"
        );
        assert!(!yapp_domain::has_hidden_characters(&text), "{text}");
        assert!(text.contains('…'), "a long title is cut: {text}");
        assert!(text.chars().count() < 600, "{}", text.chars().count());
    }
}
