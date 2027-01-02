//! `panel.toml`, which the maker's AI writes beside its program: what starts it, and how
//! often. For a bot that answers it's `bot.toml`: that's started when someone writes to it. A
//! panel with a game beside it says under `[game]` what starts the game's program, which stays.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use toml::{Table, Value};

use super::contract::Kind;
use super::secrets;

pub const FILE: &str = "panel.toml";
pub const BOT_FILE: &str = "bot.toml";
const EXAMPLE: &str = "run = [\"python3\", \"panel.py\"]\nevery = \"1m\"";
const BOT_EXAMPLE: &str = "run = [\"python3\", \"bot.py\"]";
const GAME_EXAMPLE: &str = "[game]\nrun = [\"python3\", \"game.py\"]";
const DAY: u64 = 24 * 60 * 60;

/// What `panel.toml` or `bot.toml` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    pub kind: Kind,
    /// The program and what it's started with. Never through a shell.
    pub run: Vec<String>,
    /// How often it's asked for a page, besides presses.
    pub every: Option<Duration>,
    /// What starts the program of a game that goes with it.
    pub game: Option<Vec<String>>,
}

impl Panel {
    pub fn in_folder(folder: &Path) -> Result<Panel> {
        let is_bot = folder.join(BOT_FILE).exists();
        if is_bot && folder.join(FILE).exists() {
            bail!("There's a {FILE} and a {BOT_FILE} in this folder: give each its own.");
        }
        let (file, kind) = match is_bot {
            true => (BOT_FILE, Kind::Bot),
            false => (FILE, Kind::Panel),
        };
        let path = folder.join(file);
        let text = match secrets::read_plain(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Not "." for the one it's started in.
                bail!(none_in(&std::path::absolute(folder)?))
            }
            Err(e) => return Err(e).with_context(|| format!("Can't read {}", path.display())),
        };
        Panel::parse(&text, kind).with_context(|| format!("{} needs a change", path.display()))
    }

    fn parse(text: &str, kind: Kind) -> Result<Panel> {
        let mut table: Table = text
            .trim_start_matches('\u{feff}')
            .parse()
            .map_err(|e: toml::de::Error| anyhow!("{e}"))?;
        let run = table.remove("run");
        let (example, known) = match kind {
            Kind::Panel => (EXAMPLE, "There are `run`, `every` and `[game]`."),
            Kind::Bot => (BOT_EXAMPLE, "There's only `run`."),
        };
        let run = run.ok_or_else(|| anyhow!("It doesn't say what to start. Add:\n\n{example}"))?;
        let every = table
            .remove("every")
            .map(|every| often(&every))
            .transpose()?;
        if every.is_some() && kind == Kind::Bot {
            bail!("A bot is started when someone writes to it: leave out `every`.");
        }
        if table.contains_key("stays") {
            bail!(
                "`stays` isn't for a panel: its program is started anew each time. Use `every`. A \
                 game's program stays, and has a part of its own:\n\n{GAME_EXAMPLE}"
            );
        }
        let game = table.remove("game").map(game).transpose()?;
        if game.is_some() && kind == Kind::Bot {
            bail!("A game goes with a panel, not with a bot: leave out `[game]`.");
        }
        if let Some(key) = table.keys().next() {
            bail!("`{key}` isn't known here. {known}");
        }
        Ok(Panel {
            kind,
            run: program(run)?,
            every,
            game,
        })
    }
}

/// What `[game]` starts.
fn game(part: Value) -> Result<Vec<String>> {
    let how = || anyhow!("`game` is a part of its own, with only `run` in it:\n\n{GAME_EXAMPLE}");
    let Value::Table(mut part) = part else {
        bail!(how());
    };
    let run = part.remove("run").filter(|_| part.is_empty());
    program(run.ok_or_else(how)?).context("In `[game]`")
}

/// Why `folder` can't be used by somebody who picks it in YAPP: there's nothing of theirs in it.
pub fn missing_in(folder: &Path) -> Option<String> {
    if [BOT_FILE, FILE]
        .iter()
        .any(|file| folder.join(file).exists())
    {
        return None;
    }
    let nothing = || {
        format!(
            "There's no {BOT_FILE} or {FILE} in {}. Choose the folder that your AI made.",
            folder.display()
        )
    };
    Some(with_another_ending(folder).unwrap_or_else(nothing))
}

fn with_another_ending(folder: &Path) -> Option<String> {
    [BOT_FILE, FILE].iter().find_map(|file| {
        let hidden = format!("{file}.txt");
        folder.join(&hidden).exists().then(|| {
            format!(
                "The file in {} is called {hidden}, though its ending may not be shown. Save it \
                 again as {file}.",
                folder.display()
            )
        })
    })
}

/// Mostly somebody who never saw a terminal is in another folder than their program's, or saved
/// the file with an ending that Windows and macOS don't show.
fn none_in(folder: &Path) -> String {
    if let Some(why) = with_another_ending(folder) {
        return why;
    }
    format!(
        "Your program isn't in {}. This has to start in the folder that your AI made, the one with \
         {BOT_FILE} in it, or {FILE} for a panel. Type cd and a space, drag that folder into this \
         window, press Enter, and paste the line again.\n\n\
         If you write it yourself, {BOT_FILE} is this:\n\n{BOT_EXAMPLE}\n\n\
         And {FILE}:\n\n{EXAMPLE}",
        folder.display()
    )
}

fn program(run: Value) -> Result<Vec<String>> {
    let parts = match run {
        Value::Array(parts) => parts,
        Value::String(line) => {
            let parts: Vec<_> = line.split_whitespace().map(|p| format!("{p:?}")).collect();
            bail!(
                "`run` is a list, one part each: run = [{}]",
                parts.join(", ")
            );
        }
        _ => bail!("`run` is a list: run = [\"python3\", \"panel.py\"]"),
    };
    let parts: Option<Vec<String>> = parts
        .into_iter()
        .map(|part| part.as_str().map(str::to_owned))
        .collect();
    match parts {
        Some(parts) if parts.first().is_some_and(|first| !first.trim().is_empty()) => Ok(parts),
        _ => bail!("`run` is a list of texts: run = [\"python3\", \"panel.py\"]"),
    }
}

/// `"90s"`, `"1m"`, `"2h"` or `"1d"`.
fn often(every: &Value) -> Result<Duration> {
    let how = "`every` is a time from \"10s\" to \"1d\": \"30s\", \"5m\" or \"2h\"";
    let text = every.as_str().ok_or_else(|| anyhow!("{how}"))?.trim();
    let digits = text.trim_end_matches(|c: char| !c.is_ascii_digit());
    let unit = match text[digits.len()..].trim() {
        "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => DAY,
        _ => bail!("{how}"),
    };
    let seconds = digits.parse::<u64>().ok().and_then(|n| n.checked_mul(unit));
    match seconds {
        Some(seconds @ 10..=DAY) => Ok(Duration::from_secs(seconds)),
        _ => bail!("{how}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrong(text: &str) -> String {
        Panel::parse(text, Kind::Panel).unwrap_err().to_string()
    }

    #[test]
    fn it_says_what_to_start_and_how_often() {
        let panel = Panel::parse(EXAMPLE, Kind::Panel).unwrap();
        assert_eq!(panel.run, ["python3", "panel.py"]);
        assert_eq!(panel.every, Some(Duration::from_secs(60)));
        let panel = Panel::parse("run = ['C:\\My panels\\go.exe']", Kind::Panel).unwrap();
        assert_eq!(
            (panel.run[0].as_str(), panel.every),
            ("C:\\My panels\\go.exe", None)
        );
        for (every, seconds) in [("10s", 10), ("90 s", 90), ("2h", 7_200), ("1d", 86_400)] {
            let panel =
                Panel::parse(&format!("run = ['x']\nevery = '{every}'"), Kind::Panel).unwrap();
            assert_eq!(panel.every, Some(Duration::from_secs(seconds)), "{every}");
        }
    }

    #[test]
    fn whats_wrong_is_said_with_how_its_meant() {
        assert!(wrong("").contains("what to start"));
        let line = wrong("run = \"python3 panel.py\"");
        assert!(line.contains(r#"run = ["python3", "panel.py"]"#), "{line}");
        for run in ["[]", "3", "[1]", "['']"] {
            assert!(
                wrong(&format!("run = {run}")).contains("is a list"),
                "{run}"
            );
        }
        for every in [
            "'9s'",
            "'2d'",
            "'1'",
            "'m'",
            "''",
            "60",
            "'é'",
            "'99999999999999999999d'",
        ] {
            let said = wrong(&format!("run = ['x']\nevery = {every}"));
            assert!(said.contains("from \"10s\" to \"1d\""), "{every}: {said}");
        }
        assert!(wrong("run = ['x']\nstays = true").contains(GAME_EXAMPLE));
        assert!(wrong("run = ['x']\nevry = '1m'").contains("`evry` isn't known"));
        assert!(wrong("run = [").contains("line 1"));
    }

    #[test]
    fn a_game_beside_it_has_a_program_of_its_own() {
        let both = format!("{EXAMPLE}\n\n{GAME_EXAMPLE}");
        let panel = Panel::parse(&both, Kind::Panel).unwrap();
        assert_eq!(panel.run, ["python3", "panel.py"]);
        assert_eq!(panel.game.unwrap(), ["python3", "game.py"]);
        assert_eq!(Panel::parse(EXAMPLE, Kind::Panel).unwrap().game, None);
        for part in ["game = 'x'", "[game]", "[game]\nrun = ['x']\nevery = '1m'"] {
            let said = wrong(&format!("run = ['x']\n{part}"));
            assert!(said.contains(GAME_EXAMPLE), "{part}: {said}");
        }
        let list = Panel::parse("run = ['x']\n[game]\nrun = 'x y'", Kind::Panel).unwrap_err();
        assert!(format!("{list:#}").contains(r#"In `[game]`: `run` is a list"#));
        let bot = Panel::parse(&format!("run = ['x']\n{GAME_EXAMPLE}"), Kind::Bot).unwrap_err();
        assert!(bot.to_string().contains("not with a bot"), "{bot}");
    }

    #[test]
    fn a_bots_file_makes_it_a_bot() {
        let folder = tempfile::tempdir().unwrap();
        let write = |file: &str, text: &str| std::fs::write(folder.path().join(file), text);
        write(BOT_FILE, "run = ['python3', 'bot.py']").unwrap();
        let bot = Panel::in_folder(folder.path()).unwrap();
        assert_eq!((bot.kind, bot.every), (Kind::Bot, None));
        write(FILE, EXAMPLE).unwrap();
        let both = Panel::in_folder(folder.path()).unwrap_err().to_string();
        assert!(both.contains("give each its own"), "{both}");
        std::fs::remove_file(folder.path().join(FILE)).unwrap();
        write(BOT_FILE, EXAMPLE).unwrap();
        let often = format!("{:#}", Panel::in_folder(folder.path()).unwrap_err());
        assert!(often.contains("leave out `every`"), "{often}");
        let empty = Panel::parse("", Kind::Bot).unwrap_err().to_string();
        assert!(empty.contains("bot.py") && !empty.contains("every"));
    }

    #[test]
    fn a_folder_without_one_says_how_to_make_one() {
        let folder = tempfile::tempdir().unwrap();
        let said = Panel::in_folder(folder.path()).unwrap_err().to_string();
        assert!(said.contains("Your program isn't in") && said.contains("run = ["));
        assert!(said.contains("drag that folder"), "{said}");
        std::fs::write(folder.path().join("bot.toml.txt"), BOT_EXAMPLE).unwrap();
        let said = Panel::in_folder(folder.path()).unwrap_err().to_string();
        assert!(said.contains("called bot.toml.txt"), "{said}");
    }

    /// It may be somebody else's folder, and it's read as soon as it's picked.
    #[test]
    fn only_a_plain_file_of_a_sane_size_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(BOT_FILE);
        let why = || format!("{:#}", Panel::in_folder(folder.path()).unwrap_err());
        std::fs::write(&file, "#".repeat(65_000) + "\nrun = ['x']").unwrap();
        assert_eq!(Panel::in_folder(folder.path()).unwrap().run, ["x"]);
        std::fs::write(&file, "#".repeat(65_537)).unwrap();
        assert!(why().contains("longer than 64 KB"), "{}", why());
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(why().contains("plain file"), "{}", why());
        #[cfg(unix)]
        {
            std::fs::remove_dir(&file).unwrap();
            // Nobody writes to it, so reading it would never end.
            let pipe = std::process::Command::new("mkfifo").arg(&file).status();
            assert!(pipe.unwrap().success());
            assert!(why().contains("plain file"), "{}", why());
        }
    }
}
