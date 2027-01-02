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

/// How each step stands, in one sign: `✓` past, `…` now, `○` open, and the helper's number behind it. One
/// that didn't work is `✗`, with the number of what's done in its place.
fn stands(job: &Job) -> String {
    let sign = |step: &Step| {
        let sign = match step.how {
            _ if step.failed => "✗",
            How::Past => "✓",
            How::Now => "…",
            How::Open => "○",
        };
        let number = |n: Option<String>| n.unwrap_or_default();
        let instead = number(step.instead.map(|n| n.to_string()));
        format!("{sign}{}{instead}", number(step.by.map(|n| n.to_string())))
    };
    job.steps.iter().map(sign).collect::<Vec<_>>().join(" ")
}

fn at(job: &mut Job, step: usize, helper: Option<u32>, helped: bool) -> String {
    let mut with = json!({ "step": step });
    if let Some(helper) = helper {
        with["helper"] = helper.into();
    }
    assert_eq!(job.is_at(&with, helped, &[]), Ok(None));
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
        let why = plan(2).is_at(&json!({ "step": 1, "helper": not }), false, &[]);
        assert!(why.unwrap_err().contains("from 1 to 9"));
    }
}

fn didnt_work(job: &mut Job, step: usize, instead: &str) -> Result<String, String> {
    let with = json!({ "step": step, "instead": instead });
    job.is_at(&with, false, &["hunter2hunter2".to_owned()])
        .map(Option::unwrap)
}

#[test]
fn a_step_that_didnt_work_has_its_way_round_behind_it() {
    let mut job = plan(4);
    at(&mut job, 2, None, false);
    let told = didnt_work(&mut job, 2, "Ask **Kari**").unwrap();
    assert_eq!(stands(&job), "✓ ✗3 … ○ ○");
    assert_eq!(job.steps[2].title.as_str(), "Ask Kari");
    assert_eq!(
        told,
        "Step 2 is shown as one that didn't work. What you do in its place is step 3 now. The \
         numbers after it changed: 4. Part 3; 5. Part 4"
    );
    // That one doesn't work either, and then the first once more.
    didnt_work(&mut job, 3, "Ask Mira").unwrap();
    assert_eq!(stands(&job), "✓ ✗3 ✗4 … ○ ○");
    assert!(didnt_work(&mut job, 2, "x").unwrap_err().contains("step 3"));
    // One that's further up moves the numbers that stand below.
    didnt_work(&mut job, 1, "Look again").unwrap();
    assert_eq!(stands(&job), "✗2 … ✗4 ✗5 ○ ○ ○");
    // Going on changes nothing of that, and another try does.
    assert_eq!(at(&mut job, 6, None, false), "✗2 ✓ ✗4 ✗5 ✓ … ○");
    assert_eq!(at(&mut job, 3, None, false), "✗2 ✓ … ✗5 ○ ○ ○");
}

#[test]
fn the_last_step_can_fail_and_there_may_be_no_way_round() {
    let mut job = plan(2);
    let told = didnt_work(&mut job, 2, "Write it by hand").unwrap();
    assert_eq!(stands(&job), "✓ ✗3 …");
    assert!(told.ends_with("is step 3 now."), "{told}");
    let told = didnt_work(&mut job, 3, "Nothing.").unwrap();
    assert_eq!(stands(&job), "✓ ✗3 ✗");
    assert!(told.contains("Call now with the step"), "{told}");
    let why = didnt_work(&mut job, 1, "✓✓").unwrap_err();
    assert!(
        why.contains("no words") && stands(&job) == "✓ ✗3 ✗",
        "{why}"
    );
    didnt_work(&mut job, 3, "Use hunter2hunter2").unwrap();
    assert!(!job.steps[3].title.as_str().contains("hunter2"));
}

#[test]
fn a_full_plan_gets_no_step_more() {
    let mut job = plan(STEPS);
    let told = didnt_work(&mut job, 7, "Another way").unwrap();
    assert!(told.contains("30 steps at most"), "{told}");
    assert_eq!(job.steps.len(), STEPS);
    assert!(job.steps[6].failed && job.steps[6].instead.is_none());
}

#[test]
fn what_was_refused_isnt_told_as_what_didnt_work() {
    let mut job = plan(3);
    at(&mut job, 1, None, false);
    job.is_refused();
    let told = didnt_work(&mut job, 1, "Without it").unwrap();
    assert_eq!(stands(&job), "○ … ○ ○");
    assert!(
        job.steps[0].refused && told.contains("stays open"),
        "{told}"
    );
}

#[test]
fn of_two_helpers_one_fails_and_the_other_goes_on() {
    let mut job = plan(3);
    at(&mut job, 1, Some(1), true);
    at(&mut job, 2, Some(2), true);
    let with = json!({ "step": 1, "helper": 1, "instead": "Ask Kari" });
    job.is_at(&with, true, &[]).unwrap();
    assert_eq!(stands(&job), "✗12 …1 …2 ○");
}

/// The AI tool's own list of what to do comes again with each change to it, and knows none of ours.
#[test]
fn a_list_of_the_ais_own_takes_no_failure_away() {
    let mut job = plan(3);
    at(&mut job, 1, Some(4), true);
    didnt_work(&mut job, 1, "Another way").unwrap();
    let mut lists = |how: [How; 3]| {
        let titles = ["Part 1", "Part 2", "Part 3"];
        job.plans(titles.into_iter().zip(how), &[]);
        stands(&job)
    };
    assert_eq!(lists([How::Past, How::Open, How::Open]), "✗42 … ○ ○");
    assert_eq!(lists([How::Past, How::Now, How::Open]), "✗42 ✓ … ○");
    assert_eq!(lists([How::Open, How::Past, How::Now]), "✗42 ✓ ✓ …");
    assert_eq!(lists([How::Now, How::Past, How::Past]), "…4 ✓ ✓");
}
