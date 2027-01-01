//! The pages that run a workspace: which there are for you, by what your switches open,
//! and what's on each to be found by typing.

use yapp_client_core::ClientHandle;
use yapp_domain::{Power, Standing};

use crate::icons::Icon;
use crate::paged::find::Setting;
use crate::paged::{Tab, TabGroup};
use crate::running::github::ChannelRepositories;
use crate::running::link_cards::LinkCardsPage;

/// What's on the pages, by the names drawn there.
pub(super) const PEACE: &str = "Keep the peace";
pub(super) const WORD_FILTER: &str = "Word filter";
pub(super) const VOICE: &str = "Moving people";
pub(super) const VOICE_ROOMS: &str = "Voice rooms";
pub(super) const EVENTS: &str = "Events";
pub(super) const GAMES: &str = "Games";
pub(super) const WELCOME_PAGE: &str = "Welcome page";
pub(super) const TONE: &str = "Tone here";
pub(super) const LOOK_ICON: &str = "Icon";
pub(super) const LOOK_COLOUR: &str = "Colour";
pub(super) const LOOK_BANNER: &str = "Banner";
pub(super) const LOOK_NAME: &str = "Name";
pub(super) const SOUNDBOARD: &str = "Soundboard";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunPage {
    Reports,
    Held,
    People,
    Roles,
    Channels,
    Invites,
    Apps,
    Webhooks,
    AiTools,
    LinkCards,
    GitHub,
    Look,
    Welcome,
    Emoji,
    Sounds,
    Bans,
    Log,
}

impl RunPage {
    /// All of them, in the list's order and groups.
    pub(super) const GROUPS: [&[RunPage]; 3] = [
        &[
            RunPage::Reports,
            RunPage::Held,
            RunPage::People,
            RunPage::Roles,
            RunPage::Channels,
            RunPage::Invites,
        ],
        &[
            RunPage::Apps,
            RunPage::Webhooks,
            RunPage::AiTools,
            RunPage::LinkCards,
            RunPage::GitHub,
        ],
        &[
            RunPage::Look,
            RunPage::Welcome,
            RunPage::Emoji,
            RunPage::Sounds,
            RunPage::Bans,
            RunPage::Log,
        ],
    ];

    /// Whether someone who stands at `me` has it, on this server. The server checks again.
    pub(crate) fn is_for(self, me: Standing, client: &ClientHandle) -> bool {
        let moderation = client.server_has_moderation();
        let settings = me.may(Power::ManageSettings);
        match self {
            RunPage::Reports => moderation && me.may(Power::WorkReports),
            RunPage::Held => {
                moderation && (me.may(Power::WorkReports) || me.may(Power::ManageWordFilter))
            }
            RunPage::People => true,
            RunPage::Roles => me.may(Power::ManageRoles) && client.server_has_roles(),
            RunPage::Channels => {
                me.may(Power::ManageChannels)
                    || settings
                        && (client.server_has_voice_host()
                            || client.server_has_rooms()
                            || client.server_has_events()
                            || client.server_has_games_together())
            }
            RunPage::Invites => me.may(Power::ManageInvites),
            RunPage::Apps => me.may(Power::ManageApps),
            RunPage::Webhooks => me.may(Power::ManageWebhooks) && client.server_has_webhooks(),
            RunPage::AiTools => settings && client.server_has_ai_tools(),
            RunPage::LinkCards => LinkCardsPage::is_for(me, client),
            RunPage::GitHub => ChannelRepositories::is_for(me, client),
            RunPage::Look => (settings || me.may(Power::ChangeLook)) && client.server_has_looks(),
            RunPage::Welcome => {
                settings && (client.server_has_welcome() || client.server_has_tones())
            }
            RunPage::Emoji => me.may(Power::ManageEmoji),
            RunPage::Sounds => {
                client.server_has_soundboard() && (settings || me.may(Power::ManageEmoji))
            }
            RunPage::Bans => me.may(Power::BanMember),
            RunPage::Log => me.may(Power::ReadAudit),
        }
    }

    /// Whether what's called `name` is on it for them. The page asks before it draws one
    /// that may be missing, and the search before it offers it.
    pub(crate) fn has(self, name: &str, me: Standing, client: &ClientHandle) -> bool {
        let moderation = client.server_has_moderation();
        match name {
            PEACE => moderation && (me.may(Power::Lockdown) || me.may(Power::TimeOut)),
            WORD_FILTER => moderation && me.may(Power::ManageWordFilter),
            VOICE => me.may(Power::ManageSettings) && client.server_has_voice_host(),
            VOICE_ROOMS => me.may(Power::ManageSettings) && client.server_has_rooms(),
            EVENTS => me.may(Power::ManageSettings) && client.server_has_events(),
            GAMES => me.may(Power::ManageSettings) && client.server_has_games_together(),
            WELCOME_PAGE => me.may(Power::ManageSettings) && client.server_has_welcome(),
            TONE => me.may(Power::ManageSettings) && client.server_has_tones(),
            LOOK_ICON | LOOK_COLOUR | LOOK_BANNER => me.may(Power::ChangeLook),
            LOOK_NAME => me.may(Power::ManageSettings),
            SOUNDBOARD => me.may(Power::ManageSettings) && client.server_has_soundboard(),
            _ => true,
        }
    }
}

/// The pages that are `there`, in their groups, without empty ones.
pub(super) fn groups(there: impl Fn(RunPage) -> bool) -> Vec<TabGroup<RunPage>> {
    let groups = RunPage::GROUPS.iter().map(|group| TabGroup {
        title: "",
        tabs: (group.iter().copied())
            .filter(|page| there(*page))
            .collect(),
    });
    groups.filter(|g| !g.tabs.is_empty()).collect()
}

/// The pages of someone who stands at `me`, for ⌘K.
pub(crate) fn pages_for(me: Standing, client: &ClientHandle) -> Vec<RunPage> {
    let groups = groups(|page| page.is_for(me, client)).into_iter();
    groups.flat_map(|group| group.tabs).collect()
}

/// Whether ⌘K offers `name` on `page` as a place of its own: Members and Invite people are
/// actions there already.
pub(crate) fn goes_by_itself(page: RunPage, name: &str) -> bool {
    let has_an_action = matches!(page, RunPage::People | RunPage::Invites);
    !(has_an_action && name == page.label())
}

/// Whether they help run the place: more is theirs than what every member may have, the
/// people here and inviting others.
pub(crate) fn helps_run(me: Standing, client: &ClientHandle) -> bool {
    let everyones = [RunPage::People, RunPage::Invites];
    (pages_for(me, client).iter()).any(|page| !everyones.contains(page))
}

impl Tab for RunPage {
    fn label(self) -> &'static str {
        match self {
            RunPage::Reports => "Reports",
            RunPage::Held => "Held",
            RunPage::People => "People",
            RunPage::Roles => "Roles",
            RunPage::Channels => "Channels",
            RunPage::Invites => "Invites",
            RunPage::Apps => "Apps",
            RunPage::Webhooks => "Webhooks",
            RunPage::AiTools => "AI tools",
            RunPage::LinkCards => "Link cards",
            RunPage::GitHub => "GitHub",
            RunPage::Look => "Look",
            RunPage::Welcome => "Welcome",
            RunPage::Emoji => "Emoji",
            RunPage::Sounds => "Sounds",
            RunPage::Bans => "Bans",
            RunPage::Log => "Log",
        }
    }

    fn icon(self) -> Icon {
        match self {
            RunPage::Reports => Icon::Report,
            RunPage::Held => Icon::Pending,
            RunPage::People => Icon::Members,
            RunPage::Roles => Icon::Account,
            RunPage::Channels => Icon::Channel,
            RunPage::Invites => Icon::Invites,
            RunPage::Apps => Icon::Apps,
            RunPage::Webhooks => Icon::Link,
            RunPage::AiTools => Icon::Actions,
            RunPage::LinkCards => Icon::OpenExternally,
            RunPage::GitHub => Icon::PullRequest,
            RunPage::Look => Icon::Appearance,
            RunPage::Welcome => Icon::Info,
            RunPage::Emoji => Icon::Emoji,
            RunPage::Sounds => Icon::Sounds,
            RunPage::Bans => Icon::Block,
            RunPage::Log => Icon::RateLimits,
        }
    }

    fn description(self) -> &'static str {
        match self {
            RunPage::Reports => "Messages and people someone asked you to look at.",
            RunPage::Held => "Messages the word filter held back, and its words.",
            RunPage::People => "Who's here, and what you can do with each of them.",
            RunPage::Roles => "What people may do here, and who belongs together.",
            RunPage::Channels => "The channels you can see, and how voice rooms work.",
            RunPage::Invites => "Links that let people join, and the ones still open.",
            RunPage::Apps => "The apps in this workspace, and adding new ones.",
            RunPage::Webhooks => "Secret URLs that GitHub, CI or a script post to.",
            RunPage::AiTools => "Whether members' AI tools may read this workspace.",
            RunPage::LinkCards => "Which sites' links show a small card here.",
            RunPage::GitHub => "What numbers like #123 lead to in a channel.",
            RunPage::Look => "How this workspace looks to everyone in it.",
            RunPage::Welcome => "What newcomers read first, and how lively it is here.",
            RunPage::Emoji => "This workspace's own emoji.",
            RunPage::Sounds => "Short sounds to play to everyone in a voice room.",
            RunPage::Bans => "Who can't come back until the ban is lifted.",
            RunPage::Log => "What those who run this place did, and when.",
        }
    }

    fn settings(self) -> &'static [Setting] {
        match self {
            RunPage::Held => &[(WORD_FILTER, "words block hold swear forbidden note automod")],
            RunPage::People => &[(
                PEACE,
                "lockdown lock down raid pause invites timed out time-out timeout mute lift",
            )],
            RunPage::Channels => &[
                (VOICE, "everyone can move drag voice rooms between"),
                (
                    VOICE_ROOMS,
                    "temporary room who can start make how many open",
                ),
                (EVENTS, "event who can make plan calendar"),
                (GAMES, "turn on off play together who plays"),
            ],
            RunPage::Look => &[
                (
                    LOOK_ICON,
                    "picture image logo photo emoji letters initials shape avatar tile",
                ),
                (LOOK_COLOUR, "color theme"),
                (LOOK_BANNER, "picture header cover image under the name"),
                (LOOK_NAME, "rename title call"),
            ],
            RunPage::Welcome => &[
                (
                    WELCOME_PAGE,
                    "rules about description agree suggested channels newcomers",
                ),
                (TONE, "focus mixed play calm lively animation gif stickers"),
            ],
            RunPage::Sounds => &[(SOUNDBOARD, "turn on off play sounds voice rooms who can")],
            RunPage::Reports
            | RunPage::Roles
            | RunPage::Invites
            | RunPage::Apps
            | RunPage::Webhooks
            | RunPage::AiTools
            | RunPage::LinkCards
            | RunPage::GitHub
            | RunPage::Emoji
            | RunPage::Bans
            | RunPage::Log => &[],
        }
    }

    fn words(self) -> &'static str {
        match self {
            RunPage::Reports => "moderation reported flagged spam harassment dismiss",
            RunPage::Held => "moderation review release waiting filter",
            RunPage::People => "members who kick remove ban block message leave bots",
            RunPage::Roles => "permissions admin moderator rights groups people who can",
            RunPage::Channels => "rename topic edit new private",
            RunPage::Invites => "invite link code join sign up revoke add people",
            RunPage::Apps => "bots integrations",
            RunPage::Webhooks => "integration github url post",
            RunPage::AiTools => "mcp tokens claude members agent workspace",
            RunPage::LinkCards => {
                "preview github youtube video pull request issue pr run commit release file"
            }
            RunPage::GitHub => "repository number issue pull request pr",
            RunPage::Look => "appearance customise customize design brand",
            RunPage::Welcome => "newcomers onboarding first",
            RunPage::Emoji => "custom picture upload add image",
            RunPage::Sounds => "soundboard add upload effect joke airhorn wav ogg opus",
            RunPage::Bans => "banned unban lift kick out",
            RunPage::Log => "moderation audit history who did what",
        }
    }
}
