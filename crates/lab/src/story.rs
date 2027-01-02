//! A story: who's in a community and what they said, checked before anything is seeded. The
//! lab's is `story.toml`; the showcase has `stories/` too.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use time::macros::format_description;
use time::{Date, Duration, OffsetDateTime, Time, UtcOffset};
use yapp_domain::{
    ChannelMedium, IconShape, Presence, ProfileColour, Role, RoleIcon, Switch, mentioned_names,
};

/// The story as it's shipped.
pub const STORY: &str = include_str!("../story.toml");
/// All of them, by the name `yapp-lab --story` takes. One person owns every place.
pub const STORIES: [(&str, &str); 5] = [
    ("club", STORY),
    ("workplace", include_str!("../stories/workplace.toml")),
    ("dev", include_str!("../stories/dev.toml")),
    ("arcade", include_str!("../stories/arcade.toml")),
    ("northside", include_str!("../stories/northside.toml")),
];

/// The sounds in `stories/sounds/`, made for this from sine waves and noise: a kettle that
/// comes to the boil, a small bell struck twice, and an engine that lights.
const SOUNDS: [(&str, &[u8]); 3] = [
    ("kettle.ogg", include_bytes!("../stories/sounds/kettle.ogg")),
    ("bell.ogg", include_bytes!("../stories/sounds/bell.ogg")),
    (
        "liftoff.ogg",
        include_bytes!("../stories/sounds/liftoff.ogg"),
    ),
];

/// The pictures in `stories/pictures/`, each made from the drawing beside it at the size the app
/// keeps: `sips -s format png`, then `cwebp -lossless`.
const PICTURES: [(&str, &[u8]); 2] = [
    (
        "northside-sign.webp",
        include_bytes!("../stories/pictures/northside-sign.webp"),
    ),
    (
        "northside-banner.webp",
        include_bytes!("../stories/pictures/northside-banner.webp"),
    ),
];

/// The latest a message of a past day may be, so it's always before the ones "35 min ago",
/// also just after midnight.
const LAST_CLOCK: Time = time::macros::time!(23:00);
/// The furthest back "min ago" goes, for the same reason.
const MOST_MINUTES_AGO: i64 = 59;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Story {
    pub community: Community,
    pub people: Vec<Person>,
    pub roles: Vec<OwnRole>,
    pub sections: Vec<Section>,
    pub channels: Vec<Channel>,
    pub event: Option<Event>,
    pub messages: Vec<Message>,
    /// On its soundboard.
    pub sounds: Vec<Sound>,
    #[serde(default)]
    pub presses: Vec<Presses>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Community {
    pub name: String,
    pub look: Look,
    pub welcome: Welcome,
}

/// Its icon and banner. Anyone who may change a place's look can make the same.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Look {
    pub colour: ProfileColour,
    pub shape: IconShape,
    pub sign: Sign,
    pub banner: Banner,
}

/// What's in one of [`PICTURES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Picture(pub &'static [u8]);

/// What's on its icon: one emoji, or one of [`PICTURES`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum Sign {
    Emoji(String),
    Picture(Picture),
}

/// What's under its name: `"drawn"` from its colour and shape, or one of [`PICTURES`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum Banner {
    Drawn,
    Picture(Picture),
}

impl TryFrom<String> for Sign {
    type Error = String;

    fn try_from(text: String) -> Result<Sign, String> {
        match text.ends_with(".webp") {
            true => picture(&text).map(Sign::Picture),
            false => Ok(Sign::Emoji(text)),
        }
    }
}

impl TryFrom<String> for Banner {
    type Error = String;

    fn try_from(text: String) -> Result<Banner, String> {
        match text.as_str() {
            "drawn" => Ok(Banner::Drawn),
            file => picture(file).map(Banner::Picture),
        }
    }
}

fn picture(file: &str) -> Result<Picture, String> {
    let found = PICTURES.iter().find(|(name, _)| *name == file);
    let (_, bytes) = found.ok_or_else(|| format!("no picture {file:?}"))?;
    Ok(Picture(bytes))
}

/// Its welcome page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Welcome {
    pub description: String,
    pub suggested: Vec<Suggested>,
}

/// A channel to start in.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggested {
    pub channel: String,
    pub to_do: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    /// Their username.
    pub name: String,
    /// Their display name.
    pub shown: String,
    pub role: Role,
    /// The community's own roles they hold.
    #[serde(default)]
    pub roles: Vec<String>,
    pub colour: Option<ProfileColour>,
    pub bio: Option<String>,
    pub status: Option<String>,
    /// What they chose to show while they're connected.
    #[serde(default)]
    pub presence: Presence,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnRole {
    pub name: String,
    pub icon: RoleIcon,
    pub colour: ProfileColour,
    pub switches: Vec<Switch>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub name: String,
    pub channels: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub name: String,
    pub emoji: String,
    /// One of [`SOUNDS`].
    pub file: String,
}

impl Sound {
    /// What's in the file.
    pub fn bytes(&self) -> Result<&'static [u8]> {
        let mut all = SOUNDS.iter();
        let found = all.find(|(name, _)| *name == self.file);
        found
            .map(|(_, bytes)| *bytes)
            .with_context(|| format!("no sound {}", self.file))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    pub name: String,
    #[serde(default)]
    pub medium: ChannelMedium,
    pub topic: Option<String>,
    /// Who's in it, which makes it private.
    pub only: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub at: When,
    #[serde(rename = "in")]
    pub channel: String,
    pub by: String,
    pub name: String,
    pub text: String,
    pub starts: When,
    pub minutes: u32,
    /// The voice channel it's in.
    pub room: String,
    pub going: Vec<String>,
    pub interested: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub at: When,
    #[serde(rename = "in")]
    pub channel: String,
    pub by: String,
    pub text: String,
    /// A name for `re` to go by.
    pub id: Option<String>,
    /// The message it answers.
    pub re: Option<String>,
    /// In a forum, the post's title.
    pub title: Option<String>,
    pub poll: Option<Poll>,
    #[serde(default)]
    pub reactions: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub thread: Vec<Reply>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub at: When,
    pub by: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub question: String,
    pub options: Vec<String>,
    /// Which option each voted for, counting from 0.
    pub votes: BTreeMap<String, usize>,
}

/// What people press on a channel's panel once it's there, one after the other.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Presses {
    #[serde(rename = "in")]
    pub channel: String,
    pub who: Vec<Press>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Press {
    pub by: String,
    /// The button's id.
    pub button: String,
    /// The id of the row it's on, if it's on one.
    pub row: Option<String>,
}

/// When something happens, seen from the moment of seeding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum When {
    /// So many days from today (before it when negative), at this time.
    Day(i64, Time),
    MinutesAgo(i64),
}

impl TryFrom<String> for When {
    type Error = String;

    fn try_from(text: String) -> Result<When, String> {
        let bad = || format!("{text:?} is neither \"-3 19:05\" nor \"25 min ago\"");
        if let Some(minutes) = text.strip_suffix(" min ago") {
            return minutes.parse().map(When::MinutesAgo).map_err(|_| bad());
        }
        let (day, clock) = text.split_once(' ').ok_or_else(bad)?;
        let clock = Time::parse(clock, format_description!("[hour]:[minute]"));
        match (day.parse(), clock) {
            (Ok(day), Ok(clock)) => Ok(When::Day(day, clock)),
            _ => Err(bad()),
        }
    }
}

/// The moment of seeding, on the clocks of whoever seeds.
#[derive(Debug, Clone, Copy)]
pub struct Now(pub OffsetDateTime);

impl Now {
    pub fn at(offset: UtcOffset) -> Now {
        Now(OffsetDateTime::now_utc().to_offset(offset))
    }

    pub fn moment(self, when: When) -> OffsetDateTime {
        match when {
            When::Day(days, clock) => {
                let day = self.day(days);
                day.with_time(clock).assume_offset(self.0.offset())
            }
            When::MinutesAgo(minutes) => self.0 - Duration::minutes(minutes),
        }
    }

    /// The day `days` from today.
    pub fn day(self, days: i64) -> Date {
        self.0.date() + Duration::days(days)
    }
}

impl Story {
    /// The story as it's shipped.
    pub fn shipped() -> Result<Story> {
        Story::from_toml(STORY).context("story.toml")
    }

    /// The one of [`STORIES`] with this name.
    pub fn called(name: &str) -> Result<Story> {
        let story = STORIES.iter().find(|(called, _)| *called == name);
        let (_, text) = story.with_context(|| format!("no story is called {name:?}"))?;
        Story::from_toml(text).with_context(|| format!("the story {name}"))
    }

    /// Read and check a story.
    pub fn from_toml(text: &str) -> Result<Story> {
        let story: Story = toml::from_str(text)?;
        story.check()?;
        Ok(story)
    }

    /// The one who owns the community.
    pub fn owner(&self) -> &Person {
        let owner = self.people.iter().find(|p| p.role == Role::Owner);
        owner.unwrap_or_else(|| unreachable!("checked: there is one owner"))
    }

    pub fn channel(&self, name: &str) -> Option<&Channel> {
        self.channels.iter().find(|c| c.name == name)
    }

    /// Whether `person` can read `channel`.
    pub fn reads(&self, person: &str, channel: &Channel) -> bool {
        channel
            .only
            .as_ref()
            .is_none_or(|only| only.iter().any(|name| name == person))
    }

    /// Only what's about these channels, and of that only what these people do: a story that's
    /// added to a place where the rest of it happened already.
    pub fn only_in(mut self, channels: &[&str], people: &[&str]) -> Story {
        let channel = |name: &String| channels.contains(&name.as_str());
        let person = |name: &String| people.contains(&name.as_str());
        self.people.retain(|p| person(&p.name));
        self.channels.retain(|c| channel(&c.name));
        for channel in &mut self.channels {
            channel.only.iter_mut().for_each(|only| only.retain(person));
        }
        for section in &mut self.sections {
            section.channels.retain(channel);
        }
        self.sections.retain(|section| !section.channels.is_empty());
        let welcome = &mut self.community.welcome;
        welcome.suggested.retain(|s| channel(&s.channel));
        self.event = None;
        self.presses.retain(|panel| channel(&panel.channel));
        for panel in &mut self.presses {
            panel.who.retain(|press| person(&press.by));
        }
        self.messages
            .retain(|m| channel(&m.channel) && person(&m.by));
        let said: HashSet<String> = self.messages.iter().filter_map(|m| m.id.clone()).collect();
        for message in &mut self.messages {
            message.re.take_if(|re| !said.contains(re));
            message.thread.retain(|reply| person(&reply.by));
            message
                .reactions
                .values_mut()
                .for_each(|who| who.retain(person));
            if let Some(poll) = &mut message.poll {
                poll.votes.retain(|who, _| person(who));
            }
        }
        self
    }

    /// What `at` says of each message holds, whoever seeds it and whenever: everyone and
    /// everything named is there, and each channel's messages go oldest first.
    fn check(&self) -> Result<()> {
        let owners = self.people.iter().filter(|p| p.role == Role::Owner);
        ensure!(owners.count() == 1, "one person is the owner");
        let names: HashSet<&str> = self.people.iter().map(|p| p.name.as_str()).collect();
        ensure!(names.len() == self.people.len(), "a username is used twice");
        for person in &self.people {
            for role in &person.roles {
                let there = self.roles.iter().any(|r| &r.name == role);
                ensure!(there, "{} holds {role:?}, which isn't a role", person.name);
            }
        }
        for section in &self.sections {
            for name in &section.channels {
                self.known_channel(name)
                    .with_context(|| format!("section {}", section.name))?;
            }
        }
        for channel in &self.channels {
            for name in channel.only.iter().flatten() {
                ensure!(names.contains(name.as_str()), "nobody is called {name}");
            }
        }
        for suggested in &self.community.welcome.suggested {
            let channel = self.known_channel(&suggested.channel)?;
            ensure!(channel.only.is_none(), "a welcome suggests open channels");
        }
        if let Some(event) = &self.event {
            self.check_event(event)?;
        }
        for panel in &self.presses {
            let channel = self.known_channel(&panel.channel)?;
            for press in &panel.who {
                self.may_be_there(&press.by, channel)?;
            }
        }

        let any_day = Now(time::macros::datetime!(2026-06-15 00:01 UTC));
        let mut newest: HashMap<&str, OffsetDateTime> = HashMap::new();
        let mut ids: HashMap<&str, &str> = HashMap::new();
        for m in &self.messages {
            let what = || format!("{}'s {:?} in #{}", m.by, m.text, m.channel);
            self.check_message(m).with_context(what)?;
            let at = any_day.moment(m.at);
            let before = newest.insert(&m.channel, at);
            ensure!(before.is_none_or(|b| b <= at), "{}: out of order", what());
            if let Some(re) = &m.re {
                ensure!(
                    ids.get(re.as_str()) == Some(&m.channel.as_str()),
                    "{}: answers {re:?}, which isn't before it in its channel",
                    what()
                );
            }
            if let Some(id) = &m.id {
                ensure!(ids.insert(id, &m.channel).is_none(), "{id:?} is used twice");
            }
        }
        Ok(())
    }

    fn check_message(&self, m: &Message) -> Result<()> {
        let channel = self.known_channel(&m.channel)?;
        past(m.at)?;
        self.may_be_there(&m.by, channel)?;
        ensure!(
            (channel.medium == ChannelMedium::Forum) == m.title.is_some(),
            "a forum's posts have titles, and nothing else has one"
        );
        ensure!(
            m.text.is_empty() == m.poll.is_some(),
            "a message has text or a poll"
        );
        for name in mentioned_names(&m.text) {
            self.may_be_there(&name, channel)?;
        }
        for who in m.reactions.values().flatten() {
            self.may_be_there(who, channel)?;
        }
        if let Some(poll) = &m.poll {
            for (who, option) in &poll.votes {
                self.may_be_there(who, channel)?;
                ensure!(*option < poll.options.len(), "{who} voted for no option");
            }
        }
        let any_day = Now(time::macros::datetime!(2026-06-15 00:01 UTC));
        let mut newest = any_day.moment(m.at);
        for reply in &m.thread {
            past(reply.at)?;
            self.may_be_there(&reply.by, channel)?;
            let at = any_day.moment(reply.at);
            ensure!(newest <= at, "{:?}: out of order", reply.text);
            newest = at;
        }
        Ok(())
    }

    fn check_event(&self, e: &Event) -> Result<()> {
        let channel = self.known_channel(&e.channel)?;
        past(e.at)?;
        ensure!(
            matches!(e.starts, When::Day(1.., _)),
            "the event is still to come"
        );
        let room = self.known_channel(&e.room)?;
        ensure!(
            room.medium == ChannelMedium::Voice,
            "#{} isn't a voice channel",
            e.room
        );
        for who in [&e.by].into_iter().chain(&e.going).chain(&e.interested) {
            self.may_be_there(who, channel)?;
        }
        Ok(())
    }

    fn known_channel(&self, name: &str) -> Result<&Channel> {
        self.channel(name)
            .with_context(|| format!("there's no channel {name}"))
    }

    fn may_be_there(&self, name: &str, channel: &Channel) -> Result<()> {
        ensure!(
            self.people.iter().any(|p| p.name == name),
            "nobody is called {name}"
        );
        ensure!(
            self.reads(name, channel),
            "{name} can't read #{}",
            channel.name
        );
        Ok(())
    }
}

/// Whether `at` is behind whoever seeds, at any time of day, and before what comes after it.
fn past(at: When) -> Result<()> {
    match at {
        When::Day(..=-1, clock) if clock <= LAST_CLOCK => Ok(()),
        When::MinutesAgo(1..=MOST_MINUTES_AGO) => Ok(()),
        other => bail!("{other:?} isn't always in the past"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{datetime, time};

    #[test]
    fn the_story_is_a_lived_in_community() {
        let story = Story::shipped().unwrap();
        assert_eq!(story.people.len(), 10);
        for role in [Role::Owner, Role::Admin, Role::Moderator, Role::Member] {
            assert!(story.people.iter().any(|p| p.role == role), "{role:?}");
        }
        assert!(story.people.iter().any(|p| !p.roles.is_empty()));
        for medium in [ChannelMedium::Voice, ChannelMedium::Forum] {
            assert!(story.channels.iter().any(|c| c.medium == medium));
        }
        assert!(story.channels.iter().any(|c| c.only.is_some()));
        assert!(story.messages.len() > 120);
        assert!(story.messages.iter().any(|m| m.poll.is_some()));
        assert!(story.messages.iter().any(|m| m.re.is_some()));
        assert!(story.messages.iter().any(|m| !m.thread.is_empty()));
        // Something on each of the last two weeks' days.
        for day in 1..=14 {
            let on_it = |m: &&Message| matches!(m.at, When::Day(d, _) if d == -day);
            assert!(story.messages.iter().any(|m| on_it(&m)), "day -{day}");
        }
    }

    #[test]
    fn the_places_have_one_owner_and_nobody_else_in_common() {
        let all = STORIES.map(|(name, _)| Story::called(name).unwrap());
        assert!(all.iter().all(|s| s.owner().name == all[0].owner().name));
        let mut names = HashSet::new();
        let people = all.iter().flat_map(|s| &s.people);
        for person in people.filter(|p| p.role != Role::Owner) {
            assert!(names.insert(&person.name), "{} is in two", person.name);
        }
        let looks: HashSet<_> = all.iter().map(|s| &s.community.look.sign).collect();
        assert_eq!(looks.len(), all.len());
        assert!(Story::called("moon").is_err());
    }

    #[test]
    fn a_part_of_a_story_is_one_too() {
        let whole = Story::called("northside").unwrap();
        let there = ["mira", "ada", "sam"];
        let part = whole.only_in(&["shop", "night-bus"], &there);
        part.check().unwrap();
        assert_eq!(part.sections.len(), 1);
        assert!(
            part.messages
                .iter()
                .any(|m| m.poll.is_some() || m.by == "sam")
        );
        assert!(part.messages.iter().all(|m| m.re.is_none()), "to nobody");
        let shop = part.channel("shop").unwrap();
        assert_eq!(shop.only.as_ref().unwrap(), &["mira", "ada"]);
    }

    #[test]
    fn times_are_seen_from_the_moment_of_seeding() {
        let now = Now(datetime!(2026-03-01 00:20 +1));
        let read = |text: &str| When::try_from(text.to_owned());
        assert_eq!(read("-2 18:30"), Ok(When::Day(-2, time!(18:30))));
        assert_eq!(
            now.moment(read("-2 18:30").unwrap()),
            datetime!(2026-02-27 18:30 +1)
        );
        assert_eq!(
            now.moment(read("35 min ago").unwrap()),
            datetime!(2026-02-28 23:45 +1)
        );
        assert!(read("yesterday").is_err() && read("-2 25:00").is_err());
    }

    /// The shipped story with `from` replaced by `to`: why it's refused.
    fn refused(from: &str, to: &str) -> String {
        assert!(STORY.contains(from), "{from:?} isn't in the story");
        let error = Story::from_toml(&STORY.replacen(from, to, 1)).unwrap_err();
        format!("{error:#}")
    }

    #[test]
    fn a_story_that_cant_have_happened_is_refused() {
        let why = refused("by = \"kofi\"", "by = \"nobody\"");
        assert!(why.contains("nobody is called nobody"), "{why}");
        let why = refused("re = \"rules\"", "re = \"soup\"");
        assert!(why.contains("isn't before it in its channel"), "{why}");
        let why = refused("at = \"-14 18:05\"", "at = \"-14 17:05\"");
        assert!(why.contains("out of order"), "{why}");
        let why = refused("at = \"18 min ago\"", "at = \"0 18:00\"");
        assert!(why.contains("always in the past"), "{why}");
        // Someone who can't read a private channel says nothing in it, not even with an emoji.
        let why = refused(
            "{ \"👍\" = [\"ines\", \"mira\"] }",
            "{ \"👍\" = [\"kofi\"] }",
        );
        assert!(why.contains("kofi can't read #staff"), "{why}");
    }
}
