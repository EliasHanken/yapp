//! The AI's tools of ours, for an agent that we start. The AI tool starts a small process for them,
//! `yapp-agent tools`, which holds nothing: it only passes lines on to the worker ([`pipe`]), by a
//! socket in the agent's own folder. No command of the AI reaches that one: the sandbox shuts every
//! socket and that folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt as _, BufReader, copy};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{AbortHandle, JoinSet};
use yapp_bot::types::MOST_HELPERS;
use yapp_mcp_lines::{Line, next_line};

use crate::in_answer;
use crate::mcp::{
    REVISION, add_picture, answer, edit_page, error, make_page, read_page, take_task,
    the_hooks_tool, told,
};
use crate::own::Own;
use crate::results::MOST;
use crate::settings::{BEGIN, FINISH, NOW, READY, SERVER, SHOW};

const LINE_BYTES: usize = 1024 * 1024;
/// What waits for the worker at once.
const AT_ONCE: usize = 32;
/// The path of a socket has to be shorter than this on a Mac.
const PATH_BYTES: usize = 104;

/// A call of one of our tools, by the AI or by its tool's own hook.
#[derive(Debug)]
pub struct Call {
    pub tool: String,
    pub with: Value,
    /// Dropped without an answer it's a no.
    pub back: oneshot::Sender<Result<String, String>>,
}

impl Call {
    /// Whoever asked may be gone.
    pub fn say(self, said: Result<String, String>) {
        let _ = self.back.send(said);
    }

    /// Nobody waits for the answer any more.
    pub fn is_given_up(&self) -> bool {
        self.back.is_closed()
    }
}

/// Where the calls come in, for as long as it's there.
pub struct Desk {
    path: PathBuf,
    pub calls: mpsc::Receiver<Call>,
    listens: tokio::task::JoinHandle<()>,
}

impl Desk {
    /// In the agent's own folder, which its worker holds.
    pub fn open(own: &Own) -> Result<Desk> {
        let path = socket(own.path());
        if path.as_os_str().len() >= PATH_BYTES {
            bail!(
                "The path to {} is too long for a socket.",
                own.path().display()
            );
        }
        // Left by a worker that was cut off.
        let _ = std::fs::remove_file(&path);
        let socket = UnixListener::bind(&path);
        let socket = socket.with_context(|| format!("Can't listen in {}", own.path().display()))?;
        let (to_us, calls) = mpsc::channel(AT_ONCE);
        let listens = tokio::spawn(async move {
            while let Ok((line, _)) = socket.accept().await {
                tokio::spawn(serve(line, to_us.clone()));
            }
        });
        Ok(Desk {
            path,
            calls,
            listens,
        })
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.listens.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

fn socket(own: &Path) -> PathBuf {
    own.join("s")
}

/// `yapp-agent tools`: what comes in goes to the worker of the agent in `own`, and back.
pub async fn pipe(own: &Path) -> Result<()> {
    let line = UnixStream::connect(socket(own)).await;
    let (mut from, mut to) = line.context("This agent isn't running")?.into_split();
    let (mut input, mut out) = (tokio::io::stdin(), tokio::io::stdout());
    let back = async {
        copy(&mut from, &mut out).await?;
        out.flush().await
    };
    // Whichever ends first, the other has nobody left.
    tokio::select! {
        done = copy(&mut input, &mut to) => done.map(drop)?,
        done = back => done?,
    }
    Ok(())
}

/// Speak MCP on `line`. Each call is answered by itself: the hook asks about a step while one of our
/// tools still works. One that the AI takes back, or whose line is gone, is given up.
async fn serve(line: UnixStream, to_us: mpsc::Sender<Call>) {
    let (input, mut out) = line.into_split();
    let mut input = BufReader::new(input);
    let (say, mut said) = mpsc::channel::<Value>(AT_ONCE);
    tokio::spawn(async move {
        while let Some(message) = said.recv().await {
            if out
                .write_all(format!("{message}\n").as_bytes())
                .await
                .is_err()
            {
                return;
            }
        }
    });
    // What still waits ends with the line.
    let mut calls = JoinSet::new();
    let mut open: HashMap<String, AbortHandle> = HashMap::new();
    while let Ok(Some(line)) = next_line(&mut input, LINE_BYTES).await {
        while calls.try_join_next().is_some() {}
        open.retain(|_, call| !call.is_finished());
        let message = match &line {
            Line::Message(bytes) => serde_json::from_slice::<Value>(bytes).ok(),
            Line::TooLong => None,
        };
        let Some(message) = message else {
            continue;
        };
        if message["method"] == "notifications/cancelled" {
            if let Some(call) = open.remove(&message["params"]["requestId"].to_string()) {
                call.abort();
            }
            continue;
        }
        let (Some(id), Some(method)) = (message.get("id"), message["method"].as_str()) else {
            continue;
        };
        let (id, say, to_us) = (id.clone(), say.clone(), to_us.clone());
        let params = &message["params"];
        let result = match method {
            "initialize" => json!({
                "protocolVersion": REVISION,
                "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "tools": {} },
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": tools() }),
            "tools/call" => {
                let tool = params["name"].as_str().unwrap_or_default().to_owned();
                let with = params["arguments"].clone();
                let its_id = id.to_string();
                let waits = calls.spawn(async move {
                    let said = call(&to_us, tool, with).await;
                    let _ = say.send(answer(&id, &said)).await;
                });
                open.insert(its_id, waits);
                continue;
            }
            _ => {
                let _ = say.send(error(&id, -32601, "Method not found")).await;
                continue;
            }
        };
        let _ = say.send(answer(&id, &result)).await;
    }
}

async fn call(to_us: &mpsc::Sender<Call>, tool: String, with: Value) -> Value {
    let (back, said) = oneshot::channel();
    let asked = to_us.send(Call { tool, with, back }).await;
    match (asked, said.await) {
        (Ok(()), Ok(Ok(text))) => told(&text, false),
        (Ok(()), Ok(Err(why))) => told(&why, true),
        _ => told("yapp-agent has ended, so this can't be done.", true),
    }
}

/// Which files changed we see ourselves. Why, only the AI can say.
fn why_files() -> Value {
    json!({ "type": "array",
        "description": "Why you changed each file since you last said, for the people in the \
            channel. Which ones changed is seen by itself",
        "items": { "type": "object", "properties": {
            "file": { "type": "string", "description": "Its path, from your folder" },
            "why": { "type": "string", "description": "What it does for people now, in a few \
                plain words, such as “The page asks which look you want”" },
        }, "required": ["file", "why"], "additionalProperties": false } })
}

/// Which pages there are we see ourselves, too.
fn made() -> Value {
    let text = |about: &str| json!({ "type": "string", "description": about });
    json!({ "type": "array", "maxItems": MOST,
        "description": "Which pages and pictures people see as what came of it, the best first. Only \
            those you made in this job. Without this they see the newest",
        "items": { "type": "object", "properties": {
            "page": text("Its id. Leave it out for the job's page"),
            "picture": text("The id of a picture on it, if you mean another than the newest"),
            "says": text("What one sees there, in a few plain words"),
        }, "additionalProperties": false } })
}

fn tools() -> [Value; 12] {
    let text = |about: &str| json!({ "type": "string", "description": about });
    let texts = |about: &str| {
        json!({ "type": "array", "items": { "type": "string" },
        "description": about })
    };
    let tool = |name: &str, about: &str, with: Value, needs: &[&str]| {
        json!({ "name": name, "description": about, "inputSchema": { "type": "object",
            "properties": with, "required": needs, "additionalProperties": false } })
    };
    [
        the_hooks_tool(),
        tool(
            BEGIN,
            "Say what you'll do and what your person gets, before your first real step. They read \
             it in YAPP at once. Leave it out only for what you can answer in under half a minute. \
             Call it again if it becomes something else. Plain words for somebody who doesn't \
             code: no file names, commands or tools.",
            json!({
                "will": text("One short sentence: what you'll do, such as “I'll compare the trains”"),
                "you_get": text("One short sentence: what they have in the end, such as “You get \
                    one page with my pick and the cost”"),
                "steps": texts("2 to 6 steps, a few plain words each, such as “The trains”"),
                "title": text("What to call the job, in two to five words"),
                "until": text("When you think it's done, if you can tell, such as “in 10 minutes”"),
            }),
            &["will", "you_get", "steps", "title"],
        ),
        tool(
            NOW,
            "Say which of your steps you're at, each time you come to the next, and which a helper of \
             yours begins.",
            json!({
                "step": { "type": "integer", "minimum": 1,
                    "description": "Its number, by the steps you gave with begin" },
                "helper": { "type": "integer", "minimum": 1, "maximum": MOST_HELPERS,
                    "description": "If a helper does it: which one, by a number you give it" },
                "instead": text("Only if that step didn't work: what you do in its place, in a few \
                    plain words, or “nothing”. It becomes the next step, and you hear the new numbers"),
                "files": why_files(),
            }),
            &["step"],
        ),
        tool(
            READY,
            "Say that something can be looked at or used already, while you go on. Only for what \
             your person can really open now.",
            json!({ "what": text("What it is and where, in one sentence") }),
            &["what"],
        ),
        tool(
            FINISH,
            "The last thing you do for each order that you began with begin: what came of it. Your \
             person reads it as a message of its own. The result first, then the rest. If you \
             need something from them, it goes into needs_you, and not into the result.",
            json!({
                "needs_you": text("Only if you can't go on without them, or something was refused that \
                    they'd want: what you need, in one or two sentences, with your own pick. They read \
                    it first"),
                "not_done": text("What they asked for and isn't done, if there is any"),
                "result": text("What they have now, in a few plain sentences. What's longer goes \
                    into the job's page with show, before this"),
                "where": text("Where it is, such as a page's title"),
                "decided_for_you": texts("What you decided without asking, each with why"),
                "files": why_files(),
                "made": made(),
                "not_checked": text("What nobody tried or checked, honestly. If there's nothing: \
                    “nothing I know of”"),
            }),
            &["result", "not_checked"],
        ),
        tool(
            SHOW,
            "Add to the page that your job has in Docs, if your person chose a place for one: what \
             you make, as it's ready. The page has your title, your steps and the result by itself. \
             People who don't code read it.",
            json!({
                "add": text("Something that's ready, as Markdown for the end of the page: whole \
                    paragraphs, up to 6000 letters"),
                "how": text("If there's code: how it was made, what was changed and which tests \
                    ran. It goes into a page of its own inside, for those who want it"),
            }),
            &[],
        ),
        in_answer::tool(),
        add_picture(),
        make_page(),
        read_page(),
        edit_page(),
        take_task(),
    ]
}
