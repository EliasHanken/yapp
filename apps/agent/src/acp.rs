//! An AI tool that we start ourselves and speak to over stdio, by the
//! [Agent Client Protocol](https://agentclientprotocol.com), version 1: JSON-RPC, one message a
//! line. Only this module knows how that looks. The others get [`Tells`], so another version is
//! another mapping.
//!
//! **The protocol is no wall:** the tool does its steps itself, and keeps to our answers or doesn't.
//! What holds stands in how it's started. What's here makes sure that it can't do more *through us*:
//! we offer it no files and no terminal, and refuse those calls, since they'd run outside its
//! sandbox. What it sends is a stranger's: each line has a size, what waits has a number, and a tool
//! that speaks nonsense is ended.

mod hold;
mod read;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt as _, BufReader};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::mpsc;
use tokio::time::{Instant, timeout, timeout_at};
use yapp_mcp_lines::{Line, next_line};

use yapp_bot::types::AgentModelDto;

use crate::allows::Learned;
use crate::alone::Alone;

use hold::Held;
pub use read::{End, How, Kind, Step, Task, TaskHow};

const VERSION: u64 = 1;
/// A change comes with the whole file before and after.
const LINE_BYTES: usize = 8 * 1024 * 1024;
/// How many lines that aren't the protocol's a tool may write before it's taken for broken.
const NONSENSE: u32 = 20;
/// How long it may take to answer what isn't a turn.
const PATIENCE: Duration = Duration::from_secs(60);
/// How long a turn that's over waits for the answers about words that were given into it.
const LATE: Duration = Duration::from_secs(2);
/// What may wait to be read by it. One that doesn't read is taken for dead.
const UNREAD: usize = 64;
/// How many questions and commands are kept in mind.
const KEPT: usize = 64;
const NOT_THERE: i64 = -32601;

/// What the tool said it can do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Can {
    /// Go on with a session from before, without telling it all again.
    resume: bool,
    /// The same, telling it all again.
    load: bool,
    /// Take a word in the middle of a turn. It's the bridge's own, and no part of the protocol.
    pub steer: bool,
}

/// How a session begins.
#[derive(Debug, Clone)]
pub struct Session<'a> {
    pub folder: &'a Path,
    /// The one MCP server it gets, in the protocol's words.
    pub server: Value,
    /// What only this tool understands, such as its walls.
    pub meta: Value,
    /// The only mode it may work in, if it has modes.
    pub mode: &'a str,
    /// Go on with this one, if it's still there.
    pub before: Option<&'a str>,
    /// The models that it may work with, the one it should take first. None: whichever it takes
    /// itself.
    pub models: Vec<Wanted>,
    /// The ids of those of them of which nobody knows yet how hard they can think.
    pub learn: Vec<String>,
}

/// A model that a session may have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    pub id: String,
    /// The ids of how hard it may think, the one it should take first. None: as the tool has it, which
    /// is never touched then.
    pub efforts: Vec<String>,
}

/// A session that's open.
#[derive(Debug)]
pub struct Opened {
    pub id: String,
    /// It's the one from before.
    pub goes_on: bool,
    /// The id of its model, if the tool says.
    pub model: Option<String>,
    /// How hard that one thinks, by the tool's word, if it was told.
    pub effort: Option<String>,
    /// Those that the tool has, in its words.
    pub models: Vec<AgentModelDto>,
    /// And how hard some of them can think.
    pub efforts: Vec<Learned>,
}

/// What the tool tells, in our words.
#[derive(Debug, Clone, PartialEq)]
pub enum Tells {
    /// The whole plan as it is now.
    Plan(Vec<Task>),
    Step(Step),
    /// A part of what the AI says.
    Said(String),
    /// The AI thinks. What, nobody is told.
    Thinks,
    /// A helper of the AI's, and whether it works.
    Helper(String, bool),
    /// It's in another mode now.
    Mode(String),
    Asks(Question),
    /// It doesn't want the answer to this one any more.
    Withdrawn(Asked),
    /// Whether the word given with [`Ai::steer`] got into the turn. It comes before the turn's end,
    /// or never.
    Steered(bool),
    Ended(End),
    /// Something of this tool's alone, which the protocol leaves room for. It only comes if
    /// [`Session::meta`] asks for it.
    Own {
        method: String,
        params: Value,
    },
}

/// Which question. Each is answered once.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Asked(String);

/// Whether a step may be done.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub id: Asked,
    /// The step it's about.
    pub step: String,
    pub kind: Kind,
    /// The whole command, if it's about one and the tool said it.
    pub command: Option<String>,
    /// What the AI says that the command is for.
    pub what_for: Option<String>,
    /// The file, as the tool said it.
    pub file: Option<String>,
    /// The tool's own word for what it would use, and what with. Only the tool's part of us reads it
    /// ([`crate::tool::Tool::wants`]).
    pub tool: String,
    pub with: Value,
}

struct Open {
    /// As the tool wrote it: a number or a text.
    id: Value,
    once: Option<Value>,
    never: Option<Value>,
}

/// A running AI tool.
pub struct Ai {
    held: Held,
    to_it: mpsc::Sender<String>,
    /// Read by a task of its own: a line that's half read would be lost each time [`Ai::next`] is
    /// dropped.
    from_it: mpsc::Receiver<std::io::Result<Line>>,
    asked: u64,
    nonsense: u32,
    pub can: Can,
    session: String,
    prompt: Option<u64>,
    steers: HashSet<u64>,
    /// How the turn ended, and until when that waits for the answers to `steers`.
    ended: Option<(End, Instant)>,
    helpers: HashSet<String>,
    open: HashMap<Asked, Open>,
    /// The command of a step, which its question needn't say again.
    commands: VecDeque<(String, String)>,
}

impl Ai {
    /// Start `command`, and say hello.
    pub async fn start(command: Alone) -> Result<Ai> {
        let (held, input, output) = Held::start(command)?;
        let (to_it, waits) = mpsc::channel(UNREAD);
        tokio::spawn(write(input, waits));
        // One at a time, so a tool that floods waits for us and fills nothing.
        let (line, from_it) = mpsc::channel(1);
        tokio::spawn(read_lines(output, line));
        let mut ai = Ai {
            held,
            to_it,
            from_it,
            asked: 0,
            nonsense: 0,
            can: Can::default(),
            session: String::new(),
            prompt: None,
            steers: HashSet::new(),
            ended: None,
            helpers: HashSet::new(),
            open: HashMap::new(),
            commands: VecDeque::new(),
        };
        let hello = json!({
            "protocolVersion": VERSION,
            "clientCapabilities": {
                "fs": { "readTextFile": false, "writeTextFile": false },
                "terminal": false,
                "subagents": {},
                // Without it compacting comes as a step, if at all.
                "session": { "compaction": {} },
            },
            "clientInfo": { "name": "yapp-agent", "title": "YAPP",
                "version": env!("CARGO_PKG_VERSION") },
        });
        let hello = ai.ask("initialize", hello).await?;
        if hello["protocolVersion"] != VERSION {
            bail!("The AI tool doesn't speak version {VERSION} of the Agent Client Protocol.");
        }
        let can = &hello["agentCapabilities"];
        ai.can = Can {
            resume: can["sessionCapabilities"]["resume"].is_object(),
            load: can["loadSession"] == true,
            steer: hello["_meta"]["steering"]["supported"] == true,
        };
        Ok(ai)
    }

    /// Open a session, or go on with the one before. It's in `session.mode` then, and has one of
    /// `session.models`, or it's an error.
    pub async fn open(&mut self, session: &Session<'_>) -> Result<Opened> {
        let how = match self.can {
            Can { resume: true, .. } => Some("session/resume"),
            Can { load: true, .. } => Some("session/load"),
            _ => None,
        };
        let with = json!({ "cwd": session.folder, "mcpServers": [session.server],
            "_meta": session.meta });
        let mut opened = None;
        if let (Some(before), Some(how)) = (session.before, how) {
            let mut with = with.clone();
            with["sessionId"] = before.into();
            // One that's gone is no reason to stop. One that died is, and shows at the next word.
            let again = self.ask(how, with).await;
            opened = again.ok().map(|said| (before.to_owned(), said, true));
        }
        let (id, said, goes_on) = match opened {
            Some(opened) => opened,
            None => {
                let said = self.ask("session/new", with).await?;
                let id = said["sessionId"].as_str().filter(|id| !id.is_empty());
                let id = id.context("The AI tool opened no session.")?.to_owned();
                (id, said, false)
            }
        };
        self.session.clone_from(&id);
        let (mut model, models) = read::models(&said);
        let (mut effort, mut efforts) = (None, Vec::new());
        if session.models.is_empty() {
            efforts.extend(model.clone().map(|id| (id, read::efforts(&said).1)));
        } else {
            // The list is only ever that of the model it has.
            for id in &session.learn {
                if models.iter().any(|one| one.id == *id)
                    && let Some(said) = self.has_model(id).await
                {
                    efforts.push((id.clone(), read::efforts(&said).1));
                }
            }
            let (id, said) = self.takes_one(&session.models, &models).await?;
            efforts.push((id.id.clone(), read::efforts(&said).1));
            effort = self.thinks(id, &said).await?;
            model = Some(id.id.clone());
        }
        // It takes the first one from its person's own settings. And another model can have another
        // mode, so it's said again after one was chosen.
        let is = said["modes"]["currentModeId"].as_str();
        if is.is_some_and(|is| is != session.mode || !session.models.is_empty()) {
            let mode = json!({ "sessionId": id, "modeId": session.mode });
            let set = self.ask("session/set_mode", mode).await;
            set.with_context(|| {
                format!("The AI tool doesn't go into the mode “{}”", session.mode)
            })?;
        }
        Ok(Opened {
            id,
            goes_on,
            model,
            effort,
            models,
            efforts,
        })
    }

    /// The first of `wanted` that the tool `has` and takes, and what it said then. By its own word it
    /// has that one.
    async fn takes_one<'a>(
        &mut self,
        wanted: &'a [Wanted],
        has: &[AgentModelDto],
    ) -> Result<(&'a Wanted, Value)> {
        // One that isn't on its list could be taken for another that reads like it, or passed on.
        let there = wanted
            .iter()
            .filter(|want| has.iter().any(|one| one.id == want.id));
        for want in there {
            if let Some(said) = self.has_model(&want.id).await {
                return Ok((want, said));
            }
        }
        bail!(
            "The AI tool has none of the models that you allowed any more. To see which there are, \
             type yapp-agent models and the agent's name."
        )
    }

    /// It takes the model `id`: what it says of its settings then.
    async fn has_model(&mut self, id: &str) -> Option<Value> {
        let said = self.sets(read::MODEL, id).await.ok()?;
        (read::models(&said).0.as_deref() == Some(id)).then_some(said)
    }

    /// The first effort of `want` that the tool takes for that model, which it has and `said` so.
    /// None: nobody set a limit, and it's as the tool has it.
    async fn thinks(&mut self, want: &Wanted, said: &Value) -> Result<Option<String>> {
        let has = read::efforts(said).1;
        if want.efforts.is_empty() {
            return Ok(None);
        }
        // Where the tool lists none, nobody can say whether it keeps to the limit.
        for id in &want.efforts {
            if !has.iter().any(|one| one.id == *id) || self.sets(read::EFFORT, id).await.is_err() {
                continue;
            }
            // The answer to that only says again what it was told. Told its model once more, the
            // bridge asks Claude Code how hard it really thinks, which settings can have decided.
            let said = self.has_model(&want.id).await;
            if said.is_some_and(|said| read::efforts(&said).0.as_ref() == Some(id)) {
                return Ok(Some(id.clone()));
            }
        }
        bail!(
            "The AI tool doesn't think as you allowed, whatever it's told. Look for what sets its \
             effort on this computer, or type yapp-agent effort, the agent's name and the model."
        )
    }

    async fn sets(&mut self, what: &str, id: &str) -> Result<Value> {
        let set = json!({ "sessionId": self.session, "configId": what, "value": id });
        self.ask("session/set_config_option", set).await
    }

    /// Give it `text` to work on. One turn at a time.
    pub fn prompt(&mut self, text: &str) -> Result<()> {
        if self.prompt.is_some() {
            bail!("The AI is at work already.");
        }
        self.helpers.clear();
        self.prompt = Some(self.request("session/prompt", &self.words(text))?);
        Ok(())
    }

    /// Put `text` into the turn that runs, where the tool can do that ([`Can::steer`]). What became
    /// of it comes as [`Tells::Steered`].
    pub fn steer(&mut self, text: &str) -> Result<()> {
        let mut words = self.words(text);
        // Without it one that came too late would begin a turn of its own.
        words["_meta"] = json!({ "steering": { "idleBehavior": "promptRequired" } });
        let id = self.request("_session/steering", &words)?;
        self.steers.insert(id);
        Ok(())
    }

    fn words(&self, text: &str) -> Value {
        json!({ "sessionId": self.session, "prompt": [{ "type": "text", "text": text }] })
    }

    /// Ask it to end the turn. What it still asks for is a no.
    pub fn cancel(&mut self) -> Result<()> {
        for (_, open) in std::mem::take(&mut self.open) {
            self.answer(&open.id, &json!({ "outcome": { "outcome": "cancelled" } }))?;
        }
        let session = json!({ "sessionId": self.session });
        self.send(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": session }))
    }

    /// The answer to a question: yes for this one time, or no.
    pub fn may(&mut self, id: &Asked, yes: bool) -> Result<()> {
        let Some(open) = self.open.remove(id) else {
            return Ok(());
        };
        let option = if yes { open.once } else { open.never };
        let outcome = match option {
            Some(option) => json!({ "outcome": "selected", "optionId": option }),
            // Without a no to pick, or a yes that's for this once, nothing is allowed.
            None => json!({ "outcome": "cancelled" }),
        };
        self.answer(&open.id, &json!({ "outcome": outcome }))
    }

    /// The next thing it tells. An error is the end of it: it died, or speaks nonsense. This can be
    /// dropped while it waits, and nothing gets lost.
    pub async fn next(&mut self) -> Result<Tells> {
        loop {
            let message = match self.ended {
                None => self.message().await?,
                Some((end, _)) if self.steers.is_empty() => return Ok(self.is_over(end)),
                Some((end, until)) => match timeout_at(until, self.message()).await {
                    Ok(Ok(message)) => message,
                    // It took too long, or died. The turn was over before.
                    Ok(Err(_)) | Err(_) => return Ok(self.is_over(end)),
                },
            };
            if let Some(told) = self.told(&message)? {
                return Ok(told);
            }
        }
    }

    /// See what it has started by now. What's seen once is found again at the end, also if it was left
    /// running on its own.
    pub fn looks_after(&mut self) {
        self.held.looks();
    }

    fn is_over(&mut self, end: End) -> Tells {
        self.ended = None;
        self.steers.clear();
        Tells::Ended(end)
    }

    /// End it and all it started.
    pub async fn end(self) {
        // Without its input it may end by itself.
        drop(self.to_it);
        self.held.end().await;
    }

    async fn message(&mut self) -> Result<Value> {
        loop {
            let line = self.from_it.recv().await;
            let line = line.context("The AI tool ended.")??;
            let message = match &line {
                Line::Message(bytes) if bytes.trim_ascii().is_empty() => continue,
                Line::Message(bytes) => serde_json::from_slice::<Value>(bytes).ok(),
                Line::TooLong => None,
            };
            match message.filter(Value::is_object) {
                Some(message) => return Ok(message),
                None => self.nonsense += 1,
            }
            if self.nonsense >= NONSENSE {
                bail!("The AI tool doesn't speak the Agent Client Protocol.");
            }
        }
    }

    /// Ask, and wait for the answer. What it tells meanwhile is from before, or nothing yet.
    async fn ask(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.request(method, &params)?;
        let answer = async {
            loop {
                let message = self.message().await?;
                if message["method"].is_string() {
                    self.refuse(&message)?;
                } else if message["id"] == id {
                    return result(message);
                }
            }
        };
        let answer = timeout(PATIENCE, answer).await;
        answer.map_err(|_| anyhow!("The AI tool doesn't answer ({method})."))?
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<u64> {
        self.asked += 1;
        let id = self.asked;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        Ok(id)
    }

    fn answer(&self, id: &Value, result: &Value) -> Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    /// Files, a terminal, or what else it asks of us: there's none here.
    fn refuse(&self, message: &Value) -> Result<()> {
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
            return Ok(());
        };
        let error = json!({ "code": NOT_THERE, "message": "yapp-agent doesn't offer that" });
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "error": error }))
    }

    fn send(&self, message: &Value) -> Result<()> {
        // Never waited for: a Stop must get by.
        let sent = self.to_it.try_send(format!("{message}\n"));
        sent.map_err(|_| anyhow!("The AI tool doesn't listen any more."))
    }

    fn told(&mut self, message: &Value) -> Result<Option<Tells>> {
        let params = &message["params"];
        match message["method"].as_str() {
            Some("session/update") => Ok(self.update(params)),
            Some("session/request_permission") => self.question(message),
            Some("$/cancel_request") => {
                let id = Asked(params["requestId"].to_string());
                let was = self.open.remove(&id);
                Ok(was.map(|_| Tells::Withdrawn(id)))
            }
            Some(method) if method.starts_with('_') && message.get("id").is_none() => {
                let is_ours = params["sessionId"] == *self.session;
                Ok(is_ours.then(|| Tells::Own {
                    method: method.to_owned(),
                    params: params.clone(),
                }))
            }
            Some(_) => self.refuse(message).map(|()| None),
            None => {
                let Some(id) = message["id"].as_u64() else {
                    return Ok(None);
                };
                if self.prompt == Some(id) {
                    self.prompt = None;
                    self.ended = Some((End::of(message), Instant::now() + LATE));
                    return Ok(None);
                }
                let steered = self.steers.remove(&id);
                let injected = message["result"]["outcome"] == "injected";
                Ok(steered.then_some(Tells::Steered(injected)))
            }
        }
    }

    /// Whether `session` is ours, or that of a helper that was named.
    fn knows(&self, session: &Value) -> bool {
        let id = session.as_str().unwrap_or_default();
        id == self.session || self.helpers.contains(id)
    }

    fn update(&mut self, params: &Value) -> Option<Tells> {
        if !self.knows(&params["sessionId"]) {
            return None;
        }
        let update = &params["update"];
        let from_a_helper = params["sessionId"] != *self.session;
        match update["sessionUpdate"].as_str()? {
            "subagent_update" => {
                let id = update["sessionId"].as_str()?;
                if !self.helpers.contains(id) && self.helpers.len() >= KEPT {
                    return None;
                }
                self.helpers.insert(id.to_owned());
                let state = update["state"]["state"].as_str()?;
                Some(Tells::Helper(
                    id.to_owned(),
                    matches!(state, "running" | "requires_action"),
                ))
            }
            "tool_call" | "tool_call_update" => {
                let mut step = Step::read(update)?;
                if from_a_helper {
                    // People hear how many helpers there are, and not what each does.
                    step.does = None;
                }
                if let Some(command) = read::command(update) {
                    self.commands.retain(|(id, _)| *id != step.id);
                    self.commands.push_back((step.id.clone(), command));
                    if self.commands.len() > KEPT {
                        self.commands.pop_front();
                    }
                }
                Some(Tells::Step(step))
            }
            // A helper speaks to the AI that has it, and has a plan and a mode of its own.
            _ if from_a_helper => None,
            "plan" => Some(Tells::Plan(Task::read_all(&update["entries"]))),
            "agent_message_chunk" => {
                let text = update["content"]["text"].as_str()?;
                Some(Tells::Said(text.to_owned()))
            }
            "agent_thought_chunk" => Some(Tells::Thinks),
            "compaction_update" => Step::compacts(update).map(Tells::Step),
            "current_mode_update" => {
                let mode = update["currentModeId"].as_str().unwrap_or_default();
                Some(Tells::Mode(mode.to_owned()))
            }
            _ => None,
        }
    }

    fn question(&mut self, message: &Value) -> Result<Option<Tells>> {
        let params = &message["params"];
        let id = message.get("id").filter(|id| !id.is_null());
        let step = Step::read(&params["toolCall"]);
        let (Some(id), Some(step)) = (id, step) else {
            return self.refuse(message).map(|()| None);
        };
        let asked = Asked(id.to_string());
        let too_many = self.open.len() >= KEPT || self.open.contains_key(&asked);
        if self.prompt.is_none() || too_many || !self.knows(&params["sessionId"]) {
            return self.refuse(message).map(|()| None);
        }
        let word = |said: &Value| said.as_str().unwrap_or_default().to_owned();
        let options = params["options"].as_array().map_or(&[][..], Vec::as_slice);
        // Never the one that's for always.
        let option = |kind: &str| {
            let option = options.iter().find(|option| option["kind"] == kind);
            option.map(|option| option["optionId"].clone())
        };
        let open = Open {
            id: id.clone(),
            once: option("allow_once"),
            never: option("reject_once"),
        };
        self.open.insert(asked.clone(), open);
        let command = read::command(&params["toolCall"]).or_else(|| {
            let mut kept = self.commands.iter().rev();
            Some(kept.find(|(of, _)| *of == step.id)?.1.clone())
        });
        // What the tool names in the question counts, or else what it is by the command.
        let kind = step.kind.unwrap_or(match command {
            Some(_) => Kind::Run,
            None => Kind::Other,
        });
        Ok(Some(Tells::Asks(Question {
            id: asked,
            step: step.id,
            kind,
            command,
            what_for: read::what_for(&params["toolCall"]),
            file: step.file,
            tool: word(&params["toolCall"]["name"]),
            with: params["toolCall"]["rawInput"].clone(),
        })))
    }
}

async fn write(mut input: ChildStdin, mut waits: mpsc::Receiver<String>) {
    while let Some(line) = waits.recv().await {
        let sent = input.write_all(line.as_bytes()).await;
        if sent.is_err() || input.flush().await.is_err() {
            return;
        }
    }
}

async fn read_lines(output: ChildStdout, line: mpsc::Sender<std::io::Result<Line>>) {
    let mut output = BufReader::new(output);
    while let Some(read) = next_line(&mut output, LINE_BYTES).await.transpose() {
        let ended = read.is_err();
        if line.send(read).await.is_err() || ended {
            return;
        }
    }
}

fn result(mut message: Value) -> Result<Value> {
    if message.get("error").is_some_and(|error| !error.is_null()) {
        // Its words could be anything, so they're for the terminal and never for the channel.
        let why = message["error"]["message"].as_str().unwrap_or("no reason");
        bail!("The AI tool says: {why}");
    }
    Ok(message["result"].take())
}
