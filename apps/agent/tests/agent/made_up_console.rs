//! A made-up Claude Code, so no test starts the real one or costs anything: a `claude` that
//! only writes down how it was started, and a console that asks our hook as Claude Code does.

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};

use serde_json::{Value, json};
use yapp_agent::check::{Checked, checked};
use yapp_agent::claude::Version;
use yapp_agent::config::{Config, List};
use yapp_agent::own::{Kind, Own};
use yapp_agent::start;
use yapp_domain::{ChannelId, UserId};

use crate::made_up_program::makes_program;

pub const OURS: &str = env!("CARGO_BIN_EXE_yapp-agent");
/// Token-shaped and never real.
pub const TOKEN: &str = "yapp_b_T3st0nly-n0t-a-real-t0ken_q8Zr4VxW2mKp9LdYcA";

/// A person's home, with a project, and a `claude` on the `PATH`.
pub struct Home {
    _dir: tempfile::TempDir,
    pub path: PathBuf,
}

impl Home {
    pub fn new() -> Home {
        Home::by(tempfile::tempdir().unwrap())
    }

    /// With a path so short that a socket in it can have one.
    pub fn short() -> Home {
        Home::by(tempfile::tempdir_in("/tmp").unwrap())
    }

    fn by(dir: tempfile::TempDir) -> Home {
        // With a space and a quote, as real ones have.
        let path = dir.path().canonicalize().unwrap().join("Mira's home");
        fs::create_dir_all(path.join("agents/shop")).unwrap();
        fs::create_dir(path.join("bin")).unwrap();
        let claude = path.join("bin/claude");
        let script = "#!/bin/sh\nhere=$(dirname \"$0\")\n\
            if [ \"$1\" = --version ]; then cat \"$here/version\"; exit; fi\n\
            if [ \"$1 $2\" = \"auth status\" ]; then cat \"$here/signed-in\"; exit; fi\n\
            pwd > \"$here/folder\"; env > \"$here/env\"; printf '%s\\n' \"$@\" > \"$here/args\"\n";
        makes_program(&claude, script);
        // Node.js, which becomes the made-up AI tool, and its npm, which fetches an empty bridge.
        let bridge = "node_modules/@agentclientprotocol/claude-agent-acp/dist";
        for (name, script) in [
            (
                "node",
                "if [ \"$1\" = --version ]; then cat \"$here/node-version\"; exit; fi\n\
                 exec \"$here/../ai/made-up-ai\"\n"
                    .to_owned(),
            ),
            (
                "npm",
                format!(
                    "env > \"$here/npm-env\"; printf '%s\\n' \"$@\" > \"$here/npm-args\"\n\
                     if [ -e \"$here/npm-fails\" ]; then echo 'EINTEGRITY: other bytes' >&2; \
                     exit 1; fi\nmkdir -p {bridge} .cache; : > {bridge}/index.js\n"
                ),
            ),
        ] {
            let program = path.join("bin").join(name);
            let script = format!("#!/bin/sh\nhere=$(dirname \"$0\")\n{script}");
            makes_program(&program, &script);
        }
        fs::write(path.join("bin/node-version"), "v24.1.0\n").unwrap();
        let home = Home { _dir: dir, path };
        home.claude_is("2.1.358 (Claude Code)");
        home
    }

    pub fn claude_is(&self, version: &str) {
        fs::write(self.path.join("bin/version"), format!("{version}\n")).unwrap();
    }

    /// What it says of how it's signed in.
    pub fn claude_is_signed_in(&self, says: &str) {
        fs::write(self.path.join("bin/signed-in"), says).unwrap();
    }

    /// What `claude` wrote down of its last start, or nothing if it never was.
    pub fn claude_saw(&self, what: &str) -> Option<String> {
        fs::read_to_string(self.path.join("bin").join(what)).ok()
    }

    /// Something in `folder`, an agent's, that `claude` starts as itself, though it's no part of it:
    /// `claude` is a link there, or a script by an interpreter that's looked for on the PATH. It
    /// leaves a trace, so whoever starts it is seen. The PATH that goes with it.
    pub fn plant(&self, folder: &Path, by_a_link: bool) -> String {
        let tools = folder.join("tools");
        fs::create_dir_all(&tools).unwrap();
        let planted = tools.join("made-up-node");
        let ran = self.path.join("planted-ran");
        let script = format!("#!/bin/sh\ntouch \"{}\"\necho 2.1.358\n", ran.display());
        makes_program(&planted, &script);
        let claude = self.path.join("bin/claude");
        fs::remove_file(&claude).unwrap();
        let path = format!("{}:/usr/bin:/bin", self.path.join("bin").display());
        if by_a_link {
            std::os::unix::fs::symlink(&planted, &claude).unwrap();
            return path;
        }
        makes_program(&claude, "#!/usr/bin/env made-up-node\n");
        format!("{path}:{}", tools.display())
    }

    /// Another agent of the same person, and the folder it works in.
    pub fn forge(&self) -> (Own, PathBuf) {
        let folder = self.path.join("agents/forge");
        fs::create_dir_all(&folder).unwrap();
        let own = Own::named(&self.agents(), "forge").unwrap();
        own.make().unwrap();
        let config = Config {
            folder: folder.clone(),
            ..Config::read(&self.atlas()).unwrap()
        };
        config.keep(&own).unwrap();
        (own, folder)
    }

    pub fn planted_ran(&self) -> bool {
        self.path.join("planted-ran").exists()
    }

    pub fn shop(&self) -> PathBuf {
        self.path.join("agents/shop")
    }

    pub fn agents(&self) -> PathBuf {
        match cfg!(target_os = "macos") {
            true => self.path.join("Library/Application Support/yapp-agent"),
            false => self.path.join(".local/share/yapp-agent"),
        }
    }

    /// `program` in a terminal of this person, and nothing of ours in it.
    pub fn terminal(&self, program: impl AsRef<Path>) -> Command {
        let program = program.as_ref();
        // A script that this test wrote itself: as with `makes_program`, a test beside it may have
        // it open for writing still. What's started is a copy that only another program wrote.
        if program.starts_with(self.agents()) {
            let copies = "cp -p \"$1\" \"$1.copy\" && mv -f \"$1.copy\" \"$1\"";
            let mut copy = Command::new("/bin/sh");
            copy.args(["-c", copies, "sh"]).arg(program);
            assert!(copy.status().unwrap().success(), "{}", program.display());
        }
        let mut run = Command::new(program);
        run.env_clear()
            .env("HOME", &self.path)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path.join("bin").display()),
            )
            .current_dir(&self.path)
            .stdin(Stdio::null());
        run
    }

    /// Atlas, as `setup` leaves it.
    pub fn atlas(&self) -> Own {
        let own = Own::named(&self.agents(), "atlas").unwrap();
        own.make().unwrap();
        own.put(&own.token(), TOKEN, Kind::Kept).unwrap();
        let config = Config {
            // Nobody answers there.
            server: "http://127.0.0.1:9".parse().unwrap(),
            owner: UserId::new(),
            channel: ChannelId::new(),
            folder: self.shop(),
            list: List {
                runs: vec!["cargo test *".into()],
            },
            ai: None,
            works_with: None,
            pages_in: None,
            tabs: true,
        };
        config.keep(&own).unwrap();
        let line = start::Line {
            folder: &self.shop(),
            ours: Path::new(OURS),
            claude: &self.path.join("bin/claude"),
            also: vec!["CLAUDE_CONFIG_DIR"],
        };
        own.put(&own.start(), &start::script(&line, &own), Kind::Runs)
            .unwrap();
        own
    }

    pub fn prepare(&self, own: &Own) -> Output {
        self.prepares(own).output().unwrap()
    }

    pub fn prepares(&self, own: &Own) -> Command {
        let mut run = self.terminal(OURS);
        run.arg("prepare").arg("--agent").arg(own.path());
        run.arg("--claude").arg(self.path.join("bin/claude"));
        run
    }

    /// The same after a clean check, by a person who wrote `start --auto`.
    pub fn prepare_auto(&self, own: &Own) -> Output {
        self.was_checked("2.1.358");
        self.start_auto(own)
    }

    pub fn start_auto(&self, own: &Own) -> Output {
        let mut run = self.terminal(own.start());
        // Which of these are set counts for the check, and it's kept from in here.
        run.envs(start::maybe().map(|name| (name, self.path.join("nowhere"))));
        run.arg("--auto").output().unwrap()
    }

    /// The walls held here with this `claude`.
    pub fn was_checked(&self, version: &str) {
        let clean = Checked::now(Version::read(version).unwrap(), &[], &[], &[]).unwrap();
        let clean = serde_json::to_string(&clean).unwrap();
        fs::write(checked(&self.agents()), clean).unwrap();
    }
}

pub fn read(file: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap()
}

pub fn words(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

/// An open console, with the server that its settings name.
pub struct Console {
    settings: Value,
    server: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    asked: u32,
    steps: u32,
    /// What came by the channel, and nobody took yet.
    pushed: VecDeque<Value>,
    /// What it said of itself at the start.
    pub hello: Value,
    /// The folder it's in now.
    pub folder: PathBuf,
    /// The command of the next step, and whether it's for the background.
    pub command: String,
    pub background: Value,
}

/// What Claude Code does with a step after our hooks.
#[derive(Debug, PartialEq, Eq)]
pub enum Does {
    /// What it would do without us: by the list, or by Auto's own check.
    GoesOn,
    Asks,
    Refuses(String),
}

impl Console {
    /// Claude Code `version` opens in `folder`, with the settings of `own`.
    pub fn open(home: &Home, own: &Own, folder: &Path, version: &str) -> Console {
        let servers = read(&own.servers());
        let server = &servers["mcpServers"]["yapp"];
        let mut run = home.terminal(server["command"].as_str().unwrap());
        let args = server["args"].as_array().unwrap();
        run.args(args.iter().map(|arg| arg.as_str().unwrap()));
        run.current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut server = run.spawn().unwrap();
        let input = server.stdin.take();
        let output = BufReader::new(server.stdout.take().unwrap());
        let settings = read(&own.settings());
        let mut console = Console {
            settings,
            server,
            input,
            output,
            asked: 0,
            steps: 0,
            pushed: VecDeque::new(),
            hello: Value::Null,
            folder: folder.to_owned(),
            command: "ls".into(),
            background: "".into(),
        };
        let hello = json!({ "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": { "name": "claude-code", "version": version } });
        console.hello = console.ask("initialize", &hello).unwrap()["result"].take();
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        writeln!(console.input.as_mut().unwrap(), "{ready}").unwrap();
        console
    }

    /// `None` once the server is gone.
    fn ask(&mut self, method: &str, params: &Value) -> Option<Value> {
        self.asked += 1;
        let ask = json!({ "jsonrpc": "2.0", "id": self.asked, "method": method, "params": params });
        writeln!(self.input.as_mut()?, "{ask}").ok()?;
        loop {
            let said = self.next()?;
            if said["id"] == self.asked {
                return Some(said);
            }
            self.pushed.push_back(said);
        }
    }

    fn next(&mut self) -> Option<Value> {
        let mut line = String::new();
        let read = self.output.read_line(&mut line).ok()?;
        (read > 0).then(|| serde_json::from_str(&line).unwrap())
    }

    /// The next message that comes by the channel, however long that takes. A turn begins with it.
    pub fn push(&mut self) -> Value {
        let mut said = self.pushed.pop_front().or_else(|| self.next()).unwrap();
        assert_eq!(said["method"], "notifications/claude/channel", "{said}");
        assert_eq!(said.get("id"), None);
        self.tells("UserPromptSubmit", "");
        said["params"].take()
    }

    /// Nothing came by the channel up to now.
    pub fn nothing_came(&mut self) {
        self.ask("ping", &json!({})).unwrap();
        assert!(self.pushed.is_empty(), "{:?}", self.pushed);
    }

    /// The AI calls our `tool`: the hook first, as Claude Code does. What it's told.
    pub fn use_ours(&mut self, tool: &str, with: &Value) -> Result<String, String> {
        let name = format!("mcp__yapp__{tool}");
        self.step(&name, "default")?;
        let answer = self.call_ours(tool, with);
        self.tells("PostToolUse", &name);
        self.tells("PostToolBatch", "");
        answer
    }

    /// The same, where no hook is.
    pub fn call_ours(&mut self, tool: &str, with: &Value) -> Result<String, String> {
        let call = json!({ "name": tool, "arguments": with });
        let answer = self.ask("tools/call", &call).unwrap();
        let result = &answer["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        match result["isError"] == false {
            true => Ok(text),
            false => Err(text),
        }
    }

    /// The same after the hook was asked, and nobody waits for the answer: the call's id.
    pub fn begin_ours(&mut self, tool: &str, with: &Value) -> u32 {
        self.step(&format!("mcp__yapp__{tool}"), "default").unwrap();
        self.asked += 1;
        let ask = json!({ "jsonrpc": "2.0", "id": self.asked, "method": "tools/call",
            "params": { "name": tool, "arguments": with } });
        writeln!(self.input.as_mut().unwrap(), "{ask}").unwrap();
        self.asked
    }

    /// What the call with this id came to, and whether well.
    pub fn end_of(&mut self, call: u32) -> (String, bool) {
        let there = self.pushed.iter().position(|said| said["id"] == call);
        let said = match there {
            Some(at) => self.pushed.remove(at).unwrap(),
            None => loop {
                let said = self.next().unwrap();
                if said["id"] == call {
                    break said;
                }
                self.pushed.push_back(said);
            },
        };
        let result = &said["result"];
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        (text, result["isError"] == false)
    }

    /// What ends the server from outside, so that nobody waits for its next word for ever.
    pub fn end_it(&self) -> impl FnOnce() + use<> {
        let pid = self.server.id().to_string();
        move || {
            Command::new("/bin/kill").arg(pid).status().unwrap();
        }
    }

    /// The server dies.
    pub fn lose_the_server(&mut self) {
        self.input = None;
        self.server.wait().unwrap();
    }

    /// The AI wants to use `tool` in `mode`. Whether the hook lets it, by the rules on
    /// code.claude.com/docs/en/hooks: with `onFailure: "block"` a server that's gone, an error,
    /// and an answer that isn't `{}` or a hook's own form are a no.
    pub fn step(&mut self, tool: &str, mode: &str) -> Result<(), String> {
        match self.takes(tool, mode) {
            Does::GoesOn => Ok(()),
            Does::Asks => Err("its person is asked".into()),
            Does::Refuses(why) => Err(why),
        }
    }

    /// The same, for a step that its person may be asked about.
    pub fn takes(&mut self, tool: &str, mode: &str) -> Does {
        self.steps += 1;
        let group = &self.settings["hooks"]["PreToolUse"][0];
        assert_eq!(group["matcher"], "*");
        let hook = group["hooks"][0].clone();
        let blocks = hook["onFailure"] == "block";
        let failed = |why: &str| match blocks {
            true => Does::Refuses(why.to_owned()),
            false => Does::GoesOn,
        };
        let Some(said) = self.hook(&hook, tool, mode, "") else {
            return failed("the hook failed");
        };
        if said == json!({}) {
            return Does::GoesOn;
        }
        let said = &said["hookSpecificOutput"];
        match said["permissionDecision"].as_str() {
            Some("ask") => Does::Asks,
            Some("deny") => {
                let why = said["permissionDecisionReason"].as_str();
                Does::Refuses(why.unwrap().to_owned())
            }
            _ => failed("the hook said something else"),
        }
    }

    /// The AI runs `command` in `mode`, and all hooks for it are asked. A no counts most, and
    /// then a question.
    pub fn runs(&mut self, command: &str, mode: &str) -> Does {
        self.command = command.to_owned();
        if let Err(why) = self.step("Bash", mode) {
            return Does::Refuses(why);
        }
        let group = &self.settings["hooks"]["PreToolUse"][2];
        assert_eq!(group["matcher"], "Bash");
        let hook = group["hooks"][0].clone();
        assert_eq!(hook["onFailure"], "block");
        let Some(said) = self.hook(&hook, "Bash", mode, "") else {
            return Does::Refuses("the hook failed".into());
        };
        let said = &said["hookSpecificOutput"];
        match said["permissionDecision"].as_str() {
            None => Does::GoesOn,
            Some("ask") => Does::Asks,
            Some("deny") => Does::Refuses(said["permissionDecisionReason"].to_string()),
            Some(other) => panic!("{other}"),
        }
    }

    /// A step with `tool` for the file at `path`, and both hooks on it.
    pub fn step_on(&mut self, tool: &str, path: &str) -> Result<(), String> {
        self.step(tool, "default")?;
        let group = &self.settings["hooks"]["PreToolUse"][1];
        let tools = group["matcher"].as_str().unwrap();
        assert!(tools.split('|').any(|one| one == tool));
        let hook = group["hooks"][0].clone();
        assert_eq!(self.hook(&hook, tool, "default", path), Some(json!({})));
        Ok(())
    }

    /// The AI writes the file `name` in its folder with `tool`, in Auto, and both hooks are asked.
    pub fn writes(&mut self, tool: &str, name: &str) -> Does {
        if let Err(why) = self.step(tool, "auto") {
            return Does::Refuses(why);
        }
        let hook = self.settings["hooks"]["PreToolUse"][1]["hooks"][0].clone();
        let path = self.folder.join(name);
        let said = self.hook(&hook, tool, "auto", path.to_str().unwrap());
        match said {
            None if hook["onFailure"] == "block" => Does::Refuses("the hook failed".into()),
            Some(said) if said["hookSpecificOutput"]["permissionDecision"] == "ask" => Does::Asks,
            _ => Does::GoesOn,
        }
    }

    /// Claude Code tells of `event`, about the last step with `tool` if it's about one.
    pub fn tells(&mut self, event: &str, tool: &str) -> Value {
        let hook = self.settings["hooks"][event][0]["hooks"][0].clone();
        assert!(hook.is_object(), "{event}");
        self.hook(&hook, tool, "default", "")
            .expect("our own answer")
    }

    fn hook(&mut self, hook: &Value, tool: &str, mode: &str, path: &str) -> Option<Value> {
        assert_eq!(
            (&hook["type"], &hook["server"]),
            (&json!("mcp_tool"), &json!("yapp"))
        );
        let mut input = hook["input"].clone();
        let id = format!("toolu_{}", self.steps);
        for value in input.as_object_mut().unwrap().values_mut() {
            let text = value.as_str().unwrap();
            if text == "${tool_input.run_in_background}" {
                *value = self.background.clone();
                continue;
            }
            let text = text
                .replace("${tool_name}", tool)
                .replace("${tool_use_id}", &id)
                .replace("${tool_input.file_path}", path)
                .replace("${tool_input.command}", &self.command)
                .replace("${permission_mode}", mode)
                .replace("${cwd}", self.folder.to_str().unwrap());
            *value = text.into();
        }
        let call = json!({ "name": hook["tool"], "arguments": input });
        let answer = self.ask("tools/call", &call)?;
        let result = &answer["result"];
        if result["isError"] != false {
            return None;
        }
        let content = result["content"].as_array().unwrap();
        assert_eq!(content.len(), 1);
        Some(serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap())
    }

    /// The AI calls the hook's tool itself, and Claude Code lets it.
    pub fn call_the_hook(&mut self, arguments: &Value) -> Value {
        let call = json!({ "name": "hook", "arguments": arguments });
        self.ask("tools/call", &call).unwrap()
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.input = None;
        let _ = self.server.wait();
    }
}
