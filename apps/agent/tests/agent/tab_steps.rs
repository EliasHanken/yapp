//! Who does a step of a job, on its tab: the real server, the real program and a made-up AI tool.

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::tab::{is_allowed, tab, writes};
use crate::tab_made::more;
use crate::worker::{Work, begin, finish};
use crate::worker_pages::uses;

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
        { "wait": 6000 },
        // It begins with its own while one still works.
        helper("one", "idle"),
        now(&json!({ "step": 3 })),
        { "wait": 6000 },
        helper("two", "idle"),
        now(&json!({ "step": 3 })),
        { "stay": "" },
        finish("The shop is dark."),
    ])]);
    let order = work.write("@forge make it dark").await;
    let both = json!([{ "how": "now", "by": 1 }, { "how": "now", "by": 2 }, { "how": "open" }]);
    more(&pool, &order, are(both)).await;
    let three = json!([{ "how": "now", "by": 1 }, { "how": "now", "by": 2 }, { "how": "now" }]);
    more(&pool, &order, are(three)).await;
    let past = json!([{ "how": "past", "by": 1 }, { "how": "past", "by": 2 }, { "how": "now" }]);
    more(&pool, &order, are(past)).await;
    work.ai.may_go_on();
    tab(&pool, &order, |page| page.contains("The shop is dark.")).await;
}
