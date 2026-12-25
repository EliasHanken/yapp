//! The made-up people of the showcase go about their day while somebody has the app open:
//! every half minute or so one of them says something, answers, reacts or presses a button on
//! a panel. In the same order every time, silently, and each line once.
//!
//! What they do on the panels leaves the best part to whoever is looking: the crew takes the
//! other stations once somebody took one, and a red build waits a while for a volunteer.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, ensure};
use reqwest::Method;
use serde::Deserialize;
use yapp_domain::{ChannelId, InstallationId, MessageId, UserId};
use yapp_protocol::apps::InstallationDto;
use yapp_protocol::http::{MessageDto, PostMessageRequest};
use yapp_protocol::interactions::InteractRequest;
use yapp_protocol::panels::{PanelAnswer, PanelRow, PanelsResponse};
use yapp_protocol::widgets::WidgetNode;

use crate::api::{Api, Session};
use crate::bots::installation;
use crate::online::Online;
use crate::seed::{channel_named, community, password, words};
use crate::story::{STORIES, Story};

const SMALL_TALK: &str = include_str!("../stories/small-talk.toml");
/// How often to look at the panels, and whether the app is open.
const BEAT: Duration = Duration::from_secs(5);
/// Between two things somebody says or does in the chat: from so many beats to so many.
const QUIET_BEATS: (usize, usize) = (4, 9);
/// How often somebody else comes by, in beats: every five minutes.
const NEXT_BEATS: usize = 60;
const A_DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SmallTalk {
    scenes: Vec<Scene>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    story: String,
    #[serde(rename = "in")]
    channel: String,
    by: String,
    text: String,
    answers: Vec<Answer>,
    /// Who reacts to the first line, with what.
    #[serde(default)]
    react: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    by: String,
    text: String,
}

/// One thing somebody does in the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does<'a> {
    Says(&'a str),
    /// To the scene's first line.
    Reacts(&'a str),
}

impl Scene {
    /// Who does what, in order.
    fn steps(&self) -> Vec<(&str, Does<'_>)> {
        let first = (self.by.as_str(), Does::Says(&self.text));
        let reactions = self.react.iter();
        let reactions = reactions.map(|(who, emoji)| (who.as_str(), Does::Reacts(emoji)));
        let answers = self.answers.iter();
        let answers = answers.map(|a| (a.by.as_str(), Does::Says(&a.text)));
        std::iter::once(first)
            .chain(reactions)
            .chain(answers)
            .collect()
    }
}

/// The small talk, checked: everyone's in the place and can read the channel.
fn small_talk() -> Result<Vec<Scene>> {
    let talk: SmallTalk = toml::from_str(SMALL_TALK).context("small-talk.toml")?;
    for scene in &talk.scenes {
        let story = Story::called(&scene.story)?;
        let channel = story.channel(&scene.channel);
        let channel = channel.with_context(|| format!("no channel #{}", scene.channel))?;
        for (who, _) in scene.steps() {
            let there = story.people.iter().any(|p| p.name == who);
            let reads = there && story.reads(who, channel);
            ensure!(reads, "{who} can't read #{}", scene.channel);
            ensure!(who != story.owner().name, "{who} is whoever is looking");
        }
    }
    Ok(talk.scenes)
}

/// What a panel shows, for deciding what to press on it.
struct Seen {
    rows: Vec<PanelRow>,
    /// The people who live here, and never whoever is looking.
    crew: Vec<UserId>,
    /// How long it has looked like this.
    since: Duration,
}

/// The button to press, on which row, and by whom of the crew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Press<'a> {
    button: &'a str,
    row: &'a str,
    by: usize,
}

/// A panel some of them use.
struct Habit {
    story: &'static str,
    app: &'static str,
    channel: &'static str,
    people: &'static [&'static str],
    next: fn(&Seen) -> Option<Press<'_>>,
}

const HABITS: [Habit; 4] = [
    Habit {
        story: "dev",
        app: "dev.yapp.mission-control",
        channel: "launch-pad",
        people: &["emeka", "linnea", "saoirse", "juno"],
        next: say_go,
    },
    Habit {
        story: "dev",
        app: "dev.yapp.workshop",
        channel: "workshop",
        people: &["hana"],
        next: |seen| after(seen, 1_200, "print"),
    },
    Habit {
        story: "dev",
        app: "dev.yapp.build-line",
        channel: "builds",
        people: &["teo"],
        next: |seen| after(seen, 120, "take").or_else(|| after(seen, 15, "push")),
    },
    Habit {
        story: "workplace",
        app: "dev.yapp.front-desk",
        channel: "front-desk",
        people: &["noor", "odette"],
        next: help_out,
    },
];

/// Once somebody who isn't crew has a station, the crew takes the free ones, one a beat.
fn say_go(seen: &Seen) -> Option<Press<'_>> {
    let taken = |row: &&PanelRow| row.person.is_some_and(|who| !seen.crew.contains(&who));
    let asked = seen.rows.iter();
    let asked = asked.filter(|r| matches!(button(r), Some("go" | "no-go")));
    asked.clone().find(taken)?;
    let free = asked.clone().find(|r| r.person.is_none())?;
    let busy: Vec<UserId> = asked.filter_map(|r| r.person).collect();
    let by = seen.crew.iter().position(|who| !busy.contains(who))?;
    Some(Press {
        button: "go",
        row: &free.id,
        by,
    })
}

/// `button`, once nobody else pressed it for so many seconds.
fn after<'a>(seen: &'a Seen, seconds: u64, name: &'a str) -> Option<Press<'a>> {
    let row = seen.rows.iter().find(|r| button(r) == Some(name))?;
    (seen.since >= Duration::from_secs(seconds)).then_some(Press {
        button: name,
        row: &row.id,
        by: 0,
    })
}

/// Finish what one of them has, or take the oldest when nobody else does. One stays for
/// whoever is looking.
fn help_out(seen: &Seen) -> Option<Press<'_>> {
    if seen.since < Duration::from_secs(150) {
        return None;
    }
    let with = |name| {
        let rows = seen.rows.iter();
        rows.filter(move |r| button(r) == Some(name))
    };
    let mut mine = with("done").filter_map(|r| {
        let by = seen.crew.iter().position(|who| r.person == Some(*who))?;
        Some(Press {
            button: "done",
            row: &r.id,
            by,
        })
    });
    mine.next().or_else(|| {
        let waiting = with("take").count();
        let oldest = with("take").next().filter(|_| waiting > 1)?;
        Some(Press {
            button: "take",
            row: &oldest.id,
            by: waiting % seen.crew.len(),
        })
    })
}

fn button(row: &PanelRow) -> Option<&str> {
    row.button.as_ref().map(|b| b.custom_id.as_str())
}

/// A panel as it was the last time.
struct Watched {
    habit: &'static Habit,
    /// Those who use it, signed in.
    people: Vec<Session>,
    channel: ChannelId,
    installed: InstallationId,
    panel: String,
    rows: Vec<PanelRow>,
    changed: Instant,
}

/// Everybody who does something, signed in once.
struct People {
    api: Api,
    signed_in: HashMap<String, Session>,
}

impl People {
    async fn get(&mut self, name: &str) -> Result<&Session> {
        if !self.signed_in.contains_key(name) {
            let session = self.api.login(name, &password(name)).await?;
            self.signed_in.insert(name.to_owned(), session);
        }
        Ok(&self.signed_in[name])
    }

    /// Whoever should be online is, and nobody else.
    async fn show(&mut self, online: &mut Online) -> Result<()> {
        online.leave();
        for name in online.missing() {
            let who = self.get(&name).await?.clone();
            online.connect(name, &who)?;
        }
        Ok(())
    }
}

/// Live in the places on `server`, until stopped, for as long as an app of `dir` is open, or
/// `always`. Which lines were said is kept in `dir`.
pub async fn live(server: &str, dir: &Path, always: bool) -> Result<()> {
    loop {
        a_day(server, dir, always).await?;
    }
}

/// [`live`] until everyone's sign-in is a day old: it lasts a week, and this may run longer.
async fn a_day(server: &str, dir: &Path, always: bool) -> Result<()> {
    let began = SystemTime::now();
    let mut people = People {
        api: Api::new(server)?,
        signed_in: HashMap::new(),
    };
    let scenes = small_talk()?;
    let steps: Vec<(usize, &str, Does<'_>)> = (scenes.iter().enumerate())
        .flat_map(|(scene, s)| {
            s.steps()
                .into_iter()
                .map(move |(who, does)| (scene, who, does))
        })
        .collect();
    let kept = dir.join("small-talk.said");
    let mut said: usize = std::fs::read_to_string(&kept)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0);
    let mut first_lines: HashMap<usize, MessageId> = HashMap::new();
    let mut watched = Vec::new();
    for habit in &HABITS {
        match watch(&mut people, habit).await {
            Ok(panel) => watched.push(panel),
            // A bot that isn't there: the others are.
            Err(e) => println!("people: nobody uses {}: {e:#}", habit.app),
        }
    }

    let stories: Vec<Story> = (STORIES.iter())
        .map(|(name, _)| Story::called(name))
        .collect::<Result<_>>()?;
    let mut online = Online::new(&stories);

    let mut quiet = pause(said);
    for beat in 1.. {
        tokio::time::sleep(BEAT).await;
        // Not by an Instant, which may stand still while the computer sleeps.
        if began.elapsed().is_ok_and(|gone| gone > A_DAY) {
            break;
        }
        if !always && !somebody_looks(dir) {
            online.everyone_leaves();
            continue;
        }
        if beat % NEXT_BEATS == 0 {
            online.comes_by(beat / NEXT_BEATS);
        }
        for panel in &mut watched {
            match panel.look().await {
                Ok(pressed) => pressed.iter().for_each(|who| online.comes(who)),
                Err(e) => println!("people: {}: {e:#}", panel.habit.app),
            }
        }
        quiet = quiet.saturating_sub(1);
        let next = steps.get(said).filter(|_| quiet == 0);
        if let Some((_, who, _)) = next {
            online.comes(who);
        }
        if let Err(e) = people.show(&mut online).await {
            println!("people: {e:#}");
        }
        let Some((scene, who, does)) = next else {
            continue;
        };
        let story = &scenes[*scene];
        match step(&mut people, story, who, *does, first_lines.get(scene)).await {
            Ok(Some(id)) => {
                first_lines.entry(*scene).or_insert(id);
            }
            Ok(None) => {}
            Err(e) => println!("people: {who}: {e:#}"),
        }
        said += 1;
        quiet = pause(said);
        std::fs::write(&kept, said.to_string())?;
    }
    online.everyone_leaves();
    Ok(())
}

/// How many beats pass before thing number `n`: uneven, and the same every time.
fn pause(n: usize) -> usize {
    let (least, most) = QUIET_BEATS;
    least + n * 7 % (most - least + 1)
}

/// Whether an app that showcase.sh opened is still open.
fn somebody_looks(dir: &Path) -> bool {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let pids = files.map(|f| f.path()).filter(|path| is_an_apps(path));
    let mut pids = pids.filter_map(|path| std::fs::read_to_string(path).ok());
    pids.any(|started| {
        // Its number, and on the next line the command it was started with.
        let pid = started.lines().next().unwrap_or_default();
        let ps = Command::new("ps")
            .args(["-ww", "-o", "command=", "-p", pid])
            .output();
        ps.is_ok_and(|ps| String::from_utf8_lossy(&ps.stdout).contains("yapp-gpui"))
    })
}

fn is_an_apps(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| name.starts_with("app-") && name.ends_with(".pid"))
}

/// Do one thing in the chat. Answers what was said.
async fn step(
    people: &mut People,
    scene: &Scene,
    who: &str,
    does: Does<'_>,
    first: Option<&MessageId>,
) -> Result<Option<MessageId>> {
    let story = Story::called(&scene.story)?;
    let me = people.get(who).await?;
    let channel = channel_named(me, &story, &scene.channel).await?.to_string();
    let messages = ["v1", "channels", &channel, "messages"];
    match (does, first) {
        (Does::Says(text), _) => {
            let req = PostMessageRequest {
                silent: true,
                ..words(text)
            };
            let sent: MessageDto = me.post(&messages, &req).await?;
            Ok(Some(sent.id))
        }
        (Does::Reacts(emoji), Some(first)) => {
            let first = first.to_string();
            me.set(&[&messages[..], &[&first, "reactions", emoji]].concat())
                .await?;
            Ok(None)
        }
        // The first line was said before a restart.
        (Does::Reacts(_), None) => Ok(None),
    }
}

async fn watch(people: &mut People, habit: &'static Habit) -> Result<Watched> {
    let story = STORIES.iter().find(|(name, _)| *name == habit.story);
    let story = Story::called(story.context("no such story")?.0)?;
    let owner = people.get(&story.owner().name).await?.clone();
    let community = community(&owner, &story).await?;
    let community = community.context("the place isn't there")?.id.to_string();
    let installed: InstallationDto = installation(&owner, &community, habit.app).await?;
    let channel = channel_named(&owner, &story, habit.channel).await?;
    let path = ["v1", "channels", &channel.to_string(), "panels"];
    let there: PanelsResponse = owner.get(&path).await?;
    let mut panels = there.panels.into_iter();
    let panel = panels.find(|p| p.installation_id == installed.id);
    let mut crew = Vec::new();
    for name in habit.people {
        crew.push(people.get(name).await?.clone());
    }
    Ok(Watched {
        habit,
        people: crew,
        channel,
        installed: installed.id,
        panel: panel.context("its panel isn't in the channel")?.panel_id,
        rows: Vec::new(),
        changed: Instant::now(),
    })
}

impl Watched {
    /// Look at the panel, and press what there's to press. Answers who did.
    async fn look(&mut self) -> Result<Option<&'static str>> {
        let (channel, app) = (self.channel.to_string(), self.installed.to_string());
        let me = &self.people[0];
        let path = ["v1", "channels", &channel, "panels", &app, &self.panel];
        let PanelAnswer::Page { content, .. } = me.get(&path).await? else {
            return Ok(None);
        };
        let rows: Vec<PanelRow> = (content.into_iter())
            .filter_map(|block| match block {
                WidgetNode::Rows { rows } => Some(rows),
                _ => None,
            })
            .flatten()
            .collect();
        // Only what can be pressed: a clock on the page isn't news.
        let buttons = |rows: &[PanelRow]| -> Vec<_> {
            let all = rows
                .iter()
                .map(|r| (r.id.clone(), r.person, r.button.clone()));
            all.collect()
        };
        if buttons(&rows) != buttons(&self.rows) {
            self.changed = Instant::now();
        }
        self.rows = rows;
        let seen = Seen {
            rows: self.rows.clone(),
            crew: self.people.iter().map(|p| p.user).collect(),
            since: self.changed.elapsed(),
        };
        let Some(press) = (self.habit.next)(&seen) else {
            return Ok(None);
        };
        let ask = InteractRequest::WidgetButton {
            installation_id: self.installed,
            widget_id: self.panel.clone(),
            custom_id: press.button.to_owned(),
            row: Some(press.row.to_owned()),
        };
        let path = ["v1", "channels", &channel, "interactions"];
        let who = &self.people[press.by];
        who.send(Method::POST, &path, Some(&ask)).await?;
        Ok(self.habit.people.get(press.by).copied())
    }
}

#[cfg(test)]
mod tests {
    use yapp_protocol::panels::RowButton;

    use super::*;

    fn row(id: &str, person: Option<UserId>, button: Option<(&str, &str)>) -> PanelRow {
        PanelRow {
            person,
            button: button.map(|(id, label)| RowButton::new(id, label)),
            ..PanelRow::new(id)
        }
    }

    fn seen(crew: &[UserId], seconds: u64, rows: Vec<PanelRow>) -> Seen {
        Seen {
            rows,
            crew: crew.to_vec(),
            since: Duration::from_secs(seconds),
        }
    }

    #[test]
    fn everyone_who_talks_is_there_and_nobody_says_a_thing_twice() {
        let scenes = small_talk().unwrap();
        let mut lines: Vec<&str> = scenes.iter().map(|s| s.text.as_str()).collect();
        let all = lines.len();
        lines.sort_unstable();
        lines.dedup();
        assert_eq!(lines.len(), all);
        for (story, _) in STORIES {
            assert!(scenes.iter().any(|s| s.story == story), "{story} is quiet");
        }
        // Never faster than one thing every 20 seconds, never slower than one in a minute.
        let slow: Vec<u32> = (0..50).map(|n| pause(n) as u32 * 5).collect();
        assert!(slow.iter().all(|s| (20..=60).contains(s)), "{slow:?}");
    }

    #[test]
    fn the_crew_waits_for_somebody_to_take_a_station() {
        let (crew, mira) = ([UserId::new(), UserId::new()], UserId::new());
        let go = Some(("go", "Go"));
        let free = || row("engines", None, go);
        assert_eq!(say_go(&seen(&crew, 999, vec![free()])), None);
        // Those of the crew alone don't start it either.
        let own = row("weather", Some(crew[0]), go);
        assert_eq!(say_go(&seen(&crew, 999, vec![own.clone(), free()])), None);
        let page = seen(&crew, 0, vec![row("guidance", Some(mira), go), own, free()]);
        let press = say_go(&page).unwrap();
        assert_eq!((press.row, press.by), ("engines", 1));
    }

    #[test]
    fn a_red_build_waits_for_a_volunteer_first() {
        let red = || vec![row("now", None, Some(("take", "I'll fix it")))];
        assert_eq!(after(&seen(&[], 119, red()), 120, "take"), None);
        assert!(after(&seen(&[], 120, red()), 120, "take").is_some());
        assert_eq!(after(&seen(&[], 999, red()), 120, "push"), None);
    }

    #[test]
    fn the_front_desk_ends_what_it_has_and_leaves_one_for_you() {
        let (noor, mira) = (UserId::new(), UserId::new());
        let waits = |id: &str| row(id, Some(mira), Some(("take", "I'll take it")));
        let has = |id: &str, who| row(id, Some(who), Some(("done", "Done")));
        assert_eq!(help_out(&seen(&[noor], 999, vec![waits("1")])), None);
        assert_eq!(help_out(&seen(&[noor], 9, vec![has("3", noor)])), None);
        let page = seen(&[noor], 999, vec![waits("1"), waits("2"), has("3", mira)]);
        assert_eq!(help_out(&page).unwrap().row, "1");
        let page = seen(&[noor], 999, vec![waits("1"), waits("2"), has("3", noor)]);
        assert_eq!(help_out(&page).unwrap().row, "3");
    }
}
