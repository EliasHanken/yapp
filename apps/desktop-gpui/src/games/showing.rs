//! Where a game you start would be seen, and who sees it; or why it can't be, in words.

use yapp_domain::{ChannelId, ChannelMedium, ChannelUse};
use yapp_protocol::http::UserDto;

use crate::people::conversation_name;
use crate::room_row::all_of;
use crate::shell::Shell;
use crate::welcome_page::rules_line;

/// The most of a name that goes on a button, or in the row before what it says of them.
const NAME_MOST: usize = 24;

/// Whether a game can be shown where you are.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Showing {
    /// Nothing to say of it: the server is an older one, or no channel is open.
    Unknown,
    In(Spot),
    /// Not there, and why.
    Not(String),
}

/// A channel or a conversation to be seen playing in.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Spot {
    pub channel: ChannelId,
    seen_by: SeenBy,
}

#[derive(Clone, Debug, PartialEq)]
enum SeenBy {
    /// Everyone who reads the channel called this.
    Channel(String),
    /// These people, by name.
    People(Vec<String>),
}

impl Spot {
    /// What the button says that plays there.
    pub fn play_label(&self) -> String {
        match &self.seen_by {
            SeenBy::Channel(name) => format!("Play in #{}", shortened(name)),
            SeenBy::People(_) => "Play here".to_owned(),
        }
    }

    /// What the button says that asks the people there to a game.
    pub fn ask_label(&self) -> String {
        match &self.seen_by {
            SeenBy::Channel(name) => format!("Ask #{}…", shortened(name)),
            SeenBy::People(_) => "Ask…".to_owned(),
        }
    }

    /// What the dialog that asks them is called.
    pub fn ask_title(&self) -> String {
        match &self.seen_by {
            SeenBy::Channel(name) => format!("Ask #{name} to play"),
            SeenBy::People(_) => "Ask them to play".to_owned(),
        }
    }

    /// Who sees it, said before you press. `invisible`: you're shown as offline otherwise.
    pub fn who_sees(&self, invisible: bool) -> String {
        let seen = match &self.seen_by {
            SeenBy::Channel(name) => format!("People in #{name} see that you play"),
            // People choose their names: as the first word, "Nobody" would turn it round.
            SeenBy::People(_) => format!("Seen {}", self.place()),
        };
        match invisible {
            true => format!("{seen}, even though you're invisible."),
            false => format!("{seen}."),
        }
    }

    /// The place in a sentence: "in #games", "in your conversation with Ada".
    pub fn place(&self) -> String {
        match &self.seen_by {
            SeenBy::Channel(name) => format!("in #{name}"),
            SeenBy::People(names) => format!("in your conversation with {}", all_of(names)),
        }
    }
}

pub(super) fn shortened(name: &str) -> String {
    match name.chars().count() > NAME_MOST {
        true => {
            let start: String = name.chars().take(NAME_MOST - 1).collect();
            format!("{}…", start.trim_end())
        }
        false => name.to_owned(),
    }
}

impl Shell {
    /// `channel` as a place to play in; `None` if it isn't in your list any more.
    pub(super) fn spot(&self, channel: ChannelId) -> Option<Spot> {
        let direct = self.directs.iter().find(|d| d.id == channel);
        let seen_by = match direct {
            Some(d) if d.others.is_empty() => SeenBy::People(vec![conversation_name(&d.others)]),
            Some(d) => SeenBy::People(d.others.iter().map(|p| p.display_name.clone()).collect()),
            None => {
                let mut all = self.workspaces.iter().flat_map(|w| &w.channels);
                SeenBy::Channel(all.find(|c| c.id == channel)?.name.clone())
            }
        };
        Some(Spot { channel, seen_by })
    }

    /// Whether you can be seen playing in `channel`. The server looks again.
    pub(super) fn showing_in(&self, channel: ChannelId) -> Showing {
        let Some(spot) = self.spot(channel) else {
            return Showing::Unknown;
        };
        if !self.client.server_has_games_together() {
            return Showing::Unknown;
        }
        match self.why_not_shown(channel, &spot) {
            Some(why) => Showing::Not(why),
            None => Showing::In(spot),
        }
    }

    fn why_not_shown(&self, channel: ChannelId, spot: &Spot) -> Option<String> {
        if let Some(d) = self.directs.iter().find(|d| d.id == channel) {
            // In a group whoever blocked whom still talks to the others.
            let [other] = d.others.as_slice() else {
                return None;
            };
            let UserDto { display_name, .. } = other;
            return (self.client.is_blocked(other.id))
                .then(|| format!("You blocked {display_name}."));
        }
        let mut communities = self.workspaces.iter();
        let (community, medium) = communities.find_map(|w| {
            let found = w.channels.iter().find(|c| c.id == channel)?;
            Some((w, found.medium))
        })?;
        let place = spot.place();
        if medium == ChannelMedium::Forum {
            return Some("A forum has no chat to show a game over.".to_owned());
        }
        if !self.client.games_on_in(community.id) {
            return Some(format!(
                "{} doesn't show games in its channels.",
                community.name
            ));
        }
        if self.client.rules_pending(community.id) {
            return Some(rules_line(&community.name, &format!("play {place}")));
        }
        if self.client.timed_out_in(channel).is_some() {
            return Some(format!("You're timed out, so nobody {place} can see it."));
        }
        (!self.client.may_use(channel, ChannelUse::Post))
            .then(|| format!("Only some roles may write {place}."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen_by(seen_by: SeenBy) -> Spot {
        Spot {
            channel: ChannelId::new(),
            seen_by,
        }
    }

    /// Names are anyone's to choose, so no person's stands where the sentence begins.
    #[test]
    fn who_sees_it_is_said_whatever_theyre_called() {
        let with = |names: &[&str]| {
            let names = names.iter().map(|n| (*n).to_owned()).collect();
            seen_by(SeenBy::People(names))
        };
        let nobody = with(&["Nobody"]);
        assert_eq!(
            nobody.who_sees(false),
            "Seen in your conversation with Nobody."
        );
        assert_eq!(
            nobody.who_sees(true),
            "Seen in your conversation with Nobody, even though you're invisible."
        );
        let two = with(&["Ada", "Bo"]).who_sees(false);
        assert_eq!(two, "Seen in your conversation with Ada and Bo.");
        let channel = seen_by(SeenBy::Channel("games".to_owned()));
        let said = "People in #games see that you play.";
        assert_eq!(channel.who_sees(false), said);
    }
}
