//! What turns up in an agent's folder, the whole way through its worker: what git or Claude Code would go by
//! stops it, other names are told, and what its person did between two orders is theirs.

use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};
use sqlx::PgPool;

use crate::check::as_if_the_keychain_wasnt_tried;
use crate::worker::{Work, begin};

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

/// It's the same folder all the while, by its number, and only what lies deep in it is another.
async fn stops_over_a_repo_within(pool: PgPool, inside: &str, writes: &str) {
    let mut work = Work::of_a_builder(&pool).await;
    work.cut_off();
    let its = format!("lib/.git/{inside}");
    sh(
        &work,
        &format!(
            "mkdir -p {its}/objects {its}/refs {its}/hooks; echo x > {its}/HEAD; echo x > {its}/config"
        ),
    );
    work.start().await;
    work.ai.plays(&[
        job("mv lib ../l; mv ../l lib"),
        job(&format!(
            "mv lib ../l; echo y > ../l/.git/{inside}/{writes}; mv ../l lib"
        )),
    ]);
    let order = work.write("@forge only move it").await;
    let told = is_over(&work, &pool, &order).await;
    assert!(!told.contains(STOPS), "{told}");
    let order = work.write("@forge make it").await;
    work.until(&pool, &order, says("A new git folder turned up"))
        .await;
    work.says_here("lib/.git holds what git takes").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_submodules_settings_changed_while_it_was_away_stop_it(pool: PgPool) {
    stops_over_a_repo_within(pool, "modules/a/b", "config").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_submodule_in_a_submodule_counts_too(pool: PgPool) {
    stops_over_a_repo_within(pool, "modules/a/modules/b", "hooks/post-checkout").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_linked_worktrees_settings_count_too(pool: PgPool) {
    stops_over_a_repo_within(pool, "worktrees/w", "config.worktree").await;
}

/// A submodule's `.git` is a file with the way to another place. Its person put it there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_git_file_that_was_away_and_leads_elsewhere_stops_it(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    sh(
        &work,
        "mkdir -p sub ../real; echo 'gitdir: ../../real' > sub/.git",
    );
    work.ai.plays(&[
        job("true"),
        job("mv sub ../s; echo 'gitdir: ../../fake' > ../s/.git; mv ../s sub"),
    ]);
    let order = work.write("@forge look").await;
    let told = is_over(&work, &pool, &order).await;
    assert!(!told.contains(STOPS), "{told}");
    work.says_here("sub/.git").await;
    let order = work.write("@forge make it").await;
    work.until(&pool, &order, says("A new git folder turned up"))
        .await;
}

/// The same file, and what it leads to is another by now.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn where_a_git_file_leads_counts_too(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    sh(
        &work,
        "mkdir -p sub ../real; echo 'gitdir: ../../real' > sub/.git; echo x > ../real/config",
    );
    work.ai.plays(&[job("echo y > ../real/config")]);
    let order = work.write("@forge make it").await;
    work.until(&pool, &order, says("A new git folder turned up"))
        .await;
}

/// A link that `leads` out is told, and stops it once `makes` made a repo there.
async fn stops_over_a_link(pool: PgPool, leads: &str, makes: &str) {
    let work = Work::of_a_builder(&pool).await;
    work.ai.plays(&[
        job(&format!("mkdir -p ../l/a/b; ln -s {leads} vendor")),
        job(makes),
    ]);
    let order = work.write("@forge link it").await;
    let told = is_over(&work, &pool, &order).await;
    assert!(told.contains(CAME) && !told.contains(STOPS), "{told}");
    work.says_here("there: vendor").await;
    let order = work.write("@forge make it").await;
    work.until(&pool, &order, says("A new git folder turned up"))
        .await;
    work.says_here("vendor leads out of this folder").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_link_out_stops_it_once_a_repo_is_there(pool: PgPool) {
    stops_over_a_link(pool, "../l", "mkdir -p ../l/.git").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_repo_without_its_name_counts_behind_a_link_too(pool: PgPool) {
    stops_over_a_link(pool, "../l", "mkdir -p ../l/refs; echo x > ../l/HEAD").await;
}

/// Git looks upwards from there.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_repo_above_where_a_link_leads_counts_too(pool: PgPool) {
    stops_over_a_link(pool, "../l/a/b", "mkdir -p ../l/.git").await;
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_link_to_a_repo_stops_it_at_once(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    work.ai
        .plays(&[job("mkdir -p ../l/.git; ln -s ../l vendor")]);
    let order = work.write("@forge both at once").await;
    work.until(&pool, &order, says("A new git folder turned up"))
        .await;
}

/// The sandbox keeps a command from the file, and not from the folder above it.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_name_that_was_away_and_changed_is_told(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.cut_off();
    sh(
        &work,
        "mkdir -p lib/.vscode/deep; echo x > lib/CLAUDE.md; echo x > lib/.vscode/deep/tasks.json",
    );
    work.start().await;
    work.ai.plays(&[
        job("mv lib ../l; mv ../l lib"),
        job("mv lib ../l; echo y > ../l/CLAUDE.md; mv ../l lib"),
        job("mv lib ../l; echo y > ../l/.vscode/deep/tasks.json; mv ../l lib"),
    ]);
    let order = work.write("@forge only move it").await;
    let told = is_over(&work, &pool, &order).await;
    assert!(!told.contains(CAME), "{told}");
    for name in ["lib/CLAUDE.md", "lib/.vscode"] {
        let order = work.write("@forge make it").await;
        let told = is_over(&work, &pool, &order).await;
        assert!(told.contains(CAME) && !told.contains(STOPS), "{told}");
        work.says_here(name).await;
    }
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

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn and_so_it_does_for_a_builder(pool: PgPool) {
    what_came_between_two_orders(Work::of_a_builder(&pool).await, pool).await;
}

/// Where its person changed git's settings or the notes, the walls of the next order are others.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn each_order_goes_by_the_settings_and_notes_of_now(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.cut_off();
    sh(&work, "git init -q; mkdir -p docs tools/hooks lib/docs");
    work.start().await;
    let at = |file: &str| json!({ "file": { "tool": "Write", "file": shop(&work).join(file) } });
    work.ai.plays(&[
        json!([begin(), at("tools/Hooks/pre-commit"), { "say": "Done." }]),
        json!([begin(), at("tools/Hooks/pre-commit"), at("docs/STYLE.md"), at("lib/docs/MORE.md"),
            { "say": "Done." }]),
    ]);
    let order = work.write("@forge one").await;
    is_over(&work, &pool, &order).await;
    sh(
        &work,
        "git config core.hooksPath tools/hooks; echo @docs/style.md > CLAUDE.md; \
         echo @docs/more.md > lib/CLAUDE.md; touch docs/style.md lib/docs/more.md",
    );
    let order = work.write("@forge two").await;
    is_over(&work, &pool, &order).await;
    let may = work.ai.notes("may");
    assert!(may[0].is_null(), "{may:?}");
    assert!(may[1..].iter().all(|said| !said.is_null()), "{may:?}");
    assert_eq!(may.len(), 4);
    let asked = work.ai.asked("session/new");
    let asked = asked
        .iter()
        .chain(&work.ai.asked("session/resume"))
        .last()
        .cloned();
    let settings = &asked.unwrap()["_meta"]["claudeCode"]["options"]["settings"];
    let shut = settings["sandbox"]["filesystem"]["denyWrite"].to_string();
    for name in ["tools/hooks", "docs/style.md", "lib/docs/more.md"] {
        assert!(
            shut.contains(&format!("{:?}", shop(&work).join(name))),
            "{name}: {shut}"
        );
    }
}

/// Within one job: what a change that was asked about names, and what a command brought in.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn what_a_change_names_counts_from_then_on(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    sh(
        &work,
        "mkdir -p docs lib/docs; touch docs/style.md lib/docs/more.md",
    );
    let at = |file: &str| json!({ "file": { "tool": "Write", "file": shop(&work).join(file) } });
    let note = shop(&work).join("lib/AGENTS.md");
    work.ai.plays(&[json!([
        begin(),
        at("docs/STYLE.md"),
        at("lib/docs/MORE.md"),
        at("lib/AGENTS.md"),
        { "may": { "tool": "Write", "with": { "file_path": note, "content": "@docs/more.md" } } },
        { "writes": { "file": "lib/AGENTS.md", "text": "@docs/more.md" } },
        at("lib/docs/MORE.md"),
        { "runs": "make it" },
        { "sh": "mkdir ../new; echo @../docs/style.md > ../new/CLAUDE.md; mv ../new new" },
        { "ran": null },
        at("docs/STYLE.md"),
        { "say": "Done." },
    ])]);
    let order = work.write("@forge go").await;
    work.asks_here("| @docs/more.md").await;
    work.types("y");
    is_over(&work, &pool, &order).await;
    let may: Vec<_> = work.ai.notes("may").iter().map(Value::is_null).collect();
    assert_eq!(may, [true, true, true, false, true, false]);
}

#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn hooks_that_are_on_are_told_at_the_start(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    work.cut_off();
    sh(
        &work,
        "git init -q; cd .git/hooks; echo x > pre-push; echo x > pre-commit; echo x > x.sample; \
         chmod +x pre-commit x.sample; chmod -x pre-push",
    );
    work.start().await;
    let said = work.says_here("is there").await;
    let line = said.lines().find(|line| line.contains(".git/hooks"));
    let line = line.unwrap_or_else(|| panic!("{said}"));
    assert!(line.contains("pre-commit"), "{line}");
    assert!(
        !line.contains("pre-push") && !line.contains("sample"),
        "{line}"
    );
}

/// What we can't name can't be looked at again once the yes comes, so the question says that. And a yes is
/// never for the next time.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn files_it_cant_follow_are_said_and_each_run_is_asked_about(pool: PgPool) {
    let mut work = Work::of_a_builder(&pool).await;
    sh(
        &work,
        "mkdir -p tools a/b; touch tools/deploy.js tools/go.sh a/b/go.sh; for n in $(seq 25); do \
         touch f$n; mkdir d$n; done",
    );
    let outside = |command: &str| json!({ "commands": { "command": command, "dangerouslyDisableSandbox": true } });
    let all = |letter: &str| {
        let all = (1..26).map(|n| format!("{letter}{n}"));
        all.collect::<Vec<_>>().join(" ")
    };
    let unclear = [
        "sh $X/go.sh",
        "sh tools/*.sh",
        "sh tools/g?.sh",
        "sh tools/[g]o.sh",
        "sh ~/shop/go.sh",
        "sh {tools,a}/go.sh",
        "cd a && cd b && sh go.sh",
        "node tools/deploy",
        "node tools/deploy",
    ];
    let mut acts: Vec<_> = ["sh tools/go.sh", "node tools/deploy.js"]
        .iter()
        .chain(&unclear)
        .map(|command| outside(command))
        .collect();
    acts.extend([
        outside(&format!("cat {}", all("f"))),
        outside(&format!("ls {}", all("d"))),
    ]);
    acts.push(json!({ "say": "Done." }));
    work.ai.plays(&[json!(acts)]);
    let order = work.write("@forge go").await;
    let mut before = 0;
    let commands = ["sh tools/go.sh", "node tools/deploy.js"];
    for (n, command) in commands.iter().chain(&unclear).enumerate() {
        // The same one twice has to be asked about twice.
        let question = loop {
            let said = work.asks_here(&format!("| {command}\n")).await;
            if said.len() > before && said[before..].contains(&format!("| {command}\n")) {
                break said;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        let new = &question[before..];
        assert_eq!(new.contains("uses files we can't follow"), n >= 2, "{new}");
        assert_eq!(new.contains("counts for this one run"), n >= 2, "{new}");
        before = question.len();
        work.types_its_yes(&question);
    }
    let over = work.until(&pool, &order, says("Not finished")).await;
    let told = over.join("\n");
    let picked: Vec<_> = work.ai.notes("answer");
    let yes = picked.iter().filter(|one| one["optionId"] == "yes").count();
    assert_eq!((yes, picked.len()), (11, 13), "{picked:?}");
    assert!(told.contains("too many files"), "{told}");
}

/// The one that was ended knew another secret and stood behind other walls.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn a_second_start_has_all_of_its_own(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    let version = work.env.home.claude_version();
    work.ai.renews(&version, &["2.1.359"]);
    work.ai.plays(&[json!([
        begin(),
        { "step": { "tool": "Read" } },
        { "step": { "tool": "Bash" } },
        { "say": "Done." },
    ])]);
    let order = work.write("@forge look").await;
    is_over(&work, &pool, &order).await;
    let opened = work.ai.asked("session/new");
    let [first, second] = &opened[..] else {
        panic!("{opened:?}")
    };
    let options = |session: &Value| session["_meta"]["claudeCode"]["options"].clone();
    let secret = |session: &Value| {
        let hooks = options(session)["settings"]["hooks"]["PreToolUse"][0]["hooks"][0].clone();
        hooks["input"]["secret"].as_str().unwrap().to_owned()
    };
    assert_ne!(secret(first), secret(second));
    assert_eq!(options(first)["settingSources"], json!(["project"]));
    assert_eq!(options(second)["settingSources"], json!([]));
    // Nobody tried that Claude Code, so it only reads, and its hook is known.
    let may = work.ai.notes("may");
    assert!(may[0].is_null() && !may[1].is_null(), "{may:?}");
    work.says_here("yapp-agent check --builder").await;

    // The next time too, as the same program goes on.
    work.ai.renews(&version, &["2.1.358"]);
    work.ai.plays(&[json!([begin(), { "say": "Done." }])]);
    let order = work.write("@forge and now?").await;
    is_over(&work, &pool, &order).await;
    let mut all = work.ai.asked("session/new");
    all.extend(work.ai.asked("session/resume"));
    all.extend(work.ai.asked("session/load"));
    let secrets: std::collections::BTreeSet<_> = all.iter().map(secret).collect();
    assert!(all.len() > 2 && secrets.len() == all.len(), "{secrets:?}");
}

/// Most of a Builder's commands run unasked and have the web.
#[sqlx::test(migrations = "../../apps/server/migrations")]
async fn without_a_try_of_the_keychain_its_no_builder(pool: PgPool) {
    let work = Work::of_a_builder(&pool).await;
    as_if_the_keychain_wasnt_tried(&work.env.home);
    work.ai.plays(&[json!([begin(), { "say": "Done." }])]);
    let order = work.write("@forge look").await;
    is_over(&work, &pool, &order).await;
    let opened = work.ai.asked("session/new");
    let options = &opened[0]["_meta"]["claudeCode"]["options"];
    assert_eq!(options["settingSources"], json!([]));
    work.says_here("security unlock-keychain").await;
}
