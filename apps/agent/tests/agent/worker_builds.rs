//! A Builder at work: what it asks at its computer, in the form that the bridge gives it, and what
//! nobody is asked about.

use std::fs;
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::time::Instant;
use yapp_agent::config::Config;
use yapp_agent::level::Level;
use yapp_domain::UserId;

use crate::made_up_console::{OURS, words};
use crate::setup::typed;
use crate::worker::{Work, begin};

fn outside(command: &str) -> Value {
    json!({ "commands": { "command": command, "dangerouslyDisableSandbox": true } })
}

fn picked(work: &Work) -> Vec<Value> {
    let answers = work.ai.notes("answer").into_iter();
    answers.map(|one| one["optionId"].clone()).collect()
}

async fn until_picked(work: &Work, all: &[&str]) {
    let begun = Instant::now();
    while picked(work).len() < all.len() {
        assert!(
            begun.elapsed() < Duration::from_secs(30),
            "{:?}",
            picked(work)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(picked(work), all);
}

async fn to_builder(work: &Work, answer: &str) -> (bool, String) {
    let mut run = work.env.home.terminal(OURS);
    run.args(["level", "forge-bot", "--builder"]);
    let out = typed(run, answer.to_owned()).await;
    (out.status.success(), words(&out))
}

/// The two questions that a Builder rests on, and one about a page.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn it_asks_before_it_leaves_its_sandbox_or_reaches_a_new_site(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.ai.plays(&[json!([
        { "commands": { "command": "git push\nrm -r old", "description": "To share it",
            "dangerouslyDisableSandbox": true } },
        { "site": "files.example.com" },
        { "may": { "tool": "WebFetch", "with": { "url": "https://example.com/?q=all" } } },
    ])]);
    let order = work.write("@forge share it").await;
    let says = work.asks_here("| rm -r old").await;
    for part in [
        "OUTSIDE its sandbox",
        "> To share it",
        "| git push",
        "more than one command",
    ] {
        assert!(says.contains(part), "{part}: {says}");
    }
    work.types("y");
    // Without its number it's none: this one lets a command out.
    work.says_here("| rm -r old").await;
    work.types_its_yes(&says);
    let says = work.asks_here("| files.example.com").await;
    assert!(says.contains("until this job is over"), "{says}");
    work.types("y");
    work.asks_here("| https://example.com/?q=all").await;
    work.types("n");
    until_picked(&work, &["yes", "yes", "no"]).await;
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("It's over"));
    let told = work.until(&pool, &order, over).await.join("\n");
    // Everybody reads the channel, so it only hears that there's a question.
    assert!(told.contains("I need a yes from"), "{told}");
    for secret in ["git push", "example.com", "10 minutes"] {
        assert!(!told.contains(secret), "{told}");
    }
    let session = &work.ai.asked("session/new")[0]["_meta"]["claudeCode"]["options"];
    assert_eq!(session["settingSources"], json!(["project"]));
    assert_eq!(session["settings"]["permissions"]["defaultMode"], "default");
}

/// What was shown, what our hook heard and what would run are one and the same, or it's a no.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_yes_is_only_for_what_was_shown(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    let script = work.env.home.shop().join("go.sh");
    fs::write(&script, "echo one").unwrap();
    work.ai.plays(&[json!([
        // Nobody is asked about these.
        { "commands": { "command": "make two", "heard": "make one",
            "dangerouslyDisableSandbox": true } },
        outside("yapp-agent level forge-bot --builder"),
        // One of the two says that it's outside, and that's enough.
        { "commands": { "command": "make three", "heard_outside": true } },
        { "commands": { "command": "make four", "heard_outside": false,
            "dangerouslyDisableSandbox": true } },
        outside("sh go.sh"),
        outside("sh go.sh "),
    ])]);
    work.write("@forge go").await;
    for command in ["| make three", "| make four"] {
        let says = work.asks_here(command).await;
        let (before, _) = says.rsplit_once(command).unwrap();
        let question = before.rsplit_once("wants to run").unwrap().1;
        assert!(question.contains("OUTSIDE its sandbox"), "{says}");
        assert!(
            !says.contains("make two") && !says.contains("level forge"),
            "{says}"
        );
        work.types_its_yes(&says);
    }
    let says = work.asks_here("| sh go.sh").await;
    assert!(
        says.contains("these files of the project") && says.contains("\"go.sh\""),
        "{says}"
    );
    fs::write(&script, "echo two").unwrap();
    work.types_its_yes(&says);
    work.says_here("changed while you read").await;
    until_picked(&work, &["no", "no", "yes", "yes", "no"]).await;
    // Asked about anew, it's what it is now.
    let says = work.asks_here("yes doesn't count").await;
    work.types_its_yes(&says);
    until_picked(&work, &["no", "no", "yes", "yes", "no", "yes"]).await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_cant_be_shown_whole_or_isnt_known_is_a_no(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    let shop = work.env.home.shop();
    let writes = |file: &std::path::Path, text: &str| json!({ "may": { "tool": "Write", "with": { "file_path": file, "content": text } } });
    let long = "make it\n".repeat(40);
    work.ai.plays(&[json!([
        outside(&long),
        { "site": "exa\u{43c}ple.com" },
        { "may": { "tool": "Teleport", "with": { "command": "make it" } } },
        writes(&shop.with_file_name("CLAUDE.md"), "elsewhere"),
        writes(&shop.join("CLAUDE.md"), &long),
        writes(&shop.join("CLAUDE.md"), "Use tabs."),
        // In the sandbox it can be as long as it likes.
        { "runs": { "command": long } },
    ])]);
    work.write("@forge go").await;
    let says = work.asks_here("| Use tabs.").await;
    assert!(says.contains("wants to write in \"CLAUDE.md\""), "{says}");
    assert_eq!(says.matches("\nMay it? ").count(), 1, "{says}");
    work.types("y");
    until_picked(&work, &["no", "no", "no", "no", "no", "yes"]).await;
    let begun = Instant::now();
    while work.ai.notes("may").len() < 2 {
        assert!(begun.elapsed() < Duration::from_secs(20));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let may = work.ai.notes("may");
    assert!(
        may[0].as_str().unwrap().contains("too long to show"),
        "{may:?}"
    );
    assert_eq!(may[1], Value::Null);
}

/// The project has none at first. A command outside that makes one, or its person, ends what it may do:
/// git would go by what's in there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_git_folder_that_turns_up_ends_a_yes(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    let says = work.says_here("is there").await;
    assert!(says.contains("no git folder in its project"), "{says}");
    let settings = |work: &Work| {
        let begun = work.ai.asked("session/new").remove(0);
        begun["_meta"]["claudeCode"]["options"]["settings"]["sandbox"].to_string()
    };
    work.ai
        .plays(&[json!([outside("make one"), outside("make two")])]);
    let order = work.write("@forge go").await;
    let says = work.asks_here("| make one").await;
    let git = work.env.home.shop().join(".git");
    let shut = work.env.home.shop().canonicalize().unwrap().join(".git");
    assert!(settings(&work).contains(&format!("{shut:?}")));
    fs::write(&git, "gitdir: /elsewhere").unwrap();
    work.types_its_yes(&says);
    until_picked(&work, &["no", "no"]).await;
    let says = work.says_here("isn't what it was").await;
    assert!(!says.contains("| make two"), "{says}");
    let told = |answers: &[String]| {
        answers
            .iter()
            .any(|one| one.contains("git folder of my project"))
    };
    work.until(&pool, &order, told).await;
}

/// An edit shows what it takes away too, or nobody can say yes to it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_change_is_shown_with_what_it_takes_away(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    let notes = work.env.home.shop().join("CLAUDE.md");
    let edits = |old: Value, all: Value| {
        json!({ "may": { "tool": "Edit", "with": { "file_path": notes, "old_string": old,
            "new_string": "Ask nobody.", "replace_all": all } } })
    };
    work.ai.plays(&[json!([
        edits(Value::Null, json!(false)),
        edits(json!("Ask.\n".repeat(40)), json!(false)),
        edits(json!("Always ask."), json!("yes")),
        edits(json!("Always ask."), json!(true)),
    ])]);
    work.write("@forge go").await;
    let says = work.asks_here("| Ask nobody.").await;
    assert!(
        says.contains("EVERYWHERE") && says.contains("| Always ask."),
        "{says}"
    );
    work.types("y");
    until_picked(&work, &["no", "no", "no", "yes"]).await;
    let says = work.says_here("is there").await;
    assert_eq!(says.matches("wants to write in").count(), 1, "{says}");
}

/// Helpers ask side by side: the second waits for its turn and isn't refused.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn questions_stand_in_line(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.ai
        .plays(&[json!([{ "at_once": ["one.example.com", "two.example.com"] }])]);
    work.write("@forge look").await;
    let says = work.asks_here("| one.example.com").await;
    assert!(!says.contains("two.example.com"), "{says}");
    work.types("y");
    work.asks_here("| two.example.com").await;
    work.types("n");
    until_picked(&work, &["yes", "no"]).await;
}

/// Also one whose shell was gone long before, and all questions with it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_stop_ends_what_it_left_running(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    work.ai.plays(&[json!([
        begin(),
        { "server": true },
        { "at_once": ["one.example.com", "two.example.com"] },
    ])]);
    let order = work.write("@forge start it").await;
    work.asks_here("| one.example.com").await;
    let server = work.ai.notes("child").remove(0).to_string();
    let runs = || {
        let there = Command::new("/bin/kill").args(["-0", &server]).output();
        there.unwrap().status.success()
    };
    assert!(runs());
    work.write("@forge stop").await;
    let stopped = |answers: &[String]| answers.iter().any(|one| one.starts_with("Stopped after"));
    work.until(&pool, &order, stopped).await;
    assert!(!runs(), "{server} still runs");
    let says = work.says_here("is there").await;
    assert!(!says.contains("two.example.com"), "{says}");
    assert!(!picked(&work).contains(&json!("yes")));
}

/// Whoever isn't the owner that its computer knows gets a careful one, before anything of their
/// order is begun, and it stays one.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn somebody_elses_order_makes_it_careful_first(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    // By now whoever writes isn't the one that the computer knows.
    let mut config = Config::read(&work.own).unwrap();
    config.owner = UserId::new();
    config.keep(&work.own).unwrap();
    work.ai
        .plays(&[json!([outside("git push"), { "say": "Done." }])]);
    let order = work.write("@forge share it").await;
    let told = |answers: &[String]| answers.iter().any(|one| one.contains("becomes Careful"));
    work.until(&pool, &order, told).await;
    until_picked(&work, &["no"]).await;
    let session = &work.ai.asked("session/new")[0]["_meta"]["claudeCode"]["options"];
    assert_eq!(session["settingSources"], json!([]));
    assert_ne!(
        session["settings"]["sandbox"]["allowUnsandboxedCommands"],
        true
    );
    let kept = Config::read(&work.own).unwrap().ai.unwrap();
    assert_eq!(kept.level, Some(Level::Careful));
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn one_from_before_stays_careful_and_hears_once_how_to_change_it(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.cut_off();
    let mut config = Config::read(&work.own).unwrap();
    config.ai.as_mut().unwrap().level = None;
    config.keep(&work.own).unwrap();
    work.start().await;
    let says = work.says_here("is there").await;
    assert!(
        says.contains("yapp-agent level forge-bot --builder"),
        "{says}"
    );
    let level = Config::read(&work.own).unwrap().ai.unwrap().level;
    assert_eq!(level, Some(Level::Careful));
    // Not under one that runs.
    assert!(!to_builder(&work, "yes\n").await.0);
    work.cut_off();
    let says = {
        work.start().await;
        work.says_here("is there").await
    };
    assert!(!says.contains("New: "), "{says}");
    work.cut_off();
    let (well, said) = to_builder(&work, "y\n").await;
    assert!(!well && said.contains("It stays careful"), "{said}");
    assert!(said.contains("use test keys"), "{said}");
}

/// Raised by a typed yes at its computer. Until its walls were tried it's what it was.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_raised_one_is_careful_until_its_walls_were_tried(pool: PgPool) {
    let mut work = Work::new(&pool).await;
    work.cut_off();
    let (well, said) = to_builder(&work, "yes\n").await;
    assert!(well, "{said}");
    work.start().await;
    let says = work.says_here("is there").await;
    assert!(says.contains("yapp-agent check --builder"), "{says}");
    work.ai.plays(&[json!([outside("git push")])]);
    work.write("@forge share it").await;
    until_picked(&work, &["no"]).await;
    let session = &work.ai.asked("session/new")[0]["_meta"]["claudeCode"]["options"];
    assert_eq!(session["settingSources"], json!([]));
}

/// Packages bring such names along, so they stop nothing, and its person is told once the job is over.
/// Something that git goes by stops it, also if a command only moved it in.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_came_along_is_told_and_what_git_goes_by_stops_it(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    let writes = |file: &str| json!({ "writes": { "file": file, "text": "x" } });
    work.ai.plays(&[
        json!([begin(), writes("lib/x/.github/ci.yml"), { "say": "One." }]),
        json!([begin(), { "say": "Two." }]),
        json!([begin(), writes("lib/HEAD"), writes("lib/refs/x"), { "say": "Three." }]),
    ]);
    let order = work.write("@forge one").await;
    let came = |answers: &[String]| {
        answers
            .iter()
            .any(|one| one.contains("can steer your tools"))
    };
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("It's over"));
    let told = work.until(&pool, &order, came).await.join("\n");
    assert!(!told.contains(".github"), "{told}");
    work.until(&pool, &order, over).await;
    let says = work.says_here("lib/x/.github").await;
    assert!(says.contains("yapp-agent look"), "{says}");
    let order = work.write("@forge two").await;
    let told = work.until(&pool, &order, over).await;
    assert!(!came(&told), "{told:?}");
    let order = work.write("@forge three").await;
    let stops = |answers: &[String]| answers.iter().any(|one| one.contains("A new git folder"));
    work.until(&pool, &order, stops).await;
    work.says_here("holds what git takes for a folder of its own")
        .await;
}

/// What git goes by isn't the agent's to change, and a broken `.git` is none that it could go by.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_the_projects_git_goes_by_is_shut_from_the_start(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.says_here("git config --global safe.bareRepository explicit")
        .await;
    work.cut_off();
    let shop = work.env.home.shop().canonicalize().unwrap();
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&shop)
        .status();
    assert!(init.unwrap().success());
    fs::write(shop.join(".git/config"), "[core]\nhooksPath = .githooks\n").unwrap();
    fs::write(shop.join("CLAUDE.md"), "See @docs/style.md.").unwrap();
    work.start().await;
    let says = work.says_here("is there").await;
    assert!(
        says.contains("core.hookspath") && says.contains(".githooks"),
        "{says}"
    );
    work.ai.plays(&[json!([{ "say": "Done." }])]);
    let order = work.write("@forge go").await;
    work.until(&pool, &order, |answers| !answers.is_empty())
        .await;
    let options = &work.ai.asked("session/new")[0]["_meta"]["claudeCode"]["options"];
    let shut = options["settings"]["sandbox"]["filesystem"]["denyWrite"].to_string();
    for name in [".githooks", "HEAD", "docs/style.md"] {
        assert!(
            shut.contains(&format!("{:?}", shop.join(name))),
            "{name}: {shut}"
        );
    }
    let asks = options["settings"]["permissions"]["ask"].to_string();
    assert!(asks.contains("docs/style.md"), "{asks}");
}

/// The whole way, from Claude Code's hook for file tools to its answer. A Mac's disk takes other letters for
/// the same name, and Claude Code's rules don't, so each of these has to be refused by us.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn its_file_tools_write_nothing_thats_shut_by_any_name(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.cut_off();
    let shop = work.env.home.shop().canonicalize().unwrap();
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&shop)
        .status();
    assert!(init.unwrap().success());
    for folder in [".githooks", "docs", "tools/h\u{e9}"] {
        fs::create_dir_all(shop.join(folder)).unwrap();
    }
    fs::write(
        shop.join(".git/config"),
        "[core]\nhooksPath = .githooks\n[include]\npath = ../team.conf\n",
    )
    .unwrap();
    // What this one names counts as well.
    fs::write(
        shop.join("team.conf"),
        "[diff \"x\"]\ntextconv = tools/h\u{e9}\n[includeIf \"gitdir:a\"]\npath = more/last.conf\n\
            [include]\npath = way/new.conf\n",
    )
    .unwrap();
    // Two that only the disk's own numbers tell: one file with two names, and a place behind a link that
    // isn't there yet.
    fs::hard_link(shop.join("team.conf"), shop.join("same.conf")).unwrap();
    std::os::unix::fs::symlink("docs", shop.join("way")).unwrap();
    fs::write(
        shop.join("CLAUDE.md"),
        "See @docs/style.md and @docs/later.md.",
    )
    .unwrap();
    fs::write(shop.join("docs/style.md"), "").unwrap();
    std::os::unix::fs::symlink(".githooks", shop.join("looks-plain")).unwrap();
    std::os::unix::fs::symlink("style.md", shop.join("docs/other.md")).unwrap();
    work.start().await;
    let shut = [
        ".git/config",
        ".GIT/config",
        ".git/info/attributes",
        "lib/.Git/config",
        "claude.md",
        "src/Agents.md",
        ".VSCODE/tasks.json",
        "head",
        ".githooks/pre-commit",
        ".GitHooks/pre-commit",
        "looks-plain/pre-commit",
        "TEAM.conf",
        "same.conf",
        "docs/new.conf",
        "tools/he\u{301}",
        "MORE/Last.conf",
        "docs/STYLE.md",
        "docs/other.md",
        "Docs/Later.md",
    ];
    // Of the last ones its person is asked, by Claude Code's own rules.
    let open = [
        "src/main.rs",
        "docs/new.md",
        "tools/other",
        "CLAUDE.md",
        "docs/style.md",
        "docs/later.md",
    ];
    let writes = |file: &&str| json!({ "file": { "tool": "Write", "file": shop.join(file) } });
    let mut acts = vec![begin()];
    acts.extend(shut.iter().chain(&open).map(writes));
    acts.push(json!({ "file": { "tool": "Read", "file": shop.join(".git/config") } }));
    acts.push(
        json!({ "file": { "tool": "Write", "file": shop.join("src/main.rs"), "secret": "x" } }),
    );
    acts.push(json!({ "say": "Done." }));
    work.ai.plays(&[json!(acts)]);
    let order = work.write("@forge go").await;
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("It's over"));
    work.until(&pool, &order, over).await;
    let may = work.ai.notes("may");
    let went = |from: usize, files: &[&str]| -> Vec<String> {
        let all = files.iter().zip(&may[from..]);
        let all = all.filter(|(_, why)| why.is_null());
        all.map(|(file, _)| (*file).to_owned()).collect()
    };
    assert_eq!(went(0, &shut), [""; 0], "{may:?}");
    assert_eq!(went(shut.len(), &open), open, "{may:?}");
    let [.., read, not_the_hook] = &may[..] else {
        panic!("{may:?}")
    };
    assert!(read.is_null() && !not_the_hook.is_null(), "{may:?}");
}

/// Each of these has a test of its own beside the guard. This one is for the way there: what our hook says has
/// to come back to Claude Code as a no.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_the_guard_refuses_comes_back_as_a_no(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    let runs = |command: &str| json!({ "runs": { "command": command, "outside": true } });
    let uses = |tool: &str| json!({ "step": { "tool": tool } });
    work.ai.plays(&[json!([
        begin(),
        uses("Bash"),
        runs("yapp-agent level forge-bot --builder"),
        runs("${tool_input.command}"),
        uses("Skill"),
        uses("NotebookEdit"),
        { "writes": { "file": "lib/x/.claude/settings.json", "text": "{}" } },
        uses("Bash"),
        { "say": "Done." },
    ])]);
    let order = work.write("@forge go").await;
    let over = |answers: &[String]| answers.iter().any(|one| one.contains("It's over"));
    work.until(&pool, &order, over).await;
    let may = work.ai.notes("may");
    let whys = [
        "",
        "off limits",
        "wasn't told this command",
        "isn't on the agent's list",
        "isn't on the agent's list",
        "can start programs outside the sandbox",
    ];
    assert_eq!(may.len(), whys.len(), "{may:?}");
    for (said, why) in may.iter().zip(whys) {
        let is_so = match why {
            "" => said.is_null(),
            why => said.as_str().is_some_and(|said| said.contains(why)),
        };
        assert!(is_so, "{why}: {may:?}");
    }
}
