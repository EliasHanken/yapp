//! A bot that keeps a machine on a panel: it looks, says in the chat when something goes
//! wrong and when it's well again, and has done what an admin presses. What the panel looks
//! like, and how to read the logs, is the bot's own ([`About`]).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use time::OffsetDateTime;
use tokio::sync::Notify;
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};
use yapp_bot::types::{ErrorCode, UserId};
use yapp_bot::{Bot, Client, Interaction, Message, Panel, PanelPage};

use crate::action::{Action, Answer, BUTTON};
use crate::log::Log;
use crate::settings::Settings;
use crate::state::{Doing, Id, Numbers, State, What};
use crate::watch::{News, Sign, Takes, Watch};
use crate::{Machine, chat};

/// Where the bot keeps what went wrong, in its storage.
const KEPT: &str = "watch";
/// How often the page is drawn again when nothing happens, for its numbers.
const NUMBERS: Duration = Duration::from_secs(10);
/// A page older than this no longer says how the machine is, and the app shows it as quiet.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// How often to ask who the admins are: someone may have joined.
const WHO: Duration = Duration::from_secs(10 * 60);
/// How far back to read a log for why something went wrong.
const LINES: u16 = 200;
/// A log on the page is read again this often at most. The server takes 20 new pages a minute,
/// and what somebody presses needs some of them.
const FOLLOWS: Duration = Duration::from_secs(5);
/// What was used over time is asked for again this often at most: a step of it is longer.
const DRAWS: Duration = Duration::from_secs(60);
/// As many numbers as a chart holds.
const POINTS: u8 = 120;
/// An app may write only so often in a channel, and its page is written there too: wait so long,
/// and so many times.
const WRITE_AGAIN: Duration = Duration::from_millis(1_200);
const WRITE_TRIES: u32 = 5;

/// Whose numbers over time the page draws ([`View::used`]), and over how many minutes: 240 for
/// an evening, 1440 for a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Past {
    Nothing,
    /// What each program the bot is about used.
    Programs(u16),
    /// What the whole machine used, its disk too.
    Machine(u16),
}

/// What something used over time, as the machine said a moment ago.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Used {
    /// The program, or `None` for the whole machine.
    pub by: Option<Id>,
    pub numbers: Numbers,
}

/// What's this bot's own.
#[derive(Clone, Copy)]
pub struct About {
    /// The panel's id in the manifest.
    pub panel: &'static str,
    /// What to look for in a log, the likeliest first.
    pub signs: &'static [Sign],
    /// How many of the newest lines of each program's logs the page shows ([`View::logs`]):
    /// 0 for a page without logs.
    pub log_lines: u16,
    pub past: Past,
    pub page: fn(&View) -> PanelPage,
}

/// Everything there is to show.
#[derive(Debug, Clone)]
pub struct View {
    pub settings: Settings,
    /// `None` when the machine can't be asked, so nobody knows.
    pub state: Option<State>,
    pub watch: Watch<UserId>,
    /// Those of [`Settings::admins`] who are here.
    pub admins: Vec<UserId>,
    /// The end of each log the page shows ([`About::log_lines`]), as it was a moment ago.
    pub logs: Vec<Log>,
    /// What was used over time ([`About::past`]).
    pub used: Vec<Used>,
}

struct Keeper {
    client: Client,
    machine: Machine,
    about: About,
    now: Mutex<View>,
    /// When the logs for the page were read last.
    logs_read: Mutex<Option<Instant>>,
    /// When the machine was last asked what was used over time.
    used_asked: Mutex<Option<Instant>>,
    /// Something was begun: look again right away.
    begun: Notify,
}

impl View {
    /// The end of the log `id`, if the page shows it and it could be read.
    pub fn log(&self, id: &Id) -> Option<&Log> {
        self.logs.iter().find(|log| log.id == *id)
    }

    /// What `program` used over time, or the whole machine for `None`, if the page draws it
    /// and the machine could say.
    pub fn used(&self, program: Option<&Id>) -> Option<&Numbers> {
        let used = self.used.iter().find(|used| used.by.as_ref() == program);
        used.map(|used| &used.numbers)
    }

    /// Somebody had this begun.
    fn began(&mut self, program: &Id, who: UserId, doing: &Doing) {
        self.watch.did(program, who, doing);
        // The page is drawn again before the machine has been asked again.
        let programs = self.state.iter_mut().flat_map(|state| &mut state.programs);
        for its in programs.filter(|its| its.id == *program) {
            its.doing = Some(doing.clone());
        }
    }
}

/// The bot on `client`.
pub async fn bot(client: Client, settings: Settings, about: About) -> Result<Bot> {
    let watch = client.stored(KEPT).await?.unwrap_or_default();
    let keeper = Arc::new(Keeper {
        machine: Machine::new(&settings.command)?,
        client: client.clone(),
        about,
        now: Mutex::new(View {
            settings,
            state: None,
            watch,
            admins: Vec::new(),
            logs: Vec::new(),
            used: Vec::new(),
        }),
        logs_read: Mutex::new(None),
        used_asked: Mutex::new(None),
        begun: Notify::new(),
    });
    keeper.find_admins().await?;
    let drawn = keeper.clone();
    let panel = Panel::new(about.panel, move |_, _| {
        let view = drawn.now().clone();
        async move { Ok((about.page)(&view).fresh_for(FRESH)) }
    })
    .every(NUMBERS);
    // Before the first page, or it would say that nobody knows.
    keeper.look(&panel).await;
    tokio::spawn(keeper.clone().keep(panel.clone()));
    let bot = Bot::new(client).panel(&panel);
    let (taken, taken_on) = (keeper.clone(), panel.clone());
    let takes = move |interaction| {
        let (keeper, panel) = (taken.clone(), taken_on.clone());
        async move { keeper.take(interaction, &panel).await }
    };
    let pressed = move |interaction| {
        let (keeper, panel) = (keeper.clone(), panel.clone());
        async move { keeper.press(interaction, &panel).await }
    };
    Ok(bot.button(BUTTON, pressed).button(chat::ON_IT, takes))
}

impl Keeper {
    fn now(&self) -> MutexGuard<'_, View> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn keep(self: Arc<Self>, panel: Panel) {
        let every = Duration::from_secs(self.now().settings.every.into());
        let mut turns = interval(every);
        turns.set_missed_tick_behavior(MissedTickBehavior::Delay);
        turns.tick().await;
        let mut asked = Instant::now();
        loop {
            // Whichever comes first.
            let _ = timeout(every, self.begun.notified()).await;
            self.look(&panel).await;
            if asked.elapsed() > WHO {
                asked = Instant::now();
                if let Err(e) = self.find_admins().await {
                    tracing::warn!("couldn't ask who's here: {e}");
                }
            }
        }
    }

    /// See how everything is, and say what's new.
    async fn look(&self, panel: &Panel) {
        let state = self.machine.state().await;
        if let Err(e) = &state {
            tracing::warn!("no answer from the machine: {e:#}");
        }
        let (news, puzzles, mut changed) = {
            let mut now = self.now();
            let View {
                settings,
                state: before,
                watch,
                ..
            } = &mut *now;
            let state = state.ok();
            let news = (state.as_ref())
                .map(|state| watch.look(state, &settings.programs))
                .unwrap_or_default();
            let puzzles = (state.as_ref())
                .map(|state| watch.puzzles(state.at))
                .unwrap_or_default();
            let changed = differ(before.as_ref(), state.as_ref());
            *before = state;
            (news, puzzles, changed)
        };
        let mut explained = false;
        for id in &puzzles {
            if self.explain(id).await {
                explained = true;
                // What the chat was told already didn't say why. What's new is said below.
                self.say_again(id).await;
            }
        }
        changed |= explained;
        // With what's new, so that the page that says it's down ends with why.
        if self.about.log_lines > 0 && due(&self.logs_read, FOLLOWS, changed) {
            let logs = self.logs().await;
            let mut now = self.now();
            changed |= now.logs != logs;
            now.logs = logs;
        }
        // A chart that ends before something stopped would hide what it's there to show.
        if self.about.past != Past::Nothing && due(&self.used_asked, DRAWS, changed) {
            let used = self.used().await;
            let mut now = self.now();
            changed |= now.used != used;
            now.used = used;
        }
        if explained || !news.is_empty() {
            // First, so that after a restart it isn't news again.
            self.remember().await;
        }
        if changed {
            panel.changed_everywhere();
        }
        for new in &news {
            self.say(new).await;
        }
    }

    /// The end of each log of the programs this is about, for the page. One that can't be read
    /// now stays as it was.
    ///
    /// THE LIVE LINES GO HERE. Once YAPP can follow lines while somebody looks, the page's
    /// sheets say that they're live, [`Machine::follow`] feeds them, and this goes.
    async fn logs(&self) -> Vec<Log> {
        let ids: Vec<Id> = {
            let now = self.now();
            let programs = now.settings.programs.iter();
            let programs = programs.filter_map(|id| now.state.as_ref()?.program(id));
            programs.flat_map(|program| program.logs.clone()).collect()
        };
        let mut logs = Vec::with_capacity(ids.len());
        for id in ids {
            match self.machine.log(&id, self.about.log_lines).await {
                Ok(lines) => logs.push(Log { id, lines }),
                Err(e) => {
                    tracing::warn!(log = %id, "couldn't read it for the page: {e:#}");
                    logs.extend(self.now().log(&id).cloned());
                }
            }
        }
        logs
    }

    /// What the page draws over time. What the machine can't say now stays as it was.
    async fn used(&self) -> Vec<Used> {
        let (programs, minutes) = match self.about.past {
            Past::Nothing => return Vec::new(),
            Past::Machine(minutes) => (vec![None], minutes),
            Past::Programs(minutes) => {
                let programs = self.now().settings.programs.clone();
                (programs.into_iter().map(Some).collect(), minutes)
            }
        };
        let mut all = Vec::with_capacity(programs.len());
        for by in programs {
            let numbers = match &by {
                Some(program) => self.machine.numbers(program, minutes, POINTS).await,
                None => self.machine.all_numbers(minutes, POINTS).await,
            };
            match numbers {
                Ok(numbers) => all.push(Used { by, numbers }),
                Err(e) => {
                    tracing::warn!("couldn't ask what was used: {e:#}");
                    let before = self.now().used.iter().find(|used| used.by == by).cloned();
                    all.extend(before);
                }
            }
        }
        all
    }

    /// Whether its log says why it went wrong.
    async fn explain(&self, program: &Id) -> bool {
        match self.machine.log(program, LINES).await {
            Ok(log) => self.now().watch.explain(program, &log, self.about.signs),
            Err(e) => {
                tracing::warn!(%program, "couldn't read its log: {e:#}");
                false
            }
        }
    }

    async fn remember(&self) {
        let watch = self.now().watch.clone();
        if let Err(e) = self.client.store(KEPT, &watch).await {
            tracing::warn!("couldn't keep what happened: {e}");
        }
    }

    /// Say it wherever the panel is.
    async fn say(&self, news: &News) {
        let Some(message) = self.in_words(news) else {
            return;
        };
        if let News::Well(id) = news {
            // Nobody has to be on it any more.
            self.say_again(id).await;
        }
        let mut said = Vec::new();
        let places = match self.client.panels().await {
            Ok(places) => places.into_iter(),
            Err(e) => return tracing::warn!("news nobody heard, but it's on the panel: {e}"),
        };
        for place in places.filter(|place| place.panel_id == self.about.panel) {
            let channel = place.channel_id;
            let mut tries = 0;
            let posted = loop {
                let posted = self.client.post(channel, message.clone()).await;
                if !too_soon(posted.as_ref().err(), &mut tries).await {
                    break posted;
                }
            };
            match posted {
                Ok(posted) => said.push((channel, posted.id)),
                Err(e) => {
                    tracing::warn!(%channel, "news nobody heard, but it's on the panel: {e}");
                }
            }
        }
        if let News::Wrong(id) = news {
            let taken = {
                let mut now = self.now();
                now.watch.told(id, said);
                now.watch.trouble(id).is_some_and(|t| t.on_it.is_some())
            };
            self.remember().await;
            if taken {
                // Somebody was quicker than this could write down where the button is.
                self.say_again(id).await;
            }
        }
    }

    fn in_words(&self, news: &News) -> Option<Message> {
        let now = self.now();
        let (News::Wrong(id) | News::Well(id)) = news;
        let name = &now.state.as_ref()?.program(id)?.name;
        let trouble = now.watch.trouble(id)?;
        Some(match news {
            News::Wrong(_) => chat::wrong(id, name, trouble, &now.settings.admins),
            News::Well(_) => chat::well(name, trouble),
        })
    }

    /// Change what the chat was told of `program`'s trouble to how it is now, in its place.
    async fn say_again(&self, program: &Id) {
        let said = self.now().watch.trouble(program).map(|t| t.said.clone());
        for (channel, id) in said.into_iter().flatten() {
            let mut tries = 0;
            let changed = loop {
                // As it is now, also if this had to wait.
                let Some(message) = self.in_words(&News::Wrong(program.clone())) else {
                    return;
                };
                let changed = self.client.edit(channel, id, message).await;
                if !too_soon(changed.as_ref().err(), &mut tries).await {
                    break changed;
                }
            };
            if let Err(e) = changed {
                tracing::warn!(%channel, "the chat still says how it was: {e}");
            }
        }
    }

    /// "I'm on it": it changes nothing on the machine, so anyone who reads it may say so.
    async fn take(&self, pressed: Interaction, panel: &Panel) -> yapp_bot::Result<()> {
        let (who, at) = (pressed.user().id, OffsetDateTime::now_utc());
        let takes = match pressed.custom_data().parse::<Id>() {
            Ok(program) => {
                let mut now = self.now();
                // A message may be about something from before. If it isn't known yet where this
                // was said, it was said just now.
                let still = now.watch.trouble(&program).is_some_and(|trouble| {
                    let on = |(_, id): &(_, _)| Some(*id) == pressed.message_id();
                    trouble.said.is_empty() || trouble.said.iter().any(on)
                });
                match still {
                    true => now.watch.takes(&program, who, at),
                    false => Takes::Over,
                }
            }
            Err(_) => Takes::Over,
        };
        match takes {
            Takes::Yours => {
                self.remember().await;
                if let Ok(program) = pressed.custom_data().parse() {
                    self.say_again(&program).await;
                }
                panel.changed_everywhere();
                pressed.ack().await
            }
            Takes::Theirs(_) => {
                let quicker =
                    "Somebody was quicker: the message says who. Two can look, of course.";
                pressed.reply_private(quicker).await
            }
            Takes::Over => {
                let over = "That's over already. Thank you all the same!";
                pressed.reply_private(over).await
            }
        }
    }

    async fn find_admins(&self) -> yapp_bot::Result<()> {
        let members = self.client.members().await?;
        let mut now = self.now();
        let named = now.settings.admins.iter();
        let here = named.filter_map(|name| members.iter().find(|m| m.username == *name));
        now.admins = here.map(|member| member.id).collect();
        Ok(())
    }

    async fn press(&self, pressed: Interaction, panel: &Panel) -> yapp_bot::Result<()> {
        let action = Action::of_button(pressed.custom_data());
        let of_ours = |action: &Action| self.now().settings.programs.contains(action.program());
        let Some(action) = action.filter(of_ours) else {
            return pressed.reply_private("I don't know that button.").await;
        };
        // Everyone in the channel sees the button, so it's here that it's decided. A bot isn't
        // told who is an admin: the settings name them, and the server says who pressed.
        let may = (self.now().settings.admins).contains(&pressed.user().username);
        if !may {
            let no = "Only the people named on the page can press this.";
            return pressed.reply_private(no).await;
        }
        // THE ASK GOES HERE. Once YAPP can ask a second person for a yes, `action` is what to
        // ask it for, and what follows is what a yes does.
        match self.machine.act(&action).await {
            Ok(Answer::Began(doing)) => {
                let who = pressed.user().id;
                self.now().began(action.program(), who, &doing);
                self.remember().await;
                self.begun.notify_one();
                panel.changed_everywhere();
                pressed.ack().await
            }
            Ok(Answer::Busy(doing)) => pressed.reply_private(already(&doing)).await,
            Ok(Answer::No(why)) => pressed.reply_private(why).await,
            Err(e) => {
                tracing::warn!("{action:?}: {e:#}");
                let unsure = "The machine didn't answer, so I don't know if it began. Look at \
                              the page before you press it again.";
                pressed.reply_private(unsure).await
            }
        }
    }
}

/// Whether to do now what's done every `every` at most: there's something new to show with
/// it, or it was done long enough ago.
fn due(done: &Mutex<Option<Instant>>, every: Duration, news: bool) -> bool {
    let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
    let due = news || done.is_none_or(|done| done.elapsed() >= every);
    if due {
        *done = Some(Instant::now());
    }
    due
}

/// Whether there's something to see besides numbers.
fn differ(one: Option<&State>, other: Option<&State>) -> bool {
    type How<'a> = (crate::state::Condition, Option<&'a Doing>, Option<&'a str>);
    let how = |state: &State| -> Vec<_> {
        let programs = state.programs.iter();
        programs
            .map(|p| -> How<'_> { (p.state, p.doing.as_ref(), p.version.as_deref()) })
            .map(|(state, doing, version)| (state, doing.cloned(), version.map(str::to_owned)))
            .collect()
    };
    one.map(how) != other.map(how)
}

/// For whoever pressed second.
fn already(doing: &Doing) -> String {
    let to = doing.to.as_deref().unwrap_or("the other one");
    match doing.what {
        What::Restart => "It's being restarted already.".to_owned(),
        What::Backup => "It's being backed up already.".to_owned(),
        What::Memory => format!("It's getting {to} GB already."),
        What::Deploy => format!("Version {to} is on its way already."),
        What::Back => format!("It's going back to {to} already."),
        What::Unknown => "Something is being done with it already.".to_owned(),
    }
}

/// Whether something wasn't written because it came too soon after something else. Then this
/// waited, and it's worth another try.
async fn too_soon(why: Option<&yapp_bot::Error>, tries: &mut u32) -> bool {
    *tries += 1;
    let again = *tries < WRITE_TRIES && why.is_some_and(|e| e.is(ErrorCode::RateLimited));
    if again {
        tokio::time::sleep(WRITE_AGAIN).await;
    }
    again
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use serde_json::json;

    use super::*;

    #[test]
    fn the_page_after_a_press_knows_that_it_began() {
        let state = json!({"name": "box", "at": "2026-12-25T12:00:00Z", "cpu": 1, "memory_mb": 1,
            "memory_most_mb": 2, "disk": {"used_mb": 1, "size_mb": 2},
            "programs": [{"id": "game", "name": "Game", "kind": "game", "state": "stopped",
                "cpu": 1, "memory_mb": 1, "memory_most_mb": 2}]});
        let settings = r#"name = "Box"
            command = ["true"]
            every = 3
            programs = ["game"]
            admins = ["ada"]"#;
        let mut view = View {
            settings: Settings::from_toml(settings).unwrap(),
            state: Some(serde_json::from_value(state).unwrap()),
            watch: Watch::default(),
            admins: Vec::new(),
            logs: Vec::new(),
            used: Vec::new(),
        };
        let game: Id = "game".parse().unwrap();
        let doing = json!({"what": "restart", "since": "2026-12-25T12:00:01Z"});
        let doing: Doing = serde_json::from_value(doing).unwrap();
        view.began(&game, UserId::new(), &doing);
        assert!(view.state.unwrap().program(&game).unwrap().underway());
    }
}
