//! All agents stopped at once (ADR-0022, 20): what an agent's program does of it, with a real server,
//! the real `yapp-agent`, and a made-up AI.

use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::Instant;
use yapp_agent::all_stop::may_begin_by_itself;

use crate::channel::Team;
use crate::setup::Env;
use crate::tab::{is_allowed, tab, writes};
use crate::worker::{Work, begin};
use crate::worker_pages::with_a_place;

const MINE: &str = "/v1/agents/stop";

fn here(env: &Env, then: &str) -> String {
    format!("/v1/workspaces/{}/agents/{then}", env.ws)
}

/// Whether a program answered the stop that it got, of its owner's or of the community's.
async fn answered(pool: &PgPool, here: bool) -> bool {
    let all = "SELECT bool_and(answered_at IS NOT NULL) FROM agent_stops \
         WHERE here = $1 AND told_at IS NOT NULL";
    let all = sqlx::query_scalar(all).bind(here).fetch_one(pool);
    all.await.unwrap_or(None).unwrap_or(false)
}

async fn until_answered(pool: &PgPool, here: bool) {
    let begun = Instant::now();
    while !answered(pool, here).await {
        assert!(begun.elapsed() < Duration::from_secs(30), "no answer");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn runs(child: &Value) -> bool {
    let child = child.to_string();
    let there = Command::new("/bin/kill").args(["-0", &child]).output();
    there.unwrap().status.success()
}

/// A job that goes on and on, with something that the AI started. That one's id.
async fn at_work(work: &Work, pool: &PgPool) -> (String, Value) {
    work.ai
        .plays(&[json!([begin(), { "child": true }, { "work": "" }])]);
    let order = work.write("@forge look at the shop").await;
    work.until(pool, &order, |answers| !answers.is_empty())
        .await;
    let begun = Instant::now();
    while work.ai.notes("child").is_empty() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    (order, work.ai.notes("child").remove(0))
}

fn is_stopped(answers: &[String]) -> bool {
    answers[0].starts_with("Stopped after")
}

fn is_done(answers: &[String]) -> bool {
    answers.iter().any(|one| one == "Done.")
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_owners_stop_ends_the_job_and_what_waits_and_then_it_says_so(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    let (order, child) = at_work(&work, &pool).await;
    let waits = work.write("@forge and then this").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(may_begin_by_itself(&work.own));
    work.env.ask(MINE, &json!({})).await;
    until_answered(&pool, false).await;
    // By the time it says so, it's so.
    assert!(!runs(&child), "{child} still runs");
    assert!(!may_begin_by_itself(&work.own));
    let answers = work.until(&pool, &order, is_stopped).await;
    assert_eq!(answers.len(), 1, "{answers:?}");
    assert!(!answers[0].contains("stopped all agents here"));

    // New orders go in as always. What waited before doesn't, and nothing begins by itself.
    work.ai.plays(&[]);
    let next = work.write("@forge how many?").await;
    work.until(&pool, &next, is_done).await;
    assert!(work.answers(&pool, &waits).await.is_empty());
    assert!(!may_begin_by_itself(&work.own));
    work.cut_off();
    work.start().await;
    assert!(!may_begin_by_itself(&work.own));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn while_a_communitys_agents_are_stopped_it_begins_nothing(pool: PgPool) {
    let work = Work::new(&pool).await;
    let (order, child) = at_work(&work, &pool).await;
    let stop = work.env.ask(&here(&work.env, "stop"), &json!({})).await;
    until_answered(&pool, true).await;
    assert!(!runs(&child), "{child} still runs");
    let answers = work.until(&pool, &order, is_stopped).await;
    assert!(
        answers[0].contains("stopped all agents here"),
        "{answers:?}"
    );
    assert!(!may_begin_by_itself(&work.own));

    let prompts = work.ai.asked("session/prompt").len();
    let between = work.write("@forge are you there?").await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let on = json!({ "stop": stop["stopped"]["stop"] });
    work.env.ask(&here(&work.env, "go-on"), &on).await;
    work.ai.plays(&[]);
    let next = work.write("@forge how many?").await;
    work.until(&pool, &next, is_done).await;
    assert!(work.answers(&pool, &between).await.is_empty());
    assert_eq!(work.ai.asked("session/prompt").len(), prompts + 1);
    assert!(may_begin_by_itself(&work.own));
}

/// Its program was ended in the middle of a job, and the stop came while it was away.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_that_was_away_gets_it_first_and_says_what_was_cut_off(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.ai.plays(&[json!([begin(), { "work": "" }])]);
    let order = work.write("@forge look").await;
    work.until(&pool, &order, |answers| !answers.is_empty())
        .await;
    // Its message is known by then, too.
    tokio::time::sleep(Duration::from_secs(1)).await;
    work.cut_off();
    let waits = work.write("@forge and then this").await;
    let prompts = work.ai.asked("session/prompt").len();
    let stop = work.env.ask(&here(&work.env, "stop"), &json!({})).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!answered(&pool, true).await, "nobody is there");

    work.start().await;
    until_answered(&pool, true).await;
    let cut = |answers: &[String]| answers[0].starts_with("Cut off");
    work.until(&pool, &order, cut).await;
    let on = json!({ "stop": stop["stopped"]["stop"] });
    work.env.ask(&here(&work.env, "go-on"), &on).await;
    work.ai.plays(&[]);
    let next = work.write("@forge how many?").await;
    work.until(&pool, &next, is_done).await;
    assert!(work.answers(&pool, &waits).await.is_empty());
    assert_eq!(work.ai.asked("session/prompt").len(), prompts + 1);
}

/// It can't keep it, so it stops and doesn't say that it did.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_that_cant_be_kept_isnt_answered(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt as _;
    let work = Work::new(&pool).await;
    let (_, child) = at_work(&work, &pool).await;
    let folder = work.own.path().to_owned();
    let may = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode));
    may(0o500).unwrap();
    work.env.ask(MINE, &json!({})).await;
    let begun = Instant::now();
    while runs(&child) {
        assert!(begun.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_secs(5)).await;
    let early = answered(&pool, false).await;
    may(0o700).unwrap();
    assert!(!early);
    // The stop comes again, and now it can.
    until_answered(&pool, false).await;
    assert!(!may_begin_by_itself(&work.own));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_console_stops_with_all_and_goes_on_with_the_next_order(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let order = "@atlas look at it all";
    team.first_order(order).await;
    team.with(|console| console.step("Bash", "default").unwrap())
        .await;
    team.shows(&pool, order, "Working").await;
    team.env.ask(MINE, &json!({})).await;
    let why = loop {
        match team.with(|console| console.step("Read", "default")).await {
            Ok(()) => tokio::time::sleep(Duration::from_millis(300)).await,
            Err(why) => break why,
        }
    };
    assert!(why.contains("stopped you from YAPP"), "{why}");
    // The command still runs, and it can't end that. So it doesn't say that it stopped.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!answered(&pool, false).await);
    team.with(|console| {
        console.tells("PostToolUse", "Bash");
        console.tells("Stop", "");
    })
    .await;
    until_answered(&pool, false).await;
    team.shows(&pool, order, "**Stopped**").await;
    assert!(!may_begin_by_itself(&team.own));
    let next = team.first_order("@atlas do this instead").await;
    assert_eq!(next["content"], "@atlas do this instead");
    team.with(|console| console.step("Read", "default").unwrap())
        .await;
}

/// Also what's typed in the console, and also after it was started again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_console_does_no_step_while_all_here_are_stopped(pool: PgPool) {
    let mut team = Team::new(&pool).await;
    let stop = team.env.ask(&here(&team.env, "stop"), &json!({})).await;
    until_answered(&pool, true).await;
    for _ in 0..2 {
        let why = team
            .with(|console| console.step("Read", "default").unwrap_err())
            .await;
        assert!(why.contains("stopped all agents"), "{why}");
        team.open().await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let on = json!({ "stop": stop["stopped"]["stop"] });
    team.env.ask(&here(&team.env, "go-on"), &on).await;
    team.first_order("@atlas do this instead").await;
    team.with(|console| console.step("Read", "default").unwrap())
        .await;
}

/// Its tab at once, in the server's words. Its page in Docs once that's open to it again.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_jobs_tab_and_page_say_that_it_was_stopped(pool: PgPool) {
    let (work, _) = with_a_place(&pool).await;
    is_allowed(&work, &pool).await;
    work.ai
        .plays(&[json!([begin(), writes("dark.css", "a\n"), { "work": "" }])]);
    let order = work.write("@forge make it dark").await;
    tab(&pool, &order, |page| page.contains("Working")).await;
    work.env
        .once_it_says(&pool, "The shop", "**Working on it**")
        .await;
    let stop = work.env.ask(&here(&work.env, "stop"), &json!({})).await;
    tab(&pool, &order, |page| page.contains("Alice stopped it")).await;
    until_answered(&pool, true).await;
    let on = json!({ "stop": stop["stopped"]["stop"] });
    work.env.ask(&here(&work.env, "go-on"), &on).await;
    // It tries every half minute.
    let begun = Instant::now();
    loop {
        let (_, page) = work.env.once_it_says(&pool, "The shop", "").await;
        if page["text"].as_str().unwrap().contains("Alice stopped me") {
            break;
        }
        assert!(begun.elapsed() < Duration::from_secs(45), "{page}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
