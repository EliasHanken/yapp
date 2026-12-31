//! Where a capture can go, and the words for it. Sending to the wrong place is the worst
//! mistake here, so a place is always said in full: the workspace of a channel, that it's
//! private, and who is in a conversation.

use gpui::SharedString;
use yapp_client_core::PictureTo;
use yapp_client_core::cache::{DirectView, WorkspaceView};
use yapp_domain::{ChannelId, ChannelKind, ChannelMedium, UserId};
use yapp_protocol::http::UserDto;

use crate::icons::Icon;
use crate::people::conversation_name;

/// How many of the last places written in are offered before anything is typed.
pub(crate) const RECENT: usize = 5;

/// A channel, a conversation, or a person to begin one with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub to: PictureTo,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Channel {
        name: String,
        workspace: String,
        private: bool,
    },
    /// The others in it.
    Conversation(Vec<UserDto>),
}

impl Place {
    pub(crate) fn icon(&self) -> Icon {
        match &self.kind {
            Kind::Channel { private: true, .. } => Icon::PrivateChannel,
            Kind::Channel { .. } => Icon::Channel,
            Kind::Conversation(others) if others.len() > 1 => Icon::Members,
            Kind::Conversation(_) => Icon::Profile,
        }
    }

    /// Its row in a list, the same wherever it stands.
    pub(crate) fn id(&self) -> SharedString {
        match self.to {
            PictureTo::Channel(id) => format!("capture-place-{id}"),
            PictureTo::Person(id) => format!("capture-person-{id}"),
        }
        .into()
    }

    /// The name in a list: "design", "Bob".
    pub(crate) fn name(&self) -> String {
        match &self.kind {
            Kind::Channel { name, .. } => name.clone(),
            Kind::Conversation(others) => conversation_name(others),
        }
    }

    /// What stands beside the name in a list: "Acme", "Acme, private", "Only the two of
    /// you, @bob", "4 people with you".
    pub(crate) fn context(&self) -> String {
        match &self.kind {
            Kind::Channel {
                workspace, private, ..
            } => match private {
                true => format!("{workspace}, private"),
                false => workspace.clone(),
            },
            Kind::Conversation(others) => match others.as_slice() {
                [] => "Your own notes".into(),
                [one] => format!("Only the two of you, @{}", one.username),
                more => format!("{} people with you", more.len()),
            },
        }
    }

    /// All of it, as the Send button says it: "#design in Acme", "Bob, only the two of
    /// you", "Bob, Eve and 2 others".
    pub(crate) fn in_full(&self) -> String {
        match &self.kind {
            Kind::Channel { .. } => format!("#{}", self.beside_icon()),
            Kind::Conversation(_) => self.beside_icon(),
        }
    }

    /// The same beside [`icon`](Place::icon), which is a channel's "#" already.
    pub(crate) fn beside_icon(&self) -> String {
        match &self.kind {
            Kind::Channel {
                name,
                workspace,
                private,
            } => {
                let private = if *private { ", a private channel" } else { "" };
                format!("{name} in {workspace}{private}")
            }
            Kind::Conversation(others) => {
                let names: Vec<_> = others.iter().map(|u| u.display_name.as_str()).collect();
                match names.as_slice() {
                    [] => "yourself".into(),
                    [one] => format!("{one}, only the two of you"),
                    [one, two] => format!("{one} and {two}"),
                    [one, two, three] => format!("{one}, {two} and {three}"),
                    [one, two, rest @ ..] => format!("{one}, {two} and {} others", rest.len()),
                }
            }
        }
    }

    /// The one other person it reaches, if it's only one.
    fn only(&self) -> Option<UserId> {
        match &self.kind {
            Kind::Conversation(others) => match others.as_slice() {
                [one] => Some(one.id),
                _ => None,
            },
            Kind::Channel { .. } => None,
        }
    }

    /// This place as it is among `places` now: `None` once you can't send there. A
    /// person you've begun a conversation with meanwhile is that conversation.
    pub(crate) fn now(&self, places: &[Place]) -> Option<Place> {
        (places.iter())
            .find(|p| p.to == self.to || (p.only().is_some() && p.only() == self.only()))
            .cloned()
    }

    /// How well `words` find it, `None` if they don't. The place's own name comes before
    /// its workspace's: Enter takes the first, and "dev" means #development, not #general
    /// in Dev Club.
    fn found(&self, words: &[String]) -> Option<Found> {
        let mut names = self.name();
        if let Kind::Conversation(others) = &self.kind {
            for other in others {
                names.push_str(&format!(" @{}", other.username));
            }
        }
        let names = names.to_lowercase();
        let all = format!("{names} {}", self.context().to_lowercase());
        let within = |text: &str| words.iter().all(|w| text.contains(w.as_str()));
        match () {
            () if !within(&all) => None,
            () if !within(&names) => Some(Found::Beside),
            () if words.first().is_some_and(|w| names.starts_with(w.as_str())) => {
                Some(Found::NameBegins)
            }
            () => Some(Found::InName),
        }
    }
}

/// Where what was typed was found in a [`Place`], the best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Found {
    /// The name begins with the first word.
    NameBegins,
    /// Elsewhere in the name, or in a username.
    InName,
    /// In what stands beside it, such as the workspace.
    Beside,
}

/// Everywhere a picture can go: channels with a running chat, conversations, and
/// `people` you have no conversation with yet. Forums take posts with titles instead,
/// and voice rooms have no chat, as in Forward.
pub(crate) fn all(
    workspaces: &[WorkspaceView],
    directs: &[DirectView],
    people: &[UserDto],
) -> Vec<Place> {
    let channels = workspaces.iter().flat_map(|w| {
        (w.channels.iter())
            .filter(|c| c.medium == ChannelMedium::Text)
            .map(|c| Place {
                to: PictureTo::Channel(c.id),
                kind: Kind::Channel {
                    name: c.name.clone(),
                    workspace: w.name.clone(),
                    // One a newer server calls something else is said to be private too:
                    // better a word too many than one missing.
                    private: c.kind != ChannelKind::Public,
                },
            })
    });
    let conversations = directs.iter().map(|d| Place {
        to: PictureTo::Channel(d.id),
        kind: Kind::Conversation(d.others.clone()),
    });
    let begun =
        |p: &UserDto| (directs.iter()).any(|d| matches!(&d.others[..], [o] if o.id == p.id));
    let others = (people.iter())
        .filter(|p| !p.bot && !begun(p))
        .map(|p| Place {
            to: PictureTo::Person(p.id),
            kind: Kind::Conversation(vec![p.clone()]),
        });
    channels.chain(conversations).chain(others).collect()
}

/// Of `places`, the last ones written in (`last`, newest first).
pub(crate) fn recent(places: &[Place], last: &[ChannelId]) -> Vec<Place> {
    (last.iter())
        .filter_map(|id| places.iter().find(|p| p.to == PictureTo::Channel(*id)))
        .take(RECENT)
        .cloned()
        .collect()
}

/// The `places` with every word of `query` in them, whatever its case, the best first.
pub(crate) fn matching(places: &[Place], query: &str) -> Vec<Place> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut found: Vec<(Found, &Place)> = (places.iter())
        .filter_map(|p| Some((p.found(&words)?, p)))
        .collect();
    // Stable: places found equally well keep their order.
    found.sort_by_key(|(how, _)| *how);
    found.into_iter().map(|(_, p)| p.clone()).collect()
}

#[cfg(test)]
mod tests {
    use yapp_client_core::cache::ChannelSummary;
    use yapp_domain::{Seq, WorkspaceId};

    use super::*;

    fn person(username: &str, name: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: name.into(),
            avatar: None,
            bot: false,
        }
    }

    fn channel(name: &str, kind: ChannelKind, medium: ChannelMedium) -> ChannelSummary {
        ChannelSummary {
            id: ChannelId::new(),
            workspace_id: WorkspaceId::new(),
            name: name.into(),
            kind,
            medium,
            latest_seq: Seq::ZERO,
            contiguous_seq: Seq::ZERO,
            unread: 0,
            mentions: 0,
            topic: String::new(),
            muted: false,
            muted_until: None,
        }
    }

    fn workspace(name: &str, channels: Vec<ChannelSummary>) -> WorkspaceView {
        WorkspaceView {
            id: WorkspaceId::new(),
            name: name.into(),
            standing: yapp_domain::Standing::built_in(yapp_domain::Role::Member),
            channels,
        }
    }

    fn direct(others: Vec<UserDto>) -> DirectView {
        DirectView {
            id: ChannelId::new(),
            others,
            latest_seq: Seq::ZERO,
            unread: 0,
            waiting: 0,
            muted: false,
            muted_until: None,
        }
    }

    fn some() -> Vec<Place> {
        let text = ChannelMedium::Text;
        let acme = workspace(
            "Acme",
            vec![
                channel("general", ChannelKind::Public, text),
                channel("plans", ChannelKind::Private, text),
                channel("Lounge", ChannelKind::Public, ChannelMedium::Voice),
                channel("ideas", ChannelKind::Public, ChannelMedium::Forum),
            ],
        );
        let club = workspace("Club", vec![channel("general", ChannelKind::Public, text)]);
        let bob = person("bob", "Bob");
        let group = ["Bob", "Eve", "Mia", "Tom"].map(|n| person(&n.to_lowercase(), n));
        let directs = [direct(vec![bob.clone()]), direct(group.to_vec())];
        all(&[acme, club], &directs, &[bob, person("zoe", "Zoe")])
    }

    fn in_full(places: &[Place]) -> Vec<String> {
        places.iter().map(Place::in_full).collect()
    }

    #[test]
    fn every_place_is_said_in_full() {
        assert_eq!(
            in_full(&some()),
            [
                "#general in Acme",
                "#plans in Acme, a private channel",
                "#general in Club",
                "Bob, only the two of you",
                "Bob, Eve and 2 others",
                "Zoe, only the two of you",
            ],
            "no forum, no voice room, and Bob once"
        );
    }

    #[test]
    fn a_conversation_of_three_names_both_others() {
        let place = &all(
            &[],
            &[direct(vec![person("bob", "Bob"), person("eve", "Eve")])],
            &[],
        )[0];
        assert_eq!(place.in_full(), "Bob and Eve");
        assert_eq!(place.context(), "2 people with you");
    }

    #[test]
    fn only_a_person_without_a_conversation_begins_one() {
        let places = some();
        let begins = |p: &&Place| matches!(p.to, PictureTo::Person(_));
        let new: Vec<_> = places.iter().filter(begins).map(Place::name).collect();
        assert_eq!(new, ["Zoe"]);
    }

    #[test]
    fn bots_you_never_talked_to_arent_offered() {
        let mut bot = person("helper", "Helper");
        bot.bot = true;
        assert!(all(&[], &[], &[bot]).is_empty());
    }

    #[test]
    fn recent_places_come_newest_first_without_those_you_left() {
        let places = some();
        let id = |p: &Place| match p.to {
            PictureTo::Channel(id) => id,
            PictureTo::Person(_) => panic!("a channel"),
        };
        let last = [id(&places[3]), ChannelId::new(), id(&places[0])];
        assert_eq!(
            in_full(&recent(&places, &last)),
            ["Bob, only the two of you", "#general in Acme"]
        );
    }

    #[test]
    fn a_place_you_lost_is_gone_and_a_person_becomes_their_new_conversation() {
        let zoe = person("zoe", "Zoe");
        let picked = &all(&[], &[], std::slice::from_ref(&zoe))[0];
        let begun = all(&[], &[direct(vec![zoe.clone()])], &[zoe]);
        assert_eq!(picked.now(&begun), Some(begun[0].clone()));
        assert_eq!(picked.now(&[]), None);
        assert_eq!(
            some()[0].now(&some()),
            None,
            "another channel called general"
        );
    }

    #[test]
    fn typing_finds_by_name_workspace_and_username() {
        let places = some();
        let found = |q: &str| in_full(&matching(&places, q));
        assert_eq!(found("GENERAL club"), ["#general in Club"]);
        assert_eq!(found("@zoe"), ["Zoe, only the two of you"]);
        assert_eq!(found("mia"), ["Bob, Eve and 2 others"]);
        assert_eq!(found("nowhere"), Vec::<String>::new());
    }

    /// Enter takes the first, and sending to the wrong place is the worst mistake here.
    #[test]
    fn a_places_own_name_comes_before_its_workspaces() {
        let text = ChannelMedium::Text;
        let names = ["general", "devices", "old-dev"];
        let club = names.map(|n| channel(n, ChannelKind::Public, text));
        let places = all(&[workspace("Dev Club", club.to_vec())], &[], &[]);
        assert_eq!(
            in_full(&matching(&places, "dev")),
            [
                "#devices in Dev Club",
                "#old-dev in Dev Club",
                "#general in Dev Club"
            ]
        );
    }

    #[test]
    fn two_people_with_one_name_are_told_apart_in_the_list() {
        let places = all(&[], &[], &[person("bob", "Bob"), person("bob2", "Bob")]);
        let contexts: Vec<_> = places.iter().map(Place::context).collect();
        assert_eq!(
            contexts,
            ["Only the two of you, @bob", "Only the two of you, @bob2"]
        );
    }
}
