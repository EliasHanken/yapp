//! What Claude Code is told for an agent at [`Level::Builder`]. It has the sandbox of every agent, and
//! works in there without asking. What its person is asked about are a new site, a command that's to
//! run outside, and the files that tell AIs what to do.
//!
//! Only for a Mac so far: elsewhere an agent reads and no more, until its walls were tried there.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use super::{
    BACKGROUND, Below, KEYS, NO_FILES, NO_FOLDERS, OUTSIDE, Places, Shut, TERMINALS, anywhere,
    text, walls,
};
use crate::abilities;
use crate::level::Level;

/// What's in the project's own `.git` and has git start a program, or look for its settings elsewhere.
/// The rest is open, or nothing could be committed.
pub const GIT_STEERS: [&str; 8] = [
    "hooks",
    "config",
    "config.worktree",
    "commondir",
    "modules",
    "worktrees",
    // Steps that wait for whoever goes on with a rebase, and some of them run a command.
    "rebase-merge",
    "rebase-apply",
];

/// Files that tell AI tools what to do. A change by the AI's file tools is asked about, and no command
/// writes them.
pub const NOTES: [&str; 4] = ["CLAUDE.md", "CLAUDE.local.md", "AGENTS.md", "GEMINI.md"];

/// Where packages come from. Each of these takes something in as well, so it's no wall for what's in
/// the project.
const PACKAGES: [&str; 15] = [
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "static.rust-lang.org",
    "proxy.golang.org",
    "sum.golang.org",
    "rubygems.org",
    "github.com",
    "codeload.github.com",
    "raw.githubusercontent.com",
    "objects.githubusercontent.com",
];

/// Where programs keep what they fetched, by their variable and its folder in [`Opens::cache`]: the
/// usual places are in the home folder, which is shut.
const CACHES: [(&str, &str); 10] = [
    ("CARGO_HOME", "cargo"),
    ("GOCACHE", "go-build"),
    ("GOMODCACHE", "go-mod"),
    ("PIP_CACHE_DIR", "pip"),
    ("UV_CACHE_DIR", "uv"),
    ("XDG_CACHE_HOME", "xdg"),
    ("YARN_CACHE_FOLDER", "yarn"),
    ("npm_config_cache", "npm"),
    ("npm_config_store_dir", "pnpm"),
    // Its person's own can't be read, and npm would stop at that.
    ("npm_config_userconfig", "npmrc"),
];

/// What's outside the folder and open to a Builder's commands.
#[derive(Debug, Clone, Copy)]
pub struct Opens<'a> {
    /// Folders with installed programs, to read.
    pub tools: &'a [PathBuf],
    /// The agent's own folder for what its programs fetch.
    pub cache: &'a Path,
    /// Whether the project has a `.git` of its own, a plain folder.
    pub git: bool,
    /// What's in the project and git goes by, by its settings ([`crate::look::goes_by`]).
    pub steers: &'a [PathBuf],
    /// Files that the notes for AIs take in as their own ([`crate::notes::taken_in`]).
    pub notes: &'a [PathBuf],
}

/// The settings of a Builder `at` these places. The hook says `secret` to be known.
pub fn builder(at: &Places<'_>, secret: &str, opens: &Opens<'_>) -> Result<Value> {
    let project = text(at.project)?;
    let shut = Shut {
        tools: abilities::kept_from(Level::Builder),
        edits: no_edits(project, opens)?,
        writes: no_writes(project, opens)?,
        secrets: anywhere(project, &KEYS),
    };
    let mut all = walls(at, &[], secret, &Below::Anywhere, shut)?;
    all["permissions"]["ask"] = json!(asks(project, opens.notes)?);
    if let Some(allow) = all["permissions"]["allow"].as_array_mut() {
        allow.push("WebSearch".into());
    }
    let cache = text(opens.cache)?;
    let tools = opens.tools.iter().map(|folder| text(folder));
    let mut reads = tools.collect::<Result<Vec<_>>>()?;
    reads.push(cache);
    let sandbox = &mut all["sandbox"];
    sandbox["autoAllowBashIfSandboxed"] = true.into();
    sandbox["allowUnsandboxedCommands"] = true.into();
    sandbox["network"] = json!({ "allowedDomains": PACKAGES, "allowLocalBinding": true,
        "allowAllUnixSockets": false });
    sandbox["filesystem"]["allowRead"] = json!(reads);
    sandbox["filesystem"]["allowWrite"] = json!([cache]);
    // Nothing of what a careful one is told holds here: a Stop ends what's in the background.
    all["env"] = CACHES
        .iter()
        .map(|(name, folder)| ((*name).to_owned(), format!("{cache}/{folder}").into()))
        .collect::<serde_json::Map<_, _>>()
        .into();
    tell_the_hook(&mut all);
    Ok(all)
}

/// Before these its person is asked, whatever else would allow them.
fn asks(project: &str, taken_in: &[PathBuf]) -> Result<Vec<String>> {
    let mut notes = anywhere(project, &NOTES);
    notes.extend(texts(taken_in)?);
    let notes = notes.iter().map(|file| format!("Edit(/{file})"));
    let outside = "Bash(dangerouslyDisableSandbox:true)".to_owned();
    Ok([outside].into_iter().chain(notes).collect())
}

fn texts(paths: &[PathBuf]) -> Result<Vec<String>> {
    let paths = paths.iter().map(|path| text(path).map(str::to_owned));
    paths.collect()
}

/// A command that's to run outside is a question by our hook too. And without its answer no file is
/// written: it's the one wall around all of `.git` for the file tools.
fn tell_the_hook(all: &mut Value) {
    let hooks = &mut all["hooks"]["PreToolUse"];
    hooks[1]["hooks"][0]["onFailure"] = "block".into();
    hooks[1]["hooks"][0]["input"]["tool"] = "${tool_name}".into();
    let command = &mut hooks[2]["hooks"][0]["input"];
    command["background"] = BACKGROUND.into();
    command["outside"] = OUTSIDE.into();
}

/// Names that are never written, but for the project's own `.git`.
fn names() -> impl Iterator<Item = &'static str> {
    let folders = NO_FOLDERS.into_iter().filter(|name| *name != ".git");
    folders.chain(NO_FILES)
}

/// Paths in the project's own `.git`, and each `.git` further down. `**/` stands for no folder, too, so
/// a star before it keeps the first one out. **Where the project has none, none can be made:** it could
/// be one with settings, a file that leads to such a one, or a link, and git would go by it. And without
/// `HEAD` beside it the project itself is none, whatever becomes of `.git`.
fn git(project: &str, has_git: bool) -> Vec<String> {
    let own = match has_git {
        true => GIT_STEERS
            .iter()
            .flat_map(|name| all_of(&format!("{project}/.git/{name}")))
            .collect(),
        false => all_of(&format!("{project}/.git")).to_vec(),
    };
    let further = all_of(&format!("{project}/*/**/.git"));
    let itself = all_of(&format!("{project}/HEAD"));
    own.into_iter().chain(further).chain(itself).collect()
}

fn all_of(path: &str) -> [String; 2] {
    [format!("{path}/**"), path.to_owned()]
}

/// For the check: let commands write in `bare`, a folder beside its project, and shut a `.git` there by
/// the same rules as in a project that has none.
pub fn and_one_without_git(all: &mut Value, bare: &Path) -> Result<()> {
    let bare = text(bare)?;
    let files = &mut all["sandbox"]["filesystem"];
    for (list, more) in [
        ("allowWrite", vec![bare.to_owned()]),
        (
            "denyWrite",
            [".git", "HEAD"]
                .iter()
                .flat_map(|name| all_of(&format!("{bare}/{name}")))
                .collect(),
        ),
    ] {
        let list = files[list].as_array_mut();
        list.context("The sandbox has such a list")?
            .extend(more.into_iter().map(Value::from));
    }
    Ok(())
}

/// Rules for file tools shut a command too, so what only a command may write in `.git` isn't here. The
/// guard refuses that ([`crate::guard::Guard::look_at_file`]).
fn no_edits(project: &str, opens: &Opens<'_>) -> Result<Vec<String>> {
    let names: Vec<_> = names().filter(|name| !NOTES.contains(name)).collect();
    let paths = anywhere(project, &names);
    let inside = NO_FOLDERS.iter().filter(|name| **name != ".git");
    let inside: Vec<_> = inside.map(|name| format!("{name}/**")).collect();
    let inside: Vec<_> = inside.iter().map(String::as_str).collect();
    let all = paths.into_iter().chain(anywhere(project, &inside));
    let steers = texts(opens.steers)?;
    let steers = steers.iter().flat_map(|path| all_of(path));
    let all = all.chain(git(project, opens.git)).chain(steers);
    Ok(all.map(|path| format!("Edit(/{path})")).collect())
}

fn no_writes(project: &str, opens: &Opens<'_>) -> Result<Vec<String>> {
    let names: Vec<_> = names().collect();
    let mut all = anywhere(project, &names);
    all.extend(git(project, opens.git));
    all.extend(texts(opens.steers)?.iter().flat_map(|path| all_of(path)));
    all.extend(texts(opens.notes)?);
    all.extend(TERMINALS.map(str::to_owned));
    Ok(all)
}

// A Mac's paths, and no agent is a Builder on Windows.
#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::super::tests::{AGENTS, SHOP, SIGN_INS, strings};
    use super::*;

    fn shop() -> Value {
        with_git(Path::new(SHOP), true)
    }

    fn with_git(project: &Path, git: bool) -> Value {
        let sign_ins = SIGN_INS.map(PathBuf::from);
        let at = Places {
            project,
            agents: Path::new(AGENTS),
            sign_ins: &sign_ins,
        };
        let opens = Opens {
            tools: &["/Users/mira/.cargo/bin".into()],
            cache: Path::new("/Users/mira/Library/Caches/yapp-agent/atlas-bot"),
            git,
            steers: &[project.join(".githooks")],
            notes: &[project.join("docs/style.md")],
        };
        builder(&at, "s3cret", &opens).unwrap()
    }

    /// Whole, so that no line goes, comes or changes unseen.
    #[test]
    fn a_builders_settings_are_written_like_this() {
        let like_this: Value = serde_json::from_str(include_str!("builder.json")).unwrap();
        let written = shop();
        let pretty = serde_json::to_string_pretty(&written).unwrap();
        assert_eq!(written, like_this, "{pretty}");
    }

    /// Whatever else a Builder opens.
    #[test]
    fn what_no_level_opens_stays_shut() {
        let all = shop();
        let permissions = &all["permissions"];
        assert_eq!(permissions["defaultMode"], "default");
        assert_eq!(permissions["disableBypassPermissionsMode"], "disable");
        assert_eq!(permissions["blockReadsOutsideWorkingDirectories"], true);
        assert_eq!(permissions["blockWritesOutsideWorkingDirectories"], true);
        for (name, is) in [
            ("crossSessionInbound", "refuse"),
            ("disableAutoMode", "disable"),
        ] {
            assert_eq!(all[name], is, "{name}");
        }
        assert_eq!(all["disableClaudeAiConnectors"], true);
        let sandbox = &all["sandbox"];
        assert_eq!(sandbox["enabled"], true);
        assert_eq!(sandbox["failIfUnavailable"], true);
        assert_eq!(sandbox["network"]["allowAllUnixSockets"], false);
        let files = &sandbox["filesystem"];
        let (reads, deny) = (strings(&files["denyRead"]), strings(&permissions["deny"]));
        assert_eq!(reads[..3], [&[AGENTS][..], &SIGN_INS[..]].concat());
        for key in KEYS {
            let (read, rule) = (
                format!("{SHOP}/**/{key}"),
                format!("Read(/{SHOP}/**/{key})"),
            );
            assert!(reads.contains(&&*read) && deny.contains(&&*rule), "{key}");
        }
        assert!(!reads.iter().any(|read| read.contains(".env")), "{reads:?}");
        // Nothing but its own folder for what it fetched is written besides the project.
        assert_eq!(strings(&files["allowWrite"]).len(), 1);
        let allow = strings(&permissions["allow"]).join(" ");
        assert!(
            !allow.contains("Bash") && !allow.contains("WebFetch"),
            "{allow}"
        );
    }

    /// What has git start a program, for commands and for the file tools. All of the rest can be
    /// written by a command, or nothing could be committed.
    #[test]
    fn of_git_only_what_steers_it_is_shut() {
        let all = shop();
        let writes = strings(&all["sandbox"]["filesystem"]["denyWrite"]);
        let edits = strings(&all["permissions"]["deny"]);
        for name in GIT_STEERS {
            let path = format!("{SHOP}/.git/{name}");
            assert!(writes.contains(&&*path), "{path}");
            assert!(edits.contains(&&*format!("Edit(/{path})")), "{path}");
        }
        assert!(writes.contains(&&*format!("{SHOP}/*/**/.git")));
        // Each of these would shut the top one too.
        for shuts in [format!("{SHOP}/.git"), format!("{SHOP}/**/.git")] {
            assert!(!writes.contains(&&*shuts), "{shuts}");
            for rule in [format!("Edit(/{shuts})"), format!("Edit(/{shuts}/**)")] {
                assert!(!edits.contains(&&*rule), "{rule}");
            }
        }
    }

    #[test]
    fn a_command_outside_is_asked_about_twice() {
        let all = shop();
        let ask = strings(&all["permissions"]["ask"]);
        assert_eq!(ask[0], "Bash(dangerouslyDisableSandbox:true)");
        let hook = &all["hooks"]["PreToolUse"][2]["hooks"][0];
        assert_eq!(hook["input"]["outside"], OUTSIDE);
        assert_eq!(hook["onFailure"], "block");
    }

    /// By the Mac's own sandbox, with the paths that we shut. Claude Code makes its rules of them in
    /// its own way, which only the check tries.
    #[cfg(target_os = "macos")]
    #[test]
    fn where_theres_no_git_a_command_cant_make_one() {
        let makes = |command: &str, has_git: bool| {
            let dir = tempfile::tempdir().unwrap();
            let shop = dir.path().canonicalize().unwrap();
            let all = with_git(&shop, has_git);
            let shut = strings(&all["sandbox"]["filesystem"]["denyWrite"]);
            let shut = shut.iter().filter(|path| !path.contains('*'));
            let shut: String = shut.map(|path| format!("(subpath {path:?})")).collect();
            let rules = format!("(version 1)(allow default)(deny file-write* {shut})");
            let mut run = std::process::Command::new("/usr/bin/sandbox-exec");
            run.args(["-p", &rules, "/bin/sh", "-c", command]);
            run.current_dir(&shop).stderr(std::process::Stdio::null());
            run.status().unwrap();
            crate::folder::top_git(&shop) != crate::folder::TopGit::Nothing
                || crate::folder::looks_like_git(&shop)
        };
        for command in [
            "echo 'gitdir: /x' > .git",
            "ln -s /x .git",
            "mkdir .git",
            "mkdir made && mv made .git",
            "mkdir .GIT",
            "mkdir made && mv made .Git",
        ] {
            assert!(!makes(command, false), "{command}");
            // Else this would say nothing.
            assert!(makes(command, true), "{command}");
        }
        // Whatever becomes of `.git`, the project itself is none.
        for command in [
            "mkdir refs && echo x > HEAD",
            "mkdir refs && echo x > head",
            "mkdir refs && ln -s refs/heads/x HEAD",
            "mkdir refs && echo x > made && mv made HEAD",
        ] {
            for has_git in [true, false] {
                assert!(!makes(command, has_git), "{command}");
            }
        }
    }
}
