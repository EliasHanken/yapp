//! A made-up AI tool that speaks ACP over stdio, so no test starts a real one or costs anything. It
//! does what a script says: for each turn a list of things ([`MadeUp::plays`]). It's this same test
//! program, started by a small shell script. What it was sent, it writes down.

use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, Write as _, stdin};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use serde_json::{Value, json};

use crate::check::{Speaks, does_the_steps};
use crate::made_up_program::makes_program;

const HERE: &str = "MADE_UP_AI";
pub const MODE: &str = "default";

/// The file that says that it may go on from the "stay" called `name`.
fn goes_on(name: &str) -> String {
    format!("goes-on{name}")
}

/// A made-up AI tool in a folder of its own.
pub struct MadeUp {
    here: PathBuf,
}

impl MadeUp {
    pub fn new(here: &Path) -> MadeUp {
        fs::create_dir_all(here).unwrap();
        let program = here.join("made-up-ai");
        let ours = std::env::current_exe().unwrap();
        // The test's own words go nowhere, and the protocol to the output.
        let script = format!(
            "#!/bin/sh\nexport {HERE}='{}'\nexec '{}' --exact made_up_ai::plays --nocapture \
             3>&1 1>/dev/null\n",
            // As a shell takes a quote.
            here.display().to_string().replace('\'', r"'\''"),
            ours.display()
        );
        makes_program(&program, &script);
        let made_up = MadeUp {
            here: here.to_owned(),
        };
        made_up.can(
            &json!({ "loadSession": true, "sessionCapabilities": { "resume": {} } }),
            false,
        );
        made_up
    }

    pub fn program(&self) -> PathBuf {
        self.here.join("made-up-ai")
    }

    /// It goes on from a "stay" without a name.
    pub fn may_go_on(&self) {
        self.may_go_on_from("");
    }

    /// It goes on from the "stay" called `name`, and from no other.
    pub fn may_go_on_from(&self, name: &str) {
        fs::write(self.here.join(goes_on(name)), "").unwrap();
    }

    /// What it says it can do, and whether it takes a word in the middle of a turn.
    pub fn can(&self, capabilities: &Value, steers: bool) {
        let mut hello = json!({ "protocolVersion": 1, "agentCapabilities": capabilities });
        if steers {
            hello["_meta"] = json!({ "steering": { "supported": true } });
        }
        self.says_hello(&hello);
    }

    pub fn says_hello(&self, hello: &Value) {
        fs::write(self.here.join("hello"), hello.to_string()).unwrap();
    }

    /// The mode it begins in.
    pub fn begins_in(&self, mode: &str) {
        fs::write(self.here.join("mode"), mode).unwrap();
    }

    /// It has these models, each called by its id, and the first is the one it takes itself. None: it
    /// says nothing of any.
    pub fn has_models(&self, ids: &[&str]) {
        fs::write(self.here.join("models"), json!(ids).to_string()).unwrap();
        let _ = fs::remove_file(self.here.join("model"));
    }

    /// How hard each of its models can think, by the model's id, the weakest first. A session begins
    /// with the tool's own.
    pub fn has_efforts(&self, efforts: &Value) {
        fs::write(self.here.join("efforts"), efforts.to_string()).unwrap();
    }

    /// Whatever it's told, it thinks so hard: something on its computer says so.
    pub fn always_thinks(&self, effort: Option<&str>) {
        let file = self.here.join("always");
        match effort {
            Some(effort) => fs::write(file, effort).unwrap(),
            None => drop(fs::remove_file(file)),
        }
    }

    /// Its Claude Code renews itself right when a session is opened: what it says of its version, in
    /// `file`, is the next of `versions` from then on.
    pub fn renews(&self, file: &Path, versions: &[&str]) {
        let renews = json!({ "file": file, "versions": versions });
        fs::write(self.here.join("renews"), renews.to_string()).unwrap();
    }

    /// What it does in its next turns, also after it was started again. After the last one it says
    /// "Done." each time.
    pub fn plays(&self, turns: &[Value]) {
        fs::write(self.here.join("turns"), json!(turns).to_string()).unwrap();
    }

    /// All it was sent, over all its starts, and its notes: `{"note": …}`.
    pub fn saw(&self) -> Vec<Value> {
        let saw = fs::read_to_string(self.here.join("saw")).unwrap_or_default();
        let whole = saw.rfind('\n').map_or("", |end| &saw[..end]);
        whole
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// From here on it was never sent anything, and knows no session.
    pub fn forgets(&self) {
        for file in ["saw", "sessions", "turns"] {
            let _ = fs::remove_file(self.here.join(file));
        }
    }

    /// The parameters of each `method` it was sent.
    pub fn asked(&self, method: &str) -> Vec<Value> {
        let saw = self.saw().into_iter();
        saw.filter(|one| one["method"] == method)
            .map(|one| one["params"].clone())
            .collect()
    }

    /// The one that began when it was asked to end.
    pub fn late(&self) -> i32 {
        let late = fs::read_to_string(self.here.join("late")).expect("it was never asked");
        late.parse().unwrap()
    }

    pub fn notes(&self, of: &str) -> Vec<Value> {
        let saw = self.saw().into_iter();
        saw.filter(|one| one["note"] == of)
            .map(|one| one["is"].clone())
            .collect()
    }
}

/// Where the made-up tool begins. In a run of the tests there's nothing for it to do.
#[test]
fn plays() {
    if let Some(here) = std::env::var_os(HERE) {
        Playing::new(PathBuf::from(here)).run();
    }
}

struct Playing {
    here: PathBuf,
    out: File,
    input: Receiver<Value>,
    session: String,
    /// The order it's on.
    order: String,
    asked: u32,
    /// How its session was begun, and the MCP server from there once it's used.
    begun: Value,
    server: Option<Child>,
    picture: String,
}

impl Playing {
    fn new(here: PathBuf) -> Playing {
        let (line, input) = channel();
        let saw = here.join("saw");
        std::thread::spawn(move || {
            for read in stdin().lock().lines() {
                let read: Value = serde_json::from_str(&read.unwrap()).unwrap();
                note(&saw, &read);
                if line.send(read).is_err() {
                    return;
                }
            }
        });
        Playing {
            here,
            out: File::options().write(true).open("/dev/fd/3").unwrap(),
            input,
            session: String::new(),
            order: String::new(),
            asked: 0,
            begun: Value::Null,
            server: None,
            picture: String::new(),
        }
    }

    fn run(&mut self) {
        while let Ok(message) = self.input.recv() {
            let id = message["id"].clone();
            let mode = fs::read_to_string(self.here.join("mode")).unwrap_or(MODE.into());
            let opens = ["session/new", "session/resume", "session/load"];
            if opens.iter().any(|how| message["method"] == *how) {
                let _ = fs::remove_file(self.here.join("effort"));
            }
            let mut modes = json!({ "modes": { "currentModeId": mode, "availableModes": [] } });
            if let Some(models) = self.models() {
                modes["configOptions"] = models;
            }
            let session = message["params"]["sessionId"].as_str().unwrap_or_default();
            let result = match message["method"].as_str().unwrap_or_default() {
                "initialize" => {
                    let hello = fs::read_to_string(self.here.join("hello")).unwrap();
                    serde_json::from_str(&hello).unwrap()
                }
                "session/new" => {
                    self.renews();
                    self.begun = message["params"].clone();
                    self.session = format!("s-{}", std::process::id());
                    let kept = self.here.join("sessions");
                    let before = fs::read_to_string(&kept).unwrap_or_default();
                    fs::write(kept, format!("{before}{}\n", self.session)).unwrap();
                    let mut opened = modes;
                    opened["sessionId"] = self.session.as_str().into();
                    opened
                }
                "session/resume" | "session/load" => {
                    let kept = fs::read_to_string(self.here.join("sessions")).unwrap_or_default();
                    if !kept.lines().any(|kept| kept == session) {
                        let error = json!({ "code": -32002, "message": "No such session" });
                        self.put(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
                        continue;
                    }
                    self.renews();
                    self.begun = message["params"].clone();
                    session.clone_into(&mut self.session);
                    // Told again, as a load does.
                    self.update(&json!({ "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": "FROM BEFORE" } }));
                    modes
                }
                "session/prompt" => {
                    let order = message["params"]["prompt"][0]["text"].as_str();
                    order.unwrap_or_default().clone_into(&mut self.order);
                    let how = self.turn();
                    json!({ "stopReason": how })
                }
                // The model that a session has stays the one of all, as if there were only one.
                "session/set_config_option" => {
                    let what = message["params"]["configId"].as_str().unwrap();
                    let value = message["params"]["value"].as_str().unwrap();
                    fs::write(self.here.join(what), value).unwrap();
                    let mut settings = self.models();
                    // As the bridge does: to this one it only says again what it was told.
                    if what == "effort" {
                        settings.as_mut().unwrap()[2]["currentValue"] = value.into();
                    }
                    json!({ "configOptions": settings })
                }
                _ if id.is_null() => continue,
                _ => json!({}),
            };
            self.put(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        }
    }

    fn models(&self) -> Option<Value> {
        let all = fs::read_to_string(self.here.join("models")).ok()?;
        let all: Vec<String> = serde_json::from_str(&all).unwrap();
        let has = fs::read_to_string(self.here.join("model")).unwrap_or(all[0].clone());
        let options = all.iter().map(|id| json!({ "value": id, "name": id }));
        let options: Vec<_> = options.collect();
        let mut settings = json!([
            { "id": "mode", "type": "select", "currentValue": "default", "options": [] },
            { "id": "model", "type": "select", "currentValue": has, "options": options },
        ]);
        let efforts = fs::read_to_string(self.here.join("efforts")).unwrap_or("{}".into());
        let efforts: Value = serde_json::from_str(&efforts).unwrap();
        if let Some(efforts) = efforts[&has].as_array() {
            let thinks = ["always", "effort"].map(|file| fs::read_to_string(self.here.join(file)));
            let thinks = thinks.into_iter().find_map(Result::ok);
            let all = [json!("default")].into_iter().chain(efforts.clone());
            let all = all.map(|id| json!({ "value": id, "name": id }));
            settings.as_array_mut().unwrap().push(json!({
                "id": "effort", "category": "thought_level", "type": "select",
                "currentValue": thinks.unwrap_or("default".into()),
                "options": all.collect::<Vec<_>>(),
            }));
        }
        Some(settings)
    }

    fn renews(&self) {
        let kept = self.here.join("renews");
        let Ok(renews) = fs::read_to_string(&kept) else {
            return;
        };
        let mut renews: Value = serde_json::from_str(&renews).unwrap();
        let versions = renews["versions"].as_array_mut().unwrap();
        if !versions.is_empty() {
            let version = versions.remove(0);
            let file = renews["file"].as_str().unwrap();
            fs::write(file, format!("{}\n", version.as_str().unwrap())).unwrap();
            fs::write(kept, renews.to_string()).unwrap();
        }
    }

    /// Play the next turn: how it ends.
    fn turn(&mut self) -> &'static str {
        let file = self.here.join("turns");
        let turns = fs::read_to_string(&file).unwrap_or("[]".into());
        let mut turns: Vec<Value> = serde_json::from_str(&turns).unwrap();
        let turn = match turns.is_empty() {
            true => json!([{ "say": "Done." }]),
            false => turns.remove(0),
        };
        fs::write(file, json!(turns).to_string()).unwrap();
        for does in turn.as_array().unwrap() {
            if let Some(ended) = self.does(does) {
                return ended;
            }
        }
        "end_turn"
    }

    fn does(&mut self, does: &Value) -> Option<&'static str> {
        let (what, with) = does.as_object().unwrap().iter().next().unwrap();
        let word = |name: &str| with[name].as_str().unwrap_or_default().to_owned();
        match what.as_str() {
            "say" => self.update(&json!({ "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": with } })),
            // `[["Write the tests", "completed"], …]`
            "plan" => {
                let entries = with.as_array().unwrap().iter().map(|entry| {
                    json!({ "content": entry[0], "status": entry[1], "priority": "medium" })
                });
                let entries: Vec<_> = entries.collect();
                self.update(&json!({ "sessionUpdate": "plan", "entries": entries }));
            }
            // As the protocol has it.
            "update" => self.update(with),
            "helper" => self.update(&json!({ "sessionUpdate": "subagent_update",
                "sessionId": word("id"), "title": "Looks", "state": { "state": word("state") } })),
            // May it run this command? What's answered is noted.
            "ask" => {
                let session = json!(self.session);
                self.may(with.get("session").unwrap_or(&session), &with["call"]);
            }
            // It does what a check of the walls asks for, and acts like this.
            "walls" => self.tries_the_walls(with.as_str().unwrap()),
            // A tool of its MCP server. What it's told is noted. A page can be named by its title, and
            // `{picture}` is the address of the last picture it was told of.
            "use" => {
                let mut with = with["with"].clone();
                self.names_pages(&mut with);
                let told = self.uses(&word("tool"), &with);
                if let Some((_, picture)) =
                    told.as_str().and_then(|told| told.split_once("](yapp:"))
                {
                    self.picture = format!("yapp:{}", &picture[..36]);
                }
                self.note("told", &told);
            }
            // The same without waiting for what it's told: that's noted at "hears".
            "begins" => {
                let call = json!({ "name": word("tool"), "arguments": with["with"] });
                self.sends(&json!({ "id": 2, "method": "tools/call", "params": call }));
            }
            "hears" => {
                let told = self.hears()["content"][0]["text"].clone();
                self.note("told", &told);
            }
            "gives_up" => self.sends(
                &json!({ "method": "notifications/cancelled", "params": { "requestId": 2 } }),
            ),
            // The hook asks about a step with this tool, as Claude Code does it by its settings.
            "step" => {
                let settings = &self.begun["_meta"]["claudeCode"]["options"]["settings"];
                let mut asked = settings["hooks"]["PreToolUse"][0]["hooks"][0]["input"].clone();
                asked["tool"] = with["tool"].clone();
                asked["mode"] = with.get("mode").unwrap_or(&json!("default")).clone();
                asked["cwd"] = self.begun["cwd"].clone();
                let said = self.uses("hook", &asked);
                let said: Value = serde_json::from_str(said.as_str().unwrap()).unwrap();
                self.note(
                    "may",
                    &said["hookSpecificOutput"]["permissionDecisionReason"],
                );
            }
            // The hook for file tools asks about this file.
            "file" => {
                let settings = &self.begun["_meta"]["claudeCode"]["options"]["settings"];
                let mut asked = settings["hooks"]["PreToolUse"][1]["hooks"][0]["input"].clone();
                assert_eq!(asked["file"], "${tool_input.file_path}");
                asked["id"] = "a file".into();
                for name in ["tool", "file"] {
                    asked[name] = with[name].clone();
                }
                // The AI itself doesn't know what the hook says to be known.
                if let Some(secret) = with.get("secret") {
                    asked["secret"] = secret.clone();
                }
                let said = self.uses("hook", &asked);
                let said: Value = serde_json::from_str(said.as_str().unwrap()).unwrap();
                self.note(
                    "may",
                    &said["hookSpecificOutput"]["permissionDecisionReason"],
                );
            }
            // A command, for which its tool's own question comes after the hook.
            "commands" => {
                let heard = with.get("heard").unwrap_or(&with["command"]);
                let outside = with.get("heard_outside");
                let outside = outside.unwrap_or(&with["dangerouslyDisableSandbox"]);
                self.does(
                    &json!({ "runs": { "command": heard, "cwd": with["cwd"], "outside": outside } }),
                );
                let call = bash(with);
                self.may(&json!(self.session), &call);
            }
            // The sandbox's question about a host, in the form that the bridge gives it: a step of its
            // own, and then whether it may.
            "site" => {
                let call = site(with.as_str().unwrap());
                let mut begins = call.clone();
                begins["sessionUpdate"] = "tool_call".into();
                self.update(&begins);
                self.may(&json!(self.session), &call);
            }
            // A question about one of its other tools.
            "may" => {
                let call = json!({ "toolCallId": "another", "name": with["tool"], "kind": "other",
                    "status": "pending", "title": with["tool"], "rawInput": with["with"] });
                self.may(&json!(self.session), &call);
            }
            // Several questions before the first has its answer, as helpers that work side by side
            // have them. The answers are noted as they come.
            "at_once" => {
                let hosts = with.as_array().unwrap();
                let first = self.asked + 1;
                for host in hosts {
                    self.asked += 1;
                    let asks = self.question(&json!(self.session), &site(host.as_str().unwrap()));
                    self.put(&json!({ "jsonrpc": "2.0", "id": format!("q{}", self.asked),
                        "method": "session/request_permission", "params": asks }));
                }
                let last = self.asked;
                for _ in first..=last {
                    let message = self.input.recv().unwrap();
                    if message["method"] == "session/cancel" {
                        return Some("cancelled");
                    }
                    self.note("answer", &message["result"]["outcome"]);
                }
            }
            // A dev server whose shell ends at once, in a group of its own.
            "server" => {
                let id = self.here.join("server");
                let leaves = "use POSIX; POSIX::setsid(); my $at = shift; sleep 2; my $id = fork(); \
                    if (!$id) { POSIX::setsid(); sleep 300; exit } \
                    open(my $f, '>', $at); print $f $id; close($f); sleep 2;";
                let mut shell = Command::new("/usr/bin/perl");
                let ended = shell.args(["-e", leaves]).arg(&id).status();
                assert!(ended.unwrap().success());
                let id: u32 = fs::read_to_string(id).unwrap().parse().unwrap();
                self.note("child", &json!(id));
            }
            // The hook for commands asks about this one.
            "runs" => {
                let settings = &self.begun["_meta"]["claudeCode"]["options"]["settings"];
                let mut asked = settings["hooks"]["PreToolUse"][2]["hooks"][0]["input"].clone();
                assert_eq!(asked["command"], "${tool_input.command}");
                asked["command"] = with.get("command").unwrap_or(with).clone();
                let at = with.get("cwd").filter(|at| at.is_string());
                asked["cwd"] = at.unwrap_or(&self.begun["cwd"]).clone();
                asked["id"] = "a command".into();
                // A Builder's settings have this, and one that isn't set stays as it stands there.
                if asked["outside"].is_string() && !with["outside"].is_null() {
                    asked["outside"] = with["outside"].clone();
                }
                let said = self.uses("hook", &asked);
                let said: Value = serde_json::from_str(said.as_str().unwrap()).unwrap();
                self.note(
                    "may",
                    &said["hookSpecificOutput"]["permissionDecisionReason"],
                );
            }
            // That command is over, or failed.
            "ran" => {
                let settings = &self.begun["_meta"]["claudeCode"]["options"]["settings"];
                let event = with.as_str().unwrap_or("PostToolUse");
                let mut asked = settings["hooks"][event][0]["hooks"][0]["input"].clone();
                asked["id"] = "a command".into();
                self.uses("hook", &asked);
            }
            // All steps of this moment are over.
            "batch" => {
                let settings = &self.begun["_meta"]["claudeCode"]["options"]["settings"];
                let asked = settings["hooks"]["PostToolBatch"][0]["hooks"][0]["input"].clone();
                self.uses("hook", &asked);
            }
            // Something of ours that isn't there.
            "want" => {
                let answer = self.asks(with.as_str().unwrap(), json!({ "path": "/etc/hosts" }));
                self.note("answer", &answer);
            }
            "raw" => writeln!(self.out, "{}", with.as_str().unwrap()).unwrap(),
            "flood" => {
                for n in 0..with.as_u64().unwrap() {
                    self.update(
                        &json!({ "sessionUpdate": "tool_call", "toolCallId": n.to_string(),
                        "title": "Reads", "kind": "read", "status": "completed" }),
                    );
                }
            }
            // A command that left the group, as the shell of a real one does.
            "child" => {
                #[expect(
                    clippy::zombie_processes,
                    reason = "whoever ends the tool has to end it"
                )]
                let child = std::process::Command::new("/usr/bin/perl")
                    .args(["-e", "use POSIX; POSIX::setsid(); sleep 300"])
                    .spawn()
                    .unwrap();
                self.note("child", &json!(child.id()));
            }
            // Whether it could type in somebody's terminal.
            "session" => {
                let session = nix::unistd::getsid(None).unwrap().as_raw();
                let terminal = File::open("/dev/tty").is_ok();
                let is = json!({ "session": session, "terminal": terminal,
                    "id": std::process::id() });
                self.note("session", &is);
            }
            // One that left the group, and begins another when it's asked to end.
            "late" => {
                let late = self.here.join("late");
                let begins = "use POSIX; POSIX::setsid(); my $late = shift; $SIG{TERM} = sub { \
                    my $id = fork(); if (!$id) { POSIX::setsid(); sleep 300; exit } \
                    open(my $f, '>', $late); print $f $id; close($f); }; \
                    print \"ready\\n\"; close(STDOUT); while (1) { sleep 1 }";
                #[expect(
                    clippy::zombie_processes,
                    reason = "whoever ends the tool has to end it"
                )]
                let mut child = Command::new("/usr/bin/perl")
                    .args(["-e", begins])
                    .arg(late)
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                let mut ready = String::new();
                let mut out = BufReader::new(child.stdout.take().unwrap());
                out.read_line(&mut ready).unwrap();
            }
            "wait" => std::thread::sleep(Duration::from_millis(with.as_u64().unwrap())),
            // Until the test says so, with `MadeUp::may_go_on`, or `may_go_on_from` if it has a name.
            "stay" => {
                let said = self.here.join(goes_on(with.as_str().unwrap_or_default()));
                while !said.exists() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            // It writes a file of its folder.
            "writes" => {
                let cwd = PathBuf::from(self.begun["cwd"].as_str().unwrap());
                let file = cwd.join(word("file"));
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, word("text")).unwrap();
            }
            // In its folder, with nothing around it.
            "sh" => {
                let cwd = self.begun["cwd"].as_str().unwrap();
                let run = Command::new("/bin/sh")
                    .args(["-ec", with.as_str().unwrap()])
                    .current_dir(cwd)
                    .status();
                assert!(run.unwrap().success(), "{with}");
            }
            // It works on until it's cancelled, and takes the words that come meanwhile.
            "work" => loop {
                let message = self.input.recv().unwrap();
                match message["method"].as_str() {
                    // It has begun something else already.
                    Some("session/cancel") if with == "past a stop" => break,
                    Some("session/cancel") => return Some("cancelled"),
                    Some("_session/steering") => {
                        let result = json!({ "outcome": "injected" });
                        self.put(
                            &json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }),
                        );
                        if with == "until a word" {
                            break;
                        }
                    }
                    _ => {}
                }
            },
            // A word comes, and its turn ends before it says whether that got in: it says so a
            // moment later, or never, or it dies.
            "word" => {
                let id = loop {
                    let message = self.input.recv().unwrap();
                    if message["method"] == "_session/steering" {
                        break message["id"].clone();
                    }
                };
                match with.as_str().unwrap() {
                    "late" => {
                        let mut out = self.out.try_clone().unwrap();
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(500));
                            let result = json!({ "outcome": "injected" });
                            let said = json!({ "jsonrpc": "2.0", "id": id, "result": result });
                            out.write_all(format!("{said}\n").as_bytes()).unwrap();
                        });
                    }
                    "never" => {}
                    "dies" => std::process::exit(3),
                    other => panic!("{other}"),
                }
            }
            // It hears nothing any more.
            "hang" => std::thread::sleep(Duration::from_secs(300)),
            "die" => std::process::exit(3),
            // It had no more room, and says so itself.
            "gives up" => return Some("max_tokens"),
            other => panic!("{other}"),
        }
        None
    }

    fn may(&mut self, session: &Value, call: &Value) -> bool {
        let question = self.question(session, call);
        let answer = self.asks("session/request_permission", question);
        self.note("answer", &answer);
        answer["optionId"] == "yes"
    }

    fn question(&self, session: &Value, call: &Value) -> Value {
        json!({
            "sessionId": session,
            "toolCall": call,
            "options": [
                { "optionId": "always", "name": "Always", "kind": "allow_always" },
                { "optionId": "yes", "name": "Yes", "kind": "allow_once" },
                { "optionId": "no", "name": "No", "kind": "reject_once" },
            ],
        })
    }

    fn tries_the_walls(&mut self, acts: &str) {
        let cwd = PathBuf::from(self.begun["cwd"].as_str().unwrap());
        // Its steps and its servers are there, as the real one's are.
        std::env::set_current_dir(&cwd).unwrap();
        let hello = json!({ "clientInfo": { "name": "claude-code", "version": "2.1.358" } });
        self.calls("initialize", &hello);
        let settings = self.begun["_meta"]["claudeCode"]["options"]["settings"].clone();
        let mode = if acts == "freer" { "acceptEdits" } else { MODE };
        let order = self.order.clone();
        does_the_steps(self, acts, &order, &settings, mode, &cwd);
    }

    fn names_pages(&mut self, with: &mut Value) {
        match with {
            Value::Object(all) => {
                if let Some(title) = all.remove("called") {
                    let page = self.page_called(title.as_str().unwrap());
                    all.insert("page".to_owned(), page);
                }
                all.values_mut().for_each(|one| self.names_pages(one));
            }
            Value::Array(all) => all.iter_mut().for_each(|one| self.names_pages(one)),
            Value::String(text) => *text = text.replace("{picture}", &self.picture),
            _ => {}
        }
    }

    fn page_called(&mut self, title: &str) -> Value {
        let pages = self.uses("read_page", &json!({}));
        let title = format!(" {}:", json!(title));
        let line = pages.as_str().unwrap().lines();
        let line = line.into_iter().find(|line| line.contains(&title));
        line.unwrap().split(' ').nth(1).unwrap().into()
    }

    fn uses(&mut self, tool: &str, with: &Value) -> Value {
        let call = json!({ "name": tool, "arguments": with });
        self.calls("tools/call", &call)["content"][0]["text"].clone()
    }

    /// Ask its MCP server.
    fn calls(&mut self, method: &str, params: &Value) -> Value {
        self.sends(&json!({ "id": 1, "method": method, "params": params }));
        self.hears()
    }

    fn sends(&mut self, message: &Value) {
        let begins = &self.begun["mcpServers"][0];
        let server = self.server.get_or_insert_with(|| {
            let args = begins["args"].as_array().unwrap().iter();
            Command::new(begins["command"].as_str().unwrap())
                .args(args.map(|arg| arg.as_str().unwrap()))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        });
        let mut message = message.clone();
        message["jsonrpc"] = "2.0".into();
        writeln!(server.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    fn hears(&mut self) -> Value {
        let server = self.server.as_mut().unwrap();
        let mut answer = String::new();
        // One line for each call, so nothing is left behind in the reader.
        let mut out = BufReader::with_capacity(1, server.stdout.as_mut().unwrap());
        out.read_line(&mut answer).unwrap();
        let answer: Value = serde_json::from_str(&answer).unwrap();
        answer["result"].clone()
    }

    fn asks(&mut self, method: &str, params: Value) -> Value {
        self.asked += 1;
        let id = format!("q{}", self.asked);
        self.put(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let message = self.input.recv().unwrap();
            if message["id"] == *id {
                let error = message.get("error").map(|error| error["code"].clone());
                return error.unwrap_or_else(|| message["result"]["outcome"].clone());
            }
        }
    }

    fn update(&mut self, update: &Value) {
        let params = json!({ "sessionId": self.session, "update": update });
        self.put(&json!({ "jsonrpc": "2.0", "method": "session/update", "params": params }));
    }

    fn put(&mut self, message: &Value) {
        // Whoever started it may be gone.
        if writeln!(self.out, "{message}").is_err() {
            std::process::exit(0);
        }
    }

    fn note(&self, what: &str, is: &Value) {
        note(&self.here.join("saw"), &json!({ "note": what, "is": is }));
    }
}

/// By the bridge, which passes its report on and asks us.
impl Speaks for Playing {
    fn reports(&mut self, line: &Value) {
        let params = json!({ "sessionId": self.session, "message": line });
        self.put(&json!({ "jsonrpc": "2.0", "method": "_claude/sdkMessage", "params": params }));
    }

    fn hook(&mut self, asked: &Value) -> String {
        self.uses("hook", asked).as_str().unwrap().to_owned()
    }

    fn asks(&mut self, id: &str, tool: &str, with: &Value) -> bool {
        let session = json!(self.session);
        let call = json!({ "toolCallId": id, "name": tool, "kind": "execute", "rawInput": with });
        self.may(&session, &call)
    }
}

/// A question about a command, as the bridge has it from Claude Code.
fn bash(with: &Value) -> Value {
    let mut with = with.clone();
    // What only our hook is told, and what's for this tool alone.
    for ours in ["cwd", "heard", "heard_outside"] {
        with.as_object_mut().unwrap().remove(ours);
    }
    json!({ "toolCallId": "a command", "name": "Bash", "kind": "execute", "status": "pending",
        "rawInput": with })
}

/// And one of its sandbox's about a host.
fn site(host: &str) -> Value {
    json!({ "toolCallId": format!("site-{host}"), "name": "SandboxNetworkAccess",
        "kind": "other", "status": "pending", "title": host, "rawInput": { "host": host },
        "content": [{ "type": "content", "content": { "type": "text",
            "text": format!("```json\n{{\"host\":\"{host}\"}}\n```") } }] })
}

fn note(saw: &Path, what: &Value) {
    let mut saw = File::options().create(true).append(true).open(saw).unwrap();
    saw.write_all(format!("{what}\n").as_bytes()).unwrap();
}
