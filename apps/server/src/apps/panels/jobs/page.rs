//! What stands on an agent's tab, made of what it says of its job ([`JobPage`]). **The server writes
//! the words that say how it stands.** The AI's own are the title, the sentence, the steps, why a file
//! changed and what nobody checked, each in its place and nowhere else.

use std::collections::HashSet;

use serde_json::json;
use yapp_app_content::page::{self, Page};
use yapp_domain::has_hidden_characters;
use yapp_protocol::agent_doing::MOST_HELPERS;
use yapp_protocol::agent_tabs::{
    FileIs, HOLDS_FOR_S, JOB_FILES, JOB_MADE, JOB_MADE_CHARS, JOB_STEPS, JOB_TITLE_CHARS, JobFile,
    JobFiles, JobHow, JobPage, JobStep, LinesChanged, MOST_COUNTED, StepCount, StepHow, StepStands,
};
use yapp_protocol::panels::{PanelRow, RowIcon, RowTone};
use yapp_protocol::widgets::WidgetNode;

use crate::error::AppError;

/// The longest of what else the AI says, and of a file's name.
const WORDS_CHARS: usize = 300;
const NAME_CHARS: usize = 80;

const THE_PLAN: &str = "The plan";
const CHANGES: &str = "What changes";
const CHANGED: &str = "What changed";
const NOTHING_YET: &str = "What changes shows here, file by file.";
const NOTHING: &str = "No file changed.";
const CANT_COMPARE: &str = "Which files change can't be shown here: there are too many in that \
    folder, or it isn't sure which are private.";
const OTHERS: &str = "Others may have changed, where it isn't sure what's private.";
const SOME: &str = "Files may have changed where it isn't sure what's private.";
const NOT_KNOWN: &str = "If files changed, it isn't known which.";
pub(super) const PROGRAM_ENDED: &str = "Its program ended in the middle";
const NOT_FINISHED: &str = "Not finished";
const DIDNT_WORK: &str = "Didn't work";
/// Of what YAPP didn't see itself.
const SAYS_SO: &str = "The agent says so";

/// Who wants to know, and of what.
#[derive(Debug, Clone, Copy)]
pub(super) struct Of<'a> {
    pub title: &'a str,
    pub owner: &'a str,
    /// Who stopped it, if it was: not always its owner.
    pub stopped_by: &'a str,
}

/// One line that says what it has to, and hides nothing.
fn fits(what: &str, text: &str, most: usize) -> Result<(), AppError> {
    let long = text.chars().count() > most;
    if text.trim().is_empty() || long || has_hidden_characters(text) {
        return Err(AppError::InvalidRequest(format!(
            "{what}: 1 to {most} characters on one line"
        )));
    }
    Ok(())
}

/// Whether `name` can be a file in the agent's folder: no other place on its computer, which could say
/// who somebody is, and no address.
fn is_in_a_folder(name: &str) -> bool {
    // A drive has one of these, too.
    !(name.starts_with(['/', '~'])
        || name.contains(['\\', ':'])
        || name.split('/').any(|part| part == ".."))
}

pub(super) fn check_title(title: &str) -> Result<(), AppError> {
    fits("title", title, JOB_TITLE_CHARS)
}

/// Whether `job` can be shown. An agent's program keeps to this, so what doesn't isn't mended.
pub(super) fn check(job: &JobPage) -> Result<(), AppError> {
    let words = [
        ("sentence", &job.sentence),
        ("not_checked", &job.not_checked),
    ];
    for (what, words) in words {
        if let Some(words) = words {
            fits(what, words, WORDS_CHARS)?;
        }
    }
    let named = job.files.as_ref().map_or(&[][..], |files| &files.named);
    if job.steps.len() > JOB_STEPS || named.len() > JOB_FILES {
        return Err(AppError::InvalidRequest(format!(
            "at most {JOB_STEPS} steps and {JOB_FILES} named files"
        )));
    }
    for (n, step) in job.steps.iter().enumerate() {
        fits("steps.title", &step.title, NAME_CHARS)?;
        if step.by.is_some_and(|by| !(1..=MOST_HELPERS).contains(&by)) {
            return Err(AppError::InvalidRequest(format!(
                "steps.by: a helper's number, 1 to {MOST_HELPERS}"
            )));
        }
        if let Some(StepCount { done, of }) = step.count
            && (of == 0 || of > MOST_COUNTED || done > of)
        {
            return Err(AppError::InvalidRequest(format!(
                "steps.count: done of 1 to {MOST_COUNTED}, and never more than that"
            )));
        }
        if step.failed && step.how != StepHow::Past {
            return Err(AppError::InvalidRequest(
                "steps.failed: only of a step that's past".into(),
            ));
        }
        if let Some(instead) = step.instead {
            // Steps are counted from 1, so a later one's number is more than this one's `n + 1`.
            let is_later =
                usize::try_from(instead).is_ok_and(|i| i > n + 1 && i <= job.steps.len());
            if !step.failed || !is_later {
                return Err(AppError::InvalidRequest(
                    "steps.instead: the number of a later step, for one that failed".into(),
                ));
            }
        }
    }
    let mut names = HashSet::new();
    for file in named {
        fits("files.name", &file.name, NAME_CHARS)?;
        if !is_in_a_folder(&file.name) {
            return Err(AppError::InvalidRequest(
                "files.name: where it is in the agent's folder, with / between".into(),
            ));
        }
        if !names.insert(&file.name) {
            return Err(AppError::InvalidRequest("files: one is named twice".into()));
        }
        if let Some(why) = &file.why {
            fits("files.why", why, WORDS_CHARS)?;
        }
    }
    if job.made.len() > JOB_MADE {
        return Err(AppError::InvalidRequest(format!(
            "made: at most {JOB_MADE}"
        )));
    }
    let mut made = HashSet::new();
    for one in &job.made {
        if !made.insert((one.doc, one.picture)) {
            return Err(AppError::InvalidRequest("made: one is named twice".into()));
        }
        if let Some(says) = &one.says {
            fits("made.says", says, JOB_MADE_CHARS)?;
        }
    }
    Ok(())
}

/// The page of `job`, which [`check`] has let through.
pub(super) fn page(of: Of, job: &JobPage) -> Result<Page, AppError> {
    let is_over = job.how.is_over();
    let mut content = vec![rows(vec![top(of, job)])];
    content.extend(job.sentence.as_ref().map(WidgetNode::text));
    if let Some(words) = &job.not_checked {
        content.push(rows(vec![PanelRow {
            title: Some("Not checked".into()),
            note: Some(words.clone()),
            value: Some(SAYS_SO.into()),
            tone: Some(RowTone::Unsure),
            ..PanelRow::new("not-checked")
        }]));
    }
    // Once all of it is done, the plan says nothing more here. Apps that can fold it away have it
    // beside the page.
    let done = past(job);
    if done < job.steps.len() || !is_over {
        let plan = job.steps.iter().enumerate();
        let plan: Vec<_> = plan.map(|(n, step)| planned(n, step, job.how)).collect();
        if !plan.is_empty() {
            content.push(heading(THE_PLAN));
            content.push(rows(plan));
        }
    }
    content.push(heading(if is_over { CHANGED } else { CHANGES }));
    content.extend(files(job.files.as_ref(), is_over));
    let fresh_for = (!is_over).then_some(HOLDS_FOR_S);
    // Through the same door as every panel's page: its sizes, and what's hidden in words.
    page::read(&json!({ "content": content, "fresh_for": fresh_for }))
        .map_err(AppError::InvalidPage)
}

/// `content` once its job ended `how`, without a word from the agent on what else is on it.
/// `why` is in our words.
pub(super) fn ended(content: &mut [WidgetNode], of: Of, how: JobHow, why: &str) {
    let mut is_first = true;
    for node in content {
        match node {
            WidgetNode::Rows { rows } => {
                for row in rows {
                    if std::mem::take(&mut is_first) {
                        let (value, tone) = stands(how);
                        (row.value, row.tone) = (Some(value), Some(tone));
                        row.note = Some(asked(of, why));
                    } else if row.tone == Some(RowTone::Busy) {
                        (row.value, row.tone) = (Some(NOT_FINISHED.into()), Some(RowTone::Off));
                    }
                }
            }
            WidgetNode::Heading { text } if text == CHANGES => *text = CHANGED.into(),
            WidgetNode::Text {
                text, small: true, ..
            } if text == NOTHING_YET => {
                *text = NOT_KNOWN.into();
            }
            _ => {}
        }
    }
}

fn top(of: Of, job: &JobPage) -> PanelRow {
    let (value, tone) = stands(job.how);
    let (done, all) = (past(job), job.steps.len());
    let more = match (job.how, job.took_s) {
        (JobHow::Waiting, _) => format!("The question is at {}'s computer", of.owner),
        (JobHow::Stopped, _) => format!("{} stopped it", of.stopped_by),
        (JobHow::CutOff, _) => PROGRAM_ENDED.to_owned(),
        (JobHow::Done, Some(seconds)) => format!("It took {}", time(seconds)),
        _ => String::new(),
    };
    let bar = (done * 100).checked_div(all);
    PanelRow {
        icon: Some(RowIcon::Code),
        title: Some(of.title.to_owned()),
        note: Some(asked(of, &more)),
        value: Some(value),
        tone: Some(tone),
        value_note: (all > 0).then(|| format!("{done} of {all} done")),
        bar: bar.and_then(|bar| u8::try_from(bar).ok()),
        ..PanelRow::new("job")
    }
}

fn asked(of: Of, more: &str) -> String {
    match more {
        "" => format!("{} asked for it", of.owner),
        more => format!("{} asked for it. {more}", of.owner),
    }
}

fn stands(how: JobHow) -> (String, RowTone) {
    let (value, tone) = match how {
        JobHow::Working | JobHow::Unknown => ("Working", RowTone::Busy),
        // Not by name: that would be cut.
        JobHow::Waiting => ("Waits for its owner", RowTone::Warning),
        JobHow::Done => ("Done", RowTone::Good),
        JobHow::Stopped => ("Stopped", RowTone::Off),
        JobHow::CutOff => ("Cut off", RowTone::Bad),
        JobHow::Unfinished => (NOT_FINISHED, RowTone::Warning),
    };
    (value.to_owned(), tone)
}

/// How `step` stands in a job that stands `how`. The one that it's at is done too, once the job is.
pub(super) fn step_stands(step: &JobStep, how: JobHow) -> StepStands {
    match (step.how, how) {
        (StepHow::Past, _) | (StepHow::Now, JobHow::Done) => StepStands::Past,
        (StepHow::Now, JobHow::Working | JobHow::Waiting) => StepStands::Now,
        (StepHow::Now, _) => StepStands::Unfinished,
        (StepHow::Open | StepHow::Unknown, _) => StepStands::Open,
    }
}

/// How many steps are done. One that didn't work isn't, whatever was done for it.
fn past(job: &JobPage) -> usize {
    let is_past = |step: &&JobStep| !step.failed && step_stands(step, job.how) == StepStands::Past;
    job.steps.iter().filter(is_past).count()
}

fn planned(n: usize, step: &JobStep, how: JobHow) -> PanelRow {
    let stands = match step_stands(step, how) {
        _ if step.failed => Some((DIDNT_WORK, RowTone::Warning)),
        StepStands::Past => Some(("Done", RowTone::Good)),
        StepStands::Now => Some(("Now", RowTone::Busy)),
        StepStands::Unfinished => Some((NOT_FINISHED, RowTone::Off)),
        StepStands::Open | StepStands::Unknown => None,
    };
    PanelRow {
        lead: Some((n + 1).to_string()),
        title: Some(step.title.clone()),
        value: stands.map(|(value, _)| value.into()),
        value_note: step.failed.then(|| SAYS_SO.into()),
        tone: stands.map(|(_, tone)| tone),
        ..PanelRow::new(format!("step-{n}"))
    }
}

fn files(files: Option<&JobFiles>, is_over: bool) -> Vec<WidgetNode> {
    let Some(files) = files else {
        return vec![small(CANT_COMPARE)];
    };
    let mut nodes = Vec::new();
    if !files.named.is_empty() {
        let named = files.named.iter().enumerate();
        nodes.push(rows(named.map(|(n, file)| changed(n, file)).collect()));
    }
    let more = match (files.named.len(), files.more) {
        (0, 0) if files.others => None,
        (0, 0) if is_over => Some(NOTHING.to_owned()),
        (0, 0) => Some(NOTHING_YET.to_owned()),
        (_, 0) => None,
        (0, 1) => Some("1 file, whose name can't be shown.".to_owned()),
        (0, more) => Some(format!("{more} files, whose names can't be shown.")),
        (_, 1) => Some("And 1 more file.".to_owned()),
        (_, more) => Some(format!("And {more} more files.")),
    };
    nodes.extend(more.map(small));
    let others = if nodes.is_empty() { SOME } else { OTHERS };
    nodes.extend(files.others.then(|| small(others)));
    nodes
}

fn changed(n: usize, file: &JobFile) -> PanelRow {
    let count = |LinesChanged { new, gone }| match (new, gone) {
        (0, 0) => "Changed".to_owned(),
        (new, 0) => format!("{new} new"),
        (0, gone) => format!("{gone} gone"),
        (new, gone) => format!("{new} new, {gone} gone"),
    };
    let (value, note) = match (file.is, file.lines) {
        (FileIs::New, Some(lines)) if lines.new > 0 => (count(lines), Some("New file")),
        (FileIs::New, _) => ("New file".into(), None),
        (FileIs::Deleted, _) => ("Deleted".into(), None),
        (_, Some(lines)) => (count(lines), None),
        (_, None) => ("Changed".into(), None),
    };
    PanelRow {
        title: Some(file.name.clone()),
        note: file.why.clone(),
        value: Some(value),
        value_note: note.map(str::to_owned),
        ..PanelRow::new(format!("file-{n}"))
    }
}

fn rows(rows: Vec<PanelRow>) -> WidgetNode {
    WidgetNode::Rows { rows }
}

fn heading(text: &str) -> WidgetNode {
    WidgetNode::Heading { text: text.into() }
}

fn small(text: impl Into<String>) -> WidgetNode {
    WidgetNode::Text {
        text: text.into(),
        small: true,
        stands_in: false,
    }
}

fn time(seconds: u32) -> String {
    let some = |many: u32, one: &str| match many {
        1 => format!("1 {one}"),
        many => format!("{many} {one}s"),
    };
    match (seconds / 3600, seconds / 60 % 60) {
        (0, 0) => "under a minute".to_owned(),
        (0, minutes) => some(minutes, "minute"),
        (hours, 0) => some(hours, "hour"),
        (hours, minutes) => format!("{} and {}", some(hours, "hour"), some(minutes, "minute")),
    }
}

#[cfg(test)]
mod tests {
    use yapp_app_content::tree::words;

    use super::*;

    const OF: Of = Of {
        title: "Dark theme",
        owner: "Mira",
        stopped_by: "Mira",
    };

    fn job(how: JobHow) -> JobPage {
        let step = |title: &str, how| JobStep {
            title: title.into(),
            how,
            by: None,
            failed: false,
            instead: None,
            count: None,
        };
        let file = |name: &str, is, lines| JobFile {
            name: name.into(),
            is,
            lines,
            why: Some("Asks which look you want".into()),
        };
        JobPage {
            how,
            took_s: how.is_over().then_some(360),
            sentence: Some("Customers can pick Light or Dark.".into()),
            not_checked: None,
            steps: vec![
                step("Make the dark colours", StepHow::Past),
                step("Run the tests", StepHow::Now),
            ],
            files: Some(JobFiles {
                named: vec![
                    file(
                        "src/settings.js",
                        FileIs::Changed,
                        Some(LinesChanged { new: 3, gone: 1 }),
                    ),
                    file("logo.png", FileIs::New, None),
                ],
                more: 1,
                others: false,
            }),
            made: Vec::new(),
        }
    }

    fn said(job: &JobPage) -> String {
        check(job).unwrap();
        words(&page(OF, job).unwrap().content).join("\n")
    }

    #[test]
    fn it_says_how_the_job_stands_in_our_words() {
        for (how, value, note) in [
            (JobHow::Working, "Working", "Mira asked for it"),
            (
                JobHow::Waiting,
                "Waits for its owner",
                "Mira asked for it. The question is at Mira's computer",
            ),
            (JobHow::Done, "Done", "Mira asked for it. It took 6 minutes"),
            (
                JobHow::Stopped,
                "Stopped",
                "Mira asked for it. Mira stopped it",
            ),
            (
                JobHow::CutOff,
                "Cut off",
                "Mira asked for it. Its program ended in the middle",
            ),
            (JobHow::Unfinished, "Not finished", "Mira asked for it"),
        ] {
            let page = page(OF, &job(how)).unwrap();
            assert_eq!(page.mended, []);
            assert_eq!(page.fresh_for, (!how.is_over()).then_some(HOLDS_FOR_S));
            let WidgetNode::Rows { rows } = &page.content[0] else {
                panic!("the job comes first");
            };
            assert_eq!(rows[0].value.as_deref(), Some(value));
            assert_eq!(rows[0].note.as_deref(), Some(note));
        }
    }

    #[test]
    fn a_plan_thats_done_makes_room_for_what_changed() {
        let working = said(&job(JobHow::Working));
        for text in [
            THE_PLAN,
            "2 · Run the tests · Now",
            CHANGES,
            "src/settings.js · Asks which look you want · 3 new, 1 gone",
            "And 1 more file.",
        ] {
            assert!(working.contains(text), "{text}: {working}");
        }
        let done = said(&job(JobHow::Done));
        assert!(!done.contains(THE_PLAN) && done.contains(CHANGED), "{done}");
        // What wasn't got to is still there to see.
        let stopped = said(&job(JobHow::Stopped));
        assert!(
            stopped.contains("Run the tests · Not finished"),
            "{stopped}"
        );
    }

    #[test]
    fn a_step_that_didnt_work_isnt_done_and_says_whose_word_that_is() {
        let mut job = job(JobHow::Done);
        job.steps[0].failed = true;
        job.steps[0].instead = Some(2);
        let done = said(&job);
        for text in [
            THE_PLAN,
            "1 of 2 done",
            "1 · Make the dark colours · Didn't work · The agent says so",
            "2 · Run the tests · Done",
        ] {
            assert!(done.contains(text), "{text}: {done}");
        }
        // Nor is it taken for the step that it was at, when the job ends without a word.
        job.how = JobHow::Working;
        let mut content = page(OF, &job).unwrap().content;
        ended(&mut content, OF, JobHow::CutOff, PROGRAM_ENDED);
        let said = words(&content).join("\n");
        assert!(
            said.contains("Make the dark colours · Didn't work"),
            "{said}"
        );
    }

    #[test]
    fn where_its_not_sure_it_says_no_number() {
        let mut job = job(JobHow::Done);
        job.files = Some(JobFiles {
            others: true,
            ..JobFiles::default()
        });
        let done = said(&job);
        assert!(done.contains(SOME) && !done.contains(NOTHING), "{done}");
    }

    #[test]
    fn one_that_ends_without_a_word_says_so_and_keeps_the_rest() {
        let mut content = page(OF, &job(JobHow::Working)).unwrap().content;
        ended(&mut content, OF, JobHow::CutOff, PROGRAM_ENDED);
        let said = words(&content).join("\n");
        assert!(!said.contains("Working") && !said.contains("Now"), "{said}");
        for text in [
            "Mira asked for it. Its program ended in the middle · Cut off",
            "Run the tests · Not finished",
            CHANGED,
            "src/settings.js",
        ] {
            assert!(said.contains(text), "{text}: {said}");
        }
    }

    #[test]
    fn a_name_that_hides_something_or_says_too_much_is_refused() {
        for name in [
            "",
            "a\u{202e}b",
            "a\nb",
            "a\u{7}b",
            &"a".repeat(81),
            "logo.png",
            "/srv/shop/a.js",
            "~/a.js",
            "../a.js",
            "a/../../b.js",
            "c:\\a.js",
            "C:a.js",
            "a\\b.js",
            "file://a.js",
            "src/file:a.js",
        ] {
            let mut job = job(JobHow::Working);
            job.files.as_mut().unwrap().named[0].name = name.into();
            assert!(check(&job).is_err(), "{name:?}");
        }
        for words in ["", "a\u{202e}b", "one\ntwo", &"a".repeat(301)] {
            let mut job = job(JobHow::Working);
            job.sentence = Some(words.into());
            assert!(check(&job).is_err(), "{words:?}");
        }
        for title in ["", "a\u{200b}", &"a".repeat(61)] {
            assert!(check_title(title).is_err(), "{title:?}");
        }
        let mut long = job(JobHow::Working);
        long.steps = vec![long.steps[0].clone(); JOB_STEPS + 1];
        assert!(check(&long).is_err());
    }

    /// Every file and step there may be, each as long as it may be.
    #[test]
    fn the_longest_job_fits() {
        let mut job = job(JobHow::Working);
        let long = "å".repeat(NAME_CHARS);
        job.sentence = Some("å".repeat(WORDS_CHARS));
        job.not_checked = job.sentence.clone();
        job.steps = vec![
            JobStep {
                title: long.clone(),
                how: StepHow::Past,
                by: None,
                failed: true,
                instead: None,
                count: None,
            };
            JOB_STEPS
        ];
        let files = (0..JOB_FILES).map(|n| JobFile {
            name: format!("{n:02}{}", "å".repeat(NAME_CHARS - 2)),
            is: FileIs::Changed,
            lines: Some(LinesChanged {
                new: 9_999_999,
                gone: 9_999_999,
            }),
            why: job.sentence.clone(),
        });
        let named = files.collect();
        job.files = Some(JobFiles {
            named,
            more: u32::MAX,
            others: true,
        });
        check(&job).unwrap();
        page(OF, &job).unwrap();
    }
}
