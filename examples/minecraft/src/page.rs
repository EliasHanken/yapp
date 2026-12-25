//! What the panel shows. Three places wait for parts that YAPP doesn't have yet, each marked:
//! LINES GO HERE, THE CHART GOES HERE and THE MOVING BAR GOES HERE.

use yapp_bot::types::{RowIcon, RowTone, UserId};
use yapp_bot::{PanelPage, Row};
use yapp_machine::Action;
use yapp_machine::chat::listed;
use yapp_machine::keeper::View;
use yapp_machine::parts::{self, percent, size};
use yapp_machine::state::{Program, State, What};
use yapp_machine::watch::Trouble;

/// From here on it's nearly full.
const NEARLY_FULL: u64 = 90;
/// Of more players than this it says how many more there are.
const MOST_PLAYERS: usize = 20;

pub fn page(view: &View) -> PanelPage {
    let Some((state, game)) = found(view) else {
        return parts::no_answer(view);
    };
    let trouble = view.watch.trouble(&game.id);
    let open = trouble.filter(|trouble| !trouble.over);
    let mut page = PanelPage::new().row(how_it_is(&view.settings.name, game));
    if let Some(trouble) = open {
        page = whats_wrong(page, trouble);
        if !game.underway() {
            page = parts::who_may_press(what_helps(page, trouble, game), view);
        }
        page = page.heading("The rest");
    }
    page = page.rows(memory(game)).row(disk(state)).rows(backup(game));
    // The buttons come before those who play: a long list would push them out of sight.
    if open.is_none() {
        page = buttons(page, game);
        page = parts::who_may_press(page, view);
    }
    page = playing(page, game, open);
    if let Some(trouble) = trouble {
        page = parts::what_happened(page, trouble);
    }
    match state.pretend {
        true => page.text("A pretend server. Nothing here is real, so press what you like."),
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

fn whats_wrong(page: PanelPage, trouble: &Trouble<UserId>) -> PanelPage {
    let page = page.heading("What I found").text(&trouble.why);
    // LINES GO HERE: the end of the log, with this line marked.
    match &trouble.line {
        Some(line) => page.text(line),
        None => page,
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

/// THE CHART GOES HERE, instead of this row: the memory of this evening
/// (`Machine::numbers`), with all it may use as the limit.
fn memory(game: &Program) -> Option<Row> {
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

fn playing(page: PanelPage, game: &Program, trouble: Option<&Trouble<UserId>>) -> PanelPage {
    let row = Row::new("playing")
        .icon(RowIcon::People)
        .title("Playing now");
    if game.players.is_empty() {
        let row = row.value("Nobody");
        let were = trouble
            .map(|trouble| &trouble.playing[..])
            .unwrap_or_default();
        return page.row(match were {
            [] => row,
            [one] => row.note(format!("{one} was in it")),
            names => row.note(format!("{} were in it", listed(names))),
        });
    }
    let here = game.players.len();
    let row = match game.seats {
        Some(seats) => row.value(format!("{here} of {seats}")),
        None => row.value(here.to_string()),
    };
    let more = Some(here.saturating_sub(MOST_PLAYERS)).filter(|more| *more > 0);
    let more = more.map(|more| Row::new("more").title(format!("And {more} more")));
    let players = game
        .players
        .iter()
        .take(MOST_PLAYERS)
        .enumerate()
        .map(|(n, player)| {
            let row = Row::new(format!("player-{n}")).icon(RowIcon::Person);
            let row = row
                .title(&player.name)
                .note(player.doing.as_deref().unwrap_or_default());
            match player.since {
                Some(since) => row.at(since),
                None => row,
            }
        });
    page.row(row).rows(players).rows(more)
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
    use yapp_bot::types::WidgetNode;
    use yapp_machine::Line;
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
        }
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
        assert!(all(&well).contains("2 of 8") && all(&well).contains("in the Nether"));
        assert!(!all(&well).contains("What happened"));
        let restart = ("do:restart:minecraft".to_owned(), "Restart".to_owned());
        assert_eq!(buttons(&well)[0], restart);
        let shown = all(&well);
        assert!(shown.find("do:restart") < shown.find("in the Nether"));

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
        assert!(all(&page).contains("And 280 more"));
        assert!(all(&page).contains("Nobody here can press"));
    }
}
