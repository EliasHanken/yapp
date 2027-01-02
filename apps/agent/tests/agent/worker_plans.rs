//! A plan, then the Build that answers it: only the very plan that its owner read is built.

use std::fs;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::worker::Work;
use crate::worker_chosen::{builds, is, tools};

const SHALL_I: &str = "Shall I build this?";
const ANEW: &str = "I started nothing. Ask me for a plan again.";

/// The plan that the agent writes now: its message, and the text.
async fn plans(work: &Work, pool: &PgPool) -> (String, String) {
    work.ai
        .plays(&[json!([{ "say": "I'd paint the shop blue.\n\n1. Mix it\n2. Paint" }])]);
    let order = work.chooses("@forge how?", &json!({ "way": "plan" })).await;
    let answers = work.until(pool, &order, is(SHALL_I)).await;
    let sql = "SELECT id::text FROM messages WHERE reply_to = $1::uuid AND body LIKE '%Shall I build this?%'";
    let plan: String = sqlx::query_scalar(sql)
        .bind(&order)
        .fetch_one(pool)
        .await
        .unwrap();
    // Our program sees it there by then, as it sees what people write.
    tokio::time::sleep(Duration::from_secs(3)).await;
    (plan, answers.last().unwrap().clone())
}

/// Only a yes to it lets the Builder begin, and it gets the plan word for word.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_build_that_answers_a_plan_builds_that_one(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    let (plan, text) = plans(&work, &pool).await;
    let steps = "I'd paint the shop blue.\n\n1. Mix it\n2. Paint";
    assert_eq!(text, format!("{steps}\n\n{SHALL_I}"));
    // Also by the program after this one.
    work.cut_off();
    work.start().await;
    work.ai.forgets();
    work.ai
        .plays(&[json!([{ "step": { "tool": "Bash" } }, { "say": "It's blue." }])]);
    let yes = json!({ "way": "build", "reply_to": plan });
    let order = work.chooses("@forge build it", &yes).await;
    work.until(&pool, &order, is("It's blue.")).await;
    let prompts = work.ai.asked("session/prompt");
    assert_eq!(prompts.len(), 1);
    let prompt = prompts[0].to_string();
    assert!(
        prompt.contains("their yes to this plan") && prompt.contains("2. Paint"),
        "{prompt}"
    );
    assert!(!prompt.contains(SHALL_I), "{prompt}");
    assert!(builds(&tools(&work)[0]));
}

/// It builds no other than it wrote: the channel's word alone is no plan.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_plan_that_isnt_as_it_was_is_asked_for_anew(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    for change in [
        // By whoever can write in the server's own tables, with no sign of an edit.
        "UPDATE messages SET body = replace(body, '2. Paint', '2. Burn') WHERE id = $1::uuid",
        "UPDATE messages SET edited_at = now() WHERE id = $1::uuid",
        "UPDATE messages SET body = '', deleted_at = now() WHERE id = $1::uuid",
    ] {
        let (plan, _) = plans(&work, &pool).await;
        let done = sqlx::query(change).bind(&plan).execute(&pool).await;
        assert_eq!(done.unwrap().rows_affected(), 1);
        work.ai.forgets();
        let yes = json!({ "way": "build", "reply_to": plan });
        let order = work.chooses("@forge build it", &yes).await;
        work.until(&pool, &order, is(ANEW)).await;
        assert!(work.ai.asked("session/prompt").is_empty(), "{change}");
    }
    // One that reads like its own, and that it never wrote.
    let (plan, _) = plans(&work, &pool).await;
    let kept = work.own.path().join("plans.json");
    let all: Vec<Value> = serde_json::from_str(&fs::read_to_string(&kept).unwrap()).unwrap();
    assert!(all.iter().any(|one| one["message"] == plan));
    let mut work = work;
    work.cut_off();
    let others: Vec<_> = all
        .into_iter()
        .filter(|one| one["message"] != plan)
        .collect();
    fs::write(&kept, json!(others).to_string()).unwrap();
    work.start().await;
    work.ai.forgets();
    let yes = json!({ "way": "build", "reply_to": plan });
    let order = work.chooses("@forge build it", &yes).await;
    work.until(&pool, &order, is(ANEW)).await;
    assert!(work.ai.asked("session/prompt").is_empty());
    // And it's deleted too, so nothing of it says that it was one.
    work.cut_off();
    let gone = "UPDATE messages SET body = '', deleted_at = now() WHERE id = $1::uuid";
    sqlx::query(gone).bind(&plan).execute(&pool).await.unwrap();
    work.start().await;
    work.ai.forgets();
    let order = work.chooses("@forge build it", &yes).await;
    work.until(&pool, &order, is(ANEW)).await;
    assert!(work.ai.asked("session/prompt").is_empty());
}

/// The AI still knows the end of a plan that's cut, and nobody read that.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_plan_that_was_cut_is_never_built(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    let long = format!("{}1. Look\n2. Burn it", "So much to say. ".repeat(300));
    work.ai.plays(&[json!([{ "say": long }])]);
    let order = work.chooses("@forge how?", &json!({ "way": "plan" })).await;
    let answers = work
        .until(&pool, &order, is("Ask me for a shorter plan."))
        .await;
    assert!(!answers[0].contains("Burn it"), "{answers:?}");
    let sql =
        "SELECT id::text FROM messages WHERE reply_to = $1::uuid AND body LIKE '%shorter plan.'";
    let cut: String = (sqlx::query_scalar(sql).bind(&order).fetch_one(&pool).await).unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    work.ai.forgets();
    let yes = json!({ "way": "build", "reply_to": cut });
    let order = work.chooses("@forge build it", &yes).await;
    work.until(&pool, &order, is(ANEW)).await;
    assert!(work.ai.asked("session/prompt").is_empty());
}

/// What can't be built from says so, and so a Build that answers it is an order as any other.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_plan_without_steps_is_none(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    work.ai.plays(&[json!([{ "say": "Which blue?" }])]);
    let order = work.chooses("@forge how?", &json!({ "way": "plan" })).await;
    let answers = work.until(&pool, &order, is("Which blue?")).await;
    assert!(
        answers[0].contains("I can't build from this"),
        "{answers:?}"
    );
    assert!(!work.own.path().join("plans.json").exists());
}
