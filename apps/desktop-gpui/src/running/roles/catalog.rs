//! What a role may turn on, as the Roles page lists it: the switches in five categories,
//! each with an icon, a name and, where the name isn't enough, a sentence.

use yapp_domain::Switch;

use crate::icons::Icon;

/// A card on the page. Whether a role makes people staff follows its switches
/// ([`Switch::makes_staff`]), never the category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Category {
    Voice,
    Community,
    Messages,
    People,
    Running,
}

impl Category {
    pub(super) const ALL: [Category; 5] = [
        Category::Voice,
        Category::Community,
        Category::Messages,
        Category::People,
        Category::Running,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Category::Voice => "Voice rooms",
            Category::Community => "Community",
            Category::Messages => "Messages",
            Category::People => "People",
            Category::Running => "Running the place",
        }
    }

    /// What it's for, in a few words.
    pub(super) fn says(self) -> &'static str {
        match self {
            Category::Voice => "Hosting games and calls",
            Category::Community => "Getting people in and making it yours",
            Category::Messages => "Keeping channels readable",
            Category::People => "When someone breaks the rules",
            Category::Running => "For those you trust with everything",
        }
    }

    pub(super) fn icon(self) -> Icon {
        match self {
            Category::Voice => Icon::NoiseSuppression,
            Category::Community => Icon::AddFriend,
            Category::Messages => Icon::Thread,
            Category::People => Icon::Members,
            Category::Running => Icon::Settings,
        }
    }

    pub(super) fn switches(self) -> &'static [Switch] {
        match self {
            Category::Voice => &[
                Switch::HostRooms,
                Switch::MovePeople,
                Switch::DisconnectPeople,
                Switch::MutePeople,
            ],
            Category::Community => &[
                Switch::InvitePeople,
                Switch::AddEmoji,
                Switch::ChangeLook,
                Switch::ManageEvents,
            ],
            Category::Messages => &[
                Switch::DeleteMessages,
                Switch::SlowDown,
                Switch::HandleReports,
                Switch::ReadAuditLog,
            ],
            Category::People => &[
                Switch::TimeOut,
                Switch::KeepOut,
                Switch::RemovePeople,
                Switch::LiftBans,
            ],
            Category::Running => &[
                Switch::ManageChannels,
                Switch::ManageApps,
                Switch::ManageWorkspace,
                Switch::ManageRoles,
            ],
        }
    }

    /// Whether every member may have all of it: nothing in it makes someone staff.
    pub(super) fn everyday(self) -> bool {
        !self.switches().iter().any(|s| s.makes_staff())
    }
}

/// How a switch is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct About {
    pub icon: Icon,
    pub name: &'static str,
    pub detail: Option<&'static str>,
}

pub(super) fn about(switch: Switch) -> About {
    let (icon, name, detail) = match switch {
        Switch::HostRooms => (
            Icon::Add,
            "Host temporary rooms",
            Some("Start one even where only hosts may, and end anyone's"),
        ),
        Switch::MovePeople => (Icon::Forward, "Move people between rooms", None),
        Switch::DisconnectPeople => (Icon::LeaveVoice, "Disconnect people", None),
        Switch::MutePeople => (Icon::Muted, "Mute people for everyone", None),
        Switch::InvitePeople => (Icon::AddFriend, "Invite people", None),
        Switch::AddEmoji => (Icon::React, "Add emoji, stickers and sounds", None),
        Switch::ChangeLook => (
            Icon::Appearance,
            "Change the look",
            Some("The workspace's icon, colour and banner. Not its name"),
        ),
        Switch::ManageEvents => (
            Icon::Pending,
            "Manage events",
            Some("Change and cancel other people's"),
        ),
        Switch::DeleteMessages => (Icon::Delete, "Delete others' messages", None),
        Switch::SlowDown => (
            Icon::RateLimits,
            "Slow mode and lockdown",
            Some("For when a channel gets out of hand"),
        ),
        Switch::HandleReports => (Icon::Report, "Handle reports", None),
        Switch::ReadAuditLog => (
            Icon::Pending,
            "Read the audit log",
            Some("Who did what, and when"),
        ),
        Switch::TimeOut => (
            Icon::Limited,
            "Time people out",
            Some("They can read, but not write or speak"),
        ),
        Switch::KeepOut => (
            Icon::Ban,
            "Keep people out of a channel",
            Some("They stay in the workspace"),
        ),
        Switch::RemovePeople => (Icon::Block, "Remove and ban people", None),
        Switch::LiftBans => (Icon::Unblock, "Lift bans", None),
        Switch::ManageChannels => (
            Icon::Channel,
            "Manage channels",
            Some("Make, change, arrange and delete them"),
        ),
        Switch::ManageApps => (Icon::Apps, "Manage apps and webhooks", None),
        Switch::ManageWorkspace => (
            Icon::Edit,
            "Manage the workspace",
            Some("Its settings, rules and blocked words"),
        ),
        Switch::ManageRoles => (
            Icon::Account,
            "Manage roles",
            Some("Never more than they have themselves"),
        ),
        Switch::Unknown => (Icon::Info, "Something newer than this app", None),
    };
    About { icon, name, detail }
}

/// The switches of `categories` that `typed` finds, by their name, their sentence or their
/// category's name.
pub(super) fn matching(typed: &str, categories: &[Category]) -> Vec<Switch> {
    let typed = typed.trim().to_lowercase();
    let found = |category: Category, switch: Switch| {
        let about = about(switch);
        [
            about.name,
            about.detail.unwrap_or_default(),
            category.title(),
        ]
        .iter()
        .any(|text| text.to_lowercase().contains(&typed))
    };
    categories
        .iter()
        .flat_map(|c| c.switches().iter().map(|s| (*c, *s)))
        .filter(|(c, s)| found(*c, *s))
        .map(|(_, s)| s)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_switch_is_in_one_category_in_order() {
        let listed: Vec<Switch> = (Category::ALL.iter())
            .flat_map(|c| c.switches().iter().copied())
            .collect();
        assert_eq!(listed, Switch::ALL);
    }

    #[test]
    fn everyone_is_offered_only_what_makes_nobody_staff() {
        let everyday: Vec<_> = Category::ALL.into_iter().filter(|c| c.everyday()).collect();
        assert_eq!(everyday, [Category::Voice, Category::Community]);
    }

    #[test]
    fn a_permission_is_found_by_its_name_its_sentence_or_its_category() {
        let find = |typed| matching(typed, &Category::ALL);
        // A banner is what the first of them changes.
        let bans = [Switch::ChangeLook, Switch::RemovePeople, Switch::LiftBans];
        assert_eq!(find(" BAN "), bans);
        assert_eq!(find("who did"), [Switch::ReadAuditLog]);
        let community = [
            Switch::InvitePeople,
            Switch::AddEmoji,
            Switch::ChangeLook,
            Switch::ManageEvents,
        ];
        assert_eq!(find("community"), community);
        assert!(find("pizza").is_empty());
        assert!(matching("ban", &[Category::Voice]).is_empty());
    }
}
