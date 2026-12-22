//! What ⌘K offers besides channels and messages, making it a command palette: things
//! to do in the app, and people to open a conversation with. Matching is plain: every
//! word typed must appear in the name, case ignored.

use crate::icons::Icon;
use yapp_domain::UserId;
use yapp_protocol::http::UserDto;

/// An action the palette can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Settings,
    NewChannel,
    NewConversation,
    NewWorkspace,
    JoinWorkspace,
    Members,
    WelcomePage,
    Activity,
    Mentions,
    Saved,
    Pins,
    EditChannel,
    ToggleMuted,
    MarkWorkspaceRead,
    ToggleMute,
    ToggleDeafen,
    LeaveVoice,
    CaptureScreen,
    Camera,
    StartRoom,
    StartPrivateRoom,
}

impl Command {
    const ALL: [Command; 21] = [
        Command::Settings,
        Command::NewChannel,
        Command::NewConversation,
        Command::NewWorkspace,
        Command::JoinWorkspace,
        Command::Members,
        Command::WelcomePage,
        Command::Activity,
        Command::Mentions,
        Command::Saved,
        Command::Pins,
        Command::EditChannel,
        Command::ToggleMuted,
        Command::MarkWorkspaceRead,
        Command::ToggleMute,
        Command::ToggleDeafen,
        Command::LeaveVoice,
        Command::CaptureScreen,
        Command::Camera,
        Command::StartRoom,
        Command::StartPrivateRoom,
    ];

    /// What it does, in words: shown in the palette and matched against the query.
    pub fn label(self) -> &'static str {
        match self {
            Command::Settings => "Open settings",
            Command::NewChannel => "New channel",
            Command::NewConversation => "New conversation",
            Command::NewWorkspace => "New workspace",
            Command::JoinWorkspace => "Join a workspace with an invite link",
            Command::Members => "Show members",
            Command::WelcomePage => "Show this workspace's welcome page and rules",
            Command::Activity => "Show Activity: what needs you",
            Command::Mentions => "Show your mentions",
            Command::Saved => "Show saved messages",
            Command::Pins => "Show pinned messages",
            Command::EditChannel => "Edit the channel: name, topic or slow mode",
            Command::ToggleMuted => "Mute or unmute this channel or conversation",
            Command::MarkWorkspaceRead => "Mark this workspace as read",
            Command::ToggleMute => "Mute or unmute your microphone",
            Command::ToggleDeafen => "Deafen or undeafen",
            Command::LeaveVoice => "Leave voice",
            Command::CaptureScreen => "Send part of your screen",
            Command::Camera => "Camera preview and effects…",
            Command::StartRoom => "Start a voice room",
            Command::StartPrivateRoom => "Start a private voice room",
        }
    }

    /// The key combination that runs it outside the palette, as GPUI writes bindings
    /// (see `main.rs`), for the hint beside it.
    pub fn keys(self) -> Option<&'static str> {
        match self {
            Command::Settings => Some("mod-,"),
            _ => None,
        }
    }

    /// The icon beside it in the palette.
    pub fn icon(self) -> Icon {
        match self {
            Command::Settings => Icon::Settings,
            Command::NewChannel | Command::NewWorkspace => Icon::Add,
            Command::NewConversation => Icon::NewMessage,
            Command::JoinWorkspace => Icon::Invites,
            Command::Members => Icon::Members,
            Command::WelcomePage => Icon::Info,
            Command::Activity => Icon::Bell,
            Command::Mentions => Icon::AtSign,
            Command::Saved => Icon::Saved,
            Command::Pins => Icon::Pin,
            Command::EditChannel => Icon::Edit,
            Command::ToggleMuted => Icon::BellOff,
            Command::MarkWorkspaceRead => Icon::Check,
            Command::ToggleMute => Icon::Muted,
            Command::ToggleDeafen => Icon::Deafen,
            Command::LeaveVoice => Icon::LeaveVoice,
            Command::CaptureScreen => crate::quick_capture::ICON,
            Command::Camera => Icon::Camera,
            Command::StartRoom => Icon::Voice,
            Command::StartPrivateRoom => Icon::PrivateChannel,
        }
    }

    /// Whether it makes sense where you are.
    fn fits(self, here: Here) -> bool {
        match self {
            Command::ToggleMute | Command::ToggleDeafen | Command::LeaveVoice => here.in_voice,
            Command::StartRoom | Command::StartPrivateRoom => here.rooms,
            Command::Camera => here.camera,
            _ => true,
        }
    }
}

/// What decides which commands make sense now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Here {
    /// You're in voice.
    pub in_voice: bool,
    /// You may make a voice room in the workspace on screen.
    pub rooms: bool,
    /// This app offers a camera of yours.
    pub camera: bool,
}

/// Whether every word of `query` (lower case) appears in `name`.
fn matches(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    let mut words = query.split_whitespace().peekable();
    words.peek().is_some() && words.all(|w| name.contains(&w.to_lowercase()))
}

/// The commands for `query`; none for an empty one.
pub fn commands(query: &str, here: Here) -> Vec<Command> {
    Command::ALL
        .into_iter()
        .filter(|c| c.fits(here))
        .filter(|c| matches(c.label(), query))
        .collect()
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

    const IN_VOICE: Here = Here {
        in_voice: true,
        rooms: false,
        camera: false,
    };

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
        assert_eq!(commands("new ch", Here::default()), [Command::NewChannel]);
        assert_eq!(commands("SETT", Here::default()), [Command::Settings]);
        assert_eq!(
            commands("new", Here::default()),
            [
                Command::NewChannel,
                Command::NewConversation,
                Command::NewWorkspace
            ]
        );
        assert!(
            commands("", Here::default()).is_empty(),
            "the plain list stays channels"
        );
        assert!(commands("zzz", Here::default()).is_empty());
    }

    #[test]
    fn the_camera_is_offered_where_there_is_one_in_voice_or_not() {
        let with = Here {
            camera: true,
            ..Here::default()
        };
        assert_eq!(commands("camera", with), [Command::Camera]);
        assert_eq!(commands("effects", with), [Command::Camera]);
        assert!(commands("camera", Here::default()).is_empty());
    }

    #[test]
    fn voice_commands_only_in_voice() {
        assert!(commands("microphone", Here::default()).is_empty());
        assert_eq!(commands("microphone", IN_VOICE), [Command::ToggleMute]);
        assert_eq!(
            commands("mute", Here::default()),
            [Command::ToggleMuted],
            "the channel's"
        );
        assert_eq!(
            commands("mute", IN_VOICE),
            [Command::ToggleMuted, Command::ToggleMute]
        );
        assert_eq!(commands("leave", IN_VOICE), [Command::LeaveVoice]);
    }

    #[test]
    fn a_room_is_offered_only_where_you_may_make_one() {
        let rooms = Here {
            rooms: true,
            ..Here::default()
        };
        assert_eq!(
            commands("voice room", rooms),
            [Command::StartRoom, Command::StartPrivateRoom]
        );
        assert!(commands("voice room", Here::default()).is_empty());
    }

    #[test]
    fn an_action_with_a_shortcut_says_which_keys_run_it() {
        assert_eq!(Command::Settings.keys(), Some("mod-,"));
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
}
