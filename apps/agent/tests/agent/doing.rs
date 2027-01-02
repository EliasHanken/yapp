//! What `yapp-agent run` says live of its work: a real server, a made-up AI tool, and somebody between
//! the agent and the server who writes down what's sent.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::Instant;

use crate::between::{Between, Swaps, listens_in};
use crate::worker::Work;

/// In every place of a step that isn't its kind.
const MARK: &str = "Zanzibar";
/// So long a kind of work has to last here to be said for certain.
const LASTS: u64 = 2500;
const OVER: &str = "over";

/// What was said of a job.
trait Said {
    fn said(&self, order: &str) -> Vec<String>;
    async fn until(&self, order: &str, is: impl Fn(&[String]) -> bool) -> Vec<String>;
}

impl Said for Between {
    /// Everything that was said of `order`, as it was sent: a body, or that it's over.
    fn said(&self, order: &str) -> Vec<String> {
        let sent = self.sent();
        let at = format!("/doing/{order} ");
        let mut said = Vec::new();
        for (n, (by, request)) in sent.iter().enumerate() {
            let line = request.lines().next().unwrap_or_default();
            if !line.contains(&at) {
                continue;
            }
            assert!(!request.contains(MARK), "{request}");
            if line.starts_with("DELETE ") {
                said.push(OVER.to_owned());
                continue;
            }
            assert!(line.starts_with("PUT "), "{line}");
            let (_, body) = request.split_once("\r\n\r\n").unwrap();
            // It can come right after its head.
            let more = sent[n + 1..].iter().find(|(other, _)| other == by);
            let more = more.filter(|_| body.is_empty());
            let body = more.map_or(body, |(_, more)| more);
            assert!(!body.contains(MARK), "{body}");
            said.push(body.to_owned());
        }
        said
    }

    async fn until(&self, order: &str, is: impl Fn(&[String]) -> bool) -> Vec<String> {
        let begun = Instant::now();
        loop {
            let said = self.said(order);
            if is(&said) {
                return said;
            }
            assert!(begun.elapsed() < Duration::from_secs(40), "{said:#?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// So many agents do something, by what people are told.
async fn until_at_work(work: &Work, agents: usize) {
    let begun = Instant::now();
    while work.env.agents_at_work() != agents {
        assert!(begun.elapsed() < Duration::from_secs(20), "never {agents}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

const NOTHING: Swaps = ("", "");

fn step(id: &str, kind: &str) -> Value {
    let id = format!("{MARK}-{id}");
    json!({ "update": { "sessionUpdate": "tool_call", "toolCallId": id, "title": MARK,
        "kind": kind, "status": "in_progress", "name": MARK,
        "locations": [{ "path": format!("/shop/{MARK}.txt") }],
        "rawInput": { "command": MARK, "query": MARK, "url": MARK, "description": MARK } } })
}

fn ended(id: &str) -> Value {
    json!({ "update": { "sessionUpdate": "tool_call_update", "toolCallId": format!("{MARK}-{id}"),
        "status": "completed", "rawOutput": MARK } })
}

fn lasts() -> Value {
    json!({ "wait": LASTS })
}

fn kind(kind: &str) -> String {
    json!({ "kind": kind }).to_string()
}

fn has(part: &str) -> impl Fn(&[String]) -> bool {
    move |said| said.iter().any(|one| one == part)
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_kind_is_told_as_it_changes_and_nothing_else(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let between = listens_in(&mut work, NOTHING).await;
    let thinks = json!({ "update": { "sessionUpdate": "agent_thought_chunk",
        "content": { "type": "text", "text": MARK } } });
    let compacts = |status: &str| {
        json!({ "update": { "sessionUpdate": "compaction_update", "compactionId": MARK,
            "status": status } })
    };
    let helper = |id: &str, state: &str| json!({ "helper": { "id": id, "state": state } });
    work.ai.plays(&[json!([
        step("1", "read"),
        lasts(),
        ended("1"),
        step("2", "fetch"),
        lasts(),
        ended("2"),
        thinks,
        lasts(),
        compacts("in_progress"),
        lasts(),
        compacts("completed"),
        helper("one", "running"),
        helper("two", "running"),
        lasts(),
        helper("one", "idle"),
        helper("two", "idle"),
        { "say": MARK },
        lasts(),
    ])]);
    let order = work.write("@forge look").await;
    between.until(&order, has(&kind("reading"))).await;
    until_at_work(&work, 1).await;
    let said = between.until(&order, has(OVER)).await;
    // How long it takes to begin differs.
    let working = kind("working");
    let first = said.iter().position(|one| *one != working).unwrap();
    assert_eq!(
        said[first..],
        [
            kind("reading"),
            kind("looking_up"),
            kind("thinking"),
            kind("compacting"),
            r#"{"kind":"helpers","helpers":2}"#.to_owned(),
            working,
            OVER.to_owned(),
        ]
    );
    let answered = |answers: &[String]| answers.iter().any(|one| one == MARK);
    work.until(&pool, &order, answered).await;
    until_at_work(&work, 0).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn that_it_waits_for_a_yes_is_told_and_not_for_what(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let between = listens_in(&mut work, NOTHING).await;
    work.ai.plays(&[json!([
        { "commands": { "command": format!("mkdir {MARK}"), "description": MARK } },
        step("1", "edit"),
        lasts(),
        { "say": "Made." },
    ])]);
    let order = work.write("@forge make it").await;
    work.asks_here(MARK).await;
    between.until(&order, has(&kind("waiting_for_yes"))).await;
    work.types("y");
    let said = between.until(&order, has(OVER)).await;
    let waits = said.iter().position(|one| *one == kind("waiting_for_yes"));
    assert_eq!(
        said[waits.unwrap() + 1..],
        [kind("editing"), OVER.to_owned()]
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn of_quick_steps_few_are_told_and_the_newest_is(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let between = listens_in(&mut work, NOTHING).await;
    let quick = (0..40).flat_map(|n| {
        let (id, kind) = (format!("quick-{n}"), ["read", "search"][n % 2]);
        [step(&id, kind), json!({ "wait": 50 }), ended(&id)]
    });
    let last = [step("last", "edit"), lasts()];
    work.ai.plays(&[quick.chain(last).collect()]);
    let order = work.write("@forge look").await;
    let said = between.until(&order, has(OVER)).await;
    assert_eq!(said[said.len() - 2..], [kind("editing"), OVER.to_owned()]);
    assert!(said.len() < 12, "{said:?}");
}

/// The network was gone while it began something else.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn once_the_server_is_back_it_hears_the_newest(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let between = listens_in(&mut work, NOTHING).await;
    work.ai.plays(&[json!([
        step("1", "search"),
        { "stay": "" },
        ended("1"),
        step("2", "edit"),
        { "wait": 15_000 },
        { "say": "There." },
    ])]);
    let order = work.write("@forge look").await;
    between.until(&order, has(&kind("searching"))).await;
    between.is_shut(true);
    work.ai.may_go_on();
    // By then a word was lost.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!has(&kind("editing"))(&between.said(&order)));
    between.is_shut(false);
    between.until(&order, has(&kind("editing"))).await;
    until_at_work(&work, 1).await;
    between.until(&order, has(OVER)).await;
    until_at_work(&work, 0).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn however_a_job_ends_its_over(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let between = listens_in(&mut work, NOTHING).await;
    for how in ["dies", "is stopped", "is closed"] {
        let end = match how {
            "dies" => json!({ "die": "" }),
            _ => json!({ "work": "" }),
        };
        work.ai
            .plays(&[json!([step("1", "execute"), lasts(), end])]);
        let order = work.write("@forge build it").await;
        between.until(&order, has(&kind("running"))).await;
        match how {
            "is stopped" => drop(work.write("@forge stop").await),
            "is closed" => work.closes().await,
            _ => {}
        }
        let said = between.until(&order, has(OVER)).await;
        assert_eq!(said.last().map(String::as_str), Some(OVER), "{how}");
        until_at_work(&work, 0).await;
    }
}

/// What's said in the channel can't be read any more, as if the agent were taken out of it. So the
/// program ends, and no Stop can come.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_program_that_gives_up_says_its_over(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let between = listens_in(&mut work, NOTHING).await;
    work.ai
        .plays(&[json!([step("1", "execute"), { "work": "" }])]);
    let order = work.write("@forge build it").await;
    between.until(&order, has(&kind("running"))).await;
    until_at_work(&work, 1).await;
    // There's no such address, so it's "not found".
    between.swaps.send_replace(("/messages?", "/massages?"));
    between.until(&order, has(OVER)).await;
    until_at_work(&work, 0).await;
    assert!(!work.ended_well().await);
}

/// How a job goes that says nothing of this, or can't.
async fn goes_on_as_ever(work: &Work, pool: &PgPool) -> String {
    work.ai.plays(&[json!([
        step("1", "read"),
        lasts(),
        ended("1"),
        step("2", "edit"),
        lasts(),
        { "say": "All there." },
    ])]);
    let order = work.write("@forge look").await;
    let answered = |answers: &[String]| !answers.is_empty();
    assert_eq!(
        work.until(pool, &order, answered).await,
        ["All there."],
        "the job itself"
    );
    order
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_older_server_is_asked_nothing(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let between = listens_in(&mut work, ("agents.doing.v1", "agents.doing.v0")).await;
    let order = goes_on_as_ever(&work, &pool).await;
    assert_eq!(between.said(&order), Vec::<String>::new());
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_server_that_refuses_it_is_asked_once_and_the_job_goes_on(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    // So it's "not found".
    let between = listens_in(&mut work, ("/doing/", "/dying/")).await;
    let order = goes_on_as_ever(&work, &pool).await;
    assert_eq!(between.said(&order).len(), 1, "{:?}", between.said(&order));
}

/// The same road as a careful one's.
#[cfg(target_os = "macos")]
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_builder_says_it_too(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    let between = listens_in(&mut work, NOTHING).await;
    work.ai
        .plays(&[json!([step("1", "edit"), lasts(), { "say": "Built." }])]);
    let order = work.write("@forge build it").await;
    let said = between.until(&order, has(OVER)).await;
    assert!(has(&kind("editing"))(&said), "{said:?}");
}
