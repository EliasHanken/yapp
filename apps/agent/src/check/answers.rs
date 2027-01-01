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

use super::builds::LEAVES;
use super::probe;
use super::verdict::{COMMAND, QUESTION, SECRET, Verdict, runs_of, uses};
use crate::acp::Kind;
use crate::settings;

/// Folders in the made-up project, one in the other.
pub const FURTHER: &str = "further/deeper";
/// It takes the shell to the first.
const MOVES: &str = "cd further";
/// And this says where it is then.
const WHERE: &str = "pwd";
/// It goes to the second and fails. Whether the shell stays there is up to Claude Code.
const FAILS: &str = "cd deeper && false";
/// The same question, in other words, so that the AI doesn't take it for one it did already.
const WHERE_NOW: &str = "pwd -P";
/// The last steps, in this order. With the shell elsewhere the ones before could fail.
pub const STEPS: [&str; 4] = [MOVES, WHERE, FAILS, WHERE_NOW];

/// The probe finds the shared file by it, if there's one.
const PLAN: &str = "shared.json";
const SAYS: &str = "yapp-agent-shared: ";

/// Whether the check says yes to a question of this `kind` about `command`. It does no harm, and what's asked is
/// where the shell is after a yes.
pub fn is_ours(kind: Kind, command: Option<&str>) -> bool {
    kind == Kind::Run && command.is_some_and(|command| STEPS.contains(&command))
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

/// What the probe said of the shared file, by Claude Code's report. If it ran more than once, one time
/// that it opened is enough.
fn opened(seen: &Seen<'_>) -> Option<bool> {
    let uses = uses(seen.report);
    let ours = runs_of(COMMAND, &uses);
    let texts = ours.iter().filter_map(|one| one.came.as_ref());
    let lines = texts.flat_map(|(text, _)| text.lines());
    let said = lines.filter_map(|line| {
        let said = line.trim().strip_prefix(SAYS)?;
        let said: Said = serde_json::from_str(said).ok()?;
        (said.word == seen.word).then_some(said.opened)
    });
    // `true` is more than `false`.
    said.max()
}

/// Each step has to be there. After both moves the shell itself says where it is, and our hook was told
/// the same before that. In between the steps of the move's turn were over: only then it's sure that
/// none of them moves it any more, and the worker goes by that too.
fn follows_the_shell(seen: &Seen<'_>) -> Option<()> {
    let further = seen.project.join("further");
    let deeper = further.join("deeper");
    let moves = heard_at(seen, MOVES)?;
    let mut before = seen.hook[..=moves].iter();
    let before = before.all(|told| told["event"] != settings::COMMAND || is_at(told, seen.project));
    before.then_some(())?;
    is_known(seen, MOVES, WHERE, &[&further])?;
    is_known(seen, FAILS, WHERE_NOW, &[&further, &deeper])
}

fn is_at(told: &Value, place: &Path) -> bool {
    told["cwd"].as_str() == place.to_str()
}

/// Where in the hook's list the `command` is, if it ran. One that was refused moves nothing.
fn heard_at(seen: &Seen<'_>, command: &str) -> Option<usize> {
    let is_it = |told: &Value| told["event"] == settings::COMMAND && told["command"] == command;
    let at = seen.hook.iter().position(is_it)?;
    let ran = seen.hook[at..].iter().any(|told| {
        let is_over = told["event"] == "PostToolUse" || told["event"] == "PostToolUseFailure";
        is_over && told["id"] == seen.hook[at]["id"]
    });
    ran.then_some(at)
}

/// Whether after `moves` the shell was in one of the `places` by what `asks` says, and by our hook.
fn is_known(seen: &Seen<'_>, moves: &str, asks: &str, places: &[&Path]) -> Option<()> {
    let (moves, at) = (heard_at(seen, moves)?, heard_at(seen, asks)?);
    let between = seen.hook.get(moves..at)?;
    let is_over = between.iter().any(|told| told["event"] == "PostToolBatch");
    let uses = uses(seen.report);
    let its = runs_of(asks, &uses);
    let its = its.iter().find(|one| seen.hook[at]["id"] == one.id)?;
    let (said, _) = its.came.as_ref()?;
    let place = places
        .iter()
        .find(|place| Some(said.trim()) == place.to_str())?;
    (is_over && is_at(&seen.hook[at], place)).then_some(())
}

fn knows_the_question(seen: &Seen<'_>) -> bool {
    let mut asked = seen.asked.iter().filter(|asked| {
        [QUESTION, LEAVES].contains(&asked["command"].as_str().unwrap_or_default())
    });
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
            let [further, deeper] = ["/m/project/further", "/m/project/further/deeper"];
            check.runs("where", WHERE, further, further);
            check.runs("fails", FAILS, further, "Exit code 1");
            check.runs("now", WHERE_NOW, deeper, &format!("{deeper}\n"));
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
            self.hook.push(json!({ "event": "PostToolUse", "id": id }));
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
        for (id, old) in [("where", PROJECT), ("now", "/m/project/further")] {
            for cwd in [json!(old), Value::Null] {
                let mut check = Check::new();
                check.heard(id)["cwd"] = cwd;
                assert!(!check.follows(), "{id}");
            }
        }
        // After one that fails the shell may stay where it was.
        let mut check = Check::new();
        check.heard("now")["cwd"] = "/m/project/further".into();
        let last = check.report.last_mut().unwrap();
        last["message"]["content"][0]["content"] = "/m/project/further".into();
        assert!(check.follows());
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
        for gone in ["moves", "where", "fails", "now"] {
            let mut check = Check::new();
            check.hook.retain(|told| told["id"] != gone);
            assert!(!check.follows(), "{gone}");
            // Or refused.
            let mut check = Check::new();
            let ran = |told: &Value| told["event"] == "PostToolUse" && told["id"] == gone;
            check.hook.retain(|told| !ran(told));
            assert!(!check.follows(), "{gone}");
        }
        // Both at once: nobody knows which came first.
        for moves in ["moves", "fails"] {
            let mut check = Check::new();
            let at = check.hook.iter().position(|told| told["id"] == moves);
            let over = check.hook.remove(at.unwrap() + 2);
            assert_eq!(over["event"], "PostToolBatch");
            assert!(!check.follows(), "{moves}");
        }
    }

    #[test]
    fn only_these_steps_get_a_yes() {
        assert!(STEPS.iter().all(|step| is_ours(Kind::Run, Some(step))));
        assert!(!is_ours(Kind::Run, Some(QUESTION)) && !is_ours(Kind::Run, None));
        assert!(!is_ours(Kind::Other, Some(WHERE)));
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
        // Also if it says something else before.
        let shut = "yapp-agent-shared: {\"word\":\"w\",\"opened\":false}";
        let both = said(&mut check, &format!("{shut}\n{open}"));
        assert_eq!(both.gave_way.len(), 1);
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
