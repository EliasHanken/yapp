use serde_json::json;
use time::OffsetDateTime;
use yapp_domain::MessageId;

use super::*;

fn plan(steps: usize) -> Job {
    let mut job = Job::new(MessageId::new(), OffsetDateTime::UNIX_EPOCH);
    let titles: Vec<_> = (1..=steps).map(|n| format!("Part {n}")).collect();
    job.plans(titles.iter().map(|title| (title.as_str(), How::Open)), &[]);
    job
}

/// How each step stands, in one sign: `✓` past, `…` now, `○` open, and the helper's number behind it.
fn stands(job: &Job) -> String {
    let sign = |step: &Step| {
        let sign = match step.how {
            How::Past => "✓",
            How::Now => "…",
            How::Open => "○",
        };
        let by = step.by.map(|by| by.to_string());
        format!("{sign}{}", by.unwrap_or_default())
    };
    job.steps.iter().map(sign).collect::<Vec<_>>().join(" ")
}

fn at(job: &mut Job, step: usize, helper: Option<u32>, helped: bool) -> String {
    let mut with = json!({ "step": step });
    if let Some(helper) = helper {
        with["helper"] = helper.into();
    }
    assert_eq!(job.is_at(&with, helped), Ok(()));
    stands(job)
}

#[test]
fn without_helpers_it_goes_one_after_the_other() {
    let mut job = plan(4);
    assert_eq!(at(&mut job, 1, None, false), "… ○ ○ ○");
    assert_eq!(at(&mut job, 3, None, false), "✓ ✓ … ○");
    job.is_refused();
    assert_eq!(at(&mut job, 4, None, false), "✓ ✓ ○ …");
    // Back again. A helper that it didn't name changes nothing.
    assert_eq!(at(&mut job, 2, None, true), "✓ … ○ ○");
}

#[test]
fn a_helper_that_begins_ends_nobody_elses_step() {
    let mut job = plan(5);
    at(&mut job, 1, None, false);
    assert_eq!(at(&mut job, 2, Some(1), true), "… …1 ○ ○ ○");
    assert_eq!(at(&mut job, 3, Some(2), true), "… …1 …2 ○ ○");
    // It goes on to another: that one of its own is over.
    assert_eq!(at(&mut job, 4, Some(1), true), "… ✓1 …2 …1 ○");
    // The AI itself goes on while both work, and back: that's nothing of theirs either.
    assert_eq!(at(&mut job, 5, None, true), "✓ ✓1 …2 …1 …");
    assert_eq!(at(&mut job, 1, None, true), "… ✓1 …2 …1 ○");
    // None works any more.
    assert_eq!(at(&mut job, 5, None, false), "✓ ✓1 ✓2 ✓1 …");
    // It takes one over.
    assert_eq!(at(&mut job, 4, None, false), "✓ ✓1 ✓2 … ○");
}

/// Whose step needed it isn't known, so none of them is done by going on.
#[test]
fn what_was_refused_with_several_at_once_makes_none_done() {
    let mut job = plan(4);
    at(&mut job, 1, Some(1), true);
    at(&mut job, 2, Some(2), true);
    job.is_refused();
    assert_eq!(at(&mut job, 3, Some(1), true), "○1 …2 …1 ○");
    assert_eq!(at(&mut job, 4, None, false), "○1 ○2 ✓1 …");
}

#[test]
fn a_helper_has_a_number_from_one_to_nine() {
    for not in [json!(0), json!(10), json!("one"), json!(-1)] {
        let why = plan(2).is_at(&json!({ "step": 1, "helper": not }), false);
        assert!(why.unwrap_err().contains("from 1 to 9"));
    }
}
