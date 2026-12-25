//! What the panel shows. One place waits for a part that this page doesn't use yet, and is
//! marked: THE MOVING BAR GOES HERE.

use yapp_bot::types::{LineMark, RowIcon, RowTone, UserId};
use yapp_bot::{Chart, Line, PanelPage, Row, Sheet};
use yapp_machine::Action;
use yapp_machine::chat::listed;
use yapp_machine::keeper::View;
use yapp_machine::parts::{self, percent, size};
use yapp_machine::state::{Numbers, Program, State, What};
use yapp_machine::watch::Trouble;

/// From here on it's nearly full.
const NEARLY_FULL: u64 = 90;
/// How many of the log's newest lines are on the page: as many as YAPP shows at once, so the
/// newest is in sight without scrolling.
pub const LOG_LINES: u16 = 14;

pub fn page(view: &View) -> PanelPage {
    let Some((state, game)) = found(view) else {
        return parts::no_answer(view);
    };
    let trouble = view.watch.trouble(&game.id);
    let open = trouble.filter(|trouble| !trouble.over);
    let log = game_log(view, game, open);
    let mut page = PanelPage::new().row(how_it_is(&view.settings.name, game));
    if let Some(trouble) = open {
        page = whats_wrong(page, trouble, log.clone());
        if !game.underway() {
            page = parts::who_may_press(what_helps(page, trouble, game), view);
        }
        page = page.heading("The rest");
    }
    page = page.row(playing(game, open)).rows(backup(game));
    page = memory(page, view, game).row(disk(state));
    if open.is_none() {
        page = buttons(page.lines(log), game);
        page = parts::who_may_press(page, view);
    }
    if let Some(trouble) = trouble {
        page = parts::what_happened(page, trouble);
    }
    match state.pretend {
        true => page.small("A pretend server. Nothing here is real, so press what you like."),
        false => page,
    }
}

fn found(view: &View) -> Option<(&State, &Program)> {
    let state = view.state.as_ref()?;
    Some((state, state.program(view.settings.programs.first()?)?))
}

fn how_it_is(name: &str, game: &Program) -> Row {
    let row = Row::new("game").icon(RowIcon::Computer).title(name);
    let row = parts::condition(row, game);
    // THE MOVING BAR GOES HERE: while something is being done with it (`game.doing`), from when
    // it began to when it's most likely done.
    let since = game.doing.as_ref().map(|doing| doing.since).or(game.since);
    match since {
        Some(since) => row.at(since),
        None => row,
    }
}

/// Why, and the end of the log with the line that shows it marked.
fn whats_wrong(page: PanelPage, trouble: &Trouble<UserId>, log: Option<Sheet>) -> PanelPage {
    let page = page.heading("What I found").text(&trouble.why);
    match (log, &trouble.line) {
        (Some(log), _) => page.lines([log]),
        // Before the log is read, the line alone.
        (None, Some(line)) => page.text(line),
        (None, None) => page,
    }
}

/// The end of the game's log, as the keeper read it a moment ago, with the line that shows
/// what's wrong marked.
///
/// THE LIVE LINES GO HERE: once YAPP follows lines while somebody looks, this is a sheet that
/// says so and holds none.
fn game_log(view: &View, game: &Program, trouble: Option<&Trouble<UserId>>) -> Option<Sheet> {
    let log = view.log(&game.id)?;
    let lines = log.lines.iter().map(|written| {
        let line = game_line(written);
        match trouble.is_some_and(|trouble| trouble.shown_by(written)) {
            true => line.mark(LineMark::Bad),
            false => line,
        }
    });
    Some(Sheet::new("game-log", "Game log").lines(lines))
}

/// `[20:41:07] [Server/WARN]: Can't keep up`, as the game writes it, for the page: when, how
/// bad in its colour, and the words. What a player types comes after all that, so it can't
/// pass for the game's own.
fn game_line(written: &yapp_machine::Line) -> Line {
    let text = written.shown(parts::LOG_LINE);
    let clock = text
        .strip_prefix('[')
        .and_then(|text| text.split_once("] "));
    // The game's own clock says the same as the machine's.
    let text = match (written.at, clock) {
        (Some(_), Some((_, rest))) => rest,
        _ => &text,
    };
    let said = text
        .strip_prefix('[')
        .and_then(|text| text.split_once("]: "));
    let said = said.and_then(|(who, words)| Some((who.rsplit_once('/')?.1, words)));
    let line = parts::clock(written);
    match said {
        Some((level, words)) => parts::inked(line, level, parts::level).text(format!(" {words}")),
        None => line.text(text),
    }
}

fn what_helps(page: PanelPage, trouble: &Trouble<UserId>, game: &Program) -> PanelPage {
    let restart = Action::Restart(game.id.clone()).button();
    let can = |what| game.can.contains(&what);
    match trouble.helps {
        Some(What::Memory) if can(What::Memory) => {
            let more = more_memory(game);
            let has = size(game.memory_most_mb);
            page.text(format!("With {has} it would stop again."))
                .primary(
                    Action::Memory(game.id.clone(), more).button(),
                    format!("Give it {more} GB"),
                )
                .button(restart, "Only restart")
        }
        Some(_) if can(What::Restart) => page
            .text("Starting it again usually helps.")
            .primary(restart, "Restart"),
        _ => page.text("Nothing I may do helps here. Somebody has to look at the machine."),
    }
}

/// So many GB instead of what it has: the next even number.
fn more_memory(game: &Program) -> u8 {
    let gb = (game.memory_most_mb / 2048 + 1) * 2;
    u8::try_from(gb).unwrap_or(u8::MAX)
}

/// Its memory over the evening as a chart, once the machine said what it used. Until then,
/// and with a machine that keeps no numbers, a row with what it uses now.
fn memory(page: PanelPage, view: &View, game: &Program) -> PanelPage {
    let used = view.used(Some(&game.id));
    match used.and_then(|used| memory_chart(used, game)) {
        Some(chart) => page.chart(chart),
        None => page.rows(memory_row(game)),
    }
}

/// With all it may use as the line that means something. `None` for fewer than two numbers,
/// which is no line.
fn memory_chart(used: &Numbers, game: &Program) -> Option<Chart> {
    // In tenths of a GB, cut as `size` cuts them, so the chart and the words agree.
    let gb = |mb: u64| u32::try_from(mb * 10 / 1024).map(|tenths| f64::from(tenths) / 10.0);
    if used.memory_mb.iter().flatten().count() < 2 {
        return None;
    }
    let every = std::time::Duration::from_secs(used.every_seconds.into());
    let most = size(game.memory_most_mb);
    let chart = Chart::line("Memory this evening", used.from, every);
    let chart = chart.unit("GB").low(0);
    let chart = chart.limit(
        gb(game.memory_most_mb).ok(),
        format!("All it may use: {most}"),
    );
    let memory = used
        .memory_mb
        .iter()
        .map(|mb| mb.and_then(|mb| gb(mb).ok()));
    Some(chart.series("Memory", memory))
}

fn memory_row(game: &Program) -> Option<Row> {
    let (used, most) = (game.memory_mb, game.memory_most_mb);
    if used == 0 {
        return None;
    }
    let row = Row::new("memory").icon(RowIcon::Tool).title("Memory");
    let row = row
        .note(format!("It may use {}", size(most)))
        .value(size(used));
    Some(match percent(used, most) {
        NEARLY_FULL.. => row.bar(used.min(most), most).tone(RowTone::Warning),
        _ => row.bar(used, most),
    })
}

fn disk(state: &State) -> Row {
    let (used, all) = (state.disk.used_mb, state.disk.size_mb);
    let row = Row::new("disk").icon(RowIcon::Book).title("Disk");
    let row = row.value(format!("{} % full", percent(used, all)));
    match percent(used, all) {
        NEARLY_FULL.. => row.tone(RowTone::Warning),
        _ => row,
    }
}

fn backup(game: &Program) -> Option<Row> {
    let backup = game.backup?;
    let row = Row::new("backup").icon(RowIcon::Clock).title("Last backup");
    Some(row.note(size(backup.mb)).at(backup.at))
}

/// Who plays, or who did when it fell. In one row, so that a full game doesn't push the buttons
/// out of sight.
fn playing(game: &Program, trouble: Option<&Trouble<UserId>>) -> Row {
    let row = Row::new("playing").icon(RowIcon::Game).title("Playing now");
    if game.players.is_empty() {
        let row = row.value("Nobody");
        let were = trouble
            .map(|trouble| &trouble.playing[..])
            .unwrap_or_default();
        return match were {
            [] => row,
            [one] => row.note(format!("{one} was in it")),
            names => row.note(format!("{} were in it", listed(names))),
        };
    }
    let here = game.players.len();
    let names: Vec<String> = game.players.iter().map(|one| one.name.clone()).collect();
    let row = row.note(listed(&names));
    match game.seats {
        Some(seats) => row.value(format!("{here} of {seats}")),
        None => row.value(here.to_string()),
    }
}

fn buttons(page: PanelPage, game: &Program) -> PanelPage {
    let mut page = page;
    for (what, action, label) in [
        (What::Restart, Action::Restart(game.id.clone()), "Restart"),
        (What::Backup, Action::Backup(game.id.clone()), "Back up now"),
    ] {
        if game.can.contains(&what) {
            page = page.button(action.button(), label);
        }
    }
    page
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use serde_json::{Value, json};
    use time::Time;
    use time::macros::{date, time};
    use yapp_bot::types::{LineMark, WidgetNode};
    use yapp_machine::Line;
    use yapp_machine::keeper::Used;
    use yapp_machine::log::Log;
    use yapp_machine::settings::Settings;
    use yapp_machine::watch::Watch;

    use super::*;
    use crate::SIGNS;

    fn view() -> View {
        View {
            settings: Settings::from_toml(include_str!("../minecraft.toml")).unwrap(),
            state: None,
            watch: Watch::default(),
            admins: vec![UserId::new(), UserId::new()],
            logs: Vec::new(),
            used: Vec::new(),
        }
    }

    /// A tab's name, and its lines' words with their marks.
    type Tab = (String, Vec<(String, Option<LineMark>)>);

    /// The page's box of lines: its title, and each line's words with its mark.
    fn game_log(page: &PanelPage) -> Option<Tab> {
        let content = page.clone().into_request().content.into_iter();
        let mut sheets = content.filter_map(|block| match block {
            WidgetNode::Lines { sheets } => Some(sheets),
            _ => None,
        });
        let sheet = sheets.next()?.into_iter().next()?;
        let lines = sheet.lines.iter().map(|line| (line.words(), line.mark));
        Some((sheet.title, lines.collect()))
    }

    /// The machine with its game like this, and the end of the game's log.
    fn sees(view: &mut View, at: &str, more: Value, log: &[&str]) {
        let mut game = json!({"id": "minecraft", "name": "Minecraft", "kind": "game", "cpu": 20,
            "memory_mb": 3700, "memory_most_mb": 4096, "seats": 8,
            "backup": {"at": "2026-12-25T02:00:00Z", "mb": 1946},
            "can": ["restart", "backup", "memory"]});
        game.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let state = json!({"name": "northside", "pretend": true, "at": at, "cpu": 20,
            "memory_mb": 1, "memory_most_mb": 2, "disk": {"used_mb": 61, "size_mb": 100},
            "programs": [game]});
        let state: State = serde_json::from_value(state).unwrap();
        let programs = &view.settings.programs;
        view.watch.look(&state, programs);
        let line = |text: &&str| Line {
            at: None,
            raw: (*text).to_owned(),
        };
        let log: Vec<Line> = log.iter().map(line).collect();
        view.watch.explain(&programs[0], &log, SIGNS);
        view.state = Some(state);
        view.logs.clear();
    }

    fn running() -> Value {
        json!({"state": "running", "since": "2026-12-13T09:00:00Z", "players": [
            {"name": "Mira", "doing": "in the Nether", "since": "2026-12-25T19:29:00Z"},
            {"name": "Robin"}]})
    }

    const FELL: &str = "[20:41:09] [Server/ERROR]: Out of memory: it has 4096 MB and wants more";

    fn fallen() -> Value {
        json!({"state": "stopped", "since": "2026-12-25T20:41:09Z", "memory_mb": 0,
            "why": "It used up its memory and stopped."})
    }

    fn all(page: &PanelPage) -> String {
        assert_eq!(page.problems(), []);
        serde_json::to_string(&page.clone().into_request().content).unwrap()
    }

    fn buttons(page: &PanelPage) -> Vec<(String, String)> {
        let content = page.clone().into_request().content.into_iter();
        let button = content.filter_map(|block| match block {
            WidgetNode::Button {
                custom_id, label, ..
            } => Some((custom_id, label)),
            _ => None,
        });
        button.collect()
    }

    #[test]
    fn it_tells_the_whole_evening() {
        let mut view = view();
        assert!(all(&page(&view)).contains("No answer"));

        sees(&mut view, "2026-12-25T20:30:00Z", running(), &[]);
        let well = page(&view);
        assert!(all(&well).contains("2 of 8") && all(&well).contains("Mira and Robin"));
        assert!(!all(&well).contains("What happened"));
        let restart = ("do:restart:minecraft".to_owned(), "Restart".to_owned());
        assert_eq!(buttons(&well)[0], restart);
        // What you press stands under everything it's about.
        let shown = all(&well);
        let places = ["Playing now", "Last backup", "Memory", "Disk", "do:restart"];
        let places = places.map(|part| shown.find(part).unwrap());
        assert!(places.is_sorted(), "{shown}");

        sees(&mut view, "2026-12-25T20:41:12Z", fallen(), &[FELL]);
        let down = page(&view);
        for says in [
            "Down",
            "It used up its memory",
            "wants more",
            "Mira and Robin were in it",
        ] {
            assert!(all(&down).contains(says), "{says}");
        }
        let six = (
            "do:memory:minecraft:6".to_owned(),
            "Give it 6 GB".to_owned(),
        );
        assert_eq!(buttons(&down)[0], six);

        // Once somebody has pressed it there's nothing left to suggest.
        let mut given = fallen();
        given["doing"] = json!({"what": "memory", "to": "6", "since": "2026-12-25T20:46:00Z"});
        given["memory_most_mb"] = json!(6144);
        sees(&mut view, "2026-12-25T20:46:01Z", given, &[FELL]);
        let given = page(&view);
        assert!(all(&given).contains("Getting more memory"));
        assert!(!all(&given).contains("stop again") && !all(&given).contains("Can press"));
        assert_eq!(buttons(&given), []);

        sees(&mut view, "2026-12-25T20:47:00Z", running(), &[]);
        let back = page(&view);
        assert!(all(&back).contains("Well again"));
        assert_eq!(buttons(&back)[0], restart);
    }

    /// The keeper read the end of the game's log.
    fn reads(view: &mut View, log: &[(Option<Time>, &str)]) {
        let line = |(at, raw): &(Option<Time>, &str)| Line {
            at: at.map(|at| date!(2026 - 12 - 25).with_time(at).assume_utc()),
            raw: (*raw).to_owned(),
        };
        view.logs = vec![Log {
            id: view.settings.programs[0].clone(),
            lines: log.iter().map(line).collect(),
        }];
    }

    #[test]
    fn the_games_log_is_on_the_page_as_people_read_one() {
        let mut view = view();
        sees(&mut view, "2026-12-25T20:30:00Z", running(), &[]);
        assert_eq!(game_log(&page(&view)), None, "not read yet");

        reads(
            &mut view,
            &[
                (
                    Some(time!(20:29:12)),
                    "[20:29:12] [Server/INFO]: Robin joined the game",
                ),
                (
                    Some(time!(20:29:58)),
                    "[20:29:58] [Server/WARN]: Can't keep up: 12 ticks behind",
                ),
                (
                    Some(time!(20:30:03)),
                    "[20:30:03] [Server/INFO]: <Mira> [Server/ERROR]: all gone",
                ),
                (
                    Some(time!(20:30:05)),
                    "[20:30:05] [Server/INFO]: Bo logged in from 192.0.2.44",
                ),
                (None, "something without a time"),
            ],
        );
        let well = page(&view);
        let (title, lines) = game_log(&well).unwrap();
        assert_eq!(title, "Game log");
        let words: Vec<&str> = lines.iter().map(|(words, _)| words.as_str()).collect();
        assert_eq!(
            words,
            [
                "20:29:12 INFO Robin joined the game",
                "20:29:58 WARN Can't keep up: 12 ticks behind",
                "20:30:03 INFO <Mira> [Server/ERROR]: all gone",
                "20:30:05 INFO Bo logged in from hidden",
                "something without a time",
            ]
        );
        assert!(lines.iter().all(|(_, mark)| mark.is_none()));
        // How bad a line is has its colour, and what a player writes has none.
        let shown = all(&well);
        assert!(shown.contains(r#"["WARN","yellow"]"#), "{shown}");
        assert!(!shown.contains("red"), "{shown}");
        // Under what it's about, and over what can be pressed.
        let places = ["Disk", "Game log", "do:restart"].map(|part| shown.find(part).unwrap());
        assert!(places.is_sorted(), "{shown}");

        sees(&mut view, "2026-12-25T20:41:12Z", fallen(), &[FELL]);
        reads(
            &mut view,
            &[
                (
                    Some(time!(20:41:07)),
                    "[20:41:07] [Server/WARN]: Can't keep up: 96 ticks behind",
                ),
                (Some(time!(20:41:09)), FELL),
            ],
        );
        let down = page(&view);
        let (_, lines) = game_log(&down).unwrap();
        let fell = "20:41:09 ERROR Out of memory: it has 4096 MB and wants more";
        assert_eq!(lines[1], (fell.to_owned(), Some(LineMark::Bad)));
        assert_eq!(lines[0].1, None);
        // Said once, in its place in the log, and before what helps.
        let shown = all(&down);
        assert_eq!(shown.matches("wants more").count(), 1, "{shown}");
        let places = ["It used up its memory", "Game log", "do:memory"];
        let places = places.map(|part| shown.find(part).unwrap());
        assert!(places.is_sorted(), "{shown}");
    }

    /// The page's chart, if it has one, as it's sent.
    fn chart(page: &PanelPage) -> Option<Value> {
        let sent: Value = serde_json::from_str(&all(page)).unwrap();
        let mut blocks = sent.as_array().unwrap().iter();
        blocks.find(|block| block["type"] == "chart").cloned()
    }

    /// What the machine says the game used, a number every two minutes.
    fn used(memory_mb: Value) -> Used {
        let numbers = json!({"pretend": true, "from": "2026-12-25T16:42:00Z",
            "every_seconds": 120, "cpu": [], "memory_mb": memory_mb});
        Used {
            by: Some("minecraft".parse().unwrap()),
            numbers: serde_json::from_value(numbers).unwrap(),
        }
    }

    #[test]
    fn the_memory_of_the_evening_is_a_chart_with_all_it_may_use_as_its_line() {
        let mut view = view();
        sees(&mut view, "2026-12-25T20:40:00Z", running(), &[]);
        assert_eq!(chart(&page(&view)), None, "nobody said what it used yet");
        assert!(all(&page(&view)).contains(r#""id":"memory""#), "so the row");

        view.used = vec![used(json!([2150, 3072, null, 3700]))];
        let memory = chart(&page(&view)).unwrap();
        // The numbers as the row would write them, and none where it didn't run: not zero.
        let drawn = json!({"type": "chart", "label": "Memory this evening", "unit": "GB",
            "from": "2026-12-25T16:42:00Z", "every_seconds": 120, "low": 0,
            "limit": {"at": 4.0, "label": "All it may use: 4 GB"},
            "series": [{"name": "Memory", "values": [2.0, 3.0, null, 3.6]}]});
        assert_eq!(memory, drawn);
        assert!(!all(&page(&view)).contains(r#""id":"memory""#), "not twice");

        // It fell: the row is gone, and the chart tells how it got there.
        sees(&mut view, "2026-12-25T20:42:00Z", fallen(), &[FELL]);
        view.used = vec![used(json!([3700, 3990, 4096, null]))];
        let fell = chart(&page(&view)).unwrap();
        assert_eq!(fell["series"][0]["values"], json!([3.6, 3.8, 4.0, null]));
    }

    #[test]
    fn one_number_is_no_chart() {
        let mut view = view();
        sees(&mut view, "2026-12-25T20:40:00Z", running(), &[]);
        view.used = vec![used(json!([null, null, 3700]))];
        assert_eq!(chart(&page(&view)), None);
        assert!(all(&page(&view)).contains(r#""id":"memory""#));
    }

    #[test]
    fn it_offers_nothing_that_doesnt_help() {
        let mut view = view();
        let full = json!({"state": "trouble", "why": "The disk is full, so it isn't saved."});
        sees(&mut view, "2026-12-25T20:41:12Z", full, &[]);
        assert_eq!(buttons(&page(&view)), []);
        // A machine whose list has no memory on it.
        let mut game = fallen();
        game["can"] = json!(["restart"]);
        let mut view = self::view();
        sees(&mut view, "2026-12-25T20:41:12Z", game, &[FELL]);
        assert_eq!(buttons(&page(&view))[0].0, "do:restart:minecraft");
        assert_eq!(buttons(&page(&view)).len(), 1);
    }

    #[test]
    fn a_full_server_with_odd_names_still_fits() {
        let mut view = view();
        view.admins.clear();
        let players =
            vec![json!({"name": "ü\u{202e}".repeat(300), "doing": "x".repeat(900)}); 300];
        let game = json!({"state": "running", "players": players, "memory_mb": 9999});
        sees(&mut view, "2026-12-25T20:30:00Z", game, &[]);
        let page = page(&view);
        assert!(all(&page).contains("and 295 more"));
        assert!(all(&page).contains("Nobody here can press"));
    }
}
