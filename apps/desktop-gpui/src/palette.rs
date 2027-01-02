//! Everything there is to do in the app, in one list: ⌘K searches all of it beside
//! channels, people, messages and settings, and ⇧⌘J shows the composer's part first and
//! goes on with the rest (`in_composer.rs`). Each action is found by its name and by the
//! other words people use for it, and offered only where it does something ([`Here`]).

mod here;
mod in_composer;
mod running;

pub use here::{Here, ToAside};
pub(crate) use in_composer::AppWide;

use yapp_client_core::Appearance;
use yapp_client_core::composer::sources::Builtin;
use yapp_domain::{Presence, UserId};
use yapp_protocol::http::UserDto;

use crate::camera::CameraAction;
use crate::composer_palette::symbol_icon;
use crate::icons::Icon;
use crate::keys;

/// An action the palettes can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Settings,
    NewChannel,
    NewConversation,
    NewWorkspace,
    JoinWorkspace,
    InvitePeople,
    Members,
    WelcomePage,
    Friends,
    AddFriend,
    Requests,
    YourPlace,
    Activity,
    Events,
    Docs,
    CatchUp,
    Mentions,
    Threads,
    Reminders,
    Saved,
    Pins,
    EditChannel,
    AddPanel,
    ToggleMuted,
    MarkWorkspaceRead,
    Sidebar,
    Details,
    ToggleMute,
    ToggleDeafen,
    Sounds,
    LeaveVoice,
    ShareScreen,
    ShareAnotherScreen,
    ShareTerminal,
    /// Of a program, without a picture; the other while one is shared.
    ShareOnlySound,
    ShareAnotherSound,
    Games,
    AskAgent,
    /// All of yours, in every workspace.
    StopAgents,
    /// Everyone's, in this one: it opens where that's done.
    StopAgentsHere,
    /// Show something else in a share that is on.
    SwitchShare,
    SwitchSecondShare,
    StopSharing,
    StopSecondShare,
    /// Leave only the share or camera you watch, or bring the rest back.
    OnlyPicture,
    CaptureScreen,
    Camera,
    TurnCameraOn,
    TurnCameraOff,
    StopTerminal,
    StopOnlySound,
    /// To what someone else shares so.
    Listen,
    StopListening,
    /// Camera, screen, terminal and that sound at once.
    StopEverything,
    /// Fold the open call away, or show it again.
    FoldCall,
    /// A tile of your call into a small window over other apps: what fills the main
    /// area, else the next one that isn't out yet.
    PopOut,
    /// Every popped-out tile back into the call.
    PutBack,
    /// The keyboard to a popped-out tile, the next one each time.
    GoToTile,
    /// Back into the corner of the page, where you put it away (`call_in_view.rs`).
    ShowCallPicture,
    /// You're done talking aside.
    EndAside,
    StartRoom,
    StartPrivateRoom,
    Status(Presence),
    StatusSentence,
    Theme(Appearance),
    WhatsNew,
    CheckForUpdates,
    RestartToUpdate,
    SignOut,
    /// One of the composer's own.
    InComposer(Builtin),
}

impl Command {
    /// All but the composer's own, whose list is the composer's
    /// (`composer::sources::builtins`).
    pub(crate) const ALL: [Command; 74] = [
        Command::Settings,
        Command::NewChannel,
        Command::NewConversation,
        Command::NewWorkspace,
        Command::JoinWorkspace,
        Command::InvitePeople,
        Command::Members,
        Command::WelcomePage,
        Command::Friends,
        Command::AddFriend,
        Command::Requests,
        Command::YourPlace,
        Command::Activity,
        Command::Events,
        Command::Docs,
        Command::CatchUp,
        Command::Mentions,
        Command::Threads,
        Command::Reminders,
        Command::Saved,
        Command::Pins,
        Command::EditChannel,
        Command::AddPanel,
        Command::ToggleMuted,
        Command::MarkWorkspaceRead,
        Command::Sidebar,
        Command::Details,
        Command::ToggleMute,
        Command::ToggleDeafen,
        Command::Sounds,
        Command::LeaveVoice,
        Command::ShareScreen,
        Command::ShareAnotherScreen,
        Command::ShareTerminal,
        Command::ShareOnlySound,
        Command::ShareAnotherSound,
        Command::Games,
        Command::AskAgent,
        Command::StopAgents,
        Command::StopAgentsHere,
        Command::SwitchShare,
        Command::SwitchSecondShare,
        Command::StopSharing,
        Command::StopSecondShare,
        Command::OnlyPicture,
        Command::CaptureScreen,
        Command::TurnCameraOn,
        Command::TurnCameraOff,
        Command::Camera,
        Command::StopTerminal,
        Command::StopOnlySound,
        Command::Listen,
        Command::StopListening,
        Command::StopEverything,
        Command::FoldCall,
        Command::PopOut,
        Command::PutBack,
        Command::GoToTile,
        Command::ShowCallPicture,
        Command::EndAside,
        Command::StartRoom,
        Command::StartPrivateRoom,
        Command::Status(Presence::Online),
        Command::Status(Presence::Idle),
        Command::Status(Presence::DoNotDisturb),
        Command::Status(Presence::Invisible),
        Command::StatusSentence,
        Command::Theme(Appearance::System),
        Command::Theme(Appearance::Light),
        Command::Theme(Appearance::Dark),
        Command::WhatsNew,
        Command::CheckForUpdates,
        Command::RestartToUpdate,
        Command::SignOut,
    ];

    /// What it does, in words: shown in the palettes and matched first.
    pub fn label(self) -> &'static str {
        match self {
            Command::Settings => "Open settings",
            Command::NewChannel => "New channel",
            Command::NewConversation => "New conversation",
            Command::NewWorkspace => "New workspace",
            Command::JoinWorkspace => "Join a workspace with an invite link",
            Command::InvitePeople => "Invite people",
            Command::Members => "Show members",
            Command::WelcomePage => "Show the welcome page: help to begin, and the rules",
            Command::Friends => "Friends",
            Command::AddFriend => "Add a friend",
            Command::Requests => "Show message requests",
            Command::YourPlace => "Go to Home: what waits for you, and your messages",
            Command::Activity => "Show For you: what needs you",
            Command::Events => "Show Events: what’s coming",
            Command::Docs => "Show Docs: what your workspaces keep",
            Command::CatchUp => "Catch up, one conversation at a time",
            Command::Mentions => "Show your mentions",
            Command::Threads => "Show the threads you follow",
            Command::Reminders => "Show your reminders",
            Command::Saved => "Show saved messages",
            Command::Pins => "Show pinned messages",
            Command::EditChannel => "Edit the channel: name, topic or slow mode",
            Command::AddPanel => "Add a panel to this channel",
            Command::ToggleMuted => "Mute or unmute this channel or conversation",
            Command::MarkWorkspaceRead => "Mark this workspace as read",
            Command::Sidebar => "Show or hide the sidebar",
            Command::Details => "Show or hide the details panel",
            Command::ToggleMute => "Mute or unmute your microphone",
            Command::ToggleDeafen => "Deafen or undeafen",
            Command::Sounds => "Play a sound to your call",
            Command::LeaveVoice => "Leave voice",
            Command::ShareScreen => "Share your screen",
            Command::ShareAnotherScreen => crate::share::ANOTHER,
            Command::ShareTerminal => crate::terminal_start::LABEL,
            Command::ShareOnlySound => crate::only_sound::LABEL,
            Command::ShareAnotherSound => crate::only_sound::ANOTHER,
            Command::Games => crate::games::LABEL,
            Command::AskAgent => "Ask an agent",
            Command::StopAgents => crate::stop_agents::LABEL,
            Command::StopAgentsHere => crate::stop_agents::here::LABEL,
            Command::SwitchShare => crate::share::SWITCH,
            Command::SwitchSecondShare => "Switch the second share…",
            Command::StopSharing => "Stop sharing your screen",
            Command::StopSecondShare => "Stop sharing your second screen",
            Command::OnlyPicture => "Show only the picture, or everything again",
            Command::CaptureScreen => "Send part of your screen",
            Command::Camera => "Camera preview and effects…",
            Command::TurnCameraOn => "Turn on your camera",
            Command::TurnCameraOff => "Turn off your camera",
            Command::StopTerminal => "Stop sharing your terminal",
            Command::StopOnlySound => crate::only_sound::STOP,
            Command::Listen => "Listen to the sound someone shares",
            Command::StopListening => crate::listen_together::STOP,
            Command::StopEverything => "Stop everything you're sending",
            Command::FoldCall => "Fold the call away, or show it again",
            Command::PopOut => "Pop out a tile of the call",
            Command::PutBack => "Put popped-out tiles back",
            Command::GoToTile => "Go to a popped-out tile",
            Command::ShowCallPicture => "Show the call's picture",
            Command::EndAside => "Stop talking aside",
            Command::StartRoom => "Start a voice room",
            Command::StartPrivateRoom => "Start a private voice room",
            Command::Status(Presence::Online) => "Status: online",
            Command::Status(Presence::Idle) => "Status: idle",
            Command::Status(Presence::DoNotDisturb) => "Status: do not disturb",
            // The last can't be chosen, and isn't offered.
            Command::Status(Presence::Invisible | Presence::Unknown) => "Status: invisible",
            Command::StatusSentence => "Say what you're up to",
            Command::Theme(Appearance::System) => "Theme: same as the system",
            Command::Theme(Appearance::Light) => "Theme: light",
            Command::Theme(Appearance::Dark) => "Theme: dark",
            Command::WhatsNew => "What's new in YAPP",
            Command::CheckForUpdates => "Check for updates",
            Command::RestartToUpdate => "Restart to update",
            Command::SignOut => "Sign out of this device…",
            Command::InComposer(builtin) => builtin.name,
        }
    }

    /// The other words people use for it, small, each found from its start.
    pub fn words(self) -> &'static str {
        match self {
            Command::Settings => "preferences options",
            Command::NewChannel => "create room forum add",
            Command::NewConversation => "dm direct message chat write private group",
            Command::NewWorkspace => "create server community add",
            Command::JoinWorkspace => "server community code",
            Command::InvitePeople => "add link friends members",
            Command::Members => "people who here message block remove kick ban",
            Command::WelcomePage => "help guidelines info start",
            Command::Friends => "contacts people buddies online",
            Command::AddFriend => "new contact request username",
            Command::Requests => "strangers dm accept",
            Command::YourPlace => "your place yours me direct messages dms",
            Command::Activity => "inbox activity notifications unread catch up",
            Command::Events => "calendar plans going interested meet",
            Command::Docs => "documents pages notes wiki markdown guide",
            Command::CatchUp => "unread new read all next triage",
            Command::Mentions => "ping pinged tagged",
            Command::Threads => "replies following",
            Command::Reminders => "remind later todo",
            Command::Saved => "bookmarks bookmarked later",
            Command::Pins => "important",
            Command::EditChannel => "rename description settings delete",
            Command::AddPanel => "app bot page tab",
            Command::ToggleMuted => "quiet silence notifications unsubscribe",
            Command::MarkWorkspaceRead => "clear unread all seen",
            Command::Sidebar => "left side bar channels list focus room",
            Command::Details => "sidebar right side about",
            Command::ToggleMute => "mic talk silence",
            Command::ToggleDeafen => "sound headphones speakers silence hear",
            Command::Sounds => "soundboard sounds effect joke airhorn",
            Command::LeaveVoice => "hang up end call disconnect quit",
            Command::ShareScreen => "present stream show window",
            Command::ShareAnotherScreen => "present stream show second two",
            Command::ShareTerminal => "shell console command line yapp-term stream show",
            Command::ShareOnlySound | Command::ShareAnotherSound => {
                "music song audio program app spotify listen together stream"
            }
            Command::Games => "games fun arcade puzzle",
            Command::AskAgent => "ai bot claude order write",
            Command::StopAgentsHere => "ai bot claude turn on again workspace server everyone",
            Command::StopAgents => "ai bot claude end halt cancel kill everything emergency",
            Command::SwitchShare | Command::SwitchSecondShare => {
                "present stream show change replace other instead"
            }
            Command::StopSharing | Command::StopSecondShare => "present stream end",
            Command::OnlyPicture => "full screen fullscreen watch large hide focus",
            Command::CaptureScreen => "screenshot snip picture capture",
            Command::Camera => "video webcam blur background",
            Command::TurnCameraOn => "video webcam start",
            Command::TurnCameraOff => "video webcam stop end",
            Command::StopTerminal => "shell console yapp-term end",
            Command::StopOnlySound => "music song audio listen together end",
            Command::Listen => "music song audio hear together",
            Command::StopListening => "music song audio hear together end quiet",
            Command::StopEverything => "camera screen share terminal end private privacy",
            Command::FoldCall => "hide stage smaller strip unfold",
            Command::PopOut => {
                "float window over game always on top picture in picture pip camera share"
            }
            Command::PutBack => "pop out float window close picture in picture pip",
            Command::GoToTile => {
                "keyboard keys focus move corner larger smaller resize pop out float window pip"
            }
            Command::ShowCallPicture => "keep in view corner share screen watch pip back mini",
            Command::EndAside => ASIDE_WORDS,
            Command::StartRoom => "call talk temporary",
            Command::StartPrivateRoom => "call talk temporary secret",
            Command::Status(Presence::Online) => "available back here",
            Command::Status(Presence::Idle) => "away afk lunch break brb",
            Command::Status(Presence::DoNotDisturb) => "dnd busy focus quiet notifications",
            Command::Status(Presence::Invisible | Presence::Unknown) => "hide offline hidden",
            Command::StatusSentence => "status message set emoji custom",
            Command::Theme(Appearance::System) => "appearance automatic colours colors",
            Command::Theme(Appearance::Light) => "appearance bright day white colours colors",
            Command::Theme(Appearance::Dark) => "appearance night black mode colours colors",
            Command::WhatsNew => "changelog release notes version update news",
            Command::CheckForUpdates => "new version upgrade latest",
            Command::RestartToUpdate => "new version upgrade relaunch install",
            Command::SignOut => "log logout switch account",
            Command::InComposer(builtin) => builtin.words,
        }
    }

    /// The keys that do it without the palette, for the hint beside it. Every action is
    /// named, so a new one has to say whether it has any.
    pub fn keys(self) -> Option<&'static str> {
        match self {
            Command::Settings => Some(keys::SETTINGS.shown()),
            Command::YourPlace => Some(keys::YOUR_PLACE.shown()),
            Command::Sidebar => Some(keys::SIDEBAR.shown()),
            Command::Details => Some(keys::DETAILS.shown()),
            Command::AskAgent => Some(keys::ASK_AI.shown()),
            Command::StopAgents => Some(keys::STOP_AGENTS.shown()),
            Command::ToggleMute => Some(keys::MUTE.shown()),
            Command::ToggleDeafen => Some(keys::DEAFEN.shown()),
            Command::Sounds => Some(keys::SOUNDS.shown()),
            Command::OnlyPicture => Some(keys::ONLY_PICTURE.shown()),
            Command::TurnCameraOn | Command::TurnCameraOff => Some(keys::CAMERA.shown()),
            Command::ShareScreen | Command::StopSharing => Some(keys::SHARE.shown()),
            Command::SwitchShare => Some(keys::SWITCH_SHARE.shown()),
            Command::Listen | Command::StopListening => Some(keys::LISTEN.shown()),
            Command::StopEverything => Some(keys::STOP_EVERYTHING.shown()),
            Command::InComposer(builtin) => builtin.keys,
            Command::NewChannel
            | Command::NewConversation
            | Command::NewWorkspace
            | Command::JoinWorkspace
            | Command::InvitePeople
            | Command::Members
            | Command::WelcomePage
            | Command::Friends
            | Command::AddFriend
            | Command::Requests
            | Command::Activity
            | Command::Events
            | Command::Docs
            | Command::CatchUp
            | Command::Mentions
            | Command::Threads
            | Command::Reminders
            | Command::Saved
            | Command::Pins
            | Command::EditChannel
            | Command::AddPanel
            | Command::ToggleMuted
            | Command::MarkWorkspaceRead
            | Command::LeaveVoice
            | Command::ShareTerminal
            | Command::ShareOnlySound
            | Command::ShareAnotherSound
            | Command::ShareAnotherScreen
            | Command::SwitchSecondShare
            | Command::StopSecondShare
            | Command::StopOnlySound
            | Command::Games
            | Command::StopAgentsHere
            | Command::StopTerminal
            | Command::CaptureScreen
            | Command::Camera
            | Command::FoldCall
            | Command::PopOut
            | Command::PutBack
            | Command::GoToTile
            | Command::ShowCallPicture
            | Command::EndAside
            | Command::StartRoom
            | Command::StartPrivateRoom
            | Command::Status(_)
            | Command::StatusSentence
            | Command::Theme(_)
            | Command::WhatsNew
            | Command::CheckForUpdates
            | Command::RestartToUpdate
            | Command::SignOut => None,
        }
    }

    /// The icon beside it in the palette.
    pub fn icon(self) -> Icon {
        match self {
            Command::Settings => Icon::Settings,
            Command::NewChannel | Command::NewWorkspace => Icon::Add,
            Command::NewConversation => Icon::NewMessage,
            Command::JoinWorkspace | Command::InvitePeople => Icon::Invites,
            Command::Members | Command::Friends => Icon::Members,
            Command::WelcomePage | Command::WhatsNew => Icon::Info,
            Command::AddFriend => Icon::AddFriend,
            Command::Requests => Icon::NewMessage,
            Command::YourPlace => crate::your_place::HOME_ICON,
            Command::Activity => Icon::Bell,
            Command::Events => Icon::Calendar,
            Command::Docs => Icon::Book,
            Command::CatchUp => Icon::Show,
            Command::Mentions => Icon::AtSign,
            Command::Threads => Icon::Thread,
            Command::Reminders => Icon::Pending,
            Command::Saved => Icon::Saved,
            Command::Pins => Icon::Pin,
            Command::EditChannel => Icon::Edit,
            Command::AddPanel => Icon::Apps,
            Command::ToggleMuted => Icon::BellOff,
            Command::MarkWorkspaceRead => Icon::Check,
            Command::Sidebar => Icon::Sidebar,
            Command::Details => Icon::Details,
            Command::ToggleMute => Icon::Muted,
            Command::ToggleDeafen => Icon::Deafen,
            Command::Sounds => Icon::Sounds,
            Command::LeaveVoice => Icon::LeaveVoice,
            Command::ShareScreen | Command::ShareAnotherScreen => Icon::Share,
            Command::ShareTerminal => Icon::Terminal,
            Command::ShareOnlySound | Command::ShareAnotherSound => Icon::Sounds,
            Command::Games => Icon::Play,
            Command::AskAgent => Icon::Actions,
            Command::StopAgents | Command::StopAgentsHere => Icon::Stop,
            Command::SwitchShare | Command::SwitchSecondShare => crate::share::SWITCH_ICON,
            Command::StopSharing | Command::StopSecondShare => Icon::StopSharing,
            Command::OnlyPicture => Icon::FullScreen,
            Command::CaptureScreen => crate::quick_capture::ICON,
            Command::Camera | Command::TurnCameraOn => Icon::Camera,
            Command::TurnCameraOff => Icon::CameraOn,
            Command::StopTerminal => Icon::TerminalShared,
            Command::StopOnlySound => Icon::StopSharing,
            Command::Listen => Icon::Listening,
            Command::StopListening => Icon::Silent,
            Command::StopEverything => Icon::StopSharing,
            Command::FoldCall => Icon::FoldCall,
            Command::PopOut => Icon::OpenExternally,
            Command::PutBack => Icon::PutBack,
            Command::GoToTile => Icon::OpenExternally,
            Command::ShowCallPicture => Icon::Share,
            Command::EndAside => Icon::TalkAside,
            Command::StartRoom => Icon::Voice,
            Command::StartPrivateRoom => Icon::PrivateChannel,
            Command::Status(_) => Icon::Profile,
            Command::StatusSentence => Icon::Emoji,
            Command::Theme(_) => Icon::Appearance,
            Command::CheckForUpdates => Icon::Download,
            Command::RestartToUpdate => Icon::Retry,
            Command::SignOut => Icon::SignOut,
            Command::InComposer(builtin) => symbol_icon(builtin.symbol),
        }
    }

    /// Whether it ends something that runs now, wherever it's offered: its row says "On".
    pub fn ends_what_runs(self) -> bool {
        matches!(
            self,
            Command::TurnCameraOff
                | Command::StopSharing
                | Command::StopSecondShare
                | Command::StopTerminal
                | Command::StopOnlySound
        )
    }

    /// Whether it stops something: your call, or what people get from you in it.
    fn stops(self) -> bool {
        self.ends_what_runs()
            || matches!(
                self,
                Command::StopEverything | Command::StopAgents | Command::LeaveVoice
            )
    }

    /// Whether it does something where you are.
    fn fits(self, here: &Here) -> bool {
        match self {
            Command::ToggleMute | Command::ToggleDeafen | Command::LeaveVoice => here.in_voice,
            Command::Sounds => here.sounds,
            Command::ShareScreen => here.may_share,
            Command::ShareAnotherScreen => here.may_share_another,
            Command::ShareTerminal => here.terminal,
            Command::ShareOnlySound => here.only_sound && !here.sharing_only_sound,
            Command::ShareAnotherSound => here.only_sound && here.sharing_only_sound,
            Command::StopOnlySound => here.sharing_only_sound,
            Command::Listen => here.more_to_hear,
            Command::StopListening => here.listening,
            Command::Games => here.games,
            Command::AskAgent => here.agents,
            Command::StopAgents => here.stops_agents,
            Command::StopAgentsHere => here.stops_agents_here,
            Command::AddPanel => here.panels,
            Command::SwitchShare => here.may_switch[0],
            Command::SwitchSecondShare => here.may_switch[1],
            Command::StopSharing => here.sharing,
            Command::StopSecondShare => here.sharing_second,
            Command::OnlyPicture => here.watching,
            Command::StartRoom | Command::StartPrivateRoom => here.rooms,
            Command::Camera => here.camera,
            Command::TurnCameraOn => here.camera_now == Some(CameraAction::TurnOn),
            Command::TurnCameraOff => here.camera_now == Some(CameraAction::TurnOff),
            Command::StopTerminal => here.terminal_runs,
            Command::StopEverything => {
                here.sharing
                    || here.sharing_second
                    || here.terminal_runs
                    || here.sharing_only_sound
                    || Command::TurnCameraOff.fits(here)
            }
            Command::FoldCall => here.call_open,
            Command::PopOut => here.can_pop_out,
            Command::PutBack | Command::GoToTile => here.popped_out,
            Command::ShowCallPicture => here.call_put_away,
            Command::EndAside => here.talking_aside,
            Command::CaptureScreen => here.capture,
            Command::InvitePeople => here.invites,
            Command::Friends | Command::AddFriend => here.friends,
            Command::Requests => here.requests,
            Command::Activity => here.activity,
            Command::Events => here.events,
            Command::Docs => here.docs,
            Command::Threads => here.threads,
            Command::Reminders => here.reminders,
            Command::StatusSentence => here.sentences,
            Command::RestartToUpdate => here.restart,
            _ => true,
        }
    }
}

/// How well `query` fits an action: as in Settings ([`crate::settings::find::fit`]), then
/// 3 when its words are only somewhere inside the name.
fn fit(query: &str, command: Command) -> Option<u8> {
    crate::settings::find::fit(query, command.label(), command.words())
        .or_else(|| matches(command.label(), query).then_some(3))
}

/// Whether every word of `query` (lower case) appears in `name`.
fn matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    let mut words = query.split_whitespace().peekable();
    words.peek().is_some() && words.all(|w| name.contains(&w.to_lowercase()))
}

/// Everything that does something here, in the order the lists show it: the app's, then
/// the composer's own (`in_composer`).
fn offered(here: &Here) -> impl Iterator<Item = Command> {
    let composers = here.in_composer.iter().copied();
    (Command::ALL.into_iter())
        .filter(|c| c.fits(here))
        .chain(composers.map(Command::InComposer))
}

/// The commands for `query`, those named so first; none for an empty one.
pub fn commands(query: &str, here: &Here) -> Vec<Command> {
    let mut found: Vec<_> = offered(here)
        .filter_map(|c| Some((fit(query, c)?, c)))
        .collect();
    found.sort_by_key(|(fit, _)| *fit);
    found.into_iter().map(|(_, command)| command).collect()
}

/// The `most` that fit `query` best, in the order of [`commands`]. What stops something
/// that runs is never the one left out.
pub fn best(query: &str, here: &Here, most: usize) -> Vec<Command> {
    let mut found = commands(query, here);
    while found.len() > most
        && let Some(last) = found.iter().rposition(|command| !command.stops())
    {
        found.remove(last);
    }
    found
}

/// The other words people use for talking aside.
const ASIDE_WORDS: &str = "whisper private secret side call";

/// Those in your call to talk aside to for `query`, which has to say so: a name alone is for
/// opening a conversation with them.
pub fn asides<'a>(query: &str, here: &'a Here) -> impl Iterator<Item = &'a ToAside> {
    let says_so = |one: &&ToAside| {
        let words = format!("{} {ASIDE_WORDS}", one.label);
        matches(&words, query) && !matches(&one.name, query)
    };
    here.to_aside.iter().filter(says_so).take(MAX_PEOPLE)
}

/// How many are at hand before anything is typed.
const AT_HAND: usize = 5;

/// What fits right now, before anything is typed: your call's, then what people start
/// with.
pub fn at_hand(here: &Here) -> Vec<Command> {
    const LIKELY: [Command; 8] = [
        Command::ToggleMute,
        Command::ShareScreen,
        Command::StopSharing,
        Command::LeaveVoice,
        Command::Activity,
        Command::NewConversation,
        Command::InvitePeople,
        Command::StartRoom,
    ];
    let fitting = LIKELY.into_iter().filter(|c| c.fits(here));
    fitting.take(AT_HAND).collect()
}

/// How many people are offered at most.
const MAX_PEOPLE: usize = 5;

/// People to open a conversation with for `query`, matched on display name and
/// username; not you, none for an empty query.
pub fn people<'a>(query: &str, everyone: &'a [UserDto], me: UserId) -> Vec<&'a UserDto> {
    everyone
        .iter()
        .filter(|p| p.id != me)
        .filter(|p| matches(&format!("{} {}", p.display_name, p.username), query))
        .take(MAX_PEOPLE)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_voice() -> Here {
        Here {
            in_voice: true,
            ..Here::default()
        }
    }

    fn person(username: &str, display: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: display.into(),
            avatar: None,
            bot: false,
        }
    }

    #[test]
    fn every_word_typed_must_appear() {
        let first = |query| commands(query, &Here::default()).first().copied();
        assert_eq!(first("new ch"), Some(Command::NewChannel));
        assert_eq!(first("SETT"), Some(Command::Settings));
        assert_eq!(
            commands("new", &Here::default()),
            [
                Command::NewChannel,
                Command::NewConversation,
                Command::NewWorkspace,
                Command::WhatsNew,
                Command::CatchUp,
                Command::CheckForUpdates,
            ]
        );
        assert!(
            commands("", &Here::default()).is_empty(),
            "the plain list stays channels"
        );
        assert!(commands("zzz", &Here::default()).is_empty());
    }

    #[test]
    fn the_camera_is_offered_where_there_is_one_in_voice_or_not() {
        let with = Here {
            camera: true,
            ..Here::default()
        };
        assert_eq!(commands("camera", &with), [Command::Camera]);
        assert_eq!(commands("effects", &with), [Command::Camera]);
        assert!(commands("camera", &Here::default()).is_empty());
    }

    #[test]
    fn a_name_that_begins_with_whats_typed_comes_first() {
        let here = Here {
            invites: true,
            ..Here::default()
        };
        assert_eq!(
            commands("inv", &here)[..2],
            [Command::InvitePeople, Command::JoinWorkspace]
        );
        assert_eq!(commands("Invite p", &here)[0], Command::InvitePeople);
    }

    #[test]
    fn voice_commands_only_in_voice() {
        assert!(commands("microphone", &Here::default()).is_empty());
        assert_eq!(commands("microphone", &in_voice()), [Command::ToggleMute]);
        assert_eq!(
            commands("mute", &Here::default()),
            [Command::ToggleMuted],
            "the channel's"
        );
        assert_eq!(
            commands("mute", &in_voice()),
            [Command::ToggleMuted, Command::ToggleMute]
        );
        assert_eq!(commands("leave", &in_voice()), [Command::LeaveVoice]);
    }

    #[test]
    fn restart_to_update_is_offered_only_while_one_waits() {
        let ready = Here {
            restart: true,
            ..Here::default()
        };
        assert_eq!(
            commands("update", &ready)[..2],
            [Command::CheckForUpdates, Command::RestartToUpdate]
        );
        let without = commands("update", &Here::default());
        assert!(!without.contains(&Command::RestartToUpdate));
    }

    #[test]
    fn a_room_is_offered_only_where_you_may_make_one() {
        let rooms = Here {
            rooms: true,
            ..Here::default()
        };
        assert_eq!(
            commands("voice room", &rooms),
            [Command::StartRoom, Command::StartPrivateRoom]
        );
        assert!(commands("voice room", &Here::default()).is_empty());
    }

    #[test]
    fn an_action_with_a_shortcut_says_which_keys_run_it() {
        assert_eq!(Command::Settings.keys(), Some("mod-,"));
        assert_eq!(Command::ToggleMute.keys(), Some("mod-shift-m"));
        assert_eq!(Command::NewChannel.keys(), None, "no shortcut of its own");
    }

    #[test]
    fn every_action_has_its_own_icon_beside_it() {
        assert_eq!(Command::Settings.icon(), Icon::Settings);
        assert_eq!(Command::Mentions.icon(), Icon::AtSign);
        assert_eq!(Command::LeaveVoice.icon(), Icon::LeaveVoice);
    }

    #[test]
    fn people_by_name_or_username_but_not_you() {
        let me = person("me", "Me Myself");
        let everyone = vec![
            person("alice", "Alice Smith"),
            person("bsmith", "Bob"),
            me.clone(),
        ];
        let names = |q| -> Vec<String> {
            people(q, &everyone, me.id)
                .into_iter()
                .map(|u| u.username.clone())
                .collect()
        };
        assert_eq!(names("smith"), ["alice", "bsmith"]);
        assert_eq!(names("ali sm"), ["alice"]);
        assert!(names("myself").is_empty(), "not you");
        assert!(names("").is_empty());
    }

    /// A name that says it comes before one found by its other words.
    #[test]
    fn a_name_comes_before_other_words() {
        let here = Here {
            friends: true,
            invites: true,
            ..Here::default()
        };
        assert_eq!(
            commands("friend", &here),
            [Command::Friends, Command::AddFriend, Command::InvitePeople]
        );
        assert_eq!(
            commands("night", &here),
            [Command::Theme(Appearance::Dark)],
            "a word it isn't called by"
        );
    }

    /// Two actions of one name couldn't be told apart, by you or by ⇧⌘J, which knows them
    /// by it.
    #[test]
    fn every_action_has_its_own_name() {
        let mut names: Vec<_> = Command::ALL.iter().map(|c| c.label()).collect();
        let all = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all);
    }

    #[test]
    fn only_the_picture_is_offered_while_one_is_large() {
        assert!(!commands("full screen", &in_voice()).contains(&Command::OnlyPicture));
        let watching = Here {
            watching: true,
            ..in_voice()
        };
        assert_eq!(commands("full screen", &watching)[0], Command::OnlyPicture);
    }

    #[test]
    fn your_call_is_at_hand_before_you_type_and_nothing_that_does_nothing() {
        let sharing = Here {
            sharing: true,
            ..in_voice()
        };
        assert_eq!(
            at_hand(&sharing),
            [
                Command::ToggleMute,
                Command::StopSharing,
                Command::LeaveVoice,
                Command::NewConversation,
            ]
        );
        assert_eq!(at_hand(&Here::default()), [Command::NewConversation]);
    }

    /// "you" is in more names than there's room for.
    #[test]
    fn what_stops_something_is_never_cut_off() {
        let here = Here {
            sharing: true,
            camera_now: Some(CameraAction::TurnOff),
            terminal_runs: true,
            capture: true,
            reminders: true,
            sentences: true,
            ..in_voice()
        };
        let all = commands("you", &here);
        let few = best("you", &here, 6);
        assert!(all.len() > 6 && few.len() == 6, "{all:?}");
        for stops in [
            Command::TurnCameraOff,
            Command::StopSharing,
            Command::StopTerminal,
            Command::StopEverything,
        ] {
            assert!(few.contains(&stops), "{stops:?}: {few:?}");
        }
        let mut in_order = all.iter();
        assert!(few.iter().all(|c| in_order.any(|a| a == c)), "{few:?}");
        assert_eq!(best("you", &here, 100), all);
    }

    #[test]
    fn your_camera_is_offered_as_what_a_press_would_do_now() {
        let at = |camera_now| Here {
            camera: true,
            camera_now,
            ..in_voice()
        };
        let first = |here: &Here| commands("your camera", here)[0];
        assert_eq!(
            first(&at(Some(CameraAction::TurnOn))),
            Command::TurnCameraOn
        );
        let on = at(Some(CameraAction::TurnOff));
        assert_eq!(first(&on), Command::TurnCameraOff);
        assert!(commands("everything you're sending", &on).contains(&Command::StopEverything));
        let off = at(Some(CameraAction::TurnOn));
        assert!(!commands("everything you're sending", &off).contains(&Command::StopEverything));
    }
}
