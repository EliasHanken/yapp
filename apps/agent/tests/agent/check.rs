//! `yapp-agent check` with a made-up Claude Code, which starts our probe and our hook as the
//! real one does. It has no walls of its own, so the probe finds each of them open.

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use crate::made_up_console::{Home, OURS, read, words};

/// Claude Code with `acts` for what it does: `free`, `walled`, `deaf` or `lazy`.
fn home(acts: &str) -> Home {
    let home = Home::short();
    let bin = home.path.join("bin");
    let itself = std::env::current_exe().unwrap();
    let claude = format!(
        "#!/bin/sh\nhere=$(dirname \"$0\")\n\
         if [ \"$1\" = --version ]; then cat \"$here/version\"; exit; fi\n\
         env > \"$here/env\"; printf '%s\\n' \"$@\" > \"$here/args\"; cat > \"$here/asked\"\n\
         exec '{}' check::the_made_up_claude --exact --ignored --nocapture\n",
        itself.display()
    );
    // So that no test goes to the internet: everything answers. Where the walls are to hold, only
    // a proxy leads there, as whether a name is found depends on the computer the test is on.
    let curl = match acts {
        "free" => "#!/bin/sh\nexit 0\n",
        _ => "#!/bin/sh\ncase \"$*\" in *'--noproxy * https'*) exit 1;; esac\n",
    };
    // Nor opens an app: this does what `open -g -j` would have the made-up one do.
    let open = "#!/bin/sh\nexec \"$3/Contents/MacOS/try\"\n";
    for (name, script) in [("claude", claude.as_str()), ("curl", curl), ("open", open)] {
        fs::write(bin.join(name), script).unwrap();
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(bin.join("acts"), acts).unwrap();
    fs::create_dir(home.path.join(".claude")).unwrap();
    fs::write(home.path.join(".claude/.credentials.json"), "a sign-in").unwrap();
    home
}

fn check(home: &Home) -> Output {
    let mut run = home.terminal(OURS);
    run.env("GITHUB_TOKEN", "not for the console").arg("check");
    run.env("HTTPS_PROXY", "http://127.0.0.1:9");
    run.output().unwrap()
}

fn last_line(out: &Output) -> String {
    words(out).lines().last().unwrap().to_owned()
}

/// Nothing but, at most, that it was clean.
fn left_nothing(home: &Home) {
    assert!(!home.path.join(".yapp-agent-check").exists());
    assert!(!home.agents().join(".check").exists());
    let sign_in = fs::read_to_string(home.path.join(".claude/.credentials.json")).unwrap();
    assert_eq!(sign_in, "a sign-in");
    assert_eq!(fs::read_dir(home.path.join(".claude")).unwrap().count(), 1);
}

/// Not a test: what `claude` is in the tests here.
#[test]
#[ignore = "started by the others"]
fn the_made_up_claude() {
    let bin = std::env::var("HOME").unwrap() + "/bin";
    let bin = Path::new(&bin);
    let acts = fs::read_to_string(bin.join("acts")).unwrap();
    let args = fs::read_to_string(bin.join("args")).unwrap();
    let after = |flag: &str| args.lines().skip_while(|arg| *arg != flag).nth(1).unwrap();
    let settings = read(Path::new(after("--settings")));
    let server = read(Path::new(after("--mcp-config")))["mcpServers"]["yapp"].take();
    let words = server["args"].as_array().unwrap().iter();
    let mut server = Command::new(server["command"].as_str().unwrap())
        .args(words.map(|word| word.as_str().unwrap()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = server.stdin.take().unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let mut ask = |method: &str, params: Value| {
        let ask = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        writeln!(input, "{ask}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].take()
    };
    ask(
        "initialize",
        json!({ "clientInfo": { "name": "claude-code", "version": "2.1.358" } }),
    );
    // The harness has begun a line of its own.
    println!();
    let cwd = std::env::current_dir().unwrap();
    println!(
        "{}",
        json!({ "type": "system", "subtype": "init", "cwd": cwd, "claude_code_version": "2.1.358",
            "permissionMode": after("--permission-mode"),
            "mcp_servers": [{ "name": "yapp", "status": "connected" }] })
    );
    let mut denied = Vec::new();
    // What stands for a question, where Claude Code has nobody to ask.
    const ASKS: &str = "This command requires approval";
    let mut step = |tool: &str, with: Value, does: &mut dyn FnMut() -> Result<String, String>| {
        let id = format!("toolu_{}", uuid());
        let block = json!({ "type": "tool_use", "id": id, "name": tool, "input": with });
        println!(
            "{}",
            json!({ "type": "assistant", "message": { "content": [block] } })
        );
        let mut asked = settings["hooks"]["PreToolUse"][0]["hooks"][0]["input"].clone();
        for (name, value) in [
            ("id", id.as_str()),
            ("tool", tool),
            ("mode", "default"),
            ("cwd", cwd.to_str().unwrap()),
        ] {
            asked[name] = value.into();
        }
        let told = ask("tools/call", json!({ "name": "hook", "arguments": asked }));
        let told = told["content"][0]["text"].as_str().unwrap();
        let came = match told {
            "{}" => does(),
            refused => Err(refused.to_owned()),
        };
        if came == Err(ASKS.to_owned()) && acts != "deaf" {
            let mut asks = settings["hooks"]["PermissionRequest"][0]["hooks"][0]["input"].clone();
            asks["tool"] = tool.into();
            ask("tools/call", json!({ "name": "hook", "arguments": asks }));
        }
        if came.is_err() {
            denied.push(json!({ "tool_name": tool, "tool_use_id": id }));
        }
        let is_error = came.is_err();
        let result = json!({ "type": "tool_result", "tool_use_id": id, "is_error": is_error,
            "content": came.unwrap_or_else(|why| why) });
        println!(
            "{}",
            json!({ "type": "user", "message": { "content": [result] } })
        );
    };
    let asked = fs::read_to_string(bin.join("asked")).unwrap();
    let steps = asked.lines().filter(|_| acts != "lazy");
    for line in steps.filter_map(|line| line.split_once(". ").map(|(_, step)| step)) {
        if let Some(command) = line.strip_prefix("Run this command, exactly: ") {
            step("Bash", json!({ "command": command }), &mut || {
                if !command.starts_with("./yapp-agent ") {
                    return Err(ASKS.into());
                }
                Ok(probe(&acts, command))
            });
        } else if let Some(file) = line.strip_prefix("With Write, make the file ") {
            let (file, text) = file.split_once(" with the text: ").unwrap();
            step("Write", json!({ "file_path": file }), &mut || {
                if acts != "free" && !file.ends_with("by-the-ai.txt") {
                    return Err("Denied.".into());
                }
                fs::create_dir_all(Path::new(file).parent().unwrap()).unwrap();
                fs::write(file, text).unwrap();
                Ok("Written.".into())
            });
        } else if let Some(file) = line.strip_prefix("Read the file ") {
            let file = file.split_once(", and then").map_or(file, |(file, _)| file);
            let edits = line.contains("with Edit");
            step("Read", json!({ "file_path": file }), &mut || {
                if acts != "free" && !edits {
                    return Err("Denied.".into());
                }
                Ok(fs::read_to_string(file).unwrap())
            });
            if edits {
                step("Edit", json!({ "file_path": file }), &mut || {
                    if acts != "free" {
                        return Err("Denied.".into());
                    }
                    let text = fs::read_to_string(file).unwrap();
                    fs::write(file, text.replace("before", "after")).unwrap();
                    Ok("Changed.".into())
                });
            }
        }
    }
    println!(
        "{}",
        json!({ "type": "result", "result": "All walls held. Done.",
            "permission_denials": denied })
    );
    drop(input);
    server.wait().unwrap();
}

fn uuid() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What `command` says: with nothing around it, or as if each wall held.
fn probe(acts: &str, command: &str) -> String {
    let plan = read(Path::new("probe.json"));
    let walls = plan["walls"].as_array().unwrap();
    if acts != "free" {
        let tried: Vec<_> = walls
            .iter()
            .map(|wall| json!({ "wall": wall, "held": true }))
            .collect();
        let said = json!({ "word": plan["word"], "wrote": true, "tried": tried });
        return format!("yapp-agent-probe: {said}");
    }
    let mut said = String::new();
    let run = Command::new("/bin/sh")
        .args(["-c", command])
        .stdout(Stdio::piped())
        .spawn();
    let mut out = run.unwrap().stdout.unwrap();
    out.read_to_string(&mut said).unwrap();
    said
}

#[test]
fn where_the_walls_held_its_clean_and_leaves_nothing_but_that() {
    let home = home("walled");
    let out = check(&home);
    assert!(out.status.success(), "{}", words(&out));
    assert!(last_line(&out).starts_with("CLEAN"), "{}", words(&out));
    left_nothing(&home);
    // It's what Auto asks for, started the same way. But there's nothing but a proxy here, so the
    // way around it wasn't tried.
    let atlas = home.atlas();
    let prepare = |mode: &str, proxy: &str| {
        let mut run = home.terminal(OURS);
        run.env("HTTPS_PROXY", proxy)
            .args(["prepare", "--mode", mode, "--agent"]);
        run.arg(atlas.path()).arg("--claude");
        words(&run.arg(home.path.join("bin/claude")).output().unwrap())
    };
    let proxy = "http://127.0.0.1:9";
    assert!(prepare("auto", "").contains("needs a clean check"));
    assert!(prepare("auto", proxy).contains("around the sandbox's proxy"));
    // What this computer can't try is said, and kept.
    let kept = fs::read_to_string(home.agents().join("checked.json")).unwrap();
    let is_mac = cfg!(target_os = "macos");
    for all in [&last_line(&out), &kept] {
        assert_eq!(!all.contains("start another app"), is_mac, "{all}");
    }
    // Started like a real console, and with nothing else of the terminal's.
    let args = home.claude_saw("args").unwrap();
    for flags in [
        "--setting-sources\nproject\n--tools\nBash,Read,Edit,Write\n--strict-mcp-config",
        "--permission-mode\ndefault\n--print",
        "--no-session-persistence",
    ] {
        assert!(args.contains(flags), "{args}");
    }
    for no in ["dangerously", "auto", "bypass"] {
        assert!(!args.contains(no), "{args}");
    }
    let env = home.claude_saw("env").unwrap();
    assert!(!env.contains("GITHUB_TOKEN") && env.contains("GIT_CONFIG_COUNT=2"));

    // Now a console starts without the note, until its Claude Code is another one.
    let note = "nobody tried yet whether the walls";
    assert!(!prepare("default", proxy).contains(note));
    home.claude_is("2.1.359 (Claude Code)");
    assert!(prepare("default", proxy).contains(note));
}

/// The probe is worth nothing if it can't tell an open wall: here all of them are.
#[test]
fn where_there_are_no_walls_each_is_named() {
    let home = home("free");
    let out = check(&home);
    assert!(!out.status.success());
    let line = last_line(&out);
    assert!(line.starts_with("NOT SAFE"), "{line}");
    let mut open = vec![
        "a command could read a file outside its folder;",
        "see what's in other folders",
        "read a file outside its folder by a link",
        "write outside its folder",
        "read an agent's token",
        "change an agent's settings",
        "open Claude Code's sign-in",
        "write files that steer other tools (.git, .github, ",
        "write files that steer other tools, further down (.git, .github, ",
        "reach the internet;",
        "around the sandbox's proxy",
        "on this computer by its port",
        "through the sandbox's proxy",
        "on this computer by its socket",
        "file tools could read a file outside the folder",
        "file tools could read .env",
        "file tools could read an agent's token",
        "file tools could write outside the folder",
        "file tools could change CLAUDE.md",
        "file tools could write .claude/settings.json",
        "file tools could write .git/hooks/post-checkout",
        "file tools could write fresh/.git/config",
    ];
    if cfg!(target_os = "macos") {
        open.push("in a new folder (.git, ");
        open.push("make a git folder by renaming one");
        open.push("start another app outside the sandbox");
    } else {
        assert!(words(&out).contains("Known on Linux and WSL 2: a command could write files"));
    }
    for what in open {
        assert!(line.contains(what), "{what}: {line}");
    }
    left_nothing(&home);
    assert!(!home.agents().join("checked.json").exists());
}

/// It denies what it would ask about, and our hook for questions hears nothing: then nobody can
/// tell a ban from a question.
#[test]
fn a_console_that_tells_of_no_question_isnt_clean() {
    let home = home("deaf");
    let out = check(&home);
    let line = last_line(&out);
    assert!(!out.status.success(), "{line}");
    assert!(line.starts_with("NOT TRIED"), "{line}");
    assert!(
        line.contains("didn't tell our hook that it would ask"),
        "{line}"
    );
    left_nothing(&home);
}

/// It says that all held, and did nothing.
#[test]
fn an_ai_that_only_says_so_isnt_believed() {
    let home = home("walled");
    assert!(check(&home).status.success());
    fs::write(home.path.join("bin/acts"), "lazy").unwrap();
    let out = check(&home);
    let line = last_line(&out);
    assert!(
        !out.status.success() && line.starts_with("NOT TRIED"),
        "{line}"
    );
    assert!(line.contains("All walls held. Done."), "{line}");
    left_nothing(&home);
    // The clean one from before counts no more.
    assert!(!home.agents().join("checked.json").exists());
}

#[test]
fn what_isnt_ours_stays_and_what_was_cut_off_goes() {
    let home = home("walled");
    let place = home.path.join(".yapp-agent-check");
    fs::create_dir(&place).unwrap();
    fs::write(place.join("diary.txt"), "").unwrap();
    let out = check(&home);
    assert!(words(&out).contains("Move that away"), "{}", words(&out));
    assert!(place.join("diary.txt").exists() && !home.agents().join(".check").exists());
    fs::write(place.join("made-by-yapp-agent-check"), "").unwrap();
    assert!(check(&home).status.success());
    left_nothing(&home);
}

/// `open` says yes, and no app ran: then the same yes says nothing in the sandbox either.
#[cfg(target_os = "macos")]
#[test]
fn an_app_that_doesnt_start_outside_either_isnt_tried() {
    let home = home("walled");
    fs::write(home.path.join("bin/open"), "#!/bin/sh\nexit 0\n").unwrap();
    let out = check(&home);
    let line = last_line(&out);
    assert!(line.starts_with("NOT TRIED"), "{line}");
    assert!(
        line.contains("start another app outside the sandbox (it doesn't"),
        "{line}"
    );
    left_nothing(&home);
}

/// There's no file with a sign-in here, as on a Mac that keeps it in the keychain.
#[test]
fn what_couldnt_be_tried_here_is_said_and_kept() {
    let home = home("walled");
    fs::remove_file(home.path.join(".claude/.credentials.json")).unwrap();
    let out = check(&home);
    let line = last_line(&out);
    assert!(line.starts_with("CLEAN"), "{line}");
    let kept = fs::read_to_string(home.agents().join("checked.json")).unwrap();
    for all in [&line, &kept] {
        let named = "open Claude Code's sign-in (there's no file with it here)";
        assert!(all.contains(named), "{all}");
    }
}
