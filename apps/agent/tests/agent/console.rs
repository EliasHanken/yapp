//! From the script a person starts to each step of the AI: the real program, and a made-up
//! Claude Code.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use serde_json::{Value, json};
use yapp_agent::folder::gits_below;

use crate::made_up_console::{Console, Does, Home, OURS, TOKEN, read, words};
use crate::made_up_program::makes_program;

const NOW: &str = "2.1.358";

#[test]
fn start_opens_claude_code_in_its_folder_with_our_settings() {
    let home = Home::new();
    let atlas = home.atlas();
    let out = home.terminal(atlas.start()).output().unwrap();
    assert!(out.status.success(), "{}", words(&out));
    let shop = home.shop().display().to_string();
    assert_eq!(home.claude_saw("folder").unwrap().trim_end(), shop);
    let args = home.claude_saw("args").unwrap();
    let args: Vec<&str> = args.lines().collect();
    let (servers, settings) = (atlas.servers(), atlas.settings());
    let like_this = [
        "--setting-sources",
        "project",
        "--tools",
        "Bash,Read,Edit,Write",
        "--strict-mcp-config",
        "--mcp-config",
        servers.to_str().unwrap(),
        "--settings",
        settings.to_str().unwrap(),
        "--permission-mode",
        "default",
        "--dangerously-load-development-channels",
        "server:yapp",
    ];
    assert_eq!(args, like_this);
    let allow = &read(&atlas.settings())["permissions"]["allow"];
    assert_eq!(
        *allow,
        json!([
            format!("Edit(/{shop}/**)"),
            "mcp__yapp__hello",
            "mcp__yapp__reply",
            "mcp__yapp__say",
            "mcp__yapp__read_page",
            "mcp__yapp__edit_page",
            "mcp__yapp__take_task",
            "mcp__yapp__add_picture",
            "mcp__yapp__show",
            "mcp__yapp__ask",
            "mcp__yapp__read_request",
            "mcp__yapp__read_channel",
            "mcp__yapp__add_to_answer",
            "Bash(cargo test *)"
        ])
    );
}

#[test]
fn the_console_gets_only_the_named_variables() {
    let home = Home::new();
    let atlas = home.atlas();
    let mut run = home.terminal(atlas.start());
    for (name, value) in [
        ("ANTHROPIC_API_KEY", "sk-no"),
        ("GITHUB_TOKEN", "no"),
        ("YAPP_BOT_TOKEN", "no"),
        ("LD_PRELOAD", ""),
        ("MY OWN", "no"),
        ("USER", "mira"),
        ("LOGNAME", "mira"),
        ("SHELL", "/bin/zsh"),
        ("TERM", "xterm"),
        ("LANG", "nb_NO.UTF-8"),
        ("TMPDIR", "/tmp/a b"),
        ("CLAUDE_CONFIG_DIR", "/tmp/its own"),
        ("HTTPS_PROXY", "http://p"),
    ] {
        run.env(name, value);
    }
    let out = run.output().unwrap();
    assert!(out.status.success(), "{}", words(&out));
    let env = home.claude_saw("env").unwrap();
    // The shell of the made-up one adds these by itself.
    let own = ["PWD", "SHLVL", "_", "OLDPWD"];
    let names = |env: &str| {
        let names = env.lines().filter_map(|line| line.split_once('='));
        let mut names: Vec<_> = names.map(|(name, _)| name.to_owned()).collect();
        names.retain(|name| !own.contains(&name.as_str()) && !name.starts_with("__CF"));
        names.sort();
        names
    };
    let all = [
        "CLAUDE_CONFIG_DIR",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_KEY_0",
        "GIT_CONFIG_KEY_1",
        "GIT_CONFIG_VALUE_0",
        "GIT_CONFIG_VALUE_1",
        "HOME",
        "LANG",
        "LOGNAME",
        "PATH",
        "SHELL",
        "TERM",
        "TMPDIR",
        "USER",
    ];
    assert_eq!(names(&env), all);
    assert!(env.contains("TMPDIR=/tmp/a b\n") && env.contains("CLAUDE_CONFIG_DIR=/tmp/its own\n"));

    // One that isn't set stays away, and isn't there empty.
    let out = home.terminal(atlas.start()).output().unwrap();
    assert!(out.status.success(), "{}", words(&out));
    let env = home.claude_saw("env").unwrap();
    for name in ["CLAUDE_CONFIG_DIR", "LANG", "LOGNAME", "TMPDIR", "USER"] {
        assert!(!names(&env).contains(&name.to_owned()), "{env}");
    }
}

#[test]
fn the_secret_is_new_each_start_and_in_no_argument() {
    let home = Home::new();
    let atlas = home.atlas();
    let mut secrets = Vec::new();
    for _ in 0..3 {
        let out = home.terminal(atlas.start()).output().unwrap();
        assert!(out.status.success(), "{}", words(&out));
        let secret = fs::read_to_string(atlas.secret()).unwrap();
        assert_eq!(secret.len(), 64);
        let hook = &read(&atlas.settings())["hooks"]["PreToolUse"][0]["hooks"][0];
        assert_eq!(hook["input"]["secret"], secret.as_str());
        let seen = [
            home.claude_saw("args").unwrap(),
            home.claude_saw("env").unwrap(),
            fs::read_to_string(atlas.start()).unwrap(),
            fs::read_to_string(atlas.servers()).unwrap(),
            words(&out),
        ];
        for seen in seen {
            assert!(!seen.contains(&secret) && !seen.contains(TOKEN), "{seen}");
        }
        assert!(!read(&atlas.settings()).to_string().contains(TOKEN));
        secrets.push(secret);
    }
    secrets.sort();
    secrets.dedup();
    assert_eq!(secrets.len(), 3);
    for file in [
        atlas.secret(),
        atlas.settings(),
        atlas.servers(),
        atlas.token(),
        atlas.config(),
    ] {
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", file.display());
    }
}

/// Everything setup refused is refused again, as it can have changed since.
#[test]
fn what_turned_up_since_stops_the_start() {
    let refused = |change: &dyn Fn(&Home), why: &str| {
        let home = Home::new();
        let atlas = home.atlas();
        change(&home);
        let out = home.terminal(atlas.start()).output().unwrap();
        assert!(
            !out.status.success() && words(&out).contains(why),
            "{why}: {}",
            words(&out)
        );
        assert_eq!(home.claude_saw("args"), None, "{why}");
    };
    refused(
        &|home| {
            fs::create_dir(home.shop().join(".claude")).unwrap();
            fs::write(home.shop().join(".claude/settings.json"), "{}").unwrap();
        },
        "settings of its own",
    );
    let open = |file: std::path::PathBuf| {
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    };
    refused(&|home| open(home.atlas().token()), "can be read by others");
    refused(
        &|home| open(home.atlas().path().to_owned()),
        "open to others",
    );
    refused(
        &|home| fs::remove_file(home.atlas().token()).unwrap(),
        "can't read",
    );
    refused(
        &|home| fs::write(home.shop().join(".git"), "gitdir: x").unwrap(),
        "linked worktree",
    );
    refused(
        &|home| {
            let file = home.atlas().config();
            let config = fs::read_to_string(&file).unwrap();
            fs::write(file, config.replace("cargo test *", "* x")).unwrap();
        },
        "can't be on the list",
    );
    refused(&|home| fs::remove_dir(home.shop()).unwrap(), "");
    refused(
        &|home| fs::create_dir_all(home.shop().join(".claude/skills/x")).unwrap(),
        ".claude/skills",
    );
    refused(
        &|home| {
            fs::create_dir(home.shop().join(".git")).unwrap();
            fs::write(home.shop().join(".git/commondir"), "../plant").unwrap();
        },
        "commondir",
    );
    refused(
        &|home| {
            fs::create_dir(home.shop().join("lib")).unwrap();
            fs::write(home.shop().join("lib/.git"), "gitdir: ../plant").unwrap();
        },
        "lib/.git",
    );
    // `claude` on the PATH led somewhere else when it was set up.
    refused(
        &|home| {
            let theirs = home.shop().join("claude");
            fs::rename(home.path.join("bin/claude"), &theirs).unwrap();
            std::os::unix::fs::symlink(&theirs, home.path.join("bin/claude")).unwrap();
        },
        "claude lies in the agent's folder",
    );
}

/// Asking `claude` for its version starts it, with no sandbox around it. So each place is looked at
/// before that, by all that ask, and for the folders of all agents: any of them could write there.
#[test]
fn nothing_of_the_folders_runs_before_its_place_is_looked_at() {
    for n in 0..16 {
        let (by_a_link, of_another) = (n % 2 == 0, n / 2 % 2 == 0);
        let how = ["ask me", "auto", "setup", "check"][n / 4];
        let home = Home::new();
        let atlas = home.atlas();
        let (_, forges) = home.forge();
        home.was_checked(NOW);
        let folder = if of_another { forges } else { home.shop() };
        let path = home.plant(&folder, by_a_link);
        let mut run = match how {
            "ask me" | "auto" => home.terminal(atlas.start()),
            _ => home.terminal(OURS),
        };
        match how {
            "auto" => drop(run.arg("--auto")),
            "setup" => drop(run.args(["setup", "--folder"]).arg(home.shop())),
            "check" => drop(run.arg("check")),
            _ => {}
        }
        let out = run.env("PATH", path).output().unwrap();
        let said = words(&out);
        let case = format!("{how}, link {by_a_link}, another's {of_another}: {said}");
        assert!(!home.planted_ran(), "{case}");
        assert!(!out.status.success(), "{case}");
        assert!(said.contains("in the agent's folder"), "{case}");
        if of_another {
            let whose = format!("One of your agents works in {}", folder.display());
            assert!(said.contains(&whose), "{case}");
        }
    }
}

/// Nobody can tell where it works, so nothing starts. But they hear which one, and what to do.
#[test]
fn an_agent_with_a_broken_file_is_named_and_can_be_deleted() {
    let home = Home::new();
    let atlas = home.atlas();
    let (forge, _) = home.forge();
    fs::write(forge.config(), "folder = ").unwrap();
    let mut setup = home.terminal(OURS);
    setup.args(["setup", "--folder"]).arg(home.shop());
    let mut check = home.terminal(OURS);
    check.arg("check");
    for out in [
        home.prepare(&atlas),
        setup.output().unwrap(),
        check.output().unwrap(),
    ] {
        let said = words(&out);
        assert!(!out.status.success(), "{said}");
        let delete = format!("delete {}", forge.path().display());
        assert!(
            said.contains(&delete) && said.contains("agent.toml"),
            "{said}"
        );
    }
    fs::remove_dir_all(forge.path()).unwrap();
    let out = home.prepare(&atlas);
    assert!(out.status.success(), "{}", words(&out));
}

/// It's no console yet, but it's the same program.
#[test]
fn asked_for_its_version_claude_gets_the_named_variables_alone() {
    let home = Home::new();
    let claude = home.path.join("bin/claude");
    let script = "#!/bin/sh\nenv > \"$(dirname \"$0\")/env\"\necho 1.0.0\n";
    makes_program(&claude, script);
    let mut run = home.terminal(OURS);
    run.env("GITHUB_TOKEN", "not for it").arg("check");
    let said = words(&run.output().unwrap());
    let env = home.claude_saw("env").expect(&said);
    assert!(env.contains("HOME=") && env.contains("PATH="), "{env}");
    assert!(!env.contains("GITHUB_TOKEN"), "{env}");
}

/// Only there can a command make one that no wall stops.
#[test]
fn a_start_names_what_came_since_the_last_one_on_linux() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let home = Home::new();
    let atlas = home.atlas();
    let first = words(&home.prepare(&atlas));
    assert!(!first.contains("New in the agent's folder"), "{first}");
    fs::create_dir_all(home.shop().join("fresh/.git")).unwrap();
    let second = words(&home.prepare(&atlas));
    assert!(second.contains("New in the agent's folder") && second.contains("fresh/.git"));
}

/// What the AI writes into its folder isn't what the person's Claude Code starts by name.
#[test]
fn a_terminal_with_the_project_on_its_path_starts_nothing() {
    let home = Home::new();
    let atlas = home.atlas();
    let shop = home.shop().display().to_string();
    for (more, why) in [
        (format!("{shop}/node_modules/.bin"), "node_modules/.bin"),
        ("bin".to_owned(), "bin"),
        (String::new(), "an empty entry"),
    ] {
        let mut run = home.terminal(atlas.start());
        run.env("PATH", format!("/usr/bin:/bin:{more}"));
        let out = run.output().unwrap();
        let said = words(&out);
        assert!(!out.status.success(), "{more}: {said}");
        assert!(said.contains("PATH") && said.contains(why), "{said}");
        assert_eq!(home.claude_saw("args"), None, "{more}");
    }
}

/// Git itself reads them, so they hold for every `git` that's started from the console.
#[test]
fn git_starts_no_program_of_the_folders() {
    let home = Home::new();
    let atlas = home.atlas();
    let out = home.terminal(atlas.start()).output().unwrap();
    assert!(out.status.success(), "{}", words(&out));
    let env = home.claude_saw("env").unwrap();
    let says = |name: &str| {
        let mut git = std::process::Command::new("git");
        let git = git.envs(git_vars(&env)).current_dir(home.shop());
        let out = git.args(["config", "--get", name]).output().unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    assert_eq!(says("core.fsmonitor"), "false");
    assert_eq!(says("safe.bareRepository"), "explicit");
}

fn git_vars(env: &str) -> Vec<(&str, &str)> {
    let lines = env.lines().filter_map(|line| line.split_once('='));
    lines.filter(|(name, _)| name.starts_with("GIT_")).collect()
}

/// `/cd` in the console.
#[test]
fn a_console_that_moved_away_does_nothing() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    console.step("Read", "default").unwrap();
    console.folder = home.path.join("agents");
    let refused = console.step("Read", "default").unwrap_err();
    assert!(refused.contains("This agent works in"), "{refused}");
    console.folder = home.shop();
    console.step("Read", "default").unwrap();
}

/// By the list from the start, which a `yapp-agent` that's started again goes by as well.
#[test]
fn a_git_folder_that_turned_up_ends_it_also_after_a_restart() {
    let home = Home::new();
    let atlas = home.atlas();
    let old = home.shop().join("vendor/old/.git");
    fs::create_dir_all(&old).unwrap();
    assert!(home.prepare(&atlas).status.success());
    let kept = read(&atlas.gits());
    match cfg!(target_os = "macos") {
        // There the sandbox keeps commands from making one.
        true => assert_eq!(kept, Value::Null),
        false => assert_eq!(kept["found"][0]["path"], json!(old)),
    }
    let gits = gits_below(&home.shop(), None).unwrap();
    fs::write(atlas.gits(), serde_json::to_string(&gits).unwrap()).unwrap();
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    console.step("Bash", "default").unwrap();
    fs::create_dir_all(home.shop().join("docs/.git")).unwrap();
    let refused = console.step("Read", "default").unwrap_err();
    assert!(refused.contains("docs/.git is new"), "{refused}");
    drop(console);
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    let refused = console.step("Read", "default").unwrap_err();
    assert!(refused.contains("docs/.git is new"), "{refused}");
    drop(console);
    // Without the list nobody can tell.
    fs::remove_file(atlas.gits()).unwrap();
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    let refused = console.step("Read", "default").unwrap_err();
    assert!(refused.contains("wasn't started right"), "{refused}");
}

/// A console with walls: press Shift+Tab, and it refuses to work.
#[test]
fn a_step_goes_on_only_in_the_mode_that_asks() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    console.step("Bash", "default").unwrap();
    for mode in [
        "acceptEdits",
        "plan",
        "auto",
        "dontAsk",
        "bypassPermissions",
    ] {
        let refused = console.step("Bash", mode).unwrap_err();
        assert!(refused.contains("Shift+Tab"), "{refused}");
    }
    console.step("Write", "default").unwrap();
    for tool in [
        "Agent",
        "WebFetch",
        "mcp__claude-artifacts__publish",
        "mcp__yapp__hook",
    ] {
        console.step(tool, "default").unwrap_err();
    }
}

#[test]
fn the_ai_learns_nothing_from_the_hooks_tool() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let secret = fs::read_to_string(atlas.secret()).unwrap();
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    let guessed =
        json!({ "secret": "guessed", "event": "PreToolUse", "tool": "Bash", "mode": "default" });
    for arguments in [Value::Null, json!({}), guessed] {
        let answer = console.call_the_hook(&arguments);
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        assert!(!answer.to_string().contains(&secret));
    }
    console.step("Read", "default").unwrap();
}

#[test]
fn without_an_answer_from_us_nothing_runs() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    console.step("Read", "default").unwrap();
    console.lose_the_server();
    assert_eq!(
        console.step("Read", "default").unwrap_err(),
        "the hook failed"
    );
}

#[test]
fn a_console_that_wasnt_started_right_does_nothing() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let elsewhere = home.path.join("agents");
    let refused = |folder: &std::path::Path, version: &str, why: &str| {
        let mut console = Console::open(&home, &atlas, folder, version);
        let said = console.step("Read", "default").unwrap_err();
        assert!(said.contains(why), "{said}");
    };
    refused(&elsewhere, NOW, "This agent works in");
    refused(&home.shop(), "2.1.340", "2.1.341");
    refused(&home.shop(), "", "didn't say its version");
    // Settings from the start before: the secret isn't that one any more.
    let old = fs::read_to_string(atlas.settings()).unwrap();
    assert!(home.prepare(&atlas).status.success());
    fs::write(atlas.settings(), old).unwrap();
    refused(&home.shop(), NOW, "the hook failed");
}

#[test]
fn a_second_console_of_the_same_agent_doesnt_start() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let mut first = Console::open(&home, &atlas, &home.shop(), NOW);
    first.step("Read", "default").unwrap();
    let out = home.terminal(atlas.start()).output().unwrap();
    assert!(
        !out.status.success() && words(&out).contains("open already"),
        "{}",
        words(&out)
    );
    assert_eq!(home.claude_saw("args"), None);
    let mut second = Console::open(&home, &atlas, &home.shop(), NOW);
    assert!(
        second
            .step("Read", "default")
            .unwrap_err()
            .contains("open already")
    );
    first.step("Read", "default").unwrap();
    drop((first, second));
    assert!(home.prepare(&atlas).status.success());
}

/// Without a way to YAPP it opens all the same, and says that it won't hear anybody.
#[test]
fn the_start_says_when_yapp_isnt_there() {
    let home = Home::new();
    let atlas = home.atlas();
    let out = home.terminal(atlas.start()).output().unwrap();
    assert!(out.status.success());
    let said = words(&out);
    assert!(
        said.contains("YAPP can't be reached right now, at http://127.0.0.1:9"),
        "{said}"
    );
    assert!(home.claude_saw("args").is_some());
}

/// Whoever starts it by hand sits there, so a Stop from before is over.
#[test]
fn a_new_start_ends_a_stop() {
    let home = Home::new();
    let atlas = home.atlas();
    home.prepare(&atlas);
    let shop = home.shop();
    fs::write(atlas.stopped(), "").unwrap();
    let mut console = Console::open(&home, &atlas, &shop, "2.1.358");
    let why = console.step("Read", "default").unwrap_err();
    assert!(why.contains("stopped you from YAPP"), "{why}");
    drop(console);
    assert!(home.prepare(&atlas).status.success());
    let mut console = Console::open(&home, &atlas, &shop, "2.1.358");
    console.step("Read", "default").unwrap();
}

/// Claude Code started us again, maybe in the middle of a job from YAPP, and YAPP isn't there: a
/// Stop couldn't come through.
#[test]
fn after_a_restart_no_step_goes_on_before_yapp_is_there() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let shop = home.shop();
    let mut console = Console::open(&home, &atlas, &shop, NOW);
    console.step("Read", "default").unwrap();
    drop(console);
    let mut console = Console::open(&home, &atlas, &shop, NOW);
    let why = console.step("Read", "default").unwrap_err();
    assert!(
        why.contains("started again") && why.contains("close this console"),
        "{why}"
    );
    drop(console);
    // Whoever starts it by hand sits there.
    assert!(home.prepare(&atlas).status.success());
    let mut console = Console::open(&home, &atlas, &shop, NOW);
    console.step("Read", "default").unwrap();
}

#[test]
fn only_the_word_at_the_computer_starts_auto() {
    let home = Home::new();
    let atlas = home.atlas();
    // Without a check, with one of another Claude Code, and with an older one.
    let auto = |home: &Home| {
        let out = home.start_auto(&atlas);
        (out.status.success(), words(&out))
    };
    let (started, said) = auto(&home);
    assert!(!started && said.contains("yapp-agent check"), "{said}");
    home.was_checked("2.1.357");
    assert!(!auto(&home).0);
    home.was_checked("2.1.344");
    home.claude_is("2.1.344 (Claude Code)");
    assert!(auto(&home).1.contains("2.1.345"));
    home.claude_is("2.1.358 (Claude Code)");
    for wrong in [
        vec!["auto"],
        vec!["--auto", "--auto"],
        vec!["--permission-mode", "auto"],
    ] {
        let out = home.terminal(atlas.start()).args(&wrong).output().unwrap();
        assert!(!out.status.success(), "{wrong:?}");
    }
    assert_eq!(home.claude_saw("args"), None);
    assert!(!atlas.auto().exists() && !atlas.settings().exists());

    let out = home.prepare_auto(&atlas);
    assert!(out.status.success(), "{}", words(&out));
    let args = home.claude_saw("args").unwrap();
    assert!(args.contains("--permission-mode\nauto\n"), "{args}");
    let in_auto = read(&atlas.settings());
    assert_eq!(in_auto["permissions"]["defaultMode"], "auto");
    // The next one without the word is an ordinary one again.
    fs::write(atlas.asks(), "").unwrap();
    let out = home.terminal(atlas.start()).output().unwrap();
    assert!(out.status.success(), "{}", words(&out));
    assert!(!atlas.auto().exists() && !atlas.asks().exists());
    assert_eq!(read(&atlas.settings())["disableAutoMode"], "disable");
}

#[test]
fn ask_me_asks_in_an_auto_console_too() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare_auto(&atlas).status.success());
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    assert_eq!(console.runs("rm -r old", "auto"), Does::GoesOn);
    assert!(matches!(
        console.runs("ls", "acceptEdits"),
        Does::Refuses(_)
    ));
    // Said meanwhile, and kept: Claude Code started us again.
    drop(console);
    fs::write(atlas.asks(), "").unwrap();
    fs::remove_file(atlas.read_up_to()).unwrap();
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    for mode in ["auto", "default"] {
        assert_eq!(console.runs("rm -r old", mode), Does::Asks);
        assert_eq!(console.runs("cargo test; rm -r old", mode), Does::Asks);
        assert_eq!(console.runs("cargo test --lib", mode), Does::GoesOn);
    }
    for back in [json!(true), json!("true")] {
        console.background = back;
        assert!(matches!(
            console.runs("cargo test", "auto"),
            Does::Refuses(_)
        ));
    }
    // Another Claude Code than the one whose walls were tried.
    drop(console);
    fs::remove_file(atlas.read_up_to()).unwrap();
    let mut console = Console::open(&home, &atlas, &home.shop(), "2.1.359");
    assert_eq!(console.hello["capabilities"], json!({ "tools": {} }));
    assert!(matches!(console.runs("ls", "auto"), Does::Refuses(_)));
}

#[test]
fn in_auto_a_folder_goes_only_after_a_question() {
    let home = Home::new();
    let atlas = home.atlas();
    fs::create_dir_all(home.shop().join("photos")).unwrap();
    fs::create_dir_all(home.shop().join("node_modules")).unwrap();
    // A disk may keep whole seconds.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert!(home.prepare_auto(&atlas).status.success());
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::create_dir_all(home.shop().join("try/deep")).unwrap();
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    assert_eq!(console.runs("rm -rf photos", "auto"), Does::Asks);
    assert_eq!(console.runs("ls; rm -r photos", "auto"), Does::Asks);
    for goes_on in ["rm -rf node_modules", "rm -rf try", "rm README.md", "ls"] {
        assert_eq!(console.runs(goes_on, "auto"), Does::GoesOn, "{goes_on}");
    }
}

/// Claude Code asks before these in a console started in "Ask me", and in Auto it doesn't.
#[test]
fn ask_me_asks_about_files_in_an_auto_console_too() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare_auto(&atlas).status.success());
    let steers = [
        ".cargo/config.toml",
        ".envrc",
        ".pre-commit-config.yaml",
        "sub/.zshrc",
    ];
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    assert_eq!(console.writes("Write", ".envrc"), Does::GoesOn);
    drop(console);
    fs::write(atlas.asks(), "").unwrap();
    fs::remove_file(atlas.read_up_to()).unwrap();
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    for tool in ["Edit", "Write"] {
        for file in steers {
            assert_eq!(console.writes(tool, file), Does::Asks, "{tool} {file}");
        }
        assert_eq!(console.writes(tool, "README.md"), Does::GoesOn);
    }
    assert_eq!(console.writes("Read", ".cargo/config.toml"), Does::GoesOn);
    // Without an answer from us nothing is written.
    let settings = read(&atlas.settings());
    for hook in [1, 2] {
        let hook = &settings["hooks"]["PreToolUse"][hook]["hooks"][0];
        assert_eq!(hook["onFailure"], "block");
    }
}

/// Where Claude Code asks by itself, it does so without us, and we never hear the command.
#[test]
fn an_ordinary_console_tells_us_no_command() {
    let home = Home::new();
    let atlas = home.atlas();
    assert!(home.prepare(&atlas).status.success());
    let settings = read(&atlas.settings()).to_string();
    assert!(!settings.contains("tool_input.command"));
    let mut console = Console::open(&home, &atlas, &home.shop(), NOW);
    assert_eq!(console.runs("rm -r old", "default"), Does::GoesOn);
    console.background = json!(true);
    assert!(matches!(console.runs("ls", "default"), Does::Refuses(_)));
}
