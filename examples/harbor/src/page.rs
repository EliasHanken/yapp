//! What the panel shows. One place waits for a part that this page doesn't use yet, and is
//! marked: THE MOVING BAR GOES HERE.

use yapp_bot::types::{Ink, LineMark, RowIcon, RowTone, UserId};
use yapp_bot::{Chart, PanelPage, Row, Sheet};
use yapp_machine::Action;
use yapp_machine::keeper::View;
use yapp_machine::log::Log;
use yapp_machine::parts::{self, percent, size};
use yapp_machine::state::{Condition, Numbers, Program, State, What};
use yapp_machine::watch::Trouble;

/// From here on it's nearly full.
const NEARLY_FULL: u64 = 90;
/// How many of each log's newest lines are on the page: as many as YAPP shows at once, so the
/// newest is in sight without scrolling.
pub const LOG_LINES: u16 = 14;

pub fn page(view: &View) -> PanelPage {
    let Some(state) = &view.state else {
        return parts::no_answer(view);
    };
    let programs = view.settings.programs.iter();
    let programs: Vec<&Program> = programs.filter_map(|id| state.program(id)).collect();
    let open = |program: &Program| open(view, program);

    let page = PanelPage::new();
    // The chart says itself what it's about.
    let mut page = match view.used(None).and_then(|used| last_day(used, state)) {
        Some(chart) => page.chart(chart),
        None => page.heading("The machine").rows(numbers(state)),
    };
    page = page.heading("What runs on it");
    page = page.rows((programs.iter()).map(|program| row(program, open(program), state)));
    for program in &programs {
        if let Some(trouble) = open(program) {
            page = whats_wrong(page, program, trouble);
        }
    }
    page = page.lines(logs(view, &programs));
    for program in programs.iter().filter(|program| open(program).is_none()) {
        page = deploy(page, program);
    }
    page = parts::who_may_press(page, view);
    if let Some(trouble) = view.watch.newest() {
        page = parts::what_happened(page, trouble);
    }
    match state.pretend {
        true => page.small("A pretend machine. Nothing here is real, so press what you like."),
        false => page,
    }
}

/// What's wrong with `program` now, if something is.
fn open<'a>(view: &'a View, program: &Program) -> Option<&'a Trouble<UserId>> {
    let trouble = view.watch.trouble(&program.id);
    trouble.filter(|trouble| !trouble.over)
}

/// Its processor, memory and disk over the last day, each in percent of all there is. `None`
/// for fewer than two numbers, which is no line: then the rows say how it is now.
fn last_day(used: &Numbers, state: &State) -> Option<Chart> {
    if used.cpu.iter().flatten().count() < 2 {
        return None;
    }
    let of = |all: u64| move |mb: &Option<u64>| mb.map(|mb| percent(mb, all));
    let every = std::time::Duration::from_secs(used.every_seconds.into());
    let chart = Chart::line("This machine, the last day", used.from, every);
    let chart = chart.unit("%").low(0).high(100);
    let chart = chart.series("Processor", used.cpu.iter().copied());
    let memory = used.memory_mb.iter().map(of(state.memory_most_mb));
    let mut chart = chart.series("Memory", memory);
    // A machine may keep none of its disk.
    if !used.disk_mb.is_empty() {
        chart = chart.series("Disk", used.disk_mb.iter().map(of(state.disk.size_mb)));
    }
    Some(chart)
}

/// How full it is now, for a machine that doesn't say what it used over time.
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

fn row(program: &Program, trouble: Option<&Trouble<UserId>>, state: &State) -> Row {
    let row = Row::new(program.id.as_str()).title(&program.name);
    let row = row.icon(RowIcon::Box).note(about(program, state));
    // THE MOVING BAR GOES HERE: while something is being done with it (`program.doing`), from
    // when it began to when it's most likely done.
    let row = parts::condition(row, program);
    let row = match (program.state, program.until) {
        (Condition::Waiting, Some(until)) if program.doing.is_none() => row.at(until),
        _ => row,
    };
    button(row, program, trouble)
}

/// "version 1.8.1, 212 MB", or "up 41 days, 388 MB" where nobody puts a new version from here.
fn about(program: &Program, state: &State) -> String {
    let runs = program.state == Condition::Running && !program.can.contains(&What::Deploy);
    let days = (program.since.filter(|_| runs)).map(|since| (state.at - since).whole_days());
    let up = days.filter(|days| *days > 1);
    let up = up.map(|days| format!("up {days} days"));
    let version = program.version.as_ref();
    let version = up.or(version.map(|version| format!("version {version}")));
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
    // Here too, and not only marked in its log: that may be on another tab.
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

/// The end of each log, as the keeper read it a moment ago, on a tab of its own: the
/// programs' own first, then what else there is to read, like how the deploys went.
///
/// THE LIVE LINES GO HERE: once YAPP follows lines while somebody looks, these are sheets
/// that say so and hold none.
fn logs(view: &View, programs: &[&Program]) -> Vec<Sheet> {
    let own = programs.iter().filter_map(|program| {
        let log = view.log(&program.id)?;
        Some(sheet(log, &program.name, open(view, program)))
    });
    let own_log = |log: &&Log| programs.iter().any(|program| program.id == log.id);
    let rest = view.logs.iter().filter(|log| !own_log(log));
    let rest = rest.map(|log| sheet(log, &titled(log.id.as_str()), None));
    own.chain(rest).collect()
}

/// "Deploy", for the log `deploy`.
fn titled(id: &str) -> String {
    let mut letters = id.chars();
    let first = letters.next().map(|first| first.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

fn sheet(log: &Log, title: &str, trouble: Option<&Trouble<UserId>>) -> Sheet {
    let lines = log.lines.iter().map(|written| {
        let words = written.shown(parts::LOG_LINE);
        let line = parts::inked(parts::clock(written), &words, ink_for(&words));
        match trouble.is_some_and(|trouble| trouble.shown_by(written)) {
            true => line.mark(LineMark::Bad),
            false => line,
        }
    });
    Sheet::new(log.id.as_str(), title).lines(lines)
}

/// The colours of a line's words: how bad it says it is, and for a request to the shop what
/// was asked and how it went.
fn ink_for(line: &str) -> impl Fn(&str) -> Option<Ink> {
    let method = |word: &str| match word {
        "GET" | "HEAD" => Some(Ink::Blue),
        "POST" | "PUT" | "PATCH" | "DELETE" => Some(Ink::Purple),
        _ => None,
    };
    let status = |word: &str| match word.as_bytes() {
        [b'2', _, _] => Some(Ink::Green),
        [b'3', _, _] => Some(Ink::Teal),
        [b'4', _, _] => Some(Ink::Yellow),
        [b'5', _, _] => Some(Ink::Red),
        _ => None,
    };
    let asked = line
        .split(' ')
        .next()
        .is_some_and(|word| method(word).is_some());
    move |word| match asked {
        true => method(word).or_else(|| status(word).filter(|_| word.parse::<u16>().is_ok())),
        false => parts::level(word),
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
    use time::macros::datetime;
    use yapp_bot::types::{LineMark, WidgetNode};
    use yapp_machine::keeper::Used;
    use yapp_machine::log::Log;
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
            logs: Vec::new(),
            used: Vec::new(),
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

    /// The page's chart, if it has one, as it's sent.
    fn chart(page: &PanelPage) -> Option<Value> {
        let sent: Value = serde_json::from_str(&all(page)).unwrap();
        let mut blocks = sent.as_array().unwrap().iter();
        blocks.find(|block| block["type"] == "chart").cloned()
    }

    #[test]
    fn the_machines_last_day_is_a_chart_of_all_three_in_percent() {
        let mut view = view();
        sees(&mut view, "shop", json!({}), "");
        assert_eq!(chart(&page(&view)), None, "nobody said what it used yet");
        let rows = |page: &PanelPage| {
            let all = all(page);
            ["cpu", "memory", "disk"].map(|id| all.contains(&format!(r#""id":"{id}""#)))
        };
        assert_eq!(rows(&page(&view)), [true; 3], "so the rows");

        // Of 100 MB of memory and 100 MB of disk, as `sees` has them.
        let numbers = json!({"pretend": true, "from": "2026-12-24T21:12:00Z",
            "every_seconds": 720, "cpu": [14, null, 83, 33], "memory_mb": [55, null, 66, 62],
            "disk_mb": [70, null, 72, 74]});
        let numbers = serde_json::from_value(numbers).unwrap();
        view.used = vec![Used { by: None, numbers }];
        let drawn = json!({"type": "chart", "label": "This machine, the last day", "unit": "%",
            "from": "2026-12-24T21:12:00Z", "every_seconds": 720, "low": 0, "high": 100,
            "series": [
                {"name": "Processor", "values": [14, null, 83, 33]},
                {"name": "Memory", "values": [55, null, 66, 62]},
                {"name": "Disk", "values": [70, null, 72, 74]}]});
        assert_eq!(chart(&page(&view)), Some(drawn));
        assert_eq!(rows(&page(&view)), [false; 3], "not twice");
        let title = r#""text":"The machine""#;
        assert!(!all(&page(&view)).contains(title), "the chart has its own");
    }

    #[test]
    fn a_machine_that_keeps_no_disk_numbers_gets_a_chart_of_the_other_two() {
        let mut view = view();
        sees(&mut view, "shop", json!({}), "");
        let numbers = json!({"from": "2026-12-24T21:12:00Z", "every_seconds": 720,
            "cpu": [14, 33], "memory_mb": [55, 62]});
        let numbers = serde_json::from_value(numbers).unwrap();
        view.used = vec![Used { by: None, numbers }];
        let drawn = chart(&page(&view)).unwrap();
        let names: Vec<_> = drawn["series"].as_array().unwrap().iter().collect();
        assert_eq!(names.len(), 2);
        assert_eq!(
            (&names[0]["name"], &names[1]["name"]),
            (&json!("Processor"), &json!("Memory"))
        );

        // And one number is no chart.
        let numbers = json!({"from": "2026-12-24T21:12:00Z", "every_seconds": 720,
            "cpu": [null, 33], "memory_mb": [null, 62]});
        let numbers = serde_json::from_value(numbers).unwrap();
        view.used = vec![Used { by: None, numbers }];
        assert_eq!(chart(&page(&view)), None);
    }

    #[test]
    fn what_gets_no_new_version_from_here_says_how_long_its_up() {
        let mut view = view();
        let runs = |since: &str| json!({"version": "18.1", "since": since});
        sees(&mut view, "database", runs("2026-11-14T20:00:00Z"), "");
        assert!(all(&page(&view)).contains("up 41 days, 212 MB"));
        sees(&mut view, "database", runs("2026-12-25T20:00:00Z"), "");
        assert!(all(&page(&view)).contains("version 18.1, 212 MB"));
        sees(
            &mut view,
            "shop",
            json!({"since": "2026-11-14T20:00:00Z"}),
            "",
        );
        assert!(all(&page(&view)).contains("version 1.8.1, 212 MB"));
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

    /// The keeper read the end of these logs.
    fn reads(view: &mut View, logs: &[(&str, &[&str])]) {
        let at = datetime!(2026-12-25 21:04:08 UTC);
        let line = |raw: &&str| Line {
            at: Some(at),
            raw: (*raw).to_owned(),
        };
        let log = |(id, lines): &(&str, &[&str])| Log {
            id: id.parse().unwrap(),
            lines: lines.iter().map(line).collect(),
        };
        view.logs = logs.iter().map(log).collect();
    }

    /// A tab's name, and its lines' words with their marks.
    type Tab = (String, Vec<(String, Option<LineMark>)>);

    /// The tabs of the page's box of lines.
    fn tabs(page: &PanelPage) -> Vec<Tab> {
        let content = page.clone().into_request().content.into_iter();
        let mut boxes = content.filter_map(|block| match block {
            WidgetNode::Lines { sheets } => Some(sheets),
            _ => None,
        });
        let sheets = boxes.next().unwrap_or_default().into_iter();
        assert_eq!(boxes.next(), None, "one box, with a tab for each");
        sheets
            .map(|sheet| {
                let lines = sheet.lines.iter().map(|line| (line.words(), line.mark));
                (sheet.title, lines.collect())
            })
            .collect()
    }

    #[test]
    fn each_log_has_a_tab_and_the_line_that_broke_something_is_marked() {
        let mut view = view();
        sees(&mut view, "shop", json!({}), "");
        assert_eq!(tabs(&page(&view)), [], "not read yet");

        let asked = "GET  /mugs/green     \u{1b}[33m404\u{1b}[0m    6 ms";
        let secret = "config: MAIL_USER=mugs MAIL_PASSWORD=made-up-7f3a";
        reads(
            &mut view,
            &[
                ("shop", &[asked, "POST /basket 200   31 ms"]),
                ("deploy", &["1.8.1 is live"]),
                ("letters", &[secret, "INFO letter 4071 is out"]),
            ],
        );
        let well = page(&view);
        let line = |words: &str| (words.to_owned(), None);
        assert_eq!(
            tabs(&well),
            [
                (
                    "shop".to_owned(),
                    vec![
                        line("21:04:08 GET  /mugs/green     404    6 ms"),
                        line("21:04:08 POST /basket 200   31 ms"),
                    ]
                ),
                (
                    "letters".to_owned(),
                    vec![
                        line("21:04:08 config: MAIL_USER=mugs MAIL_PASSWORD=hidden"),
                        line("21:04:08 INFO letter 4071 is out"),
                    ]
                ),
                ("Deploy".to_owned(), vec![line("21:04:08 1.8.1 is live")]),
            ]
        );
        let shown = all(&well);
        for ink in [
            r#"["GET","blue"]"#,
            r#"["POST","purple"]"#,
            r#"["404","yellow"]"#,
            r#"["200","green"]"#,
            r#"["INFO","green"]"#,
        ] {
            assert!(shown.contains(ink), "{ink}: {shown}");
        }
        // Under the programs, and over the new version's button.
        let places = ["nightly-backup", "21:04:08", "do:deploy"];
        let places = places.map(|part| shown.find(part).unwrap());
        assert!(places.is_sorted(), "{shown}");

        let bad = json!({"state": "trouble", "version": "1.8.2", "previous": "1.8.1",
            "why": "4 of 10 orders fail since version 1.8.2.",
            "can": ["restart", "deploy", "back"]});
        let failed = "POST /order           \u{1b}[31m500\u{1b}[0m    6 ms";
        sees(&mut view, "shop", bad, failed);
        reads(&mut view, &[("shop", &[asked, failed, failed])]);
        let marks: Vec<_> = tabs(&page(&view))[0].1.iter().map(|line| line.1).collect();
        assert_eq!(marks, [None, Some(LineMark::Bad), Some(LineMark::Bad)]);
        assert!(all(&page(&view)).contains(r#"["500","red"]"#));
    }

    #[test]
    fn a_page_full_of_long_lines_still_fits() {
        let mut view = view();
        let long = "POST /order body ".to_owned() + &"{\"id\":1,\"mug\":\"blue\"},".repeat(200);
        let lines = vec![long.as_str(); usize::from(LOG_LINES)];
        let ids = ["shop", "database", "letters", "nightly-backup"];
        sees(&mut view, "shop", json!({}), "");
        let logs: Vec<(&str, &[&str])> = (ids.iter().chain(&["deploy"]))
            .map(|id| (*id, lines.as_slice()))
            .collect();
        reads(&mut view, &logs);
        let page = page(&view);
        assert_eq!(page.problems(), []);
        assert_eq!(tabs(&page).len(), 5);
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
