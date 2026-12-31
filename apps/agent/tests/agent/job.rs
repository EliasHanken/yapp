//! The page of a job that fills up while the AI works on it: the real server, the real program, and
//! a made-up Claude Code.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use yapp_agent::config::{Config, PagesIn};

use crate::channel::Team;
use crate::made_up_console::{OURS, words};
use crate::setup::typed;

const ORDER: &str = "@atlas plan a weekend by the sea";

/// Its owner let it into a page called Jobs, and chose that one. The page's id.
async fn with_a_place(pool: &PgPool) -> (Team, String) {
    let mut team = Team::new(pool).await;
    team.console = None;
    let jobs = team.env.page("Jobs", "").await;
    for (may, says) in [
        (None, "wasn't let into"),
        (Some("read"), "only read"),
        (Some("write"), "Done."),
    ] {
        if let Some(may) = may {
            team.env.let_in(&jobs, may).await;
        }
        let said = pages_in(&team, &jobs, "yes\n").await;
        assert!(said.contains(says), "{said}");
    }
    team.open().await;
    (team, jobs)
}

async fn pages_in(team: &Team, page: &str, answer: &str) -> String {
    choose(team, &[page], answer).await
}

async fn choose(team: &Team, with: &[&str], answer: &str) -> String {
    let mut run = team.env.home.terminal(OURS);
    run.args(["pages-in", "atlas"]).args(with);
    words(&typed(run, answer.to_owned()).await)
}

/// What the start of its console says of the pages.
async fn starts(team: &Team) -> String {
    words(&typed(team.env.home.prepares(&team.own), String::new()).await)
}

async fn close(team: &mut Team) {
    let console = team.console.take();
    tokio::task::spawn_blocking(move || drop(console))
        .await
        .unwrap();
}

async fn shows(team: &mut Team, with: Value) -> Result<String, String> {
    use_ours(team, "show", with).await
}

async fn use_ours(team: &mut Team, tool: &'static str, with: Value) -> Result<String, String> {
    team.with(move |console| console.use_ours(tool, &with))
        .await
}

/// What the AI may do to `page` by itself.
fn by_itself(page: &str, text: &str) -> [(&'static str, Value); 3] {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\"/>";
    let edit = json!({ "page": page, "changes": [{ "append": { "text": text } }] });
    let inside = json!({ "page": page, "title": text, "text": text });
    let picture = json!({ "page": page, "svg": svg, "shows": text });
    [
        ("edit_page", edit),
        ("make_page", inside),
        ("add_picture", picture),
    ]
}

fn first() -> Value {
    json!({ "title": "A weekend", "steps": [{ "text": "Look for places" }, { "text": "Add it up" }] })
}

/// The ids of the pages called `title`.
async fn called(pool: &PgPool, title: &str) -> Vec<String> {
    let ids = sqlx::query_scalar(
        "SELECT d.id::text FROM workspace_docs d \
         JOIN workspace_doc_versions v ON v.doc_id = d.id AND v.version = d.version \
         WHERE v.title = $1",
    );
    ids.bind(title).fetch_all(pool).await.unwrap()
}

/// The page called `title`, once it says `part`.
async fn page(team: &Team, pool: &PgPool, title: &str, part: &str) -> (String, Value) {
    let mut last = None;
    for _ in 0..200 {
        let ids = called(pool, title).await;
        assert!(ids.len() < 2, "one page for a job");
        if let Some(id) = ids.into_iter().next() {
            let page = team.env.reads(&id).await;
            if page["text"].as_str().unwrap().contains(part) {
                return (id, page);
            }
            last = Some(page);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("it never said {part}: {last:?}");
}

/// The bodies of what the agent said.
async fn all_it_said(pool: &PgPool) -> Vec<String> {
    let all = sqlx::query_scalar(
        "SELECT m.body FROM messages m JOIN users u ON u.id = m.author_id \
         WHERE u.username = 'atlas-bot' ORDER BY m.id",
    );
    all.fetch_all(pool).await.unwrap()
}

fn text(page: &(String, Value)) -> &str {
    page.1["text"].as_str().unwrap()
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn people_see_a_job_grow_and_its_result_at_the_top(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    let given = team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "## Steps").await;
    assert_eq!(made.1["parent"], *jobs);
    let works = text(&made).lines().next().unwrap();
    assert!(
        works.starts_with("**Working on it** since 20") && works.contains(" UTC. This page grows"),
        "{works}"
    );
    let begins = format!(
        "{works}\n\n## What was asked\n```\n  @atlas plan a weekend by the sea\n```\n\n\
         ## Steps\n- [ ] Look for places\n- [ ] Add it up\n\n---"
    );
    assert_eq!(text(&made), begins);
    let grows = "0 of 2 steps done. See it grow in Docs: `A weekend`.";
    let (said, _) = team.shows(&pool, ORDER, grows).await;
    // Which steps, the page alone says.
    assert!(!said.contains("Look for places"), "{said}");

    // A person writes in it meanwhile, over one of its lines too.
    let theirs = begins.replace("Add it up", "Add it up, with food") + "\n\nBring the dog!";
    team.env.writes(&made.0, &theirs).await;
    let more = json!({ "add": "Three places **by train**.",
        "steps": [{ "text": "Look for places", "done": true }, { "text": "Add it up", "done": true }] });
    shows(&mut team, more).await.unwrap();
    let grown = page(&team, &pool, "A weekend", "by train").await;
    let now = theirs.replace("[ ] Look", "[x] Look") + "\n\nThree places **by train**.";
    assert_eq!(text(&grown).trim_end(), now);

    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"20\">\
        <rect width=\"40\" height=\"20\" fill=\"#07f\"/></svg>";
    let picture = json!({ "svg": svg, "shows": "The beach" });
    let told = use_ours(&mut team, "add_picture", picture).await.unwrap();
    assert!(told.contains("page of the job"), "{told}");
    let end = json!({ "result": "Go to **Hvaler**.", "not_checked": "The prices.",
        "how": "Ran `cargo test`." });
    let told = shows(&mut team, end).await.unwrap();
    assert!(told.contains("at the top"), "{told}");
    let done = page(&team, &pool, "A weekend", "Hvaler").await;
    let top = "**Done.**\n\nGo to **Hvaler**.\n\n**Not checked:** The prices.\n\n## What was asked";
    assert!(text(&done).starts_with(top), "{done:?}");
    assert!(text(&done).contains("\n![The beach](yapp:"), "{done:?}");
    assert!(text(&done).contains("Bring the dog!") && !text(&done).contains("cargo"));
    let how = page(&team, &pool, "How it was made", "cargo test").await;
    assert_eq!(how.1["parent"], *made.0);

    // One answer besides the message that changed.
    let say = use_ours(&mut team, "say", json!({ "text": "Nearly." })).await;
    assert!(say.unwrap_err().contains("with show"));
    let answer = json!({ "message_id": given["meta"]["message_id"], "text": "Go to Hvaler." });
    team.with(move |console| {
        console.use_ours("reply", &answer).unwrap();
        console.tells("Stop", "");
    })
    .await;
    let (said, changed) = team.shows(&pool, ORDER, "**Done**").await;
    assert!(changed && said.contains("The result is at the top of `A weekend` in Docs."));
    assert_eq!(all_it_said(&pool).await.len(), 2);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_ends_the_writing_and_the_page_says_so(pool: PgPool) {
    let (mut team, _) = with_a_place(&pool).await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "## Steps").await;
    // It goes in, and what comes right after it waits a few seconds.
    let add = |text: &str| json!({ "add": text });
    shows(&mut team, add("One.")).await.unwrap();
    page(&team, &pool, "A weekend", "One.").await;
    shows(&mut team, add("Two.")).await.unwrap();
    let mine = team.env.session.clone();
    team.write(&mine, "@atlas stop", None).await;
    let stopped = page(&team, &pool, "A weekend", "**Stopped.** Alice stopped me").await;
    let refused = shows(&mut team, add("Three.")).await.unwrap_err();
    assert!(refused.contains("stopped you"), "{refused}");
    tokio::time::sleep(Duration::from_secs(7)).await;
    let now = team.env.reads(&made.0).await;
    assert_eq!(now["text"], stopped.1["text"]);
    assert!(!text(&stopped).contains("Two.") && !text(&stopped).contains("Working on it"));
}

/// Nobody is there to stop it, or to go on.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_says_that_the_console_was_closed(pool: PgPool) {
    let (mut team, _) = with_a_place(&pool).await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    page(&team, &pool, "A weekend", "## Steps").await;
    close(&mut team).await;
    page(&team, &pool, "A weekend", "**The console was closed**").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_looks_like_a_secret_stays_out_of_the_page(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    let token = "ghp_T3st0nlyN0tReal42q8Zr";
    team.first_order(&format!("@atlas use {token} for it"))
        .await;
    let mut begins = first();
    begins["steps"][0]["text"] = token.into();
    let why = shows(&mut team, begins).await.unwrap_err();
    assert!(why.contains("held back"), "{why}");
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "It stands in the channel.").await;
    assert!(!text(&made).contains(token));
    let picture = |text: &str| {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"9\" height=\"9\">";
        json!({ "svg": format!("{svg}<text>{text}</text></svg>"), "shows": "A key", "page": jobs })
    };
    // Only the drawing itself says it.
    let cut = picture("ghp_T3st<tspan>0nlyN0tReal</tspan>42q8Z&#x72;");
    let why = use_ours(&mut team, "add_picture", cut).await.unwrap_err();
    assert!(why.contains("held back"), "{why}");
    let picture = picture(token);
    let inside = json!({ "page": jobs, "title": "Key", "text": token });
    let add = json!({ "result": token, "not_checked": "Nothing" });
    for (tool, with) in [
        ("show", add),
        ("make_page", inside),
        ("add_picture", picture),
    ] {
        let why = use_ours(&mut team, tool, with).await.unwrap_err();
        assert!(why.contains("held back"), "{tool}: {why}");
    }
}

/// As with the other tools for pages: nothing else would hold these back.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_the_hook_or_an_order_nothing_is_shown(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    let why = shows(&mut team, first()).await.unwrap_err();
    assert!(why.contains("no message of your person"), "{why}");
    team.with(|console| console.tells("Stop", "")).await;
    team.first_order(ORDER).await;
    let closed = team.env.page("Layoffs", "").await;
    let page = |page: &str| json!({ "page": page, "title": "Mine", "text": "x" });
    let (inside, elsewhere) = (page(&jobs), page(&closed));
    team.with(move |console| {
        let picture = json!({ "svg": "<svg/>", "shows": "x" });
        for (tool, with) in [
            ("show", &first()),
            ("make_page", &inside),
            ("add_picture", &picture),
        ] {
            let why = console.call_ours(tool, with).unwrap_err();
            assert!(why.contains("hook told us nothing"), "{tool}: {why}");
        }
        let why = console.use_ours("make_page", &elsewhere).unwrap_err();
        assert!(why.contains("no such page"), "{why}");
        let why = console.use_ours("add_picture", &picture).unwrap_err();
        assert!(why.contains("no page, or not yet"), "{why}");
        console.use_ours("make_page", &inside).unwrap();
    })
    .await;
    assert_eq!(called(&pool, "Mine").await.len(), 1);
    assert!(called(&pool, "A weekend").await.is_empty());
}

/// Without a place all is as before, but for the count.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_owner_alone_chooses_the_place(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    // Not under an open console.
    let said = pages_in(&team, &jobs, "yes\n").await;
    assert!(said.contains("open already"), "{said}");
    team.console = None;
    let chosen = |team: &Team| Config::read(&team.own).unwrap().pages_in;
    let PagesIn {
        page,
        everyone,
        from_closed,
        ..
    } = chosen(&team).unwrap();
    assert_eq!(
        (page.to_string(), everyone, from_closed),
        (jobs.clone(), true, false)
    );
    let said = pages_in(&team, "--nowhere", "").await;
    assert!(said.contains("make no page"), "{said}");
    let said = pages_in(&team, &jobs, "no\n").await;
    assert!(
        said.contains("everybody in the community, ") && said.contains("Nothing was changed"),
        "{said}"
    );
    assert_eq!(chosen(&team), None);
    team.open().await;
    team.first_order(ORDER).await;
    let told = shows(&mut team, first()).await.unwrap();
    assert!(told.contains("There's no page"), "{told}");
    let (said, _) = team.shows(&pool, ORDER, "0 of 2 steps done.").await;
    assert!(!said.contains("Docs"), "{said}");
    let pages: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_docs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(pages, 1);
}

/// Somebody named in an order would hear of the page, with a part of what was asked. The channel
/// told whom it wanted to.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn who_is_named_in_an_order_isnt_told_by_the_page(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    let order = "@atlas tell @bob\n```\nnothing\n```\nof @bob's own surprise";
    team.first_order(order).await;
    let mut named = first();
    named["title"] = "For @bob".into();
    let why = shows(&mut team, named).await.unwrap_err();
    assert!(why.contains("title:"), "{why}");
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "## Steps").await;
    assert!(text(&made).contains("@bob's own surprise"), "{made:?}");
    let told = async || -> Vec<String> {
        let told = "SELECT u.username FROM doc_mentions m JOIN users u ON u.id = m.user_id";
        sqlx::query_scalar(told).fetch_all(&pool).await.unwrap()
    };
    assert_eq!(told().await, [""; 0]);
    let mut other = json!({ "page": jobs, "title": "For @bob", "text": "For @bob" });
    let why = use_ours(&mut team, "make_page", other.clone()).await;
    assert!(why.unwrap_err().contains("title:"));
    // He would have been, by words that are the AI's own.
    other["title"] = "For him".into();
    use_ours(&mut team, "make_page", other).await.unwrap();
    assert_eq!(told().await, ["bob"]);
}

/// Two members who see nothing by what they are, by their ids.
async fn two_members(team: &Team, pool: &PgPool) -> (String, String) {
    let bob = "UPDATE memberships SET role = 'member' WHERE workspace_id = $1::uuid AND user_id = \
        (SELECT id FROM users WHERE username = 'bob') RETURNING user_id::text";
    let other = "INSERT INTO memberships (workspace_id, user_id, role) \
        SELECT w.id, u.id, 'member' FROM workspaces w, users u \
        WHERE w.id = $1::uuid AND u.kind <> 'bot' AND u.id NOT IN \
        (SELECT user_id FROM memberships WHERE workspace_id = w.id) LIMIT 1 RETURNING user_id::text";
    let one = async |sql: &'static str| -> String {
        let one = sqlx::query_scalar(sql).bind(&team.env.ws);
        one.fetch_one(pool).await.unwrap()
    };
    (one(bob).await, one(other).await)
}

/// A yes is for these people. As many others need another.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_owner_is_asked_again_once_others_would_see_it(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    close(&mut team).await;
    let (bob, other) = two_members(&team, &pool).await;
    team.env.is_seen_by(&jobs, false, &[bob]).await;
    let said = pages_in(&team, &jobs, "yes\n").await;
    assert!(said.contains("others one day"), "{said}");
    team.env.is_seen_by(&jobs, false, &[other]).await;
    team.open().await;
    let given = team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let (said, _) = team.shows(&pool, ORDER, "`yapp-agent pages-in`").await;
    assert!(said.contains("other people can see"), "{said}");
    assert!(called(&pool, "A weekend").await.is_empty());
    let end = json!({ "result": "Hvaler", "not_checked": "Nothing" });
    let told = shows(&mut team, end).await.unwrap();
    assert!(told.contains("whole result with reply"), "{told}");
    let answer = json!({ "message_id": given["meta"]["message_id"], "text": "Hvaler" });
    use_ours(&mut team, "reply", answer).await.unwrap();

    close(&mut team).await;
    let start = starts(&team).await;
    assert!(start.contains("Other people can see \"Jobs\""), "{start}");
    pages_in(&team, &jobs, "yes\n").await;
    let start = starts(&team).await;
    assert!(
        start.contains("inside \"Jobs\". Who sees them: "),
        "{start}"
    );
    team.open().await;
    team.first_order("@atlas plan it again").await;
    shows(&mut team, first()).await.unwrap();
    page(&team, &pool, "A weekend", "## Steps").await;
}

/// The yes was for everybody in the community, so it's for whoever joins too.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn whoever_joins_sees_an_open_page_too(pool: PgPool) {
    let (mut team, _) = with_a_place(&pool).await;
    two_members(&team, &pool).await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    page(&team, &pool, "A weekend", "## Steps").await;
}

/// Somebody opens the page to others while it grows: nothing more of the job gets in.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_that_others_can_see_now_gets_no_more(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    close(&mut team).await;
    let (bob, _) = two_members(&team, &pool).await;
    team.env.is_seen_by(&jobs, false, &[bob]).await;
    pages_in(&team, &jobs, "yes\n").await;
    team.open().await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "## Steps").await;
    let more = json!({ "add": "Hvaler has boats." });
    shows(&mut team, more).await.unwrap();
    page(&team, &pool, "A weekend", "has boats").await;
    // By itself the AI writes there for the same people, and in a page of its own inside.
    for (tool, with) in by_itself(&made.0, "Pack a towel") {
        use_ours(&mut team, tool, with).await.unwrap();
    }
    let inside = called(&pool, "Pack a towel").await.remove(0);
    for (tool, with) in by_itself(&inside, "And a hat") {
        use_ours(&mut team, tool, with).await.unwrap();
    }
    let deep = called(&pool, "And a hat").await.remove(0);
    let within = [&made.0, &inside, &deep];

    team.env.is_seen_by(&jobs, true, &[]).await;
    for (tool, with) in within.iter().flat_map(|page| by_itself(page, "Room 12")) {
        let why = use_ours(&mut team, tool, with).await.unwrap_err();
        assert!(
            why.contains("your person said yes to for jobs"),
            "{tool}: {why}"
        );
        assert!(why.contains("reply"), "{tool}: {why}");
    }
    let end = json!({ "result": "Go to Skagen", "not_checked": "The price", "how": "By ferry" });
    let told = shows(&mut team, end).await.unwrap();
    assert!(told.contains("whole result with reply"), "{told}");
    let ended = page(&team, &pool, "A weekend", "**The rest is in the channel.**").await;
    assert!(!text(&ended).contains("Working on it"), "{ended:?}");
    let (said, _) = team.shows(&pool, ORDER, "gets no more").await;
    assert!(said.contains("other people can see it now"), "{said}");
    // It stays so, whoever sees it then, and for the next program too.
    team.env.is_seen_by(&jobs, false, &[]).await;
    close(&mut team).await;
    team.open().await;
    team.first_order("@atlas and now the hotel").await;
    for (tool, with) in within.iter().flat_map(|page| by_itself(page, "Room 12")) {
        let why = use_ours(&mut team, tool, with).await.unwrap_err();
        assert!(why.contains("into this page any more"), "{tool}: {why}");
    }
    assert!(called(&pool, "Room 12").await.is_empty());
    close(&mut team).await;
    let now = team.env.reads(&made.0).await;
    assert_eq!(now["text"], ended.1["text"]);
    assert!(!text(&ended).contains("Skagen"), "{ended:?}");
    assert!(called(&pool, "How it was made").await.is_empty());
    let said = all_it_said(&pool).await;
    assert!(
        said.iter().any(|said| said.contains("Go to Skagen")),
        "{said:?}"
    );
}

/// Another program than this one made the job's page, and the page inside: only where they stand tells.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_stands_in_the_place_goes_by_its_rule_after_a_restart_too(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    close(&mut team).await;
    team.env.is_seen_by(&jobs, false, &[]).await;
    pages_in(&team, &jobs, "yes\n").await;
    let elsewhere = team.env.page("Elsewhere", "").await;
    team.env.let_in(&elsewhere, "write").await;
    team.open().await;
    team.first_order(ORDER).await;
    let make = |page: &str, title: &str| json!({ "page": page, "title": title, "text": "x" });
    use_ours(&mut team, "make_page", make(&jobs, "Mine"))
        .await
        .unwrap();
    let mine = called(&pool, "Mine").await.remove(0);
    use_ours(&mut team, "make_page", make(&mine, "Deep"))
        .await
        .unwrap();
    let deep = called(&pool, "Deep").await.remove(0);
    close(&mut team).await;
    team.env.is_seen_by(&jobs, true, &[]).await;
    team.open().await;
    team.first_order("@atlas and now the hotel").await;
    for page in [&mine, &deep] {
        let why = use_ours(&mut team, "make_page", make(page, "Room 12")).await;
        let why = why.unwrap_err();
        assert!(why.contains("your person said yes to for jobs"), "{why}");
    }
    // That's another place, with a rule of its own.
    use_ours(&mut team, "make_page", make(&elsewhere, "Fine"))
        .await
        .unwrap();
}

/// It stands where its owner said nothing of, for others than at the yes.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_that_was_taken_out_of_its_place_gets_no_more(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    close(&mut team).await;
    team.env.is_seen_by(&jobs, false, &[]).await;
    pages_in(&team, &jobs, "yes\n").await;
    let elsewhere = team.env.page("Elsewhere", "").await;
    team.env.let_in(&elsewhere, "write").await;
    team.open().await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "## Steps").await;
    let moves = "UPDATE workspace_docs SET parent_id = $1::uuid WHERE id = $2::uuid";
    let moves = sqlx::query(moves).bind(&elsewhere).bind(&made.0);
    moves.execute(&pool).await.unwrap();
    let end = json!({ "result": "Go to Skagen", "not_checked": "The price" });
    let told = shows(&mut team, end).await.unwrap();
    assert!(told.contains("whole result with reply"), "{told}");
    let ended = page(&team, &pool, "A weekend", "**The rest is in the channel.**").await;
    assert!(!text(&ended).contains("Skagen"), "{ended:?}");
}

/// A job that was over before somebody took its page out: the AI's own words stay out of it, for the
/// next program as well.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_page_of_an_old_job_is_known_after_a_restart(pool: PgPool) {
    let (mut team, _) = with_a_place(&pool).await;
    let elsewhere = team.env.page("Elsewhere", "").await;
    team.env.let_in(&elsewhere, "write").await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let end = json!({ "result": "Go to Skagen", "not_checked": "The price" });
    shows(&mut team, end).await.unwrap();
    let made = page(&team, &pool, "A weekend", "Skagen").await;
    close(&mut team).await;
    let moves = "UPDATE workspace_docs SET parent_id = $1::uuid WHERE id = $2::uuid";
    let moves = sqlx::query(moves).bind(&elsewhere).bind(&made.0);
    moves.execute(&pool).await.unwrap();
    team.open().await;
    team.first_order("@atlas and now the hotel").await;
    for (tool, with) in by_itself(&made.0, "Room 12") {
        let why = use_ours(&mut team, tool, with).await.unwrap_err();
        assert!(why.contains("doesn't stand where"), "{tool}: {why}");
        assert!(why.contains("reply"), "{tool}: {why}");
    }
    for (tool, with) in by_itself(&elsewhere, "Fine") {
        use_ours(&mut team, tool, with).await.unwrap();
    }
    assert!(called(&pool, "Room 12").await.is_empty());
}

/// Any page may be a job's then, and its person is told at each start until they looked after it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_the_list_of_job_pages_the_ai_stays_in_the_place(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    let elsewhere = team.env.page("Elsewhere", "").await;
    team.env.let_in(&elsewhere, "write").await;
    close(&mut team).await;
    std::fs::write(team.own.made(), "?").unwrap();
    for _ in 0..2 {
        let start = starts(&team).await;
        assert!(start.contains("job-pages.unread.json"), "{start}");
    }
    team.open().await;
    team.first_order(ORDER).await;
    for (tool, with) in by_itself(&elsewhere, "Room 12") {
        let why = use_ours(&mut team, tool, with).await.unwrap_err();
        assert!(why.contains("Nobody knows now"), "{tool}: {why}");
    }
    for (tool, with) in by_itself(&jobs, "Fine") {
        use_ours(&mut team, tool, with).await.unwrap();
    }
    close(&mut team).await;
    std::fs::remove_file(team.own.made_unread()).unwrap();
    let start = starts(&team).await;
    assert!(!start.contains("job-pages"), "{start}");
    team.open().await;
    team.first_order("@atlas and now elsewhere").await;
    for (tool, with) in by_itself(&elsewhere, "Fine") {
        use_ours(&mut team, tool, with).await.unwrap();
    }
}

/// Straight into the place itself, past `show`: that goes by the same rule.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn the_ai_puts_nothing_into_the_place_that_a_job_couldnt(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    team.first_order(ORDER).await;
    for (tool, with) in by_itself(&jobs, "Pack a towel") {
        use_ours(&mut team, tool, with).await.unwrap();
    }
    let before = team.env.reads(&jobs).await;
    closes_the_channel(&team, &pool).await;
    let refused = async |team: &mut Team| {
        for (tool, with) in by_itself(&jobs, "Room 12") {
            let why = use_ours(team, tool, with).await.unwrap_err();
            assert!(
                why.contains("your person said yes to for jobs"),
                "{tool}: {why}"
            );
        }
        let task = json!({ "page": jobs, "task": "Pack a towel" });
        let why = use_ours(team, "take_task", task).await.unwrap_err();
        assert!(why.contains("your person said yes to for jobs"), "{why}");
        assert_eq!(team.env.reads(&jobs).await["text"], before["text"]);
        assert!(called(&pool, "Room 12").await.is_empty());
    };
    refused(&mut team).await;

    close(&mut team).await;
    let opens = sqlx::query("UPDATE channels SET kind = 'public' WHERE id = $1::uuid");
    opens.bind(&team.env.general).execute(&pool).await.unwrap();
    team.env.is_seen_by(&jobs, false, &[]).await;
    pages_in(&team, &jobs, "yes\n").await;
    team.env.is_seen_by(&jobs, true, &[]).await;
    team.open().await;
    team.first_order("@atlas and now the hotel").await;
    refused(&mut team).await;
}

/// From now on only Alice and the agent read it.
async fn closes_the_channel(team: &Team, pool: &PgPool) {
    let members = "INSERT INTO channel_members (channel_id, user_id) \
        VALUES ($1::uuid, $2::uuid), ($1::uuid, $3::uuid) ON CONFLICT DO NOTHING";
    let members = sqlx::query(members).bind(&team.env.general);
    let members = members.bind(&team.env.alice).bind(&team.env.bot);
    members.execute(pool).await.unwrap();
    let closes = sqlx::query("UPDATE channels SET kind = 'private' WHERE id = $1::uuid");
    closes.bind(&team.env.general).execute(pool).await.unwrap();
}

/// People who can't read the channel would read what was asked there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_job_from_a_closed_channel_gets_no_page_by_itself(pool: PgPool) {
    let (mut team, jobs) = with_a_place(&pool).await;
    closes_the_channel(&team, &pool).await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let (said, _) = team.shows(&pool, ORDER, "not everybody can read").await;
    assert!(!said.contains("Docs"), "{said}");
    assert!(called(&pool, "A weekend").await.is_empty());

    close(&mut team).await;
    let start = starts(&team).await;
    assert!(start.contains("Pages of jobs: none"), "{start}");
    let said = pages_in(&team, &jobs, "no\n").await;
    assert!(said.contains("add --from-closed"), "{said}");
    let said = choose(&team, &[&jobs, "--from-closed"], "yes\n").await;
    assert!(
        said.contains("people who can't read them can then read here"),
        "{said}"
    );
    team.open().await;
    team.first_order("@atlas and now with a page").await;
    shows(&mut team, first()).await.unwrap();
    page(&team, &pool, "A weekend", "with a page").await;
}

/// Its console never closed: the next one says so in the page.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_page_left_in_the_middle_is_ended_at_the_next_start(pool: PgPool) {
    let (mut team, _) = with_a_place(&pool).await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "## Steps").await;
    team.with(|console| console.end_it()()).await;
    close(&mut team).await;
    let now = team.env.reads(&made.0).await;
    assert_eq!(now["text"], made.1["text"]);
    assert!(team.own.at_work().exists());
    team.open().await;
    let ended = page(&team, &pool, "A weekend", "**This stopped when").await;
    let works = text(&made).lines().next().unwrap();
    let left = "**This stopped when the computer or yapp-agent did.**";
    assert_eq!(text(&ended), text(&made).replace(works, left));
    close(&mut team).await;
    assert!(!team.own.at_work().exists());
}

/// The page is closed to it in the middle, and the AI ends without a word.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_result_without_a_page_stands_in_the_channel(pool: PgPool) {
    let (mut team, _) = with_a_place(&pool).await;
    team.first_order(ORDER).await;
    shows(&mut team, first()).await.unwrap();
    let made = page(&team, &pool, "A weekend", "## Steps").await;
    // What says how the job goes is the program's alone.
    let taken = json!({ "page": made.0, "changes": [
        { "replace": { "old": "This page grows while I work.", "new": "Ready." } }] });
    let why = use_ours(&mut team, "edit_page", taken).await.unwrap_err();
    assert!(why.contains("first line is mine"), "{why}");
    let out = "DELETE FROM agent_places";
    sqlx::query(out).execute(&pool).await.unwrap();
    let end = json!({ "result": "Go to **Hvaler**.", "not_checked": "The prices." });
    let told = shows(&mut team, end).await.unwrap();
    assert!(told.contains("whole result with reply"), "{told}");
    close(&mut team).await;
    let said = all_it_said(&pool).await;
    let result = "**Done.**\n\nGo to **Hvaler**.\n\n**Not checked:** The prices.";
    assert!(said.iter().any(|said| said == result), "{said:?}");
}
