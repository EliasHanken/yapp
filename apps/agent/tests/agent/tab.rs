//! The tab that `yapp-agent run` keeps for each job, with a real server and a made-up AI tool.

use std::fs;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::Instant;
use yapp_agent::config::Config;

use crate::made_up_console::{OURS, words};
use crate::worker::{Work, begin};

/// The job's page as the server has it, once `is` is so.
pub async fn tab(pool: &PgPool, order: &str, is: impl Fn(&str) -> bool) -> String {
    let begun = Instant::now();
    loop {
        let tab = page_of(pool, order).await;
        if tab.as_deref().is_some_and(&is) {
            return tab.unwrap();
        }
        assert!(begun.elapsed() < Duration::from_secs(40), "{tab:#?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn page_of(pool: &PgPool, order: &str) -> Option<String> {
    let page = "SELECT content::text FROM app_panels WHERE job_order::text = $1";
    let page = sqlx::query_scalar(page).bind(order);
    page.fetch_optional(pool).await.unwrap().flatten()
}

/// Whoever manages the channel says yes, as in the app.
pub async fn is_allowed(work: &Work, pool: &PgPool) {
    let allowed = "INSERT INTO agent_tab_channels (installation_id, channel_id) \
        SELECT a.installation_id, $1::uuid FROM agents a \
        JOIN users u ON u.id = a.bot_id WHERE u.username = 'forge-bot'";
    let allowed = sqlx::query(allowed).bind(&work.env.general);
    assert_eq!(allowed.execute(pool).await.unwrap().rows_affected(), 1);
}

pub fn writes(file: &str, text: &str) -> Value {
    json!({ "writes": { "file": file, "text": text } })
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_job_has_its_tab_with_what_really_changed(pool: PgPool) {
    let work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    let shop = work.env.home.shop();
    fs::write(shop.join("settings.js"), "one\ntwo\n").unwrap();
    fs::write(shop.join(".env"), "KEY=1\n").unwrap();
    // As if they were there for a while.
    tokio::time::sleep(Duration::from_secs(3)).await;
    work.ai.plays(&[json!([
        begin(),
        writes("settings.js", "one\ntwo\nthree\n"),
        writes(".env", "KEY=2\n"),
        // Names that the server would refuse with all that's on the page.
        writes("~$plan.docx", "a\n"),
        writes("a:b.js", "a\n"),
        writes("a\\b", "a\n"),
        { "use": { "tool": "now", "with": { "step": 2, "files": [
            { "file": "settings.js", "why": "The setting itself" },
            { "file": "invented.js", "why": "It says it changed this one" },
        ] } } },
        { "wait": 9000 },
        writes("dark.css", "a\n"),
        { "use": { "tool": "finish", "with": { "result": "The shop is dark.",
            "not_checked": "Old phones" } } },
    ])]);
    let order = work.write("@forge make it dark").await;
    let working = tab(&pool, &order, |page| page.contains("The setting itself")).await;
    // Whoever said yes may be somebody else than its owner, who hears of it here.
    let told = work.says_here("Its jobs have tabs").await;
    assert!(told.contains(&format!(
        "works in, {}: everybody there can read",
        work.env.general
    )));
    assert!(told.contains("yapp-agent tabs forge-bot --off"), "{told}");
    assert!(working.contains("settings.js") && working.contains("Working"));
    // The message in the chat says where to look.
    let says = |answers: &[String]| answers.first().is_some_and(|one| one.contains("The shop"));
    let chat = work.until(&pool, &order, says).await;
    assert!(chat[0].contains("tab **The shop**"), "{chat:?}");
    // What was written last is there too.
    let done = tab(&pool, &order, |page| page.contains("The shop is dark.")).await;
    assert!(done.contains("dark.css") && done.contains("Old phones"));
    assert!(done.contains("3 more"), "{done}");
    for page in [working, done] {
        assert!(
            !page.contains(".env") && !page.contains("invented"),
            "{page}"
        );
    }
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_a_yes_a_job_goes_on_as_ever(pool: PgPool) {
    let work = Work::new(&pool).await;
    work.ai.plays(&[json!([
        begin(),
        writes("dark.css", "a\n"),
        { "wait": 5000 },
        crate::worker::finish("The shop is dark."),
    ])]);
    let order = work.write("@forge make it dark").await;
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    let chat = work.until(&pool, &order, over).await;
    assert!(!chat[0].contains("tab"), "{chat:?}");
    assert_eq!(page_of(&pool, &order).await, None);
    assert!(
        !work
            .says_here("is there")
            .await
            .contains("Its jobs have tabs")
    );
}

/// What `yapp-agent tabs forge-bot` says, with `how`.
fn may(work: &Work, how: &str) -> String {
    let mut run = work.env.home.terminal(OURS);
    words(&run.args(["tabs", "forge-bot", how]).output().unwrap())
}

/// Its owner says no at their own computer, and whoever manages the channel said yes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_owner_can_say_no_to_all_of_its_tabs(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    let open = may(&work, "--off");
    assert!(open.contains("open already"), "{open}");
    work.cut_off();
    let off = may(&work, "--off");
    assert!(off.contains("Its jobs have no tabs"), "{off}");
    work.start().await;
    let says = work.says_here("yapp-agent tabs forge-bot --on").await;
    assert!(!says.contains("Its jobs have tabs"), "{says}");
    work.ai.plays(&[json!([
        begin(),
        writes("dark.css", "a\n"),
        { "wait": 5000 },
        crate::worker::finish("The shop is dark."),
    ])]);
    let order = work.write("@forge make it dark").await;
    let over = |answers: &[String]| answers.len() == 2 && answers[0].starts_with("Done in");
    let chat = work.until(&pool, &order, over).await;
    assert!(!chat[0].contains("tab"), "{chat:?}");
    assert_eq!(page_of(&pool, &order).await, None);
    work.cut_off();
    may(&work, "--on");
    assert!(Config::read(&work.own).unwrap().tabs);
}

/// The first thing the AI does is to empty the rules. They're all read before that, however much there
/// is in the folder.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn rules_that_the_ai_empties_at_once_still_hold(pool: PgPool) {
    let work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    let shop = work.env.home.shop();
    let (mut empties, mut writes_letters) = (Vec::new(), Vec::new());
    for n in 0..60 {
        let shelf = shop.join(n.to_string());
        fs::create_dir(&shelf).unwrap();
        for n in 0..200 {
            fs::write(shelf.join(format!("{n}.txt")), "a\n").unwrap();
        }
        fs::write(shelf.join(".gitignore"), "letters\n").unwrap();
        empties.push(writes(&format!("{n}/.gitignore"), ""));
        writes_letters.push(writes(&format!("{n}/letters/to-kari.txt"), "a\n"));
    }
    let works = [begin(), writes("dark.css", "a\n"), json!({ "wait": 8000 })];
    let ends = [crate::worker::finish("The shop is dark.")];
    let turn = [&empties[..], &works, &writes_letters, &ends].concat();
    work.ai.plays(&[json!(turn)]);
    let order = work.write("@forge make it dark").await;
    let done = tab(&pool, &order, |page| page.contains("The shop is dark.")).await;
    assert!(
        done.contains("/.gitignore") && !done.contains("letters"),
        "{done}"
    );
}

/// The tab says no more than the chat does: what isn't done, or waits for its owner, isn't "Done".
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_isnt_all_done_isnt_done_on_its_tab(pool: PgPool) {
    let work = Work::new(&pool).await;
    is_allowed(&work, &pool).await;
    for (n, (open, words, in_the_chat)) in [
        ("not_done", "The old pages", "**Not all of it is done.**"),
        (
            "needs_you",
            "The name of the shop",
            "**Needs you:** The name of the shop",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let mut end = crate::worker::finish("The shop is dark.");
        end["use"]["with"][open] = words.into();
        end["use"]["with"]["not_checked"] = "Old phones".into();
        let turn = json!([begin(), writes(&format!("{n}.css"), "a\n"), { "wait": 5000 }, end]);
        work.ai.plays(&[turn]);
        let order = work.write("@forge make it dark").await;
        let over = tab(&pool, &order, |page| page.contains("Old phones")).await;
        assert!(over.contains("Not finished"), "{over}");
        assert!(!over.contains("\"Done\""), "{over}");
        // In the chat's own words, without its signs.
        let says = in_the_chat.replace("**", "");
        assert!(over.contains(&says) && over.contains(words), "{over}");
        let result = |answers: &[String]| answers.iter().any(|one| one.starts_with(in_the_chat));
        work.until(&pool, &order, result).await;
    }
}
