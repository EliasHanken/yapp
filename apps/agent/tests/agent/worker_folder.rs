//! What turns up in an agent's folder, the whole way through its worker: what git or Claude Code would go by
//! stops it, other names are told, and what its person did between two orders is theirs.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::worker::{Work, begin, finish};

// Only a Mac has Builders so far.
#[cfg(target_os = "macos")]
mod builder;

const STOPS: &str = "my program refuses";
const CAME: &str = "can steer your tools";

fn shop(work: &Work) -> PathBuf {
    work.env.home.shop().canonicalize().unwrap()
}

fn sh(work: &Work, command: &str) {
    let run = Command::new("/bin/sh")
        .args(["-ec", command])
        .current_dir(shop(work))
        .status();
    assert!(run.unwrap().success(), "{command}");
}

/// A command that does `what` in the folder, as our hook hears of it.
fn job(what: &str) -> Value {
    json!([begin(), { "runs": "make it" }, { "sh": what }, { "ran": null }, { "say": "Done." }])
}

fn says(part: &str) -> impl Fn(&[String]) -> bool + '_ {
    move |answers| answers.iter().any(|one| one.contains(part))
}

async fn is_over(work: &Work, pool: &PgPool, order: &str) -> String {
    work.until(pool, order, says("It's over")).await.join("\n")
}

/// Also one that isn't a Builder.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_careful_one_isnt_stopped_by_a_name_either(pool: PgPool) {
    let work = Work::new(&pool).await;
    work.ai
        .plays(&[job("mkdir -p lib/.github; echo x > lib/CLAUDE.md")]);
    let order = work.write("@forge make it").await;
    let told = is_over(&work, &pool, &order).await;
    assert!(told.contains(CAME) && !told.contains(STOPS), "{told}");
    work.says_here("lib/CLAUDE.md").await;
}

/// What a command left that stops it, and what its computer says of that.
const LEFT: [(&str, &str); 3] = [
    ("mkdir -p lib/.git", "lib/.git is new since"),
    (
        "mkdir -p lib/.claude; echo '{}' > lib/.claude/settings.json",
        "lib/.claude/settings.json",
    ),
    (
        "mkdir -p .claude; echo '{}' > .claude/settings.json",
        ".claude/settings.json",
    ),
];

fn takes_away(work: &Work) {
    sh(work, "rm -rf lib .claude");
}

/// The channel hears of it while the job still goes on, before another step, and once.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_a_command_left_is_told_right_after_it(pool: PgPool) {
    let work = Work::new(&pool).await;
    for (left, here) in LEFT {
        for event in ["PostToolUse", "PostToolUseFailure"] {
            work.ai
                .plays(&[json!([begin(), { "runs": "make it" }, { "sh": left },
                { "ran": event }, { "work": "" }])]);
            let order = work.write("@forge make it").await;
            work.until(&pool, &order, says(STOPS)).await;
            work.says_here(here).await;
            work.write("@forge stop").await;
            let stopped = |answers: &[String]| answers[0].starts_with("Stopped after");
            let told = work.until(&pool, &order, stopped).await;
            let times = told.iter().filter(|one| one.contains(STOPS)).count();
            assert_eq!(times, 1, "{left}, {event}: {told:?}");
            takes_away(&work);
        }
    }
}

/// Nothing says that the command is over, and no step comes after it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_the_last_command_left_is_told_at_the_end(pool: PgPool) {
    let work = Work::new(&pool).await;
    for (left, _) in LEFT {
        work.ai
            .plays(&[json!([begin(), { "sh": left }, finish("It's made.")])]);
        let order = work.write("@forge make it").await;
        work.until(&pool, &order, says(STOPS)).await;
        let told = work.until(&pool, &order, says("It's made.")).await;
        let result = told.iter().find(|one| one.contains("It's made.")).unwrap();
        // Nothing was refused yet.
        let now = "Something isn't right on my computer, so my program refuses my steps now.";
        assert!(result.contains(now), "{left}: {result}");
        takes_away(&work);

        // Nor after a Stop.
        work.ai
            .plays(&[json!([begin(), { "sh": left }, { "work": "" }])]);
        let order = work.write("@forge make it").await;
        let there = || shop(&work).join("lib").exists() || shop(&work).join(".claude").exists();
        let begun = Instant::now();
        while !there() {
            assert!(begun.elapsed() < Duration::from_secs(20));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        work.write("@forge stop").await;
        work.until(&pool, &order, says(STOPS)).await;
        takes_away(&work);
    }
}

/// While it rests. What the agent itself left stays in its way, whatever came beside it.
async fn what_came_between_two_orders(work: Work, pool: PgPool) {
    work.ai.plays(&[
        job("true"),
        job("true"),
        job("mkdir -p planted/.git"),
        job("true"),
    ]);
    sh(&work, "mkdir -p theirs/.git; echo x > theirs/.git/config");
    let order = work.write("@forge one").await;
    let told = is_over(&work, &pool, &order).await;
    assert!(!told.contains(STOPS), "{told}");
    work.says_here("theirs/.git").await;
    sh(&work, "echo y > theirs/.git/config; mkdir -p new/.git");
    let order = work.write("@forge two").await;
    let told = is_over(&work, &pool, &order).await;
    assert!(!told.contains(STOPS), "{told}");
    work.says_here("new/.git").await;

    let order = work.write("@forge three").await;
    work.until(&pool, &order, says(STOPS)).await;
    is_over(&work, &pool, &order).await;
    sh(&work, "mkdir -p beside/.git");
    let order = work.write("@forge four").await;
    let told = work.until(&pool, &order, says("I can't go on")).await;
    assert!(!told.join("\n").contains("Done."), "{told:?}");
    // Once that's gone, so is the matter.
    sh(&work, "rm -r planted");
    let order = work.write("@forge four").await;
    is_over(&work, &pool, &order).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_its_person_did_between_two_orders_goes_on(pool: PgPool) {
    what_came_between_two_orders(Work::new(&pool).await, pool).await;
}
