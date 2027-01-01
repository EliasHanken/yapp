//! However a job ends, everybody hears the same of it, wherever they look: in the message that changed,
//! in the new one that notifies its owner, on its page in Docs and on its tab.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::tab::{is_allowed, tab, writes};
use crate::worker::{begin, finish};
use crate::worker_pages::with_a_place;

struct Case {
    title: &'static str,
    /// What the AI does after it wrote a file.
    does: Vec<Value>,
    changed: &'static str,
    new: Option<&'static str>,
    page: &'static str,
    tab: [&'static str; 2],
}

fn finishes(more: &Value) -> Value {
    let mut finish = finish("The shop is dark.");
    for (name, text) in more.as_object().unwrap() {
        finish["use"]["with"][name] = text.clone();
    }
    finish
}

/// The AI said that it's finished, with more or less of it done.
fn with_a_result() -> Vec<Case> {
    let ask = json!({ "ask": { "call": { "toolCallId": "1", "kind": "execute",
        "rawInput": { "command": "make dark" } } } });
    vec![
        Case {
            title: "All",
            does: vec![finishes(&json!({}))],
            changed: "Done in under a minute.",
            new: Some("The shop is dark."),
            page: "**Done.**",
            tab: ["Done", "The shop is dark."],
        },
        Case {
            title: "Some",
            does: vec![finishes(&json!({ "not_done": "The old pages" }))],
            changed: "Not finished, after less than a minute.",
            new: Some("**Not all of it is done.**"),
            page: "**Not all of it is done.**",
            tab: [
                "Not finished",
                "Not all of it is done. Not done: The old pages",
            ],
        },
        Case {
            title: "Asks",
            does: vec![finishes(&json!({ "needs_you": "Its name" }))],
            changed: "Needs you, after less than a minute.",
            new: Some("**Needs you:** Its name"),
            page: "**Needs you:** Its name",
            tab: ["Not finished", "Needs you: Its name"],
        },
        Case {
            title: "No",
            does: vec![ask, finishes(&json!({}))],
            changed: "Not finished, after less than a minute.",
            new: Some("**Not all of it is done.** You said no to a command"),
            page: "**Not all of it is done.** You said no to a command",
            tab: [
                "Not finished",
                "Not all of it is done. You said no to a command",
            ],
        },
    ]
}

/// Something isn't right once it has given its result, and that stands on its page already.
fn after_a_result() -> Vec<Case> {
    let after = |does: Value| vec![finishes(&json!({})), json!({ "wait": 1000 }), does];
    vec![
        // It could do what it liked from then on. That's told, whatever it says of its work.
        Case {
            title: "Walls",
            does: after(json!({ "update": { "sessionUpdate": "current_mode_update",
                "currentModeId": "acceptEdits" } })),
            changed: "Not finished, after less than a minute.",
            new: Some("**Not all of it is done.** The AI on my computer switched to a way of"),
            page: "**Not all of it is done.** The AI on my computer switched to a way of",
            tab: [
                "Not finished",
                "Not all of it is done. The AI on my computer switched to a way of",
            ],
        },
        // Our own guard saw it first.
        Case {
            title: "Guard",
            does: after(json!({ "step": { "tool": "Read", "mode": "acceptEdits" } })),
            changed: "Not finished, after less than a minute.",
            new: Some("**Not all of it is done.** Something wasn't right on my computer"),
            page: "**Not all of it is done.** Something wasn't right on my computer",
            tab: [
                "Not finished",
                "Not all of it is done. Something wasn't right on my computer",
            ],
        },
        Case {
            title: "Late",
            does: after(
                json!({ "ask": { "call": { "toolCallId": "1", "kind": "execute",
                "rawInput": { "command": "make dark" } } } }),
            ),
            changed: "Not finished, after less than a minute.",
            new: Some("**Not all of it is done.** You said no to a command"),
            page: "**Not all of it is done.** You said no to a command",
            tab: [
                "Not finished",
                "Not all of it is done. You said no to a command",
            ],
        },
    ]
}

/// Somebody ended it, or its program.
fn from_outside() -> Vec<Case> {
    let works = json!({ "work": "" });
    vec![
        // Its program is closed before the AI ended its turn. It has its result, so it's done.
        Case {
            title: "Given",
            does: vec![finishes(&json!({})), works.clone()],
            changed: "Done in under a minute.",
            new: Some("The shop is dark."),
            page: "**Done.**",
            tab: ["Done", "The shop is dark."],
        },
        Case {
            title: "Halt",
            does: vec![works.clone()],
            changed: "Stopped after less than a minute.",
            new: None,
            page: "**Stopped.** Alice stopped me",
            tab: ["Stopped", "You get a list."],
        },
        Case {
            title: "Shut",
            does: vec![works],
            changed: "Cut off, after less than a minute.",
            new: Some("Closed: my program was ended"),
            page: "**Cut off.** The channel says why.",
            tab: ["Cut off", "You get a list."],
        },
    ]
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_result_is_said_the_same_everywhere(pool: PgPool) {
    says_the_same(pool, with_a_result()).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_isnt_right_after_a_result_is_said_everywhere(pool: PgPool) {
    says_the_same(pool, after_a_result()).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_end_from_outside_is_said_the_same_everywhere(pool: PgPool) {
    says_the_same(pool, from_outside()).await;
}

/// Not all cases at once: they'd go over the server's limit of what an app writes in a minute.
async fn says_the_same(pool: PgPool, cases: Vec<Case>) {
    let (mut work, _) = with_a_place(&pool).await;
    is_allowed(&work, &pool).await;
    for case in cases {
        let title = case.title;
        let mut begin = begin();
        begin["use"]["with"]["title"] = title.into();
        let file = writes(&format!("{title}.css"), "a\n");
        let turn = [vec![begin, file, json!({ "wait": 5000 })], case.does].concat();
        work.ai.plays(&[json!(turn)]);
        let order = work.write("@forge make it dark").await;
        tab(&pool, &order, |page| page.contains(".css")).await;
        work.env.once_it_says(&pool, title, "## Steps").await;
        match title {
            "No" | "Late" => {
                work.asks_here("| make dark").await;
                work.types("n");
            }
            "Halt" => drop(work.write("@forge stop").await),
            "Shut" | "Given" => {
                if title == "Given" {
                    work.env.once_it_says(&pool, title, case.page).await;
                }
                // It's known here that the page is there, too.
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                work.closes().await;
                work.start().await;
            }
            _ => {}
        }
        let over = |answers: &[String]| {
            let is_new = |new| answers[1..].iter().any(|one| one.starts_with(new));
            !answers.is_empty()
                && answers[0].starts_with(case.changed)
                && case.new.is_none_or(is_new)
        };
        let said = work.until(&pool, &order, over).await;
        assert!(
            said[0].contains(&format!("on the tab **{title}**")),
            "{said:?}"
        );
        let page = work.env.once_it_says(&pool, title, case.page).await;
        let page = page.1["text"].as_str().unwrap();
        assert!(page.starts_with(case.page), "{page}");
        assert_eq!(page.contains("**Done.**"), case.tab[0] == "Done", "{page}");

        let [how, says] = case.tab;
        let is_over = |page: &str| {
            let page: Value = serde_json::from_str(page).unwrap();
            page[0]["rows"][0]["value"] == how
        };
        let page = tab(&pool, &order, is_over).await;
        let page: Value = serde_json::from_str(&page).unwrap();
        let sentence = page[1]["text"].as_str().unwrap();
        assert!(sentence.starts_with(says), "{title}: {sentence}");
        if case.tab[0] != "Done" {
            let is_more = |one: &String| one.contains("Done") || one.contains("nothing open");
            assert!(!said.iter().any(is_more), "{said:?}");
        }
    }
}
