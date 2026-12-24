//! Workspace templates (beta slice 6, docs/plans/2026-12-18-beta-slice6.md): what a new
//! workspace starts with. Data only, so the server makes exactly what the app's picker
//! describes. Everything here can be changed once the workspace exists.

use serde::{Deserialize, Serialize};

use crate::model::ChannelMedium;
use crate::{Switch, Switches, Tone};

/// Which template a workspace is made from. Apps send it only to servers with
/// `welcome.v1`. Only ever in a request, so it has no `Unknown` catch-all: a server
/// refuses a name it doesn't know.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceTemplate {
    /// Just `#general`, as before templates.
    #[default]
    Blank,
    Friends,
    Gaming,
    Study,
    OpenSource,
}

/// One channel a template makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateChannel {
    /// Already in [`crate::ChannelName`]'s normal form.
    pub name: &'static str,
    pub medium: ChannelMedium,
    /// One line under the name; empty for voice rooms.
    pub topic: &'static str,
    /// Seconds between one person's posts; 0 is off.
    pub slow_mode_s: u32,
    /// The welcome page suggests it, in this order.
    pub suggested: bool,
}

/// What a template brings. Channels are public, made in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Template {
    /// The picker's name for it.
    pub title: &'static str,
    /// One line for the picker.
    pub summary: &'static str,
    pub channels: &'static [TemplateChannel],
    /// Starter rules ([`crate::Rules`]); empty is none.
    pub rules: &'static str,
    /// What every member may do, not only those with a role for it; the workspace can
    /// change it.
    pub everyone: Switches,
    /// How lively it starts (`tone.v1`); the workspace can change it.
    pub tone: Tone,
    /// Sounds can be played in its voice rooms (`soundboard.v1`); the workspace can change
    /// it.
    pub soundboard: bool,
}

const fn text(name: &'static str, topic: &'static str) -> TemplateChannel {
    TemplateChannel {
        name,
        medium: ChannelMedium::Text,
        topic,
        slow_mode_s: 0,
        suggested: false,
    }
}

const fn voice(name: &'static str) -> TemplateChannel {
    TemplateChannel {
        name,
        medium: ChannelMedium::Voice,
        topic: "",
        slow_mode_s: 0,
        suggested: false,
    }
}

const fn suggested(channel: TemplateChannel) -> TemplateChannel {
    TemplateChannel {
        suggested: true,
        ..channel
    }
}

const fn slow(channel: TemplateChannel, seconds: u32) -> TemplateChannel {
    TemplateChannel {
        slow_mode_s: seconds,
        ..channel
    }
}

const WELCOME_TOPIC: &str = "Say hello and tell us what brought you here";

const BLANK: Template = Template {
    title: "Blank",
    summary: "Just #general, to shape as you go",
    channels: &[text("general", "")],
    rules: "",
    everyone: Switches::NONE,
    tone: Tone::Mixed,
    soundboard: false,
};

const FRIENDS: Template = Template {
    title: "Friends",
    summary: "#general, #plans, #photos, #random and a voice room",
    channels: &[
        suggested(text("general", "Whatever's on your mind")),
        text("plans", "What we're doing, and when"),
        text("photos", "Pictures worth sharing"),
        text("random", "Everything else"),
        voice("hangout"),
    ],
    rules: "",
    everyone: Switches::of(&[Switch::MovePeople, Switch::ChangeLook]),
    tone: Tone::Play,
    soundboard: true,
};

const GAMING: Template = Template {
    title: "Gaming community",
    summary: "#welcome, #looking-for-group, #clips and two voice rooms, with starter rules",
    channels: &[
        suggested(slow(text("welcome", WELCOME_TOPIC), 30)),
        text("general", "Talk about the games"),
        suggested(text(
            "looking-for-group",
            "Find people to play with: game, time, how many",
        )),
        text("clips", "Your best moments"),
        text("off-topic", "Everything that isn't games"),
        voice("lobby"),
        voice("squad"),
    ],
    rules: "Be kind. Trash talk stays about the game, never the person.\n\
            No harassment, hate or slurs.\n\
            No cheats, exploits for sale, or spam.\n\
            Moderators have the last word.",
    everyone: Switches::of(&[Switch::MovePeople]),
    tone: Tone::Play,
    soundboard: true,
};

const STUDY: Template = Template {
    title: "Study group",
    summary: "#welcome, #questions, #resources, #schedule and a study room, with starter rules",
    channels: &[
        suggested(slow(text("welcome", WELCOME_TOPIC), 10)),
        text("general", "Anything about the course"),
        suggested(text("questions", "Ask anything; say what you tried first")),
        text("resources", "Notes, links and books that helped"),
        text("schedule", "Deadlines, exams and study sessions"),
        voice("study-room"),
    ],
    rules: "Be kind: everyone is here to learn.\n\
            Help people understand; don't do their graded work for them.\n\
            Share notes you're allowed to share, and say where they're from.\n\
            Moderators have the last word.",
    everyone: Switches::NONE,
    tone: Tone::Mixed,
    soundboard: false,
};

const OPEN_SOURCE: Template = Template {
    title: "Open-source project",
    summary: "#welcome, #help, #contributing, #releases and office hours, with starter rules",
    channels: &[
        suggested(slow(text("welcome", WELCOME_TOPIC), 30)),
        text("general", "Talk about the project"),
        suggested(text(
            "help",
            "Using the project: say your version and what you tried",
        )),
        suggested(text(
            "contributing",
            "Working on the project: ideas, reviews and first issues",
        )),
        text("releases", "What's new in each release"),
        text("off-topic", "Everything else"),
        voice("office-hours"),
    ],
    rules: "Be kind and assume good faith.\n\
            No harassment, hate or spam.\n\
            Bugs and features go to the issue tracker; here is for talking.\n\
            Moderators have the last word.",
    everyone: Switches::NONE,
    tone: Tone::Mixed,
    soundboard: false,
};

impl WorkspaceTemplate {
    /// Every template, in the picker's order.
    pub const ALL: [WorkspaceTemplate; 5] = [
        WorkspaceTemplate::Blank,
        WorkspaceTemplate::Friends,
        WorkspaceTemplate::Gaming,
        WorkspaceTemplate::Study,
        WorkspaceTemplate::OpenSource,
    ];

    /// What it brings.
    pub fn template(self) -> &'static Template {
        match self {
            WorkspaceTemplate::Blank => &BLANK,
            WorkspaceTemplate::Friends => &FRIENDS,
            WorkspaceTemplate::Gaming => &GAMING,
            WorkspaceTemplate::Study => &STUDY,
            WorkspaceTemplate::OpenSource => &OPEN_SOURCE,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::{ChannelName, MAX_SUGGESTED_CHANNELS, Rules};

    /// The longest channel topic the server takes (`SetTopicRequest`).
    const MAX_TOPIC_CHARS: usize = 250;

    #[test]
    fn every_template_fits_the_limits() {
        for kind in WorkspaceTemplate::ALL {
            let t = kind.template();
            let mut names = HashSet::new();
            for ch in t.channels {
                assert_eq!(
                    ChannelName::parse(ch.name).unwrap().as_str(),
                    ch.name,
                    "{kind:?}: names are stored as written"
                );
                assert!(names.insert(ch.name), "{kind:?}: #{} twice", ch.name);
                assert!(ch.topic.chars().count() <= MAX_TOPIC_CHARS);
                assert!(!crate::has_hidden_characters(ch.topic));
                assert!(ch.slow_mode_s == 0 || (5..=21_600).contains(&ch.slow_mode_s));
                if ch.medium == ChannelMedium::Voice {
                    assert!(!ch.suggested && ch.slow_mode_s == 0 && ch.topic.is_empty());
                }
            }
            let suggested = t.channels.iter().filter(|c| c.suggested).count();
            assert!(suggested <= MAX_SUGGESTED_CHANNELS);
            assert_eq!(Rules::parse(t.rules).unwrap().as_str(), t.rules);
        }
    }

    #[test]
    fn only_the_playful_templates_start_with_a_soundboard() {
        let with: Vec<_> = WorkspaceTemplate::ALL
            .into_iter()
            .filter(|kind| kind.template().soundboard)
            .collect();
        assert_eq!(
            with,
            [WorkspaceTemplate::Friends, WorkspaceTemplate::Gaming]
        );
    }

    #[test]
    fn templates_have_wire_names() {
        let json = serde_json::to_string(&WorkspaceTemplate::OpenSource).unwrap();
        assert_eq!(json, "\"open_source\"");
        assert!(serde_json::from_str::<WorkspaceTemplate>("\"book_club\"").is_err());
    }
}
