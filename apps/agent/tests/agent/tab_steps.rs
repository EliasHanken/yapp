//! Who does a step of a job, on its tab and in the channel, and which one didn't work: the real server,
//! the real program and a made-up AI tool.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::between::listens_in;
use crate::tab::{is_allowed, tab, writes};
use crate::tab_made::more;
use crate::worker::{Work, begin, finish};
use crate::worker_pages::{told, uses};

fn now(with: &Value) -> Value {
    uses("now", with)
}

fn helper(id: &str, state: &str) -> Value {
    json!({ "helper": { "id": id, "state": state } })
}

/// How each step stands, as an app is told.
fn steps(more: &Value) -> Vec<Value> {
    let steps = more["steps"].as_array().cloned().unwrap_or_default();
    let without_its_title = |mut step: Value| {
        step.as_object_mut().unwrap().remove("title");
        step
    };
    steps.into_iter().map(without_its_title).collect()
}

fn are(steps_are: Value) -> impl Fn(&Value) -> bool {
    move |more| json!(steps(more)) == steps_are
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn two_helpers_are_at_their_steps_at_once(pool: PgPool) {
    let work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    let mut begins = begin();
    begins["use"]["with"]["steps"] = json!(["Colours", "Pictures", "Add it up"]);
    work.ai.plays(&[json!([
        begins,
        writes("dark.css", "a\n"),
        helper("one", "running"),
        now(&json!({ "step": 1, "helper": 1 })),
        helper("two", "running"),
        now(&json!({ "step": 2, "helper": 2 })),
        { "stay": "both" },
        // It begins with its own while one still works.
        helper("one", "idle"),
        now(&json!({ "step": 3 })),
        { "stay": "three" },
        helper("two", "idle"),
        now(&json!({ "step": 3 })),
        { "stay": "" },
        finish("The shop is dark."),
    ])]);
    let order = work.write("@forge make it dark").await;
    let both = json!([{ "how": "now", "by": 1 }, { "how": "now", "by": 2 }, { "how": "open" }]);
    more(&pool, &order, are(both)).await;
    work.ai.may_go_on_from("both");
    let three = json!([{ "how": "now", "by": 1 }, { "how": "now", "by": 2 }, { "how": "now" }]);
    more(&pool, &order, are(three)).await;
    work.ai.may_go_on_from("three");
    let past = json!([{ "how": "past", "by": 1 }, { "how": "past", "by": 2 }, { "how": "now" }]);
    more(&pool, &order, are(past)).await;
    work.ai.may_go_on();
    tab(&pool, &order, |page| page.contains("The shop is dark.")).await;
}

/// The last step, and then a plan that takes no more.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_step_that_didnt_work_has_what_was_done_for_it(pool: PgPool) {
    let work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    let token = std::fs::read_to_string(work.own.token()).unwrap();
    let token = token.trim();
    let mut long = begin();
    let titles: Vec<_> = (1..=30).map(|n| format!("Part {n}")).collect();
    long["use"]["with"]["steps"] = json!(titles);
    work.ai.plays(&[
        json!([
            begin(),
            writes("dark.css", "a\n"),
            now(&json!({ "step": 2, "instead": "Write it by hand" })),
            { "stay": "" },
            now(&json!({ "step": 3, "instead": format!("Use {token}") })),
            finish("The shop is dark."),
        ]),
        json!([
            long,
            writes("light.css", "a\n"),
            now(&json!({ "step": 30, "instead": "Another way" })),
            { "wait": 5000 },
            finish("The shop is light."),
        ]),
    ]);
    let order = work.write("@forge make it dark").await;
    let first = json!([
        { "how": "past" },
        { "how": "past", "failed": true, "instead": 3 },
        { "how": "now" },
    ]);
    let way = more(&pool, &order, are(first)).await;
    assert_eq!(way["steps"][2]["title"], "Write it by hand");
    let page = tab(&pool, &order, |page| page.contains("Didn't work")).await;
    assert!(page.contains("1 of 3 done"), "{page}");
    work.ai.may_go_on();
    let over = |page: &str| page.contains("The shop is dark.");
    let page = tab(&pool, &order, over).await;
    assert!(
        page.contains("2 of 4 done") && !page.contains(token),
        "{page}"
    );

    let order = work.write("@forge and light").await;
    let over = |page: &str| page.contains("The shop is light.");
    tab(&pool, &order, over).await;
    let all = more(&pool, &order, Value::is_object).await;
    let all = steps(&all);
    assert_eq!(
        (all.len(), &all[29]),
        (30, &json!({ "how": "past", "failed": true }))
    );
    let told = told(&work);
    assert!(told[1].contains("in its place is step 3 now"), "{told:?}");
    assert!(
        told.iter().any(|told| told.contains("30 steps at most")),
        "{told:?}"
    );
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn in_the_channel_a_step_that_didnt_work_has_no_tick(pool: PgPool) {
    let work = Work::new(&pool).await;
    work.ai.plays(&[json!([
        begin(),
        now(&json!({ "step": 1, "helper": 2 })),
        now(&json!({ "step": 1, "helper": 2, "instead": "Ask Kari" })),
        { "wait": 5000 },
        finish("Four things."),
    ])]);
    let order = work.write("@forge look").await;
    let shown = |answers: &[String]| answers.first().is_some_and(|one| one.contains("Ask Kari"));
    let said = work.until(&pool, &order, shown).await;
    let is = "\n✗ Look (didn't work)\n**… Ask Kari**\n○ Write it down\n0 of 3 · ";
    assert!(said[0].contains(is), "{said:?}");
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    work.until(&pool, &order, over).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_older_server_hears_of_no_helper_and_no_failure(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    let between = listens_in(&mut work, ("agents.tab.v2", "agents.tab.v0")).await;
    work.ai.plays(&[json!([
        begin(),
        writes("dark.css", "a\n"),
        now(&json!({ "step": 1, "helper": 1, "instead": "Ask Kari" })),
        { "wait": 6000 },
        finish("The shop is dark."),
    ])]);
    let order = work.write("@forge make it dark").await;
    // It isn't done, and that's all such a server can be told.
    let open = json!([{ "how": "open" }, { "how": "now" }, { "how": "open" }]);
    more(&pool, &order, are(open)).await;
    tab(&pool, &order, |page| page.contains("The shop is dark.")).await;
    for new in ["\"by\":", "\"failed\":", "\"instead\":2"] {
        assert_eq!(between.sent_with(new), 0, "{new}");
    }
}
