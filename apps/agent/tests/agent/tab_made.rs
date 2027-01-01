//! What a job's tab names as what came of it in Docs: the real server, the real program and a made-up
//! AI tool.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::Instant;

use crate::between::listens_in;
use crate::tab::{is_allowed, tab, writes};
use crate::worker::{Work, begin, finish};
use crate::worker_pages::{told, uses, with_a_place};

const SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\">\
    <rect width=\"40\" height=\"20\" fill=\"#07f\"/></svg>";

/// What an app is told of the job beside its page, as it's stored, once `is` is so.
pub async fn more(pool: &PgPool, order: &str, is: impl Fn(&Value) -> bool) -> Value {
    let begun = Instant::now();
    loop {
        let more = "SELECT job::text FROM app_panels WHERE job_order::text = $1";
        let more = sqlx::query_scalar::<_, Option<String>>(more).bind(order);
        let more = more.fetch_optional(pool).await.unwrap().flatten();
        let more = more.map_or(Value::Null, |more| serde_json::from_str(&more).unwrap());
        if is(&more) {
            return more;
        }
        assert!(begun.elapsed() < Duration::from_secs(40), "{more:#}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// So many are named.
fn names(many: usize) -> impl Fn(&Value) -> bool {
    move |more| {
        more["made"]
            .as_array()
            .is_some_and(|made| made.len() == many)
    }
}

/// The pages that are named, in their order.
fn docs(more: &Value) -> Vec<&str> {
    let made = more["made"].as_array().unwrap().iter();
    made.map(|one| one["doc"].as_str().unwrap()).collect()
}

fn is_done(page: &str) -> bool {
    page.contains("\"Done\"")
}

fn adds_picture(shows: &str) -> Value {
    uses("add_picture", &json!({ "svg": SVG, "shows": shows }))
}

/// A page inside the one for jobs, for which its person has to say yes.
fn makes(jobs: &str, title: &str) -> Value {
    uses(
        "make_page",
        &json!({ "page": jobs, "title": title, "text": "Milk" }),
    )
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_came_of_a_job_fills_up_while_it_works(pool: PgPool) {
    let (mut work, jobs) = with_a_place(&pool).await;
    is_allowed(&work, &pool).await;
    let notes = work.env.page("Notes", "Bread").await;
    work.env.let_in(&notes, "write").await;
    let plan = work.env.page("Plan", "Four walls").await;
    work.env.let_in(&plan, "write").await;
    let token = std::fs::read_to_string(work.own.token()).unwrap();
    let token = token.trim().to_owned();
    let on_the_plan = json!({ "called": "Plan", "svg": SVG, "shows": "The walls" });
    let end = json!({ "result": "The shop is dark.", "not_checked": "Old phones", "made": [
        { "called": "Shopping", "says": format!("**All** you need {token}") },
        { "called": "Notes", "says": "I only read it" },
        { "says": "The shop\u{202e} at night" },
    ] });
    work.ai.plays(&[json!([
        begin(),
        writes("dark.css", "a\n"),
        uses("read_page", &json!({ "called": "Notes" })),
        uses("edit_page", &json!({ "called": "Notes", "changes": [{ "append": { "text": "Milk" } }] })),
        { "wait": 9000 },
        adds_picture("The shelf"),
        // Its page doesn't show that one yet.
        uses("add_picture", &on_the_plan),
        { "wait": 9000 },
        makes(&jobs, "Shopping"),
        { "stay": "" },
        uses("finish", &end),
    ])]);
    let order = work.write("@forge make it dark").await;
    // Its own page first, and then the picture on it. Nobody had to think of that.
    let first = more(&pool, &order, names(1)).await;
    let (shop, _) = work.env.once_it_says(&pool, "The shop", "## Steps").await;
    assert_eq!(first["made"], json!([{ "doc": shop }]));
    let with_a_picture = more(&pool, &order, |more| more["made"][0]["picture"].is_string()).await;
    assert_eq!(docs(&with_a_picture), [&shop]);
    assert_eq!(with_a_picture["made"][0]["says"], "The shelf");
    work.asks_here("| Shopping").await;
    work.types("y");
    let both = more(&pool, &order, names(2)).await;
    let (shopping, _) = work.env.once_it_says(&pool, "Shopping", "Milk").await;
    // The newest first, as that's what an app shows large.
    assert_eq!(docs(&both), [&shopping, &shop]);
    assert!(!both.to_string().contains(&notes) && !both.to_string().contains(&plan));

    work.ai.may_go_on();
    tab(&pool, &order, is_done).await;
    let done = more(&pool, &order, |more| docs(more)[0] == shopping).await;
    assert_eq!(docs(&done), [&shopping, &shop]);
    let says = done["made"][0]["says"].as_str().unwrap();
    assert!(
        says.contains("left out") && !says.contains(&token),
        "{says}"
    );
    assert_eq!(done["made"][1]["says"], "The shop at night");
    assert!(done["made"][1]["picture"].is_string());
    let told = told(&work);
    assert!(
        told.last().unwrap().contains("Not all of `made` is shown"),
        "{told:?}"
    );
}

/// No file changed, and it's over long before a job gets a tab for its length.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_short_job_that_only_draws_has_a_tab_too(pool: PgPool) {
    let (work, _) = with_a_place(&pool).await;
    is_allowed(&work, &pool).await;
    work.ai.plays(&[json!([
        begin(),
        { "wait": 3000 },
        adds_picture("The shelf"),
        { "wait": 3000 },
        finish("The shelf is drawn."),
    ])]);
    let order = work.write("@forge draw the shelf").await;
    tab(&pool, &order, is_done).await;
    let done = more(&pool, &order, names(1)).await;
    assert_eq!(done["made"][0]["says"], "The shelf");
    assert!(done["made"][0]["picture"].is_string());
}

/// A picture on a page that was there before counts once the page shows it, and never before.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_that_got_a_picture_is_named_once_it_shows_it(pool: PgPool) {
    // No job has a page of its own here.
    let mut work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    let forge = sqlx::query_scalar("SELECT id::text FROM users WHERE username = 'forge-bot'");
    work.env.bot = forge.fetch_one(&pool).await.unwrap();
    let plan = work.env.page("Plan", "Four walls").await;
    work.env.let_in(&plan, "write").await;
    work.ai.plays(&[json!([
        begin(),
        writes("dark.css", "a\n"),
        uses("add_picture", &json!({ "called": "Plan", "svg": SVG, "shows": "The walls" })),
        { "stay": "" },
        uses("edit_page", &json!({ "called": "Plan", "changes": [
            { "replace": { "old": "Four walls", "new": "![The walls]({picture})" } }] })),
        { "wait": 6000 },
        finish("The shop is dark."),
    ])]);
    let order = work.write("@forge draw the plan").await;
    tab(&pool, &order, |page| page.contains("dark.css")).await;
    // Long enough for another word.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let before = more(&pool, &order, |more| more.is_object()).await;
    assert!(names(0)(&before), "{before}");
    work.ai.may_go_on();
    let shown = more(&pool, &order, names(1)).await;
    assert_eq!(docs(&shown), [&plan]);
    assert_eq!(shown["made"][0]["says"], "The walls");
    assert!(shown["made"][0]["picture"].is_string());
}

/// What's named in the end of a job whose page somebody deletes while it works: once the tab names it, or
/// before there's a tab.
async fn with_its_page_deleted(pool: &PgPool, is_named: bool) -> Value {
    let (work, _) = with_a_place(pool).await;
    is_allowed(&work, pool).await;
    let first = is_named.then(|| writes("dark.css", "a\n"));
    let then = [
        json!({ "stay": "" }),
        writes("light.css", "a\n"),
        json!({ "wait": 6000 }),
        finish("The shop is dark."),
    ];
    let turn: Vec<_> = [begin()].into_iter().chain(first).chain(then).collect();
    work.ai.plays(&[json!(turn)]);
    let order = work.write("@forge make it dark").await;
    let (shop, _) = work.env.once_it_says(pool, "The shop", "## Steps").await;
    if is_named {
        more(pool, &order, names(1)).await;
    }
    work.env.deletes(&shop).await;
    work.ai.may_go_on();
    tab(pool, &order, is_done).await;
    more(pool, &order, Value::is_object).await
}

/// The server tells each reader what they may know of it, as that it's gone would tell others something.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_that_was_named_stays_so_once_its_deleted(pool: PgPool) {
    let done = with_its_page_deleted(&pool, true).await;
    assert!(names(1)(&done), "{done}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_that_is_deleted_before_isnt_named(pool: PgPool) {
    let done = with_its_page_deleted(&pool, false).await;
    assert!(names(0)(&done), "{done}");
}

/// The server takes no word with such names in it, whatever they are.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_the_server_refuses_is_left_out_and_the_rest_is_said(pool: PgPool) {
    let (mut work, _) = with_a_place(&pool).await;
    is_allowed(&work, &pool).await;
    let between = listens_in(&mut work, ("\"made\":[", "\"mode\":[")).await;
    work.ai.plays(&[json!([
        begin(),
        writes("dark.css", "a\n"),
        { "wait": 9000 },
        finish("The shop is dark."),
    ])]);
    let order = work.write("@forge make it dark").await;
    let done = tab(&pool, &order, is_done).await;
    assert!(done.contains("dark.css") && done.contains("The shop is dark."));
    assert!(names(0)(
        &more(&pool, &order, |more| more.is_object()).await
    ));
    // It tried, and not over and over.
    let tried = between.sent_with("\"made\":[");
    assert!((1..=2).contains(&tried), "{tried}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn an_older_server_gets_what_it_knows(pool: PgPool) {
    let (mut work, _) = with_a_place(&pool).await;
    is_allowed(&work, &pool).await;
    let between = listens_in(&mut work, ("agents.tab.v2", "agents.tab.v0")).await;
    let mut end = finish("The shop is dark.");
    end["use"]["with"]["made"] = json!([{ "says": "The shop" }]);
    work.ai.plays(&[json!([
        begin(),
        writes("dark.css", "a\n"),
        adds_picture("The shelf"),
        { "wait": 9000 },
        end,
    ])]);
    let order = work.write("@forge make it dark").await;
    let done = tab(&pool, &order, is_done).await;
    assert!(done.contains("dark.css"));
    assert_eq!(between.sent_with("\"made\""), 0);
}
