//! The protocol's words for a plan, a step and an end, read into ours. What isn't known is left
//! out, never guessed.

use serde_json::Value;
use yapp_bot::types::{AgentDoingKind, AgentEffortDto, AgentModelDto};

use crate::steps::names_a_refusal;

/// What the bridge calls the setting for the model.
pub(super) const MODEL: &str = "model";
/// And the one for how hard that model thinks. Its list is the model's own.
pub(super) const EFFORT: &str = "effort";
/// The most tasks of a plan that are kept.
const TASKS: usize = 50;
/// The name of the step that Claude Code's bridge makes of compacting. Its kind is only `think`.
const COMPACT: &str = "compact";

/// The model that a session has, and those that there are, by what the tool `said` of its settings.
pub(super) fn models(said: &Value) -> (Option<String>, Vec<AgentModelDto>) {
    let (has, all) = setting(said, MODEL);
    let model = |(id, name)| AgentModelDto {
        id,
        name,
        ..AgentModelDto::default()
    };
    (has, all.into_iter().map(model).collect())
}

/// How hard the model that it has thinks, and how hard it can, the weakest first.
pub(super) fn efforts(said: &Value) -> (Option<String>, Vec<AgentEffortDto>) {
    let (has, mut all) = setting(said, EFFORT);
    // The tool's own, whatever that is. So it's neither more nor less than another.
    all.retain(|(id, _)| id != "default");
    let effort = |(id, name)| AgentEffortDto { id, name };
    (has, all.into_iter().map(effort).collect())
}

/// The value of the setting `which`, and the ids and names of those to choose from.
fn setting(said: &Value, which: &str) -> (Option<String>, Vec<(String, String)>) {
    let settings = said["configOptions"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let Some(setting) = settings.iter().find(|one| one["id"] == which) else {
        return (None, Vec::new());
    };
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let options = setting["options"].as_array().map_or(&[][..], Vec::as_slice);
    let options = options.iter().filter_map(|one| {
        let name = text(&one["name"]).unwrap_or_default();
        Some((text(&one["value"])?, name))
    });
    (text(&setting["currentValue"]), options.collect())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// The AI's own words.
    pub title: String,
    pub how: TaskHow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskHow {
    Open,
    Now,
    Done,
}

impl Task {
    pub(super) fn read_all(entries: &Value) -> Vec<Task> {
        let entries = entries.as_array().map_or(&[][..], Vec::as_slice);
        let task = |entry: &Value| {
            Some(Task {
                title: entry["content"].as_str()?.to_owned(),
                how: match entry["status"].as_str() {
                    Some("completed") => TaskHow::Done,
                    Some("in_progress") => TaskHow::Now,
                    _ => TaskHow::Open,
                },
            })
        };
        entries.iter().filter_map(task).take(TASKS).collect()
    }
}

/// What a step does, as far as the protocol says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Read,
    Edit,
    Run,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Open,
    Done,
    Failed,
}

/// A step that began, or what's new of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    /// The tool said so, and didn't only tell more of one that it began before.
    pub begins: bool,
    pub kind: Option<Kind>,
    /// The same for people who wait, and nothing is decided by it. Nothing if it isn't said again, or
    /// if the step is a helper's.
    pub does: Option<AgentDoingKind>,
    pub file: Option<String>,
    pub how: Option<How>,
    /// It failed, and what came of it says that something refused it.
    pub refused: bool,
}

impl Step {
    pub(super) fn read(call: &Value) -> Option<Step> {
        let id = call["toolCallId"].as_str().filter(|id| !id.is_empty())?;
        let file = call["locations"][0]["path"].as_str();
        Some(Step {
            id: id.to_owned(),
            begins: call["sessionUpdate"] == "tool_call",
            does: does(call),
            kind: call["kind"].as_str().map(|kind| match kind {
                "read" => Kind::Read,
                "edit" => Kind::Edit,
                "execute" => Kind::Run,
                _ => Kind::Other,
            }),
            file: file.map(str::to_owned),
            how: call["status"].as_str().and_then(|status| match status {
                "pending" | "in_progress" => Some(How::Open),
                "completed" => Some(How::Done),
                "failed" => Some(How::Failed),
                _ => None,
            }),
            refused: call["status"] == "failed"
                && [&call["content"], &call["rawOutput"]]
                    .iter()
                    .any(|came| names_a_refusal(&came.to_string())),
        })
    }

    /// The protocol's own word for compacting, as the step that it's for a tool without that word.
    pub(super) fn compacts(update: &Value) -> Option<Step> {
        let id = update["compactionId"]
            .as_str()
            .filter(|id| !id.is_empty())?;
        let how = match update["status"].as_str()? {
            "in_progress" => How::Open,
            "completed" | "cancelled" => How::Done,
            "failed" => How::Failed,
            _ => return None,
        };
        Some(Step {
            id: id.to_owned(),
            begins: how == How::Open,
            kind: Some(Kind::Other),
            does: Some(AgentDoingKind::Compacting),
            file: None,
            how: Some(how),
            refused: false,
        })
    }
}

/// By the protocol's kinds of tools, so it's the same whoever made the AI tool.
fn does(call: &Value) -> Option<AgentDoingKind> {
    if call["_meta"]["claudeCode"]["toolName"] == COMPACT {
        return Some(AgentDoingKind::Compacting);
    }
    Some(match call["kind"].as_str() {
        Some("read") => AgentDoingKind::Reading,
        Some("edit" | "delete" | "move") => AgentDoingKind::Editing,
        Some("execute") => AgentDoingKind::Running,
        Some("search") => AgentDoingKind::Searching,
        Some("fetch") => AgentDoingKind::LookingUp,
        Some("think") => AgentDoingKind::Thinking,
        // `other`, `switch_mode`, and what comes after this was written.
        Some(_) => AgentDoingKind::Working,
        // A step that began without one is `other`.
        None if call["sessionUpdate"] == "tool_call" => AgentDoingKind::Working,
        None => return None,
    })
}

/// The whole command of a step, if it says it. Its title doesn't count: that's made to be looked at.
pub(super) fn command(call: &Value) -> Option<String> {
    call["rawInput"]["command"].as_str().map(str::to_owned)
}

/// Its own words about it. The tool may leave them out.
pub(super) fn what_for(call: &Value) -> Option<String> {
    let said = call["rawInput"]["description"].as_str();
    said.map(str::to_owned)
        .filter(|said| !said.trim().is_empty())
}

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Done,
    /// It went as far as one turn may go.
    TooLong,
    Refused,
    Cancelled,
    Failed,
}

impl End {
    pub(super) fn of(answer: &Value) -> End {
        match answer["result"]["stopReason"].as_str() {
            Some("end_turn") => End::Done,
            Some("max_tokens" | "max_turn_requests") => End::TooLong,
            Some("refusal") => End::Refused,
            Some("cancelled") => End::Cancelled,
            _ => End::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_step_tells_whether_it_was_refused() {
        let refused = |status: &str, said: &str| {
            let call = json!({ "toolCallId": "1", "status": status,
                "content": [{ "type": "content", "content": { "type": "text", "text": said } }] });
            Step::read(&call).unwrap().refused
        };
        for said in [
            "cat: way-out: Operation not permitted",
            "File is in a directory that is denied by your permission settings.",
        ] {
            assert!(refused("failed", said), "{said}");
            assert!(!refused("completed", said));
        }
        assert!(!refused("failed", "Exit code 1"));
    }

    #[test]
    fn each_kind_of_tool_is_a_kind_of_work() {
        let does = |kind: Value| {
            let call = json!({ "sessionUpdate": "tool_call", "toolCallId": "1", "kind": kind });
            Step::read(&call).unwrap().does.unwrap()
        };
        for (kind, is) in [
            ("read", AgentDoingKind::Reading),
            ("edit", AgentDoingKind::Editing),
            ("delete", AgentDoingKind::Editing),
            ("move", AgentDoingKind::Editing),
            ("execute", AgentDoingKind::Running),
            ("search", AgentDoingKind::Searching),
            ("fetch", AgentDoingKind::LookingUp),
            ("think", AgentDoingKind::Thinking),
            ("other", AgentDoingKind::Working),
            ("switch_mode", AgentDoingKind::Working),
            ("dances", AgentDoingKind::Working),
        ] {
            assert_eq!(does(kind.into()), is, "{kind}");
        }
        assert_eq!(does(Value::Null), AgentDoingKind::Working);
        // What's told of it later needn't say it again.
        let more = json!({ "sessionUpdate": "tool_call_update", "toolCallId": "1" });
        let more = Step::read(&more).unwrap();
        assert_eq!((more.begins, more.does), (false, None));
    }

    #[test]
    fn compacting_is_known_by_both_of_its_forms() {
        let step = json!({ "sessionUpdate": "tool_call", "toolCallId": "1", "kind": "think",
            "status": "in_progress", "_meta": { "claudeCode": { "toolName": "compact" } } });
        let step = Step::read(&step).unwrap();
        assert_eq!(step.does, Some(AgentDoingKind::Compacting));
        for (status, how) in [
            ("in_progress", Some(How::Open)),
            ("completed", Some(How::Done)),
            ("cancelled", Some(How::Done)),
            ("failed", Some(How::Failed)),
            ("_paused", None),
        ] {
            let update = json!({ "sessionUpdate": "compaction_update", "compactionId": "1",
                "status": status });
            let step = Step::compacts(&update);
            assert_eq!(step.as_ref().and_then(|step| step.how), how, "{status}");
            let all_compact = step.is_none_or(|s| s.does == Some(AgentDoingKind::Compacting));
            assert!(all_compact, "{status}");
        }
    }
}
