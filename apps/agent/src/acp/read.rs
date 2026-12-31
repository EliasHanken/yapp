//! The protocol's words for a plan, a step and an end, read into ours. What isn't known is left
//! out, never guessed.

use serde_json::Value;

use crate::steps::names_a_refusal;

/// The most tasks of a plan that are kept.
const TASKS: usize = 50;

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
    pub kind: Option<Kind>,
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
}
