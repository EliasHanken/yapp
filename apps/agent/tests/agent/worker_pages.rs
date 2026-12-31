//! The page of a job of an agent that yapp-agent starts itself: from what the AI tells with `begin`,
//! `now` and `finish`, and with nothing else of its own than what `show` adds.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::made_up_console::{OURS, words};
use crate::setup::{called, typed};
use crate::worker::{Work, begin, finish};

const TITLE: &str = "The shop";

/// Forge, let into a page called Jobs that Alice chose for its jobs. The page's id.
async fn with_a_place(pool: &PgPool) -> (Work, String) {
    let mut work = Work::new(pool).await;
    let forge = sqlx::query_scalar("SELECT id::text FROM users WHERE username = 'forge-bot'");
    work.env.bot = forge.fetch_one(pool).await.unwrap();
    let jobs = work.env.page("Jobs", "").await;
    work.env.let_in(&jobs, "write").await;
    chooses(&mut work, &jobs).await;
    (work, jobs)
}

/// Alice ends it, says yes to who sees `page` now, and starts it again.
async fn chooses(work: &mut Work, page: &str) {
    work.cut_off();
    let mut run = work.env.home.terminal(OURS);
    run.args(["pages-in", "forge", page]);
    let said = words(&typed(run, "yes\n".to_owned()).await);
    assert!(said.contains("Done."), "{said}");
    work.start().await;
    work.says_here("Pages of jobs go inside \"Jobs\"").await;
}

fn uses(tool: &str, with: &Value) -> Value {
    json!({ "use": { "tool": tool, "with": with } })
}

fn at(step: u8) -> Value {
    uses("now", &json!({ "step": step }))
}

fn told(work: &Work) -> Vec<String> {
    let told = work.ai.notes("told");
    told.iter()
        .map(|told| told.as_str().unwrap().to_owned())
        .collect()
}

fn text(page: &(String, Value)) -> &str {
    page.1["text"].as_str().unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_job_fills_its_page_and_the_channel_has_the_result(pool: PgPool) {
    let (work, jobs) = with_a_place(&pool).await;
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\">\
        <rect width=\"40\" height=\"20\" fill=\"#07f\"/></svg>";
    work.ai.plays(&[json!([
        begin(),
        { "wait": 3000 },
        at(2),
        uses("show", &json!({ "add": "Four things, **by size**.", "how": "Ran `ls`." })),
        uses("add_picture", &json!({ "svg": svg, "shows": "The shelf" })),
        { "wait": 9000 },
        finish("There are **four** things."),
        finish("There are five."),
    ])]);
    let order = work.write("@forge what is in the shop? Tell @bob").await;
    let made = work.env.once_it_says(&pool, TITLE, "- [x] Look\n").await;
    assert_eq!(made.1["parent"], *jobs);
    assert!(text(&made).starts_with("**Working on it** since"));
    assert!(text(&made).contains("\n- [ ] Write it down"), "{made:?}");
    let grows = |answers: &[String]| answers.iter().any(|one| one.contains("See it grow"));
    let grown = work.until(&pool, &order, grows).await;
    // One message with the plan and the page.
    assert_eq!(grown.len(), 1);
    assert!(grown[0].ends_with("\nSee it grow in Docs: `The shop`."));

    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    let said = work.until(&pool, &order, over).await;
    assert!(said[0].ends_with("The result is at the top of `The shop` in Docs."));
    assert!(said[1].starts_with("There are four things."), "{said:?}");
    assert!(!said[1].contains("The whole of it"));
    let done = work.env.reads(&made.0).await;
    let done = done["text"].as_str().unwrap();
    assert!(
        done.starts_with("**Done.**\n\nThere are **four** things.\n\n**Not checked:**"),
        "{done}"
    );
    for part in ["- [x] Write it down", "by size", "![The shelf](yapp:"] {
        assert!(done.contains(part), "{part}: {done}");
    }
    let how = work.env.once_it_says(&pool, "How it was made", "ls").await;
    assert_eq!(how.1["parent"], *made.0);
    let told = told(&work);
    assert!(
        told.last().unwrap().contains("finished already"),
        "{told:?}"
    );
}

/// The channel takes less than the page.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_long_result_is_whole_on_the_page(pool: PgPool) {
    let (work, _) = with_a_place(&pool).await;
    let long = format!("{}The end.", "A word more. ".repeat(180));
    let longer = "A word more. ".repeat(300);
    let turn = json!([begin(), finish(&longer), finish(&long)]);
    work.ai.plays(&[turn]);
    let order = work.write("@forge tell me all").await;
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    let said = work.until(&pool, &order, over).await;
    assert!(
        said[1].ends_with("The whole of it is on the page."),
        "{said:?}"
    );
    assert!(!said[1].contains("The end."));
    work.env.once_it_says(&pool, TITLE, "The end.").await;
    let told = told(&work);
    assert!(told[1].contains("up to 2900 letters"), "{told:?}");
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_is_all_that_the_page_still_says(pool: PgPool) {
    let (work, _) = with_a_place(&pool).await;
    work.ai.plays(&[json!([
        begin(),
        { "wait": 4000 },
        uses("show", &json!({ "add": "Too late." })),
        { "work": "" },
    ])]);
    let order = work.write("@forge look at the shop").await;
    let made = work.env.once_it_says(&pool, TITLE, "## Steps").await;
    work.write("@forge stop").await;
    let stopped = |answers: &[String]| answers[0].starts_with("Stopped after");
    let said = work.until(&pool, &order, stopped).await;
    assert!(said[0].ends_with("It's in Docs: `The shop`."), "{said:?}");
    work.env
        .once_it_says(&pool, TITLE, "**Stopped.** Alice stopped me")
        .await;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let now = work.env.reads(&made.0).await;
    assert!(!now["text"].as_str().unwrap().contains("Too late"));
}

/// Cut off, closed, and without a result: no page goes on saying that it's worked on.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn however_it_ends_the_page_says_so(pool: PgPool) {
    let (mut work, _) = with_a_place(&pool).await;
    let named = |title: &str| {
        let mut begin = begin();
        begin["use"]["with"]["title"] = title.into();
        begin
    };
    work.ai.plays(&[
        json!([named("One"), { "work": "" }]),
        json!([named("Two"), { "wait": 4000 }, { "say": "Half of it." }]),
        json!([named("Three"), { "work": "" }]),
    ]);
    work.write("@forge one").await;
    work.env.once_it_says(&pool, "One", "## Steps").await;
    // It's known here that the page is there, too.
    tokio::time::sleep(Duration::from_secs(1)).await;
    work.cut_off();
    work.start().await;
    work.env
        .once_it_says(&pool, "One", "**This stopped when")
        .await;
    work.write("@forge two").await;
    work.env
        .once_it_says(&pool, "Two", "**Ended without a result.**")
        .await;
    work.write("@forge three").await;
    work.env.once_it_says(&pool, "Three", "## Steps").await;
    work.closes().await;
    work.env
        .once_it_says(&pool, "Three", "**Ended without a result.**")
        .await;
    assert!(!work.own.at_work().exists());
}

/// A page that its person chose no place for is asked about, at the computer.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_of_its_own_needs_a_yes(pool: PgPool) {
    let (mut work, jobs) = with_a_place(&pool).await;
    let page = |title: &str| {
        uses(
            "make_page",
            &json!({ "page": jobs, "title": title, "text": "Milk" }),
        )
    };
    work.ai
        .plays(&[json!([page("Shopping"), page("More shopping")])]);
    let order = work.write("@forge write me a list").await;
    work.says_here("| Shopping").await;
    let asked = |answers: &[String]| answers.iter().any(|one| one.contains("I need a yes"));
    let said = work.until(&pool, &order, asked).await;
    assert!(!said.iter().any(|one| one.contains("Shopping")), "{said:?}");
    assert!(called(&pool, "Shopping").await.is_empty());
    work.types("y");
    work.says_here("| More shopping").await;
    // Its person hears of each one, however soon.
    let twice = |answers: &[String]| {
        let asks = answers.iter().filter(|one| one.contains("I need a yes"));
        asks.count() == 2
    };
    work.until(&pool, &order, twice).await;
    work.types("n");
    let no = "You said no to a page, so that one isn't made.";
    let over = |answers: &[String]| answers.iter().any(|one| one.contains(no));
    let said = work.until(&pool, &order, over).await;
    assert!(!said.iter().any(|one| one.contains("Done")), "{said:?}");
    assert_eq!(called(&pool, "Shopping").await.len(), 1);
    assert!(called(&pool, "More shopping").await.is_empty());
    assert!(told(&work)[1].contains("said no"));
}

/// Others see the place than at the yes, or its walls weren't tried: the channel has all of it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_a_right_place_the_channel_has_it(pool: PgPool) {
    let (mut work, jobs) = with_a_place(&pool).await;
    work.env.is_seen_by(&jobs, false, &[]).await;
    chooses(&mut work, &jobs).await;
    work.env.is_seen_by(&jobs, true, &[]).await;
    let svg = json!({ "svg": "<svg/>", "shows": "x" });
    let turn = json!([begin(), { "wait": 4000 }, uses("show", &json!({ "add": "More" })),
        uses("add_picture", &svg), finish("Four things.")]);
    let other = json!([
        begin(),
        uses("show", &json!({ "add": "More" })),
        uses(
            "make_page",
            &json!({ "page": jobs, "title": "Mine", "text": "x" })
        ),
        uses("add_picture", &svg),
        finish("Four things.")
    ]);
    work.ai.plays(&[turn, other]);
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    let order = work.write("@forge look").await;
    let said = work.until(&pool, &order, over).await;
    assert!(
        said[0].contains("other people can see the place"),
        "{said:?}"
    );
    assert!(said[1].starts_with("Four things."));
    assert!(told(&work)[1].contains("no page for this job"));

    // It renews itself while the agent runs.
    work.env.is_seen_by(&jobs, false, &[]).await;
    work.env.home.claude_is("2.1.359 (Claude Code)");
    let order = work.write("@forge look again").await;
    let said = work.until(&pool, &order, over).await;
    assert!(said[1].starts_with("Four things."));
    assert!(!said[0].contains("Docs"), "{said:?}");
    let told = told(&work);
    assert!(told[5].contains("no page for this job"), "{told:?}");
    assert!(told[6].contains("only read in Docs"), "{told:?}");
    for title in [TITLE, "Mine"] {
        assert!(called(&pool, title).await.is_empty(), "{title}");
    }
    work.cut_off();
}

/// The first line of a job's page is the program's, and the ends of jobs keep their room.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_own_changes_leave_alone_what_isnt_its_own(pool: PgPool) {
    let (work, _) = with_a_place(&pool).await;
    let notes = work.env.page("Notes", &"a".repeat(9_500)).await;
    work.env.let_in(&notes, "write").await;
    let edit = |page: Value, old: &str, new: &str| {
        let mut with = page;
        with["changes"] = json!([{ "replace": { "old": old, "new": new } }]);
        uses("edit_page", &with)
    };
    let mut turn = vec![begin(), json!({ "wait": 4000 })];
    let its = json!({ "called": TITLE });
    turn.push(edit(its.clone(), "**Working on it**", "**Nearly done**"));
    turn.push(edit(its, "Write it down", "Write it all down"));
    let letters: Vec<String> = ["a", "b"].map(|letter| letter.repeat(9_500)).into();
    for n in 0..20 {
        let page = json!({ "page": notes });
        turn.push(edit(page, &letters[n % 2], &letters[(n + 1) % 2]));
    }
    turn.push(finish("Four things."));
    work.ai.plays(&[json!(turn)]);
    let order = work.write("@forge write it all down").await;
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    work.until(&pool, &order, over).await;
    let told = told(&work);
    assert!(told[1].contains("first line is mine"), "{told:?}");
    assert_eq!(told[2..12], ["It's in the page."; 10].map(str::to_owned));
    assert!(told[22].contains("for the ends of jobs"), "{told:?}");
    work.env.once_it_says(&pool, TITLE, "Four things.").await;
}

/// Others saw the job's page once: the next order puts nothing there either.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_that_was_shut_stays_so_for_the_next_order(pool: PgPool) {
    let (mut work, jobs) = with_a_place(&pool).await;
    work.env.is_seen_by(&jobs, false, &[]).await;
    chooses(&mut work, &jobs).await;
    let add = json!({ "called": TITLE, "changes": [{ "append": { "text": "Room 12" } }] });
    work.ai.plays(&[
        json!([begin(), { "wait": 6000 }, uses("edit_page", &add), finish("Four things.")]),
        json!([uses("edit_page", &add), { "say": "No." }]),
    ]);
    let order = work.write("@forge look").await;
    work.env.once_it_says(&pool, TITLE, "## Steps").await;
    work.env.is_seen_by(&jobs, true, &[]).await;
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    let said = work.until(&pool, &order, over).await;
    assert!(said[0].contains("Its page gets no more"), "{said:?}");
    work.env
        .once_it_says(&pool, TITLE, "**The rest is in the channel.**")
        .await;
    work.env.is_seen_by(&jobs, false, &[]).await;
    let order = work.write("@forge and the room").await;
    work.until(&pool, &order, |answers| !answers.is_empty())
        .await;
    let told = told(&work);
    assert!(told[1].contains("your person said yes to"), "{told:?}");
    assert!(told[3].contains("into this page any more"), "{told:?}");
    let page = work.env.once_it_says(&pool, TITLE, "").await;
    assert!(!text(&page).contains("Room 12") && !text(&page).contains("Four things"));
}
