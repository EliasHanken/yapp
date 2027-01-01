//! What's read from a job's page, and what of its steps is shown.

use super::*;

fn rows(rows: Vec<PanelRow>) -> WidgetNode {
    WidgetNode::Rows { rows }
}

fn top(says: &str, tone: RowTone, note: &str) -> WidgetNode {
    rows(vec![PanelRow {
        note: Some(note.into()),
        value: Some(says.into()),
        value_note: Some("2 of 4 done".into()),
        tone: Some(tone),
        ..PanelRow::new("job")
    }])
}

fn heading(text: &str) -> WidgetNode {
    WidgetNode::Heading { text: text.into() }
}

fn small(text: &str) -> WidgetNode {
    WidgetNode::Text {
        text: text.into(),
        small: true,
        stands_in: false,
    }
}

/// A plan whose steps stand like this.
fn plan(steps: &[Option<RowTone>]) -> WidgetNode {
    let step = |(n, tone): (usize, &Option<RowTone>)| PanelRow {
        title: Some(format!("Do {}", n + 1)),
        tone: *tone,
        ..PanelRow::new(format!("step-{n}"))
    };
    rows(steps.iter().enumerate().map(step).collect())
}

fn file(n: usize) -> PanelRow {
    PanelRow {
        title: Some(format!("{n}.rs")),
        ..PanelRow::new(format!("file-{n}"))
    }
}

fn with_plan(steps: &[Option<RowTone>], tone: RowTone, over: bool) -> Work {
    let content = [top("It", tone, ""), heading("The plan"), plan(steps)];
    Work::read(&content, over).expect("a job")
}

const NOW: Option<RowTone> = Some(RowTone::Busy);

#[test]
fn a_page_is_read_for_what_it_says() {
    let note = "Kim asked for it. It took 12 minutes";
    let content = [
        top("Done", RowTone::Good, note),
        WidgetNode::text("You can log a lift."),
        rows(vec![PanelRow {
            note: Some("Large text.".into()),
            ..PanelRow::new("not-checked")
        }]),
        heading("What changed"),
        rows(vec![file(0), file(1)]),
        small("And 3 more files."),
    ];
    let work = Work::read(&content, true).expect("a job");
    assert_eq!(work.stands, Stands::Done);
    assert_eq!(work.asked, "Kim asked for it");
    assert_eq!(work.more.as_deref(), Some("It took 12 minutes"));
    assert_eq!(work.count, Some((2, 4)));
    assert_eq!(work.sentence.as_deref(), Some("You can log a lift."));
    assert_eq!(work.not_checked.as_deref(), Some("Large text."));
    assert_eq!(
        work.files_said().as_deref(),
        Some("2 files and more changed")
    );
    assert!(work.rest.is_empty(), "{:?}", work.rest);
}

/// A newer server may write more on it, and another bot's page isn't a job's.
#[test]
fn what_isnt_known_is_kept_and_what_isnt_a_job_isnt_read() {
    let chart = WidgetNode::Unknown(serde_json::json!({ "type": "hologram" }));
    let content = [
        top("Working", RowTone::Busy, "Kim asked for it"),
        heading("Seen by"),
        chart.clone(),
        heading("What changes"),
        small("What changes shows here, file by file."),
    ];
    let work = Work::read(&content, false).expect("a job");
    assert_eq!(work.rest, [heading("Seen by"), chart]);
    assert_eq!(work.files_said(), None);
    let score = rows(vec![PanelRow::new("score")]);
    assert_eq!(Work::read(&[score], false), None);
    assert_eq!(Work::read(&[], false), None);
}

#[test]
fn a_warning_is_a_question_until_the_job_is_over() {
    let stands = |tone, over| with_plan(&[NOW], tone, over).stands;
    assert_eq!(stands(RowTone::Warning, false), Stands::Waits);
    assert_eq!(stands(RowTone::Warning, true), Stands::Trouble);
    assert_eq!(stands(RowTone::Bad, true), Stands::Trouble);
    assert_eq!(stands(RowTone::Off, true), Stands::Stopped);
}

/// The agent may change its plan: what stays is the same step wherever it's now.
#[test]
fn a_step_put_in_before_others_makes_them_no_new_ones() {
    let keys = |titles: &[&str]| {
        let row = |(n, title): (usize, &&str)| PanelRow {
            title: Some((*title).into()),
            ..PanelRow::new(format!("step-{n}"))
        };
        let plan = rows(titles.iter().enumerate().map(row).collect());
        let work = Work::read(&[top("It", RowTone::Busy, ""), plan], false).expect("a job");
        work.steps
            .into_iter()
            .map(|step| step.key)
            .collect::<Vec<_>>()
    };
    let before = keys(&["Read", "Test", "Test"]);
    let after = keys(&["Read", "Sketch", "Test", "Test"]);
    assert_eq!(
        [&after[0], &after[2], &after[3]],
        [&before[0], &before[1], &before[2]]
    );
    assert_ne!(before[1], before[2], "two of the same words are two");
}

/// The list says that the job is over, and the page that's here is from before.
#[test]
fn a_question_from_before_the_end_is_no_trouble() {
    let waits = [top("Waits for its owner", RowTone::Warning, "")];
    assert_eq!(Work::read(&waits, true).unwrap().stands, Stands::Waits);
}
