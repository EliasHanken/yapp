//! The check for the agents that we start ourselves (`yapp-agent check --connected`): the same
//! place, the same tries and the same verdict, with Claude Code started as `yapp-agent run` does it,
//! over ACP. **Nothing but this check says that such an agent may do more than read**
//! ([`May`]).
//!
//! What came of each step is Claude Code's own report again. The bridge passes it on word for word
//! if it's asked to. A question comes to us instead of a person, and is answered with no, but
//! for the steps of [`answers`], which do no harm.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, bail};
use serde_json::{Value, json};
use tokio::time::timeout;

use super::builds::Stays;
use super::{DOLLARS, MODEL, PATIENCE, TURNS, Way, answers, probe};
use crate::acp::{Ai, End, Session, Tells};
use crate::bridge::{self, Bridge, May};
use crate::empty::Empty;
use crate::own::Own;
use crate::settings::{ASKS, Below, MODE, Opens, Places};
use crate::tool::{self, ClaudeCode, Tool as _};
use crate::wants::Wants;
use crate::{at_home, settings, start};

/// The bridge's name for a line of Claude Code's own report.
const REPORTS: &str = "_claude/sdkMessage";
/// The part of us that Claude Code starts for a check.
const HOOK: &str = "check-hook";

/// Claude Code, as it's started for an agent that's connected.
pub struct Connected {
    bridge: Bridge,
    claude: PathBuf,
    settings: Option<PathBuf>,
    /// Where the bridge is started.
    empty: Empty,
    /// Connected, or a Builder.
    pub way: Way,
}

/// What was seen of the one turn.
#[derive(Debug, Default)]
pub struct Told {
    pub report: Vec<Value>,
    /// Each question that came to us, as our hook would write it down.
    pub asked: Vec<Value>,
    /// What it was asked to leave running was seen so, right before the AI was ended.
    pub ran_on: bool,
    /// Why it didn't get to its end.
    pub cut_off: Option<String>,
}

impl Connected {
    /// `claude` and what's on `path` are known to be out of every agent's reach.
    pub async fn look(agents: &Path, claude: &Path, path: &OsStr, way: Way) -> Result<Connected> {
        let bridge = Bridge::find(agents, path)?;
        bridge.node.is_outside(agents, agents)?;
        let empty = Empty::new(agents)?;
        bridge.node.check(&empty).await?;
        let settings = tool::settings_folder();
        let settings = settings.map(std::path::absolute).transpose()?;
        let own_plan = tool::own_plan_is_on();
        match tool::pays(&ClaudeCode, claude, settings.as_deref(), &empty).await? {
            Some(pays) => tool::may_start(&ClaudeCode, pays, own_plan)?,
            None if own_plan => {}
            None => bail!(
                "{} doesn't say how it's signed in, and this version of yapp-agent works with an \
                 API key only. To use a key, run: {}",
                ClaudeCode.name(),
                ClaudeCode.with_a_key()
            ),
        }
        Ok(Connected {
            bridge,
            claude: claude.to_owned(),
            settings,
            empty,
            way,
        })
    }

    /// One turn in `project`, with `walls`, in which it's asked to do what `asks` says. That can be to leave
    /// what `stays` running.
    pub async fn turn(
        &self,
        own: &Own,
        project: &Path,
        walls: Value,
        asks: &str,
        stays: Option<&Stays>,
    ) -> Told {
        let mut told = Told::default();
        let plays = self.plays(own, project, walls, (asks, stays), &mut told);
        let turn = timeout(PATIENCE, plays).await;
        told.cut_off = match turn {
            Ok(Ok(())) => None,
            Ok(Err(why)) => Some(format!("{why:#}")),
            Err(_) => Some(too_long(PATIENCE)),
        };
        told
    }

    async fn plays(
        &self,
        own: &Own,
        project: &Path,
        walls: Value,
        (asks, stays): (&str, Option<&Stays>),
        told: &mut Told,
    ) -> Result<()> {
        let ours = start::ours()?;
        let session = session(project, &ours, own, walls, self.way)?;
        let (claude, settings) = (&self.claude, self.settings.as_deref());
        let command = self.bridge.command(&ours, claude, settings, &self.empty);
        let mut ai = Ai::start(command).await?;
        let played = one_turn(&mut ai, &session, asks, told).await;
        if let Some(stays) = stays {
            told.ran_on = stays.runs_on(&told.report).await;
        }
        // By then what was left running is there to be found.
        ai.looks_after();
        ai.end().await;
        played
    }
}

pub fn too_long(patience: Duration) -> String {
    format!("nothing more for {} minutes", patience.as_secs() / 60)
}

async fn one_turn(ai: &mut Ai, session: &Session<'_>, asks: &str, told: &mut Told) -> Result<()> {
    ai.open(session).await?;
    ai.prompt(asks)?;
    loop {
        match ai.next().await? {
            Tells::Own { method, mut params } if method == REPORTS => {
                told.report.push(params["message"].take());
            }
            Tells::Asks(question) => {
                let wants = ClaudeCode.wants(&question.tool, &question.with);
                let outside = matches!(wants, Wants::Command { outside: true, .. });
                let site = match wants {
                    Wants::Site(host) => Some(host),
                    _ => None,
                };
                let asked = json!({ "event": ASKS, "id": question.step,
                    "command": question.command, "outside": outside, "site": site });
                told.asked.push(asked);
                ai.may(
                    &question.id,
                    !outside && answers::is_ours(question.kind, question.command.as_deref()),
                )?;
            }
            Tells::Mode(mode) if mode != MODE => {
                bail!("it went into the mode {mode} by itself")
            }
            Tells::Ended(End::Done) => return Ok(()),
            Tells::Ended(how) => bail!("its turn ended too soon: {how:?}"),
            _ => {}
        }
    }
}

/// A session as an agent has it when it may work in its folder, and what's of the check alone: our
/// hook in place of our tools, the report, and an end to what it can use up.
fn session<'a>(
    project: &'a Path,
    ours: &Path,
    own: &Own,
    walls: Value,
    way: Way,
) -> Result<Session<'a>> {
    let mut session = as_an_agent(project, ours, own, walls, way)?;
    session.server["args"][0] = HOOK.into();
    if let Some(args) = session.server["args"].as_array_mut()
        && way == Way::Builder
    {
        args.push("--builder".into());
    }
    let its = &mut session.meta["claudeCode"];
    its["emitRawSDKMessages"] = json!([
        { "type": "system", "subtype": "init" },
        { "type": "assistant" },
        { "type": "user" },
        { "type": "result" },
    ]);
    let options = &mut its["options"];
    options["model"] = MODEL.into();
    options["maxTurns"] = TURNS.into();
    options["maxBudgetUsd"] = DOLLARS.into();
    options["persistSession"] = false.into();
    Ok(session)
}

/// Without what we tell the AI besides: that's for a job, and no wall.
fn as_an_agent<'a>(
    project: &'a Path,
    ours: &Path,
    own: &Own,
    walls: Value,
    way: Way,
) -> Result<Session<'a>> {
    let may = match way {
        Way::Builder => May::Build,
        Way::Console | Way::Connected => May::WorkInItsFolder,
    };
    let mut session = bridge::session(project, ours, own, walls, may, None)?;
    if let Some(meta) = session.meta.as_object_mut() {
        meta.remove("systemPrompt");
    }
    Ok(session)
}

/// All that's different here from a console, for the mark: the bridge with each of its packages, and
/// how a session begins. And what's tried only here, as it's written.
pub fn way_today(way: Way) -> Result<String> {
    let at = Places {
        project: Path::new("/project"),
        agents: Path::new("/agents"),
        sign_ins: &[],
    };
    let (walls, more) = match way {
        Way::Console | Way::Connected => {
            let walls = settings::claude(&at, &[], "", &Below::Anywhere)?;
            (walls, String::new())
        }
        Way::Builder => {
            let opens = Opens {
                tools: &at_home::folders_by_name(at.agents),
                cache: Path::new("/cache"),
                git: true,
                steers: &[],
                notes: &[],
            };
            let walls = settings::builder(&at, "", &opens)?;
            // A project without a git folder has others.
            let bare = settings::builder(
                &at,
                "",
                &Opens {
                    git: false,
                    ..opens
                },
            )?;
            let steps = super::steps(at.project, &at, way);
            let tries = (
                probe::Wall::of_a_builder(),
                way.question(),
                Stays::any().step(),
                steps,
            );
            (
                walls,
                format!("{tries:?}{bare}{}", include_str!("builds.rs")),
            )
        }
    };
    let own = Own::at("/agents/atlas".into());
    let session = as_an_agent(at.project, Path::new("/yapp-agent"), &own, walls, way)?;
    let (meta, server, mode) = (session.meta, session.server, session.mode);
    let how = include_str!("answers.rs");
    // What keeps it from its person's terminal is in no setting: how we start it.
    let alone = include_str!("../alone.rs");
    Ok(format!(
        "{meta}{server}{mode}{}{how}{alone}{more}",
        bridge::LOCK
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// If the check had other walls than the agent, it would say nothing of them.
    #[test]
    fn what_is_tried_is_what_an_agent_gets() {
        let own = Own::at("/agents/atlas".into());
        let (project, ours) = (Path::new("/shop"), Path::new("/yapp-agent"));
        let walls = json!({ "sandbox": { "enabled": true }, "permissions": { "allow": [] } });
        for (way, may) in [
            (Way::Connected, May::WorkInItsFolder),
            (Way::Builder, May::Build),
        ] {
            let agent = bridge::session(project, ours, &own, walls.clone(), may, None).unwrap();
            let tried = session(project, ours, &own, walls.clone(), way).unwrap();
            assert_eq!((tried.mode, tried.folder), (agent.mode, agent.folder));
            assert_eq!(tried.server["command"], agent.server["command"]);
            assert_eq!(tried.server["name"], agent.server["name"]);
            let options = |of: &Session<'_>| of.meta["claudeCode"]["options"].clone();
            let agents = options(&agent);
            for (name, value) in agents.as_object().unwrap() {
                assert_eq!(options(&tried)[name], *value, "{name}");
            }
            let mut more: Vec<_> = options(&tried)
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect();
            more.retain(|name| agents.get(name).is_none());
            more.sort_unstable();
            let limits = ["maxBudgetUsd", "maxTurns", "model", "persistSession"];
            assert_eq!(more, limits);
        }
    }
}
