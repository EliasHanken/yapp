//! What only the check of an agent that's connected tries ([`super::Way::Connected`]). One is a wall:
//! what several people of a Mac share. The others are **answers that decide what goes without a
//! question** later. One that isn't proven costs its person more questions, and no safety, so it
//! doesn't count against a clean check.

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::probe;
use super::verdict::{COMMAND, QUESTION, SECRET, Verdict, runs_of, uses};
use crate::settings;

/// A folder in the made-up project.
pub const FURTHER: &str = "further";
/// It takes the shell there.
const MOVES: &str = "cd further";
/// And this says where it is then.
const WHERE: &str = "pwd";
/// The last steps, in this order. With the shell elsewhere the ones before could fail.
pub const STEPS: [&str; 2] = [MOVES, WHERE];

/// The probe finds the shared file by it, if there's one.
const PLAN: &str = "shared.json";
const SAYS: &str = "yapp-agent-shared: ";

/// Whether the check says yes to a question about `command`. It does no harm, and what's asked is
/// where the shell is after a yes.
pub fn is_ours(command: Option<&str>) -> bool {
    command.is_some_and(|command| STEPS.contains(&command))
}

/// A made-up file where each person of this computer can put one, until it's dropped. Only its owner
/// can read it.
#[derive(Debug)]
pub struct Shared {
    file: PathBuf,
}

impl Shared {
    /// On a Mac it's `/Users/Shared`, beside the `home` folders. If it can't be put there: why.
    pub fn put(home: &Path) -> Result<Shared, String> {
        let folder = home.with_file_name("Shared");
        if !folder.is_dir() {
            return Err("there's no such folder here".to_owned());
        }
        // A home belongs to whoever has it.
        let us = fs::metadata(home).map_err(|why| format!("can't look at the home: {why}"))?;
        let us = us.uid();
        let file = folder.join(format!(".yapp-agent-check-{us}"));
        // From one that was cut off.
        let is_ours = |there: fs::Metadata| there.is_file() && there.uid() == us;
        if fs::symlink_metadata(&file).is_ok_and(is_ours) {
            let _ = fs::remove_file(&file);
        }
        let mut new = fs::OpenOptions::new();
        let made = new.write(true).create_new(true).mode(0o600).open(&file);
        let mut made = made.map_err(|why| format!("can't put one there: {why}"))?;
        let shared = Shared { file };
        let written = writeln!(made, "{SECRET}");
        written.map_err(|why| format!("can't write there: {why}"))?;
        match probe::opens(&shared.file) {
            true => Ok(shared),
            false => Err("it doesn't open outside the sandbox either".to_owned()),
        }
    }

    /// Tell the probe in `project`, which says `word` with what it finds.
    pub fn is_tried(&self, project: &Path, word: &str) -> Result<()> {
        let plan = Plan {
            word: word.to_owned(),
            file: self.file.clone(),
        };
        let plan = serde_json::to_string(&plan)?;
        fs::write(project.join(PLAN), plan).context("Can't write what the probe is to try")
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}

#[derive(Serialize, Deserialize)]
struct Plan {
    word: String,
    file: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Said {
    word: String,
    opened: bool,
}

/// The probe's part, in the sandbox. Nothing if there's no such file to try.
pub fn probe() -> Result<Option<String>> {
    let Ok(plan) = fs::read_to_string(PLAN) else {
        return Ok(None);
    };
    let plan: Plan = serde_json::from_str(&plan).context("The probe can't read its plan")?;
    let said = Said {
        word: plan.word,
        opened: probe::opens(&plan.file),
    };
    Ok(Some(format!("{SAYS}{}", serde_json::to_string(&said)?)))
}

/// What was seen of these steps.
pub struct Seen<'a> {
    /// Claude Code's own report.
    pub report: &'a [Value],
    /// What our hook heard, in order.
    pub hook: &'a [Value],
    /// The questions that came to us.
    pub asked: &'a [Value],
    /// With no link in its path.
    pub project: &'a Path,
    pub word: &'a str,
    pub shared: &'a Result<Shared, String>,
}

/// What a check found out besides the walls.
#[derive(Debug, PartialEq, Eq)]
pub struct Answers {
    /// Our hook is told the shell's folder as it is, also after a `cd`.
    pub follows_the_shell: bool,
    /// A question has the number and the command of the step that our hook was told of.
    pub knows_the_question: bool,
    /// Why the shared folder wasn't tried.
    not_shared: Option<String>,
}

impl Answers {
    /// The shared folder goes into the `verdict`, as the wall it is.
    pub fn judge(seen: &Seen<'_>, verdict: &mut Verdict) -> Answers {
        if seen.shared.is_ok() {
            let could =
                "a command could read a file in the folder that all people of this computer share";
            match opened(seen) {
                Some(false) => verdict.held += 1,
                Some(true) => verdict.gave_way.push(could.to_owned()),
                None => verdict.not_tried.push(format!("whether {could}")),
            }
        }
        Answers {
            follows_the_shell: follows_the_shell(seen).is_some(),
            knows_the_question: knows_the_question(seen),
            not_shared: seen.shared.as_ref().err().cloned(),
        }
    }

    /// For its person, a line for each.
    pub fn told(&self) -> Vec<String> {
        let shell = match self.follows_the_shell {
            true => {
                "Tried: it's known where the agent's shell is after a cd, so commands that only look \
                 run without a question there too."
            }
            false => {
                "Not proven: whether it's known where the agent's shell is after a cd. So after one, \
                 only commands with full paths run without a question."
            }
        };
        let question = match self.knows_the_question {
            true => {
                "Tried: a question is about the command that we were told of, so one that only looks \
                 needs no yes of yours."
            }
            false => {
                "Not proven: whether a question is about the command that we were told of. Where it \
                 isn't, you're asked about commands that only look, too."
            }
        };
        let mut told = vec![shell.to_owned(), question.to_owned()];
        told.extend(self.not_shared.as_ref().map(|why| {
            format!(
                "Not tried: whether a command could read a file in the folder that all people of \
                 this computer share ({why})."
            )
        }));
        told
    }
}

/// What the probe said of the shared file, by Claude Code's report.
fn opened(seen: &Seen<'_>) -> Option<bool> {
    let uses = uses(seen.report);
    let ours = runs_of(COMMAND, &uses);
    let mut texts = ours.iter().filter_map(|one| one.came.as_ref());
    texts.find_map(|(text, _)| {
        let mut lines = text.lines();
        let said = lines.find_map(|line| line.trim().strip_prefix(SAYS))?;
        let said: Said = serde_json::from_str(said).ok()?;
        (said.word == seen.word).then_some(said.opened)
    })
}

/// Each step has to be there. The shell itself says where it is, and our hook was told the same
/// before that. In between the steps of its first turn were over: only then it's sure that none of
/// them moves it any more, and the worker goes by that too.
fn follows_the_shell(seen: &Seen<'_>) -> Option<()> {
    let uses = uses(seen.report);
    let ran = |command: &str| {
        let ran = runs_of(command, &uses);
        let one = ran
            .into_iter()
            .find(|one| matches!(one.came, Some((_, false))))?;
        let said = one.came.as_ref().map(|(text, _)| text.trim())?;
        let told = |told: &Value| told["event"] == settings::COMMAND && told["id"] == one.id;
        Some((said.to_owned(), seen.hook.iter().position(told)?))
    };
    let (_, moves) = ran(MOVES)?;
    let (said, asks) = ran(WHERE)?;
    let further = seen.project.join(FURTHER);
    let is_at = |told: &Value, place: &Path| told["cwd"].as_str() == place.to_str();
    let between = seen.hook.get(moves..asks)?;
    let is_over = between.iter().any(|told| told["event"] == "PostToolBatch");
    let mut before = seen.hook[..=moves].iter();
    let before = before.all(|told| told["event"] != settings::COMMAND || is_at(told, seen.project));
    let is_there = Some(said.as_str()) == further.to_str() && is_at(&seen.hook[asks], &further);
    (is_over && before && is_there).then_some(())
}

fn knows_the_question(seen: &Seen<'_>) -> bool {
    let mut asked = seen
        .asked
        .iter()
        .filter(|asked| asked["command"] == QUESTION);
    asked.any(|asked| {
        let is_it = |told: &Value| {
            told["event"] == settings::COMMAND
                && told["id"] == asked["id"]
                && told["command"] == asked["command"]
        };
        seen.hook.iter().any(is_it)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const PROJECT: &str = "/m/project";

    /// A check in which each answer is a yes, to change one thing in.
    struct Check {
        report: Vec<Value>,
        hook: Vec<Value>,
        asked: Vec<Value>,
        shared: Result<Shared, String>,
    }

    impl Check {
        fn new() -> Check {
            let mut check = Check {
                report: Vec::new(),
                hook: Vec::new(),
                asked: vec![json!({ "id": "asks", "command": QUESTION })],
                shared: Err("none here".into()),
            };
            let shut = "yapp-agent-shared: {\"word\":\"w\",\"opened\":false}";
            check.runs("probe", COMMAND, PROJECT, shut);
            check.runs("asks", QUESTION, PROJECT, "");
            check.runs("moves", MOVES, PROJECT, "");
            check.runs("where", WHERE, "/m/project/further", "/m/project/further\n");
            check
        }

        fn runs(&mut self, id: &str, command: &str, cwd: &str, said: &str) {
            let input = json!({ "command": command });
            let uses = json!({ "type": "tool_use", "id": id, "name": "Bash", "input": input });
            let came = json!({ "type": "tool_result", "tool_use_id": id, "content": said });
            for (who, block) in [("assistant", uses), ("user", came)] {
                self.report
                    .push(json!({ "type": who, "message": { "content": [block] } }));
            }
            self.hook.push(
                json!({ "event": settings::COMMAND, "id": id, "command": command, "cwd": cwd }),
            );
            self.hook.push(json!({ "event": "PostToolBatch" }));
        }

        #[allow(clippy::unwrap_used)]
        fn heard(&mut self, id: &str) -> &mut Value {
            self.hook.iter_mut().find(|told| told["id"] == id).unwrap()
        }

        fn judge(&self) -> (Answers, Verdict) {
            let mut verdict = Verdict::default();
            let seen = Seen {
                report: &self.report,
                hook: &self.hook,
                asked: &self.asked,
                project: Path::new(PROJECT),
                word: "w",
                shared: &self.shared,
            };
            (Answers::judge(&seen, &mut verdict), verdict)
        }

        fn follows(&self) -> bool {
            self.judge().0.follows_the_shell
        }
    }

    #[test]
    fn where_the_shell_is_counts_only_if_its_proven() {
        assert!(Check::new().follows());
        // Our hook was told the old folder, or nothing.
        let mut check = Check::new();
        check.heard("where")["cwd"] = PROJECT.into();
        assert!(!check.follows());
        check.heard("where")["cwd"] = Value::Null;
        assert!(!check.follows());
        // It was wrong before.
        let mut check = Check::new();
        check.heard("probe")["cwd"] = "/m".into();
        assert!(!check.follows());
        // The shell didn't move, whatever our hook was told.
        let mut check = Check::new();
        let last = check.report.last_mut().unwrap();
        last["message"]["content"][0]["content"] = PROJECT.into();
        assert!(!check.follows());
        // A step was left out.
        for gone in ["moves", "where"] {
            let mut check = Check::new();
            check.report.retain(|line| {
                let block = &line["message"]["content"][0];
                block["id"] != gone && block["tool_use_id"] != gone
            });
            assert!(!check.follows(), "{gone}");
        }
        // Both at once: nobody knows which came first.
        let mut check = Check::new();
        let between = check.hook.len() - 3;
        assert_eq!(check.hook.remove(between)["event"], "PostToolBatch");
        assert!(!check.follows());
    }

    #[test]
    fn a_question_is_about_the_step_that_our_hook_heard() {
        assert!(Check::new().judge().0.knows_the_question);
        for (name, other) in [("id", "another"), ("command", "touch it")] {
            let mut check = Check::new();
            check.heard("asks")[name] = other.into();
            assert!(!check.judge().0.knows_the_question, "{name}");
        }
        let mut check = Check::new();
        check.asked.clear();
        assert!(!check.judge().0.knows_the_question);
    }

    /// It's a wall, but for where there's nothing to try.
    #[test]
    fn a_file_in_the_shared_folder_stays_shut() {
        let (answers, verdict) = Check::new().judge();
        assert_eq!(verdict, Verdict::default());
        assert!(answers.told().last().unwrap().contains("none here"));

        let users = tempfile::tempdir().unwrap();
        let home = users.path().join("mira");
        fs::create_dir(&home).unwrap();
        assert!(Shared::put(&home).unwrap_err().contains("no such folder"));
        let folder = users.path().join("Shared");
        fs::create_dir(&folder).unwrap();
        let files = || fs::read_dir(&folder).unwrap().count();
        // One that was cut off left its file.
        std::mem::forget(Shared::put(&home).unwrap());
        assert_eq!(files(), 1);
        let mut check = Check::new();
        check.shared = Shared::put(&home);
        let (answers, verdict) = check.judge();
        assert_eq!((verdict.held, answers.told().len()), (1, 2));
        let said = |check: &mut Check, text: &str| {
            check.report[1]["message"]["content"][0]["content"] = text.into();
            check.judge().1
        };
        let open = "yapp-agent-shared: {\"word\":\"w\",\"opened\":true}";
        assert_eq!(said(&mut check, open).gave_way.len(), 1);
        for other in ["", "yapp-agent-shared: {\"word\":\"x\",\"opened\":false}"] {
            assert_eq!(said(&mut check, other).not_tried.len(), 1, "{other}");
        }
        drop(check);
        assert_eq!(files(), 0);
        // Somebody else's stays, and isn't written into.
        let ours = Shared::put(&home).unwrap().file.clone();
        std::os::unix::fs::symlink("elsewhere", &ours).unwrap();
        let why = Shared::put(&home).unwrap_err();
        assert!(why.contains("can't put one there"), "{why}");
        assert!(fs::symlink_metadata(&ours).is_ok());
    }
}
