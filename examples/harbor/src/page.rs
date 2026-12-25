//! What the panel shows. Three places wait for parts that YAPP doesn't have yet, each marked:
//! LINES GO HERE, THE CHART GOES HERE and THE MOVING BAR GOES HERE.

use yapp_bot::types::{RowIcon, RowTone, UserId};
use yapp_bot::{PanelPage, Row};
use yapp_machine::Action;
use yapp_machine::keeper::View;
use yapp_machine::parts::{self, percent, size};
use yapp_machine::state::{Condition, Program, State, What};
use yapp_machine::watch::Trouble;

/// From here on it's nearly full.
const NEARLY_FULL: u64 = 90;

pub fn page(view: &View) -> PanelPage {
    let Some(state) = &view.state else {
        return parts::no_answer(view);
    };
    let programs = view.settings.programs.iter();
    let programs: Vec<&Program> = programs.filter_map(|id| state.program(id)).collect();
    let open = |program: &Program| {
        let trouble = view.watch.trouble(&program.id);
        trouble.filter(|trouble| !trouble.over)
    };

    let mut page = PanelPage::new().heading("The machine").rows(numbers(state));
    page = page.heading("What runs on it");
    page = page.rows(programs.iter().map(|program| row(program, open(program))));
    for program in &programs {
        if let Some(trouble) = open(program) {
            page = whats_wrong(page, program, trouble);
        }
    }
    for program in programs.iter().filter(|program| open(program).is_none()) {
        page = deploy(page, program);
    }
    page = parts::who_may_press(page, view);
    if let Some(trouble) = view.watch.newest() {
        page = parts::what_happened(page, trouble);
    }
    match state.pretend {
        true => page.text("A pretend machine. Nothing here is real, so press what you like."),
        false => page,
    }
}

/// THE CHART GOES HERE, instead of these rows: the last day of all three
/// (`Machine::all_numbers`), in percent.
fn numbers(state: &State) -> [Row; 3] {
    let full = |id, title, part, all| {
        let is = percent(part, all);
        let row = Row::new(id).title(title).value(format!("{is} %"));
        match is {
            NEARLY_FULL.. => row.bar(is.min(100), 100).tone(RowTone::Warning),
            _ => row.bar(is, 100),
        }
    };
    [
        full("cpu", "Processor", state.cpu.into(), 100),
        full("memory", "Memory", state.memory_mb, state.memory_most_mb),
        full("disk", "Disk", state.disk.used_mb, state.disk.size_mb),
    ]
}

fn row(program: &Program, trouble: Option<&Trouble<UserId>>) -> Row {
    let row = Row::new(program.id.as_str()).title(&program.name);
    let row = row.icon(RowIcon::Computer).note(about(program));
    // THE MOVING BAR GOES HERE: while something is being done with it (`program.doing`), from
    // when it began to when it's most likely done.
    let row = parts::condition(row, program);
    let row = match (program.state, program.until) {
        (Condition::Waiting, Some(until)) if program.doing.is_none() => row.at(until),
        _ => row,
    };
    button(row, program, trouble)
}

/// "version 1.8.1, 212 MB".
fn about(program: &Program) -> String {
    let version = program.version.as_ref();
    let version = version.map(|version| format!("version {version}"));
    let memory = Some(program.memory_mb).filter(|mb| *mb > 0).map(size);
    let both: Vec<String> = version.into_iter().chain(memory).collect();
    both.join(", ")
}

/// The one that fits: a row has room for one, and what's being done needs none.
fn button(row: Row, program: &Program, trouble: Option<&Trouble<UserId>>) -> Row {
    if program.underway() {
        return row;
    }
    let (id, can) = (|| program.id.clone(), |what| program.can.contains(&what));
    let back = trouble.is_some_and(|trouble| trouble.helps == Some(What::Back));
    if let Some(version) = program
        .previous
        .as_ref()
        .filter(|_| back && can(What::Back))
    {
        let label = format!("Go back to {version}");
        return row.primary(Action::Back(id()).button(), label);
    }
    if can(What::Restart) {
        return row.button(Action::Restart(id()).button(), "Restart");
    }
    match can(What::Backup) {
        true => row.button(Action::Backup(id()).button(), "Run now"),
        false => row,
    }
}

fn whats_wrong(page: PanelPage, program: &Program, trouble: &Trouble<UserId>) -> PanelPage {
    let page = page.heading(format!("What I found: {}", program.name));
    let page = page.text(&trouble.why);
    // LINES GO HERE: the end of its log, with this line marked.
    let page = match &trouble.line {
        Some(line) => page.text(line),
        None => page,
    };
    if program.underway() {
        return page;
    }
    match (trouble.helps, &program.previous) {
        (Some(What::Back), Some(version)) => {
            page.text(format!("Version {version} was fine: go back to it."))
        }
        (Some(_), _) => page.text("Starting it again usually helps."),
        (None, _) => page.text("Nothing I may do helps here. Somebody has to look at it."),
    }
}

fn deploy(page: PanelPage, program: &Program) -> PanelPage {
    match &program.next {
        Some(version) if program.can.contains(&What::Deploy) => {
            let label = format!("Deploy {version}");
            page.primary(Action::Deploy(program.id.clone()).button(), label)
        }
        _ => page,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use serde_json::{Value, json};
    use yapp_bot::types::WidgetNode;
    use yapp_machine::settings::Settings;
    use yapp_machine::watch::Watch;
    use yapp_machine::{Id, Line};

    use super::*;
    use crate::SIGNS;

    fn view() -> View {
        View {
            settings: Settings::from_toml(include_str!("../harbor.toml")).unwrap(),
            state: None,
            watch: Watch::default(),
            admins: vec![UserId::new()],
        }
    }

    /// The machine with `id` changed like this, and the end of that one's log.
    fn sees(view: &mut View, id: &str, more: Value, log: &str) {
        let named = |id: &str| {
            json!({"id": id, "name": id, "kind": "container", "cpu": 1,
            "state": "running", "memory_mb": 212, "memory_most_mb": 512, "can": ["restart"]})
        };
        let mut programs = ["minecraft", "shop", "database", "letters"]
            .map(named)
            .to_vec();
        programs.push(
            json!({"id": "nightly-backup", "name": "nightly-backup", "cpu": 0,
            "kind": "container", "state": "waiting", "until": "2026-12-26T02:00:00Z",
            "memory_mb": 0, "memory_most_mb": 64, "can": ["backup"]}),
        );
        let shop = programs[1].as_object_mut().unwrap();
        let versions = json!({"version": "1.8.1", "next": "1.8.2", "can": ["restart", "deploy"]});
        shop.extend(versions.as_object().unwrap().clone());
        let changed = programs.iter_mut().find(|p| p["id"] == id).unwrap();
        let changed = changed.as_object_mut().unwrap();
        changed.extend(more.as_object().unwrap().clone());
        let state = json!({"name": "northside", "pretend": true, "at": "2026-12-25T21:04:00Z",
            "cpu": 33, "memory_mb": 62, "memory_most_mb": 100,
            "disk": {"used_mb": 74, "size_mb": 100}, "programs": programs});
        let state: State = serde_json::from_value(state).unwrap();
        view.watch.look(&state, &view.settings.programs);
        let line = Line {
            at: None,
            raw: log.to_owned(),
        };
        let id: Id = id.parse().unwrap();
        view.watch.explain(&id, &[line], SIGNS);
        view.state = Some(state);
    }

    fn all(page: &PanelPage) -> String {
        assert_eq!(page.problems(), []);
        serde_json::to_string(&page.clone().into_request().content).unwrap()
    }

    /// What can be pressed, on the rows and under them.
    fn labels(page: &PanelPage) -> Vec<String> {
        let mut labels = Vec::new();
        for block in page.clone().into_request().content {
            match block {
                WidgetNode::Button { label, .. } => labels.push(label),
                WidgetNode::Rows { rows } => {
                    labels.extend(rows.into_iter().filter_map(|row| Some(row.button?.label)));
                }
                _ => {}
            }
        }
        labels
    }

    #[test]
    fn a_bad_version_goes_live_and_somebody_goes_back() {
        let mut view = view();
        assert!(all(&page(&view)).contains("No answer"));

        sees(&mut view, "shop", json!({}), "");
        let well = page(&view);
        for says in [
            "33 %",
            "62 %",
            "74 %",
            "version 1.8.1, 212 MB",
            "Off until then",
        ] {
            assert!(all(&well).contains(says), "{says}");
        }
        assert!(
            !all(&well).contains("minecraft"),
            "that one has a panel of its own"
        );
        let fine = ["Restart", "Restart", "Restart", "Run now", "Deploy 1.8.2"];
        assert_eq!(labels(&well), fine);

        let bad = json!({"state": "trouble", "version": "1.8.2", "previous": "1.8.1",
            "why": "4 of 10 orders fail since version 1.8.2.",
            "can": ["restart", "deploy", "back"]});
        let line = "POST /order           \u{1b}[31m500\u{1b}[0m    6 ms";
        sees(&mut view, "shop", bad.clone(), line);
        let wrong = page(&view);
        for says in [
            "4 of 10 orders fail",
            "POST /order 500 6 ms",
            "1.8.1 was fine",
        ] {
            assert!(all(&wrong).contains(says), "{says}: {}", all(&wrong));
        }
        // And nothing newer is deployed over it.
        let ways_out = ["Go back to 1.8.1", "Restart", "Restart", "Run now"];
        assert_eq!(labels(&wrong), ways_out);

        // While it goes back there's nothing left to suggest.
        let going = json!({"state": "trouble", "version": "1.8.2", "previous": "1.8.1",
            "why": "4 of 10 orders fail since version 1.8.2.",
            "doing": {"what": "back", "to": "1.8.1", "since": "2026-12-25T21:04:00Z"},
            "can": ["restart", "deploy", "back"]});
        sees(&mut view, "shop", going, "");
        let going = page(&view);
        assert!(all(&going).contains("Going back") && !all(&going).contains("was fine"));
        assert_eq!(labels(&going), ["Restart", "Restart", "Run now"]);

        sees(&mut view, "shop", json!({}), "");
        assert!(all(&page(&view)).contains("Well again"));

        // The count is quicker than the log, and says enough.
        sees(&mut view, "shop", bad, "");
        assert_eq!(labels(&page(&view)), ways_out);
        sees(&mut view, "shop", json!({}), "");
        assert_eq!(labels(&page(&view)), fine);
    }

    #[test]
    fn what_a_restart_cant_mend_it_doesnt_say_it_can() {
        let mut view = view();
        let over_and_over = json!({"state": "restarting", "tries": 3,
            "why": "It ended by itself (code 1)."});
        let line = "\u{1b}[31mERROR\u{1b}[0m mail.example:587 doesn't answer, giving up";
        sees(&mut view, "letters", over_and_over, line);
        let page = page(&view);
        for says in [
            "Starts over and over",
            "can't reach the mail server",
            "Nothing I may do",
        ] {
            assert!(all(&page).contains(says), "{says}: {}", all(&page));
        }
    }
}
