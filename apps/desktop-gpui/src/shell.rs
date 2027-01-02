//! The window's root view: rail, sidebar, header, message list, composer, optional
//! inspector and the search overlay (docs/design/README.md, "Shell anatomy").

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton,
    NavigationDirection, ParentElement, Render, Role, ScrollHandle, SharedString, Size,
    StatefulInteractiveElement, StyleRefinement, Styled, Subscription, Task, Window, actions, div,
    list, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use tokio::sync::broadcast::error::RecvError;
use yapp_client_core::cache::{ChannelSummary, DirectView, Timeline, TimelineView, WorkspaceView};
use yapp_client_core::call::ShareId;
use yapp_client_core::{ClientError, ClientEvent, ClientHandle, ConnectionState, Revealed, format};
use yapp_domain::{
    AttachmentId, ChannelId, ChannelKind, ChannelMedium, MessageId, Seq, UserId, WorkspaceId,
};
use yapp_protocol::share::ShareSlot;

use crate::attachments::LocalFile;
use crate::avatar::{LookBanners, ProfileImages};
use crate::bench;
use crate::camera::CameraAction;
use crate::channel_menu::opening::Place;
use crate::composer::ComposeTarget;
use crate::editing::Editing;
use crate::icons::{Icon, icon};
use crate::in_sight::from_here;
use crate::message_list::{MessageList, Refreshed};
use crate::message_panel;
use crate::new_direct::{MayFind, NewDirectDialog, NewDirectEvent};
use crate::new_item::{NewItem, NewItemDialog, NewItemEvent};
use crate::paged::Paged as _;
use crate::palette::Command;
use crate::people::conversation_name;
use crate::person_menu::MenuPlace;
use crate::running::{RunEvent, RunPage, RunPanel, RunTarget};
use crate::search::{ChannelEntry, EntryKind, SearchEvent, SearchOverlay, Target};
use crate::sections::{Part, place};
use crate::selectable_text::SelectEvent;
use crate::selection::{TextPoint, TextSelection};
use crate::settings::{SettingsEvent, SettingsPanel, SettingsTab};
use crate::sidebar::Sits;
use crate::small_moves::sliding;
use crate::status;
use crate::text_input::{
    BackTabbed, BackspaceAtStart, Cancel, CaretMoved, Changed, EmptyUp, InputColors, Navigate,
    PastedFiles, Submit, TextInput,
};
use crate::theme::Theme;
use crate::ui::avatar::{self, AvatarSize};
use crate::ui::empty_state::failed_state;
use crate::ui::in_view;
use crate::ui::list::{People, Room};
use crate::ui::menu::ShowMenu;
use crate::ui::pill;
use crate::ui::problem::problem;
use crate::ui::row::{Row, named};
use crate::ui::scrollbar::{HasScrollbar as _, Scrolls as _, with_unloaded};
use crate::ui::section_label::{heading_button, section_label};
use crate::ui::sheet;
use crate::ui::shortcut;
use crate::ui::way_back;
use crate::unread;
use crate::voice;
use crate::watch_and_talk::Chat;
use crate::workspace_banner::Tint;

actions!(
    yapp,
    [
        ToggleSearch,
        /// ⌘J: the message field asks an agent, or is for the chat again.
        ToggleAi,
        /// ⇧⌘J: the composer's actions palette.
        ToggleActions,
        /// ⌘U: pick files to send with the message.
        AttachFiles,
        /// ⇧⌘T: reply in a thread under the newest message here.
        ThreadOnLast,
        NextChannel,
        PrevChannel,
        NextUnread,
        PrevUnread,
        ToggleInspector,
        CopyMessage,
        /// ⇧⌘G: the GIFs, for the message being written.
        OpenGifs,
        /// ⌃Tab: the channel or conversation you were in before this one.
        LastPlace,
        OpenSettings,
        /// Undo what the toast showing offers to undo.
        UndoToast,
        /// Escape: close the topmost open thing (see `escape.rs`).
        CloseTopmost,
        Quit
    ]
);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ModalKind {
    Emoji,
    Search,
    Settings,
    NewItem,
    NewDirect,
    AddFriend,
    Run,
    Mentions,
    Saved,
    Threads,
    Pins,
    ChannelEditor,
    SharePicker,
    SoundPicker,
    StartTerminal,
    Games,
    AskToPlay,
    KnowMe,
    Play,
    Camera,
    Forward,
    Report,
    Reminders,
    WhatsNew,
    CrashReport,
    Welcome,
    KeepOut,
    KeptOut,
    AddPanel,
    SectionName,
    DocName,
    MoveDoc,
    DocAccess,
    EventForm,
}

/// A panel over the chat (search, account). Clicking outside or Escape closes it.
pub(crate) struct Modal {
    kind: ModalKind,
    view: AnyView,
    /// Where it's scrolled to, in a window too low for all of it.
    scroll: ScrollHandle,
    /// The one it was opened from, which comes back once this is closed. Another dialog
    /// opened in this one's place takes that one's too.
    from: Option<Box<LeftOpen>>,
    _sub: Subscription,
}

impl Modal {
    pub(crate) fn is(&self, kind: ModalKind) -> bool {
        self.kind == kind
    }

    /// Whether it's in the large frame ([`crate::paged`]).
    pub(crate) fn is_large(&self) -> bool {
        matches!(self.kind, ModalKind::Settings | ModalKind::Run)
    }

    pub(crate) fn shows<V: 'static>(&self) -> Option<Entity<V>> {
        self.view.clone().downcast::<V>().ok()
    }
}

/// A modal with another in its place, and what had the keys in it.
struct LeftOpen {
    modal: Modal,
    keys: Option<FocusHandle>,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = yapp, no_json)]
pub struct SwitchWorkspace {
    pub index: usize,
}

/// Where a dialog starts, from the top of the window, where there's the height for it.
pub(crate) const MODAL_TOP: f32 = 96.0;
/// The least there is over a dialog, in a low window.
const MODAL_TOP_LEAST: f32 = 16.0;

/// Where a dialog starts in `window`. Under 640 px of height it starts higher the lower the
/// window is, so the dialog gets that room.
pub(crate) fn modal_top(window: &Window) -> gpui::Pixels {
    let height = window.viewport_size().height;
    ((height - px(256.0)) / 4.0).clamp(px(MODAL_TOP_LEAST), px(MODAL_TOP))
}
/// Start loading older history when the first visible row is this close to the top.
const LOAD_OLDER_WITHIN: usize = 10;

/// Emitted when this device's session has ended and its local data is deleted.
pub struct SignedOut {
    /// To prefill the sign-in screen.
    pub username: String,
    /// Why, when the user didn't ask (e.g. signed out from another device).
    pub notice: Option<String>,
}

impl EventEmitter<SignedOut> for Shell {}

/// How a message input shows formatting, in `t`'s colours.
pub fn rich_colors(t: &Theme) -> crate::rich_text::RichColors {
    crate::rich_text::RichColors::of(t, t.colors.text)
}

pub fn input_colors(t: &Theme) -> InputColors {
    InputColors {
        text: t.colors.text,
        placeholder: t.colors.muted,
        cursor: t.colors.accent,
        selection: t.colors.selection,
    }
}

pub struct Shell {
    pub(crate) theme: Theme,
    pub(crate) rt: crate::job::Jobs,
    /// The chat can't be shown (reading the cache failed).
    pub(crate) load_error: Option<String>,
    pub(crate) client: ClientHandle,
    pub(crate) fixture: bool,
    pub(crate) signing_out: bool,
    /// Asking to delete the account (`leaving`).
    pub(crate) leaving: crate::leaving::Leaving,
    /// Redraws the user bar when your status sentence ends.
    pub(crate) my_sentence_ends: crate::status_sentence::EndTimer,
    /// How you asked to be shown, until the server has it.
    pub(crate) presence_choice: crate::presence_choice::PresenceChoice,
    /// The Send ▾ menu (#165), open on one of its pages, and its keys.
    pub(crate) send_menu: crate::popover::PopoverToggle<crate::send_menu::SendPage>,
    pub(crate) send_menu_keys: crate::ui::menu::MenuState,
    /// The + menu (M3 slice 11) of the composer it's open for, and its keys.
    pub(crate) add_menu: crate::popover::PopoverToggle<ComposeTarget>,
    pub(crate) add_menu_keys: crate::ui::menu::MenuState,
    /// The same for the Aa (formatting) menu.
    pub(crate) format_menu: crate::popover::PopoverToggle<ComposeTarget>,
    pub(crate) format_menu_keys: crate::ui::menu::MenuState,
    /// The menu for a person right-clicked outside the People page (#144) and its
    /// keys.
    pub(crate) person_menu: crate::ui::menu::ContextMenu<crate::person_menu::PersonMenuTarget>,
    /// Channels a first hello is on its way to (`first_moves`).
    pub(crate) saying_hello: HashSet<ChannelId>,
    /// What the last press clicked, for a double-click.
    pub(crate) first_click: crate::double_click::FirstClick,
    /// The voice room the pointer is on, and how long its Join has shown there.
    pub(crate) pointed_room: Option<(ChannelId, crate::ui::steady::Steady)>,
    /// The card of the voice room the pointer rests on.
    pub(crate) card_beside: crate::room_row::CardBeside,
    /// Whose + or Aa menu is open: the channel's composer's, or the thread's.
    pub(crate) tools_for: ComposeTarget,
    /// A person's profile card, when one is open (#145).
    pub(crate) profile_card: crate::profile_card::ProfileCards,
    /// The poll whose author menu is open (#161).
    pub(crate) poll_menu: crate::ui::menu::ContextMenu<MessageId>,
    /// The message whose More menu is open (#166).
    pub(crate) row_menu: crate::ui::menu::ContextMenu<crate::message_row::RowMenu>,
    /// The row the keyboard is on (#238), in the channel's list or the thread's.
    pub(crate) row_cursor: Option<crate::message_row::RowCursor>,
    /// Which message list has focus, if one does: its keyboard row shows its bar.
    pub(crate) rows_focused: Option<ComposeTarget>,
    /// On its Remind me page: "Only if nobody replies" is on.
    pub(crate) remind_unless_replied: bool,
    /// The open channel you marked unread: it isn't marked read again while you stay.
    pub(crate) kept_unread: Option<ChannelId>,
    pub(crate) catch_up: crate::catch_up::CatchUp,
    /// Around the channel's composer and the thread's: whether the keys are inside.
    pub(crate) composer_focus: FocusHandle,
    pub(crate) thread_composer_focus: FocusHandle,
    /// A workspace's menu, from its name or its icon (`workspace_menu.rs`).
    pub(crate) workspace_menu: crate::ui::menu::ContextMenu<crate::workspace_menu::MenuFor>,
    /// How you're shown, from the badge on your picture (`profile_bar.rs`).
    pub(crate) status_menu: crate::ui::menu::ContextMenu<()>,
    pub(crate) rail: crate::rail::Rail,
    pub(crate) pointed: crate::rail::Pointed,
    /// The channel's header: its ⋯, and how wide it is.
    pub(crate) header: crate::channel_header::ChannelHeader,
    /// A channel's menu (right-click menus, slice 1): which channel, where, what page.
    pub(crate) channel_menu:
        crate::ui::menu::ContextMenu<crate::channel_menu::opening::ChannelMenuTarget>,
    /// The channels in their sections: what's folded, dragged and quiet.
    pub(crate) channel_list: crate::channel_sections::ChannelList,
    /// When the soonest mute for a while ends, and the timer that reads the lists then.
    pub(crate) mute_end_watch: Option<(time::OffsetDateTime, Task<()>)>,
    /// The polls whose voters are shown ("See who voted").
    pub(crate) poll_voters: crate::poll_card::ShownVoters,
    /// The toast over the page ("Muted #general. Undo").
    pub(crate) toasts: crate::ui::toast::Toasts<Shell>,
    /// The toast that offers to take a message back, and which message.
    pub(crate) undo_offered: Option<(u64, yapp_domain::ClientMessageId)>,
    /// What a screen reader says as it comes to the open channel.
    pub(crate) news: crate::news_said::News,
    /// The call's details over the voice bar's connection bars.
    pub(crate) call_details: crate::call_details::CallDetails,
    /// The call's sounds, and who played what.
    pub(crate) soundboard: crate::soundboard::Soundboard,
    /// Who plays what, over the chat.
    pub(crate) game_row: crate::games::row::GameRow,
    pub(crate) play_cards: crate::games::cards::PlayCards,
    /// The game that stands in this window.
    pub(crate) game_inside: crate::games::inside::GameInside,
    /// What's drawn from the call's numbers, made once per draw: a new sample redraws
    /// only if it changes this.
    pub(crate) call_figures: crate::call_delay::CallFigures,
    /// Decides when this device has been left alone.
    pub(crate) idle: crate::idle::IdleWatch,
    pub(crate) workspaces: Vec<WorkspaceView>,
    /// Direct-message conversations, newest first; shown with every workspace.
    pub(crate) directs: Vec<DirectView>,
    /// The message requests page, while it has the main area (see `dm_requests.rs`).
    pub(crate) requests: Option<crate::dm_requests::OpenRequests>,
    /// How many message requests wait, for the sidebar.
    pub(crate) requests_waiting: usize,
    /// The Friends page, while it has the main area (see `friends.rs`).
    pub(crate) friends: Option<crate::friends::OpenFriends>,
    /// What needs you: its number, and the page over the main area (see `activity.rs`).
    pub(crate) activity: crate::activity::Activity,
    /// What's yours and no workspace's, and its sidebar.
    pub(crate) yours: crate::your_place::YourPlace,
    /// What's coming: the page, and what the cards need (see `channel_events.rs`).
    pub(crate) events: crate::channel_events::Events,
    /// The Docs page, from when it was first opened (see `docs.rs`).
    pub(crate) docs: Option<crate::docs::Docs>,
    /// There's a "Your copy" of a doc: Docs is there for it even when you're in no workspace.
    pub(crate) has_doc_copies: bool,
    /// Your friends and friend requests, as client-core last held them.
    pub(crate) friend_lists: yapp_protocol::friends::FriendsResponse,
    /// Whether friends show at all (see `friends::shown`).
    pub(crate) friends_shown: bool,
    /// Friend actions on their way from a menu or card, by whom they're about: a second
    /// click on the same one is ignored until the first answers.
    pub(crate) friend_acting: HashSet<(UserId, crate::friends::FriendAction)>,
    /// An Add friend dialog closed while its send was on its way: kept until the answer,
    /// which shows as a toast.
    pub(crate) add_friend_sending: Option<(Entity<crate::friends::AddFriendDialog>, Subscription)>,
    /// The conversation whose call stage you folded down to a strip of faces: only that
    /// one, so another call (or this one, once you've moved on) starts unfolded.
    pub(crate) stage_folded: Option<ChannelId>,
    /// The keys on your call's bar, and its More.
    pub(crate) call_bar: crate::call_controls::CallBar,
    /// Talking aside in your call (`aside.rs`).
    pub(crate) aside: crate::aside::Asides,
    /// Asking a bot aloud there (`ask.rs`).
    pub(crate) ask: crate::ask::Asks,
    pub(crate) ai_field: crate::ai_field::AiField,
    /// The modifiers last heard of while a key to talk was held.
    pub(crate) modifiers_heard: gpui::Modifiers,
    /// What the call stage keeps between draws: its height, and where its tiles stand.
    pub(crate) stage_look: crate::stage::Standing,
    /// The menu of a share's or a terminal's tile, small or large.
    pub(crate) tile_menu: crate::stage::TileMenu,
    /// What lies on a large picture (`watch_and_talk/over_picture.rs`).
    pub(crate) over_picture: crate::watch_and_talk::over_picture::OverPicture,
    /// What the sign that you share opens (`one_sign.rs`).
    pub(crate) sign_menu: crate::one_sign::SignMenu,
    /// Whether your tiles say what the line would.
    pub(crate) in_sight: crate::one_sign::InSight,
    /// Those who share a sound, to choose whom to hear, and whom you do.
    pub(crate) listen_menu: crate::listen_together::ListenMenu,
    pub(crate) hearing: crate::listen_together::Hearing,
    /// The presses on what fills the main area.
    pub(crate) large_press: crate::watch_and_talk::Presses,
    pub(crate) closer: crate::watching::closer::Closer,
    /// Where the bars at the top of the main area ended when last drawn.
    pub(crate) bars_end: Rc<Cell<gpui::Pixels>>,
    /// What a toast keeps clear of.
    pub(crate) toast_room: crate::toasting::ToastRoom,
    /// When you started a call, for who it's still ringing.
    pub(crate) ring_clock: crate::stage::RingClock,
    /// The cards of the calls ringing you now (`calls`).
    pub(crate) ring_cards: Vec<crate::calls::RingCard>,
    pub(crate) cards: crate::settings_popup::Cards,
    pub(crate) ws_ix: usize,
    pub(crate) channel: Option<ChannelId>,
    pub(crate) list: Option<MessageList>,
    pub(crate) list_error: Option<String>,
    /// The message you were brought to, marked for a moment, and how many there were.
    pub(crate) found: Option<crate::small_moves::Found>,
    pub(crate) times_found: usize,
    /// Messages from people you blocked that you chose to see anyway (local ids).
    pub(crate) shown_anyway: HashSet<i64>,
    /// Text selected by mouse, possibly across several messages.
    pub(crate) text_selection: Option<TextSelection>,
    /// The channel's composer.
    pub(crate) composer: crate::composer::ComposerState,
    /// The thread open beside the channel, in place of the details panel.
    pub(crate) thread: Option<crate::thread_panel::ThreadPanel>,
    /// The thread that was open, until it's back in its card.
    pub(crate) thread_leaves: Option<crate::thread_panel::ThreadPanel>,
    /// The open channel's posts, when it's a forum (forum slice 1b).
    pub(crate) forum: Option<crate::forum_view::ForumView>,
    /// The channel you were in went (`channel_gone.rs`): none is open until you choose.
    pub(crate) gone: Option<crate::channel_gone::ChannelGone>,
    pub(crate) last_call: crate::channel_gone::LastCall,
    /// The composer focused last, which Escape and the emoji button act on.
    pub(crate) writing_in: crate::composer::ComposeTarget,
    pub(crate) drafts: crate::drafts::DraftStore,
    /// The line under the composer when something didn't work.
    pub(crate) composer_notice: Option<crate::composer_notice::ComposerNotice>,
    /// The workspaces whose welcome page opened by itself this run (beta slice 6).
    pub(crate) welcome_shown: crate::welcome_page::ShownThisRun,
    /// An invite is asked about over the whole window, by what's around the shell.
    invite_over: bool,
    /// Counts a wait under the composer down, and clears it when it's over.
    pub(crate) notice_ticker: Option<Task<()>>,
    /// Counts down the last seconds alone in a call (`alone.rs`).
    pub(crate) alone_ticker: Option<Task<()>>,
    /// Redraws while slow mode counts down or a time-out is due to end (beta slice 5b).
    pub(crate) peace_ticker: Option<Task<()>>,
    /// A workspace whose joins spiked, and how many joined: a lockdown is suggested
    /// there until it starts or you dismiss it.
    pub(crate) lockdown_suggested: Option<(WorkspaceId, u32)>,
    /// Redraws while someone in the open channel is typing, so they drop off in time.
    pub(crate) typing_ticker: Option<Task<()>>,
    /// The threads you follow and their unread replies.
    pub(crate) followed: crate::thread_follows::ThreadUnread,
    /// The message being edited in place.
    pub(crate) editing: Option<Editing>,
    /// Where the keys may be as an edit goes with its message.
    pub(crate) keys_of_lost: crate::edit_lost::KeysOfLost,
    /// What such edits had, and what wasn't sent, that found no room in the message box, to
    /// copy.
    pub(crate) lost_edits: Option<crate::edit_lost::LostEdits>,
    /// Edits with changes, left with the chat or thread they're in.
    pub(crate) edits_left: Vec<Editing>,
    /// The selection bar was drawn: text was selected in a message input.
    pub(crate) selection_bar: bool,
    /// Hosts whose links you've said yes to opening, this session (`links.rs`).
    pub(crate) trusted_hosts: std::collections::HashSet<String>,
    /// Where you had read the open channel up to when you opened it (the "New
    /// messages" line goes after it); `None` if nothing was unread.
    pub(crate) new_after: Option<Seq>,
    /// How far you've got in what's unread here, and where the list's rows were last
    /// drawn (`catching_up.rs`).
    pub(crate) catching_up: crate::catching_up::CatchingUp,
    pub(crate) drawn_rows: crate::catching_up::DrawnRows,
    /// Whether the window has focus: reading only counts while it does.
    pub(crate) window_active: bool,
    /// Files picked or dropped to go with the next message.
    /// The ⇧⌘J palette, while it's open (#165).
    pub(crate) actions: Option<crate::composer_palette::ActionsPalette>,
    /// Pasted images' temporary copies, by path, while a draft holds them.
    pub(crate) pasted: HashMap<PathBuf, tempfile::TempDir>,
    /// Which of the drafts' files are pictures that can be shown.
    pub(crate) draft_pictures: crate::draft_pictures::DraftPictures,
    /// The channel composer's drafts in the channels you're not in (#165).
    pub(crate) parked_drafts: yapp_client_core::composer::Drafts,
    /// GIFs picked to go with the next message, one per channel.
    pub(crate) draft_gifs: crate::draft_gif::DraftGifs,
    /// Where a draft with files or a GIF is being sent (another send from there waits
    /// for it): a channel, or a thread.
    pub(crate) sending: HashSet<Timeline>,
    /// The voice message being recorded, listened to or sent.
    pub(crate) voice_messages: crate::voice_message::VoiceMessages,
    /// The video that plays in a message.
    pub(crate) video_player: crate::video_message::VideoPlayer,
    /// Local copies of messages' files, as fetched.
    pub(crate) local_files: HashMap<AttachmentId, LocalFile>,
    /// The moving pictures here, as far as they've played.
    pub(crate) pictures: crate::gif_play::Pictures,
    /// Local copies of profile pictures and banners, as fetched.
    pub(crate) profile_images: ProfileImages,
    /// What's under the open workspace's name.
    pub(crate) look_banners: LookBanners,
    pub(crate) channel_members: crate::details::ChannelMembers,
    pub(crate) ahead: crate::ahead::Ahead,
    /// What the details panel says of the open channel.
    pub(crate) going_on: crate::details::GoingOn,
    /// Who the details panel lists, the agents and apps, and what they scroll in.
    pub(crate) details_people: Rc<People>,
    pub(crate) details_agents: Rc<People>,
    pub(crate) details_apps: Rc<People>,
    pub(crate) agents_here: crate::agents_here::AgentsHere,
    pub(crate) agents_beside: crate::details::AgentsBeside,
    /// The next of the sentences there that ends.
    pub(crate) details_sentence_ends: crate::status_sentence::EndTimer,
    pub(crate) details_scroll: ScrollHandle,
    /// Where the list of channels is scrolled to.
    channels_scroll: ScrollHandle,
    /// How long each Join has shown there.
    pub(crate) details_joins: HashMap<ChannelId, crate::ui::steady::Steady>,
    /// The open channel's workspace's roles, for deleting others' messages.
    pub(crate) member_roles: crate::member_roles::MemberRoles,
    /// Who is kept out of the open channel, for the menus of people there.
    pub(crate) kept_out_here: crate::keeping_out::known::KeptOutHere,
    /// Who the private voice rooms are for.
    pub(crate) room_members: crate::voice_host::RoomMembers,
    /// Someone being dragged to another voice room.
    pub(crate) person_dragging: Option<crate::voice_host::PersonDragging>,
    /// The call connecting here, and whether to say so yet.
    pub(crate) connecting: crate::connecting::Connecting,
    /// Someone moved you: the notice that says so.
    pub(crate) moved: crate::moved::MoveNotice,
    pub(crate) call_lost: Option<crate::call_lost::CallLost>,
    /// "How was the call?"
    pub(crate) call_question: crate::call_question::CallQuestion,
    /// The open channel's workspace's apps, for their cards.
    pub(crate) workspace_apps: crate::workspace_apps::WorkspaceApps,
    /// GIF files, in memory only, shared with the picker.
    pub(crate) gif_images: Entity<crate::gif_images::GifImages>,
    /// Favorite GIFs, in memory for drawing.
    pub(crate) gif_library: Entity<crate::gif_library::GifLibrary>,
    /// The question open in the confirm dialog, over everything else.
    pub(crate) confirming: Option<crate::confirming::Confirming>,
    pub(crate) quick_reactions: crate::reactions::QuickReactions,
    /// The emoji you reacted with last, since the app started, for `.` on a message.
    pub(crate) last_reaction: Option<yapp_domain::ReactionEmoji>,
    /// The row (local id) the pointer is on, and the row whose toolbar it's on (the
    /// toolbar reaches above its row). Together they decide which toolbar is drawn.
    pub(crate) hovered_row: Option<i64>,
    pub(crate) over_toolbar: Option<i64>,
    /// When the system's reduced-motion setting was last read.
    motion_checked: Option<Instant>,
    /// Workspaces' custom emoji, as loaded.
    pub(crate) custom_emoji: crate::custom_emoji::CustomEmoji,
    /// Sticker lists fetched for suggestions.
    pub(crate) known_stickers: crate::sticker_suggestions::KnownStickers,
    /// Who can read each channel opened, for `@` suggestions.
    pub(crate) channel_people: HashMap<ChannelId, Vec<yapp_protocol::http::UserDto>>,
    pub(crate) people_fetches: crate::mentions::PeopleFetches,
    /// What drawing widgets and message cards keeps between frames.
    pub(crate) nodes: crate::app_nodes::NodeState,
    /// Apps' commands in each channel opened, for `/` suggestions (see `app_commands.rs`).
    pub(crate) channel_commands: HashMap<ChannelId, Vec<yapp_protocol::interactions::CommandDto>>,
    pub(crate) command_fetches: crate::app_commands::CommandFetches,
    /// What you picked lately from the composer's suggestions: ranked higher next time,
    /// also after a restart (`Shell::keep_picks`).
    pub(crate) suggestion_recents: yapp_client_core::composer::Recents,
    /// The pointer is on the answer cards above the composer: they don't fade meanwhile.
    pub(crate) answer_cards_held: bool,
    /// Redraws when the next answer card fades (see `app_components.rs`).
    pub(crate) answer_card_fade: Option<Task<()>>,
    /// Redraws when what shows of a use of an app changes by itself.
    pub(crate) interactions_redraw: Option<Task<()>>,
    /// Apps' widgets in each channel opened, for the Details panel (see `app_widgets.rs`).
    pub(crate) channel_widgets: HashMap<ChannelId, Vec<yapp_protocol::widgets::WidgetDto>>,
    /// The panels bots keep in the open channel, and the one that's open.
    pub(crate) panels: crate::panels::Panels,
    /// The select on a bot's message whose options are open: the message, its id.
    pub(crate) open_select: Option<(yapp_domain::MessageId, String)>,
    modal: Option<Modal>,
    /// What had the keys as the settings opened (`settings_popup.rs`).
    before_settings: Option<FocusHandle>,
    /// The same once they closed, until it's drawn again.
    pub(crate) back_from_settings: Option<FocusHandle>,
    /// The role you're trying out, if you are.
    pub(crate) trying_out: Option<crate::trying_out::TryingOut>,
    pub(crate) connection: ConnectionState,
    /// It was lost only just, which isn't shown yet (`connection.rs`).
    pub(crate) short_drop: Option<crate::connection::ShortDrop>,
    /// It was lost for longer than that, and isn't back.
    pub(crate) cut_off: bool,
    /// Where you left off, kept on this device: each workspace's channel and the details
    /// panel (`coming_back.rs`).
    pub(crate) left_at: yapp_client_core::LeftAt,
    /// The places you were reading at in the channels you're not in.
    pub(crate) places: HashMap<ChannelId, crate::coming_back::Place>,
    pub(crate) focus: FocusHandle,
    pub(crate) list_focus: FocusHandle,
    /// The summary under the message whose thread was opened last, which takes focus
    /// back when the thread closes.
    pub(crate) thread_return: crate::thread_panel::ThreadReturn,
    pub(crate) tz: TimeZone,
    loading_older: bool,
    pub(crate) history_complete: HashSet<ChannelId>,
    /// Views of channels visited before, kept across switches (see `views.rs`).
    views: HashMap<ChannelId, TimelineView>,
    pub(crate) probe: Rc<Cell<Option<Instant>>>,
    /// Rings, joins, mute and messages (see `sounds.rs`).
    pub(crate) sounds: crate::sounds::Sounds,
    /// Checks back when a call you started would stop ringing unanswered.
    pub(crate) call_timeout: Option<Task<()>>,
    /// Messages and calls for you while you aren't looking (see `notifications.rs`);
    /// `None` when this run shows none.
    pub(crate) notifications: Option<crate::notifications::Notices>,
    /// Your screen share, as the sign that you share follows it (see `share.rs`).
    pub(crate) your_share: crate::share::YourShare,
    /// The second one, beside it.
    pub(crate) your_second_share: crate::share::YourShare,
    /// The sound you share without a picture, likewise (see `only_sound.rs`).
    pub(crate) your_sound: crate::only_sound::YourSound,
    /// How many joins and leaves of a call are on their way.
    pub(crate) voice_jobs: usize,
    /// The newest picture of each share you watch (see `share_video.rs`).
    pub(crate) share_videos: crate::share_video::Videos<ShareId>,
    /// Whose share you enlarged to fill the main area (see `watching.rs`).
    pub(crate) enlarged_share: Option<ShareId>,
    /// The share whose picture got smaller because of the connection, until you close that.
    pub(crate) share_made_smaller: Option<ShareId>,
    /// Your camera, as the app tells you why it stopped (see `camera.rs`).
    pub(crate) your_camera: crate::camera::YourCameraNote,
    /// What of yours in the call ended while the app was out of your sight.
    pub(crate) ended_unseen: crate::ended_unseen::EndedUnseen,
    /// The newest picture of each camera drawn in your call (see `camera_view.rs`).
    pub(crate) camera_videos: crate::share_video::Videos,
    /// The tiles of your call that are out in windows of their own (`pop_out`).
    pub(crate) pop_outs: crate::pop_out::PopOuts,
    /// Whose camera you enlarged to fill the main area; one thing fills it at a time.
    pub(crate) enlarged_camera: Option<UserId>,
    /// Terminals shared in your call, yours among them (see `terminals.rs`).
    pub(crate) terminals: crate::terminals::Terminals,
    /// What had the keys before something was enlarged over it (`escape.rs`).
    pub(crate) keys_before_enlarged: Option<crate::escape::KeysBefore>,
    /// Something large is alone in the window (`watch_and_talk.rs`).
    pub(crate) only_picture: bool,
    /// The open thread was in sight at the last draw (`watch_and_talk.rs`).
    pub(crate) thread_was_seen: bool,
    /// How big the window was at the last draw, in points.
    pub(crate) window_is: Size<f32>,
    pub(crate) chat_place_menu: crate::watch_and_talk::chat_place::ChatPlaceMenu,
    /// What you sent, on its way to its row.
    pub(crate) landings: crate::landing::Landings,
    pub(crate) pictures_sent: crate::in_pieces::PicturesSent,
    pub(crate) still_sending: crate::still_sending::StillSending,
    /// Who just joined your call, and the side panel just opened (`small_moves.rs`).
    pub(crate) stepped_in: crate::small_moves::SteppedIn,
    pub(crate) side_panel: crate::small_moves::SidePanel,
    pub(crate) beside: crate::beside_chat::BesideChat,
    /// The sidebar beside the page, away or over it (`sidebar.rs`).
    pub(crate) sidebar: crate::sidebar::Sidebar,
    /// The box of your call (`live_call.rs`) has no picture of a share now, and when that was
    /// last a new one.
    pub(crate) call_card_folded: bool,
    pub(crate) call_card_pictured: Option<Instant>,
    /// Whether you folded or opened the picture in the box of your call, and of which share.
    pub(crate) call_share_fold: Option<(crate::live_call::Begun, bool)>,
    /// The keys on the button that does.
    pub(crate) call_fold_keys: FocusHandle,
    /// The screen you watch, in the corner of what you read (`call_in_view.rs`).
    pub(crate) call_in_view: crate::call_in_view::CallInView,
    /// Who's in your call, in its box.
    pub(crate) call_faces: crate::call_faces::CallFaces,
    /// Holds the keys where the notice of a new version was put away (`update_notice.rs`).
    pub(crate) update_notice: FocusHandle,
    /// The rail, the sidebar, the messages and what's beside them, each drawn again only
    /// when something changed (see `sections.rs`).
    pub(crate) sections: crate::sections::Sections,
    /// Over the sidebar, the rings of whoever is speaking (see `lit_faces.rs`).
    pub(crate) lit_faces: crate::lit_faces::LitFaces,
    /// The reactions thrown in your call (see `thrown.rs`).
    pub(crate) thrown: crate::thrown::Thrown,
    /// What this window threw.
    #[cfg(test)]
    pub(crate) threw: Vec<yapp_protocol::thrown::ThrowReactionRequest>,
    /// The image open in the viewer over everything (see `image_viewer.rs`).
    pub(crate) image_viewer: Option<crate::image_viewer::ImageViewer>,
    /// The menu of the picture in it.
    pub(crate) picture_menu: crate::ui::menu::ContextMenu<crate::image_viewer::menu::PictureMenu>,
    /// You hid your own shares' tiles, each by its slot; the first's is kept on this device.
    pub(crate) your_share_hidden: [bool; 2],
    /// Crash reports waiting for the person's answer (see `crash_offer.rs`).
    pub(crate) crash_offer: Option<crate::crash_offer::CrashOffer>,
    /// The after-crash sheet showed this run: it asks once.
    pub(crate) crash_asked: bool,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

/// Whether `:)` becomes an emoji as you write, as Settings says now.
pub(crate) fn wants_short_emoji(client: &ClientHandle) -> impl Fn() -> bool + use<> {
    let client = client.clone();
    move || client.short_emoji()
}

impl Shell {
    /// The chat for a signed-in (or fixture) client. Marks `interactive` at the first
    /// paint and then starts the benchmark, if one was asked for.
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        fixture: bool,
        bench: Option<bench::Mode>,
        probe: Rc<Cell<Option<Instant>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = crate::appearance::theme(window, cx);
        let composer = cx.new(|cx| {
            TextInput::new("Message", input_colors(&theme), cx)
                .multiline(10)
                .of_kind(crate::message_row::COMPOSER_KIND)
                .takes_tab()
                .accepts_files()
                .formatted(rich_colors(&theme))
                .short_emoji(wants_short_emoji(&client))
        });
        let gif_images = cx.new(|_| crate::gif_images::GifImages::new(client.clone(), rt.clone()));
        let gif_library =
            cx.new(|_| crate::gif_library::GifLibrary::new(client.clone(), rt.clone()));
        // A fixture starts the same every time.
        let left_at = match fixture {
            true => Default::default(),
            false => client.left_at(),
        };
        let mut subs = vec![
            cx.observe(&gif_images, |_, _, cx| cx.notify()),
            cx.observe(&gif_library, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |this, window, cx| this.retheme(window, cx)),
            cx.observe_global_in::<crate::appearance::Chosen>(window, |this, window, cx| {
                this.retheme(window, cx)
            }),
            cx.subscribe_in(&composer, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.observe_global::<crate::text_input::YouWrote>(|this, _| {
                this.game_inside.you_did_something()
            }),
            // A key that's a command never comes to the listeners of the page.
            cx.observe_keystrokes(|this, _, _, cx| this.you_are_here(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                this.run_moved_notice(cx);
                this.run_lost_call_notice(cx);
                this.run_call_question(cx);
                if this.window_active {
                    this.sight_changed(false, cx);
                    this.game_out_of_sight(false, cx);
                    crate::motion::less::refresh(&mut this.motion_checked, cx);
                    this.ask_was_this_you(window, cx);
                } else {
                    crate::keys::window_left(cx);
                    this.first_click.forget();
                    this.game_inside.you_did_something();
                    this.tell_your_game(window, cx);
                    this.let_go_of_talk_key();
                    this.let_go_of_aside();
                    this.ask_put_away(cx);
                    this.note_mentions_seen();
                    this.look_when_away(cx);
                }
                this.see_doc_mentions(cx);
                this.mark_seen_if_watching(cx);
                this.tell_card(cx);
            }),
            cx.on_focus_lost(window, |this, window, cx| this.keep_the_keys(window, cx)),
            // Out of sight nothing is drawn, so this is said here: others' cameras and your
            // own share's picture pause, and come back with the redraw.
            cx.observe_window_visibility(window, |this, visibility, window, cx| {
                if visibility.is_visible() {
                    this.game_out_of_sight(false, cx);
                }
                this.tell_your_game(window, cx);
                this.call_in_view.sight_is(visibility.is_visible());
                this.follow_cameras(window);
                this.pop_outs_ask(cx);
                this.follow_your_preview(window);
                this.mind_voice_message_sight(window, cx);
                this.mind_video_sight(window, cx);
                this.settle_live_lines(window, cx);
                cx.notify();
            }),
            cx.observe_global::<crate::lifecycle::PutAway>(|this, cx| {
                // A key that comes up from here on isn't seen.
                this.let_go_of_talk_key();
                this.let_go_of_aside();
                this.ask_put_away(cx);
                this.camera_put_away(*cx.global(), cx);
                this.share_put_away(*cx.global(), cx);
                this.terminal_put_away(*cx.global(), cx);
                this.voice_messages_put_away(cx);
                this.game_out_of_sight(true, cx);
                this.pause_video(cx);
                this.sight_changed(true, cx);
            }),
            cx.observe_global::<crate::screen_lock::TellsOfLocks>(|_, cx| cx.notify()),
            cx.subscribe_in(&composer, window, |this, _, _: &EmptyUp, window, cx| {
                // In a command's form or after its chip, ↑ in an empty field isn't "edit
                // your last".
                if !this.has_form(ComposeTarget::Channel) && this.composer.command().is_none() {
                    this.edit_last(ComposeTarget::Channel, window, cx)
                }
            }),
            cx.subscribe(&composer, |this, _, pasted: &PastedFiles, cx| {
                this.add_pasted(ComposeTarget::Channel, pasted.0.clone(), cx)
            }),
            cx.subscribe(&composer, |this, _, _: &Changed, cx| {
                this.composer_typed(ComposeTarget::Channel, cx)
            }),
            cx.subscribe(&composer, |this, _, _: &BackspaceAtStart, cx| {
                this.unchip_command(ComposeTarget::Channel, cx)
            }),
            cx.subscribe_in(&composer, window, |this, _, _: &BackTabbed, window, cx| {
                this.options_back(ComposeTarget::Channel, window, cx)
            }),
            cx.subscribe(&composer, |this, input, _: &CaretMoved, cx| {
                this.selection_moved(&input, cx);
                this.refresh_suggestions(ComposeTarget::Channel, cx)
            }),
            cx.subscribe_in(&composer, window, |this, _, key: &Navigate, window, cx| {
                this.list_key(ComposeTarget::Channel, key.0, window, cx)
            }),
            cx.subscribe_in(&composer, window, |this, _, _: &Cancel, window, cx| {
                this.escape(window, cx);
            }),
            cx.on_focus(&composer.focus_handle(cx), window, |this, _, _| {
                this.writing_in = ComposeTarget::Channel;
                if let Some(e) = this.editing.as_mut() {
                    e.typing_here = false;
                }
            }),
        ];
        let list_focus = cx.focus_handle();
        subs.extend(Shell::watch_rows_focus(
            &list_focus,
            ComposeTarget::Channel,
            window,
            cx,
        ));
        let drafts = crate::drafts::DraftStore::new(&rt, client.clone());
        let your_share_hidden = [client.your_share_hidden(); 2];
        let game_inside = crate::games::inside::GameInside::new(&client, cx);
        let terminals = crate::terminals::Terminals::new(client.your_terminal_hidden());
        let stage_look = crate::stage::Standing::new(
            client.stage_share(),
            client.chat_place(),
            client.arranged_rooms(),
        );
        // As this device last knew them, until the server's list arrives.
        let followed = crate::thread_follows::ThreadUnread::held(&client);
        let suggestion_recents = client.recent_picks();
        let channel_list = crate::channel_sections::ChannelList::new(&client, cx);
        let voice_messages = crate::voice_message::VoiceMessages::new(&client, cx.focus_handle());
        let yours = crate::your_place::YourPlace::new(&client, fixture);
        let has_doc_copies = client.doc_copies().is_ok_and(|copies| !copies.is_empty());
        let details_scroll = ScrollHandle::default();
        let mut shell = Shell {
            theme,
            rt,
            load_error: None,
            // What it really is comes once this listens (`Shell::follow_connection`).
            connection: ConnectionState::Connecting,
            short_drop: None,
            cut_off: false,
            client,
            fixture,
            signing_out: false,
            leaving: Default::default(),
            my_sentence_ends: Default::default(),
            presence_choice: Default::default(),
            send_menu: Default::default(),
            send_menu_keys: crate::ui::menu::MenuState::new(cx),
            add_menu: Default::default(),
            add_menu_keys: crate::ui::menu::MenuState::new(cx),
            format_menu: Default::default(),
            format_menu_keys: crate::ui::menu::MenuState::new(cx),
            person_menu: crate::ui::menu::ContextMenu::new(cx),
            saying_hello: HashSet::new(),
            first_click: Default::default(),
            pointed_room: None,
            card_beside: Default::default(),
            tools_for: ComposeTarget::Channel,
            profile_card: Default::default(),
            poll_menu: crate::ui::menu::ContextMenu::new(cx),
            row_menu: crate::ui::menu::ContextMenu::new(cx),
            row_cursor: None,
            rows_focused: None,
            remind_unless_replied: false,
            kept_unread: None,
            catch_up: crate::catch_up::CatchUp::new(cx),
            composer_focus: cx.focus_handle(),
            thread_composer_focus: cx.focus_handle(),
            workspace_menu: crate::ui::menu::ContextMenu::new(cx),
            status_menu: crate::ui::menu::ContextMenu::new(cx),
            rail: crate::rail::Rail::new(cx),
            pointed: Default::default(),
            header: crate::channel_header::ChannelHeader::new(cx),
            channel_menu: crate::ui::menu::ContextMenu::new(cx),
            channel_list,
            mute_end_watch: None,
            poll_voters: Default::default(),
            toasts: Default::default(),
            undo_offered: None,
            news: Default::default(),
            call_details: crate::call_details::CallDetails::new(cx),
            soundboard: Default::default(),
            game_row: crate::games::row::GameRow::new(cx),
            play_cards: crate::games::cards::PlayCards::new(cx),
            game_inside,
            call_figures: Default::default(),
            idle: crate::idle::IdleWatch::new(Instant::now()),
            workspaces: Vec::new(),
            directs: Vec::new(),
            yours,
            requests: None,
            friends: None,
            activity: Default::default(),
            events: crate::channel_events::Events::new(cx),
            docs: None,
            has_doc_copies,
            friend_lists: crate::friends::no_lists(),
            friends_shown: false,
            friend_acting: HashSet::new(),
            add_friend_sending: None,
            requests_waiting: 0,
            stage_folded: None,
            call_bar: crate::call_controls::CallBar::new(cx),
            aside: crate::aside::Asides::new(window, cx),
            ask: crate::ask::Asks::new(window, cx),
            ai_field: crate::ai_field::AiField::new(cx),
            modifiers_heard: Default::default(),
            stage_look,
            tile_menu: crate::ui::menu::ContextMenu::new(cx),
            over_picture: crate::watch_and_talk::over_picture::OverPicture::new(cx),
            sign_menu: crate::ui::menu::ContextMenu::new(cx),
            in_sight: Default::default(),
            listen_menu: crate::ui::menu::ContextMenu::new(cx),
            hearing: Default::default(),
            large_press: Default::default(),
            closer: Default::default(),
            bars_end: Rc::default(),
            toast_room: Default::default(),
            ring_clock: Default::default(),
            ring_cards: Vec::new(),
            cards: crate::settings_popup::Cards::new(cx),
            ws_ix: 0,
            channel: None,
            list: None,
            list_error: None,
            found: None,
            times_found: 0,
            shown_anyway: HashSet::new(),
            text_selection: None,
            composer: crate::composer::ComposerState::new(composer),
            writing_in: ComposeTarget::Channel,
            thread: None,
            thread_leaves: None,
            forum: None,
            gone: None,
            last_call: Default::default(),
            drafts,
            composer_notice: None,
            welcome_shown: Default::default(),
            invite_over: false,
            notice_ticker: None,
            alone_ticker: None,
            peace_ticker: None,
            lockdown_suggested: None,
            typing_ticker: None,
            followed,
            editing: None,
            keys_of_lost: Default::default(),
            lost_edits: None,
            edits_left: Vec::new(),
            selection_bar: false,
            trusted_hosts: Default::default(),
            confirming: None,
            hovered_row: None,
            over_toolbar: None,
            quick_reactions: crate::reactions::QuickReactions::new(cx),
            last_reaction: None,
            channel_people: HashMap::new(),
            people_fetches: Default::default(),
            nodes: Default::default(),
            channel_commands: HashMap::new(),
            command_fetches: Default::default(),
            suggestion_recents,
            channel_widgets: HashMap::new(),
            panels: crate::panels::Panels::new(cx),
            open_select: None,
            answer_cards_held: false,
            answer_card_fade: None,
            interactions_redraw: None,
            custom_emoji: Default::default(),
            known_stickers: Default::default(),
            new_after: None,
            catching_up: Default::default(),
            drawn_rows: Default::default(),
            window_active: window.is_window_active(),
            motion_checked: None,
            actions: None,
            pasted: HashMap::new(),
            draft_pictures: Default::default(),
            parked_drafts: Default::default(),
            draft_gifs: Default::default(),
            sending: HashSet::new(),
            voice_messages,
            video_player: Default::default(),
            local_files: HashMap::new(),
            pictures: Default::default(),
            profile_images: ProfileImages::default(),
            look_banners: LookBanners::default(),
            channel_members: Default::default(),
            ahead: Default::default(),
            going_on: Default::default(),
            details_people: beside_a_channel(&details_scroll, cx),
            details_agents: beside_a_channel(&details_scroll, cx),
            details_apps: beside_a_channel(&details_scroll, cx),
            agents_here: Default::default(),
            agents_beside: Default::default(),
            details_sentence_ends: Default::default(),
            details_scroll,
            channels_scroll: ScrollHandle::new(),
            details_joins: HashMap::new(),
            member_roles: Default::default(),
            kept_out_here: Default::default(),
            room_members: Default::default(),
            person_dragging: None,
            connecting: Default::default(),
            moved: Default::default(),
            call_lost: None,
            call_question: Default::default(),
            workspace_apps: Default::default(),
            gif_images,
            gif_library,
            modal: None,
            before_settings: None,
            back_from_settings: None,
            trying_out: None,
            crash_offer: None,
            crash_asked: false,
            left_at,
            places: HashMap::new(),
            focus: cx.focus_handle(),
            list_focus,
            thread_return: crate::thread_panel::ThreadReturn::new(cx.focus_handle()),
            tz: TimeZone::system(),
            loading_older: false,
            history_complete: HashSet::new(),
            views: HashMap::new(),
            probe,
            // Never in tests (no audio hardware there) or a fixture.
            sounds: crate::sounds::Sounds::new(
                !cfg!(test) && !fixture && crate::sounds::Sounds::allowed_by_env(),
            ),
            call_timeout: None,
            // Never in tests or a fixture.
            notifications: (!cfg!(test) && !fixture).then(Default::default),
            your_share: Default::default(),
            your_second_share: crate::share::YourShare::second(),
            your_sound: Default::default(),
            voice_jobs: 0,
            share_videos: Default::default(),
            enlarged_share: None,
            your_camera: Default::default(),
            share_made_smaller: None,
            ended_unseen: Default::default(),
            camera_videos: Default::default(),
            pop_outs: crate::pop_out::PopOuts::new(cx),
            enlarged_camera: None,
            terminals,
            keys_before_enlarged: None,
            only_picture: false,
            thread_was_seen: false,
            window_is: window.viewport_size().map(f32::from),
            chat_place_menu: crate::ui::menu::ContextMenu::new(cx),
            landings: Default::default(),
            pictures_sent: Default::default(),
            still_sending: Default::default(),
            stepped_in: Default::default(),
            side_panel: Default::default(),
            beside: crate::beside_chat::BesideChat::new(cx),
            sidebar: crate::sidebar::Sidebar::new(cx),
            call_card_folded: false,
            call_share_fold: None,
            call_fold_keys: cx.focus_handle(),
            call_in_view: crate::call_in_view::CallInView::new(cx),
            call_faces: Default::default(),
            call_card_pictured: None,
            update_notice: cx.focus_handle(),
            sections: crate::sections::Sections::new(cx),
            lit_faces: crate::lit_faces::LitFaces::new(cx),
            thrown: Default::default(),
            #[cfg(test)]
            threw: Vec::new(),
            image_viewer: None,
            picture_menu: crate::ui::menu::ContextMenu::new(cx),
            your_share_hidden,
            _subs: {
                // The notice in the sidebar and the dots on Home and Settings follow the updater.
                if let Some(updates) = crate::updates::updates(cx) {
                    // The restart another session asked for went with it.
                    updates.update(cx, |u, _| u.take_back_restart());
                    subs.push(cx.observe(&updates, |_, _, cx| cx.notify()));
                }
                subs
            },
            _tasks: Vec::new(),
        };
        crate::quitting::asked_by(cx.weak_entity(), window.window_handle(), cx);
        shell.listen(window, cx);
        cx.on_release(|shell, cx| {
            shell.let_go_of_talk_key();
            shell.let_go_of_aside();
            shell.drop_ask();
            shell.look_banners.let_go(cx)
        })
        .detach();
        // However it quits: a notice's words are nowhere else.
        cx.on_app_quit(Shell::quits).detach();
        if !fixture {
            shell.watch_idle(cx);
        }
        shell.reload_workspaces();
        shell.requests_changed(cx);
        shell.friends_changed(cx);
        shell.activity_changed(cx);
        // What sounds compare against: opening the app plays nothing, and mentions
        // from before it opened aren't news.
        shell.observe_sounds(cx);
        if !shell.window_active {
            shell.note_mentions_seen();
        }
        shell.start_notifications(cx);
        // After an update, once: what's new in it. Never in tests or a fixture.
        if !cfg!(test) && !fixture {
            cx.defer_in(window, |this, window, cx| {
                this.whats_new_at_start(window, cx)
            });
        }
        if let Some((ws, ch)) = shell.initial_channel() {
            shell.ws_ix = ws;
            shell.select_channel(ch, cx);
        }
        shell.open_landing(cx);
        // It may have changed before the shell listened, and that event isn't coming.
        shell.follow_connection(cx);
        shell.focus_composer(window, cx);
        let this = cx.weak_entity();
        when_painted(
            window,
            shell.probe.clone(),
            Instant::now(),
            move |at, window, cx| {
                mark_at("interactive", at);
                if let Some(mode) = bench {
                    let _ = this.update(cx, |s, cx| s.start_bench(mode, window, cx));
                }
            },
        );
        crate::motion::less::refresh(&mut shell.motion_checked, cx);
        shell
    }

    /// Redraw the open dialog, which reads the client while rendering (Settings' Voice
    /// page, "Restart to update").
    pub(crate) fn redraw_modal(&self, cx: &mut Context<Self>) {
        for modal in self.open_dialogs() {
            let page = modal.view.entity_id();
            let app: &mut gpui::App = cx;
            app.notify(page);
        }
    }

    /// Sign out here: revoke the session, delete local data, back to sign-in.
    pub(crate) fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.end_session(None, cx);
    }

    /// Delete this device's session and data, then hand back to the sign-in screen. Also
    /// used when the server ends the session (signed out elsewhere, password changed):
    /// a device that was signed out remotely keeps nothing, but for another copy of the
    /// app that still uses it.
    pub(crate) fn end_session(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        if self.signing_out || self.fixture {
            return;
        }
        self.signing_out = true;
        // It would quit while what's kept here is being deleted.
        self.no_restart(cx);
        self.going_on.keep_only(|_| false);
        self.pointed.forget();
        // Before the server is asked: from here on no picture is taken or sent.
        crate::quick_capture::end(cx);
        // Nor does anyone's face or screen stay over other apps meanwhile.
        self.put_tiles_back(cx);
        self.video_player.end(cx);
        crate::video_message::decoder::sweep();
        self.voice_messages.drop_it();
        let client = self.client.clone();
        let username = client.user().username.clone();
        // Settings' Voice page may have the microphone open, and the camera's dialog shows
        // you: neither stays while the server takes its time.
        self.modal.take_if(|modal| modal.kind == ModalKind::Camera);
        self.drop_settings();
        let job = self.rt.spawn(client.logout());
        cx.spawn(async move |this, cx| {
            let left = job.await.unwrap_or(Err(ClientError::Closed));
            if let Err(e) = &left {
                eprintln!("yapp-gpui: signing out didn't delete everything here: {e}");
            }
            let notice = crate::leaving::notice(notice, &left);
            let _ = this.update(cx, |_, cx| cx.emit(SignedOut { username, notice }));
        })
        .detach();
        cx.notify();
    }

    /// Forward client events to the view. tokio's broadcast channel works on any
    /// executor, so this runs on GPUI's foreground executor.
    fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut rx = self.client.events();
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                let ev = match rx.recv().await {
                    Ok(ev) => Some(ev),
                    Err(RecvError::Lagged(_)) => None,
                    Err(RecvError::Closed) => break,
                };
                let handled = this.update_in(cx, |s, window, cx| {
                    s.on_event(ev, cx);
                    s.offer_crash_reports_if_due(window, cx);
                    s.ask_was_this_you(window, cx);
                });
                if handled.is_err() {
                    break;
                }
            }
        });
        self._tasks.push(task);
    }

    /// The page that runs a workspace, while it's open.
    pub(crate) fn run_panel(&self) -> Option<Entity<RunPanel>> {
        self.modal_view(ModalKind::Run)
    }

    /// `None`: events were dropped; refresh everything.
    pub(crate) fn on_event(&mut self, ev: Option<ClientEvent>, cx: &mut Context<Self>) {
        // A picture for a tile that is out is drawn there, and nowhere here.
        if self.pop_outs_heard(&ev, cx) {
            return;
        }
        self.follow_connecting(cx);
        if matches!(ev, None | Some(ClientEvent::VoiceChanged)) {
            self.follow_aside_call(cx);
            self.follow_ask_call(cx);
            self.restart_may_wait(cx);
        }
        match &ev {
            None => self.mind_edit_of_deleted(None, cx),
            Some(
                ClientEvent::MessagesChanged { channel_id }
                | ClientEvent::ThreadChanged { channel_id, .. },
            ) => self.mind_edit_of_deleted(Some(*channel_id), cx),
            Some(_) => {}
        }
        match ev {
            // Drawn where it's shown, with what's around it.
            Some(ClientEvent::LiveDocChanged(doc)) => self.live_doc_changed(Some(doc), cx),
            Some(ClientEvent::DocsChanged(workspace)) => self.doc_list_changed(workspace, cx),
            Some(ClientEvent::DocsOpenChanged(ws)) => self.docs_open_changed(ws, cx),
            Some(ClientEvent::DocCopiesChanged(new)) => self.doc_copies_changed(new, cx),
            // They're in For you: client-core reads them and says `InboxChanged`.
            Some(ClientEvent::DocMentionsChanged) => {}
            // Keeping the peace (beta slice 5b): drawn from the client on each render.
            // An open Events page is given whether you may make one.
            Some(ClientEvent::PeaceChanged { .. }) => {
                self.show_events(cx);
                cx.notify();
            }
            Some(ClientEvent::LockdownSuggested {
                workspace_id,
                joins,
            }) => {
                self.lockdown_suggested_in(workspace_id, joins);
                cx.notify();
            }
            // Held fetches them again, if it's there.
            Some(ClientEvent::HeldChanged { workspace_id }) => {
                if let Some(run) = self.run_panel() {
                    run.update(cx, |p, cx| p.held_changed(workspace_id, cx));
                }
                cx.notify();
            }
            // Rules started or stopped waiting (beta slice 6): drawn from the client on
            // each render.
            Some(ClientEvent::WelcomeChanged { .. }) => {
                cx.notify();
            }
            Some(ClientEvent::MessagesChanged { channel_id }) => {
                let unread_before = self.unread_of(channel_id);
                self.refresh_unread(channel_id);
                if self.directs.iter().any(|d| d.id == channel_id) {
                    self.yours.talked();
                }
                self.message_sound(channel_id, unread_before);
                self.notify_messages(channel_id, cx);
                if self.channel == Some(channel_id) {
                    self.refresh_list();
                    self.refresh_forum();
                    self.say_whats_new(cx);
                    self.going_on_changed(cx);
                    self.mark_seen_if_watching(cx);
                }
                // Its root, or reactions on its replies, may have changed.
                if self
                    .thread
                    .as_ref()
                    .is_some_and(|t| t.channel == channel_id)
                {
                    self.refresh_thread_list();
                }
                self.mind_what_is_heard(cx);
            }
            Some(ClientEvent::ReadChanged {
                channel_id,
                marked_unread,
            }) => self.read_changed(channel_id, marked_unread, cx),
            Some(ClientEvent::MutesChanged) => self.reload_workspaces(),
            Some(ClientEvent::ThreadChanged { channel_id, root }) => {
                // A reply moves its post up the forum's list.
                if self.forum.as_ref().is_some_and(|f| f.channel == channel_id) {
                    self.refresh_forum();
                }
                if self
                    .thread
                    .as_ref()
                    .is_some_and(|t| t.shows(channel_id, root))
                {
                    self.refresh_thread_list();
                }
                // Its unread, your read mark, and a sound if it's news for you.
                self.follows_changed(Some(channel_id), cx);
                self.mind_what_is_heard(cx);
            }
            // Summary lines' dots and the Threads count are read while rendering.
            Some(ClientEvent::ThreadFollowsChanged) => self.follows_changed(None, cx),
            // Names and pictures on messages come from the cache: re-read what's shown.
            Some(ClientEvent::UserChanged { user_id }) => {
                self.card_may_have_changed(Some(user_id), cx);
                if user_id == self.client.user_id() {
                    self.you_changed(cx);
                }
                self.channel_members.may_be_old();
                self.ahead.changed(None);
                self.who_is_there_changed(cx);
                self.workspace_apps.forget();
                self.agents_here.may_be_old();
                self.doc_user_changed(user_id, cx);
                self.refresh_list();
            }
            // Statuses are read while rendering (the open panel redraws with us); yours
            // going Do Not Disturb silences a ring.
            Some(ClientEvent::PresenceChanged) => {
                self.sounds.status_changed(&self.client);
                // Who's online couldn't be said before.
                self.ask_who_is_there(cx);
            }
            // Whose messages are hidden is read while rendering. An open card shows less, or
            // more, of someone; an open Events page is given what to show.
            Some(ClientEvent::BlocksChanged) => {
                self.card_may_have_changed(None, cx);
                // A share of theirs you had open has closed.
                self.forget_unwatched_videos(cx);
                self.mind_what_is_heard(cx);
                self.show_events(cx);
                self.ring_room_bells(cx);
                // Nothing of theirs is for you, or it is again.
                self.count_again(unread::CountAgain::Unread);
                self.friends_changed(cx);
                self.requests_changed(cx);
            }
            // The Members button's count is read while rendering; Reports fetches them
            // again, if it's there.
            Some(ClientEvent::ReportsChanged { workspace_id }) => {
                if let Some(run) = self.run_panel() {
                    run.update(cx, |p, cx| p.reports_changed(workspace_id, cx));
                }
                cx.notify();
            }
            Some(ClientEvent::ScheduledChanged { newly_failed }) => {
                self.scheduled_changed(&newly_failed, cx)
            }
            Some(ClientEvent::RemindersChanged { newly_due, cleared }) => {
                self.reminders_changed(&newly_due, &cleared, cx)
            }
            Some(ClientEvent::EventsChanged { newly_due, cleared }) => {
                self.notify_events(&newly_due, &cleared, cx);
                self.events_changed(cx)
            }
            // Settings › Account listens for it itself, while it's open.
            Some(ClientEvent::ExportChanged(_)) => {}
            // The sidebar's count and the open requests page.
            Some(ClientEvent::DmRequestsChanged) => self.requests_changed(cx),
            // The sidebar's For you row, red counts and the open For you page.
            Some(ClientEvent::InboxChanged) => self.activity_changed(cx),
            Some(ClientEvent::InboxChangeRefused { rows, done }) => {
                self.activity_refused(&rows, done, cx)
            }
            // The sidebar's Friends and the open Friends page.
            Some(ClientEvent::FriendsChanged) => self.friends_changed(cx),
            Some(ClientEvent::Waved { from, answers }) => self.waved(from, answers, cx),
            // Not drawn yet (docs/plans/2026-12-30-playing.md, slice 2).
            Some(ClientEvent::DoingChanged) => {}
            // What your agents do is read while rendering (`ai_field.rs`).
            Some(ClientEvent::AgentDoingChanged { channel_id }) => {
                if self.channel == Some(channel_id) {
                    cx.notify();
                }
            }
            // Settings › Account follows the list itself, while it's open; a new one is
            // asked about after any event (`passkey_added.rs`).
            Some(ClientEvent::PasskeysChanged) => {}
            // Asked about after any event too (`recovery_code_made.rs`).
            Some(ClientEvent::RecoveryCodeMade) => {}
            // Who is in voice is read while rendering; it may call for a sound. A share
            // that ended isn't watched any more: its last picture goes.
            Some(ClientEvent::VoiceChanged) => {
                self.follow_time_alone(cx);
                self.question_follows_call(self.last_call.is_leaving(), cx);
                (self.last_call).observe(self.client.voice_here(), Instant::now());
                self.tell_if_shut_out(cx);
                self.observe_sounds(cx);
                self.tell_of_move(cx);
                self.lost_call_follows_voice(cx);
                self.load_roles_in_voice(cx);
                self.friends_moved(cx);
                self.ring_room_bells(cx);
                // Where you are says whether there's still a way into an event's channel.
                self.show_events(cx);
                self.redraw_activity(cx);
                self.hearing_changed(cx);
                self.forget_unwatched_videos(cx);
                self.forget_unwatched_terminals();
                self.camera_dialog_follows_call(cx);
                self.sound_picker_follows_call(cx);
                self.sounds_changed(cx);
                self.terminal_dialog_follows_call(cx);
            }
            Some(ClientEvent::VoiceDisconnected { by, channel_id }) => {
                self.tell_of_disconnect(by, channel_id, cx);
            }
            Some(ClientEvent::CallLostToRestart { channel_id }) => {
                self.tell_of_lost_call(channel_id, cx);
            }
            // Many times a second: the rings alone are drawn again.
            Some(ClientEvent::SpeakingChanged) => return self.speaking_changed(cx),
            // The call's state (voice bar) is read while rendering; a call that ends
            // closes its details (below).
            Some(ClientEvent::CallChanged) => {
                if self.connection_quality().is_none() {
                    self.call_details.close();
                }
                self.restart_may_wait(cx);
                if self.client.voice_here().is_some() {
                    self.question_follows_call(false, cx);
                }
            }
            // The call details go with the connection bars: a call that ends or loses its
            // numbers closes them, so they don't come back by themselves next call. A
            // sample comes every second: drawn again only if what's drawn from it changed
            // (the bars, the stage's figures), or for the open details' raw numbers.
            Some(ClientEvent::CallStatsChanged) => {
                if self.connection_quality().is_none() {
                    self.call_details.close();
                }
                if !self.call_details.is_open()
                    && !self.call_figures_changed(cx.background_executor().now())
                {
                    return;
                }
            }
            // Each person's delay, on the stage's tiles and in Call details.
            Some(ClientEvent::VoiceDelaysChanged) => {
                if !self.call_figures_changed(cx.background_executor().now()) {
                    return;
                }
            }
            // Incoming calls (their cards, the stage) and who declined your call are
            // read while rendering; the ring itself is a sound.
            Some(ClientEvent::RingChanged { .. } | ClientEvent::DeclinesChanged { .. }) => {
                self.observe_sounds(cx);
                self.notify_rings(cx);
            }
            // Signs beside people in voice and their menu read it while rendering.
            Some(ClientEvent::PersonVolumesChanged) => {}
            // Settings' Voice page reads the devices, noise suppression, and whether voices
            // are evened out, shares get quieter and voices have places, while rendering:
            // redraw it if open.
            Some(
                ClientEvent::AudioDevicesChanged
                | ClientEvent::NoiseSuppressionChanged
                | ClientEvent::EvenVoicesChanged
                | ClientEvent::QuieterSharesChanged
                | ClientEvent::VoicePlacesChanged,
            ) => self.redraw_modal(cx),
            // The room's row reads it while rendering; Settings lists them.
            Some(ClientEvent::RoomBellsChanged) => {
                self.ring_room_bells(cx);
                self.redraw_modal(cx);
            }
            // Settings' Sounds page, the call's sounds and a person's menu read it while
            // rendering.
            Some(ClientEvent::SoundboardPrefsChanged) => {
                self.sounds_changed(cx);
                self.redraw_modal(cx);
            }
            Some(ClientEvent::PlaySound(sound)) => {
                self.play_to_you(sound);
                return;
            }
            Some(ClientEvent::SoundPlayed { by, name }) => self.sound_played(by, name, cx),
            Some(ClientEvent::ReactionThrown(thrown)) => self.reaction_came(thrown, cx),
            Some(ClientEvent::CallSoundsChanged) => self.sounds_changed(cx),
            Some(ClientEvent::GamesChanged) => self.games_changed(cx),
            Some(ClientEvent::GameNowChanged { game }) => self.game_now_changed(game, cx),
            Some(ClientEvent::GameSeatsChanged) => self.game_seats_changed(cx),
            Some(ClientEvent::GameNotShown { place, why }) => self.game_not_shown(place, &why, cx),
            // The core reads your call's anew and says so.
            Some(ClientEvent::SoundsChanged { workspace_id }) => {
                if let Some(run) = self
                    .run_panel()
                    .filter(|p| p.read(cx).workspace() == workspace_id)
                {
                    run.update(cx, |run, cx| run.sounds_changed(cx));
                }
                return;
            }
            Some(ClientEvent::TypingChanged { channel_id }) => self.typing_changed(channel_id, cx),
            // How apps are answering, and their answers only you see, are read while
            // rendering.
            // An answer card may have come: it fades by itself.
            Some(ClientEvent::InteractionsChanged { channel_id }) => {
                self.fade_answer_cards(cx);
                self.redraw_when_interactions_change(cx);
                self.press_goes_on(channel_id, cx);
            }
            Some(ClientEvent::WidgetsChanged { channel_id }) => {
                self.ahead.changed(Some(channel_id));
                self.widgets_changed(channel_id, cx)
            }
            Some(ClientEvent::TakeThere {
                channel_id,
                panel,
                message,
            }) => return self.take_there(channel_id, &panel, message, cx),
            Some(ClientEvent::PanelsChanged { channel_id, went }) => {
                self.ahead.changed(Some(channel_id));
                self.panels_changed(channel_id, &went, cx)
            }
            Some(ClientEvent::PanelChanged {
                channel_id,
                panel,
                rev,
            }) => return self.panel_changed(channel_id, &panel, rev, cx),
            Some(ClientEvent::LiveLinesChanged(at)) => return self.live_lines_changed(&at, cx),
            Some(ClientEvent::ShareChanged) => {
                self.your_share_changed();
                self.your_sound_changed();
                self.hearing_changed(cx);
                self.restart_may_wait(cx);
                // Settings' Sharing page says whether YAPP is in it.
                self.redraw_modal(cx);
            }
            // Your bar and the tiles read it while rendering; who went is said.
            Some(ClientEvent::AsideChanged) => self.aside_changed(cx),
            // Your bar and the card read it while rendering.
            Some(ClientEvent::AskChanged) => {
                self.mind_unseen(self.window_active, cx);
                cx.notify();
            }
            Some(ClientEvent::AskEnded(end)) => self.ask_ended(&end, cx),
            // Many a second: redraws only for a share on screen (it notifies itself).
            Some(ClientEvent::ShareFrame { share }) => {
                return self.share_frame_came(share, cx);
            }
            Some(ClientEvent::ShareMadeSmaller { share }) => self.share_made_smaller = Some(share),
            // Who watches is read while rendering; one that stopped by itself says why.
            Some(ClientEvent::TerminalChanged) => {
                self.your_terminal_changed();
                self.terminal_dialog_follows_call(cx);
                // "Restart to update" waits for it to end.
                self.redraw_modal(cx);
            }
            // Many a second: draws that terminal alone.
            Some(ClientEvent::TerminalScreen { user_id }) => {
                return self.terminal_screen_came(user_id, cx);
            }
            // Your camera's button, tile and voice bar mark are read while rendering; one
            // that stopped by itself says why.
            Some(ClientEvent::CameraChanged) => {
                self.your_camera_changed();
                // "Restart to update" waits for the call to end.
                self.redraw_modal(cx);
            }
            // Whose cameras are drawn is read while rendering, which lets go of the
            // pictures of those no longer drawn.
            Some(ClientEvent::CamerasChanged) => {}
            // Settings and the camera dialog read both while rendering.
            Some(ClientEvent::CameraEffectChanged) => {
                (self.your_camera).effect_changed(self.client.camera_effect_fallback());
                self.redraw_modal(cx);
            }
            Some(ClientEvent::CameraSettingsChanged) => self.redraw_modal(cx),
            // Many a second: redraws only for a camera on screen (it notifies itself).
            Some(ClientEvent::CameraFrame { user_id }) => {
                return self.camera_frame_came(user_id, cx);
            }
            Some(ClientEvent::CustomEmojiChanged { workspace_id }) => {
                self.custom_emoji_changed(workspace_id, cx)
            }
            Some(ClientEvent::StickersChanged(which)) => self.stickers_changed(Some(which), cx),
            Some(ClientEvent::Connection(state)) => {
                self.connection_is(state, cx);
                self.sounds_changed(cx);
            }
            Some(ClientEvent::Renewed) => self.connection_renewed(cx),
            Some(ClientEvent::ChannelsChanged) | None => {
                self.ahead.changed(None);
                self.who_is_there_changed(cx);
                self.look_for_the_first_to_ask(cx);
                self.look_at_agents(cx);
                if ev.is_none() {
                    self.follow_connection(cx);
                    self.follows_changed(None, cx);
                    self.activity_changed(cx);
                    self.events_changed(cx);
                    self.card_may_have_changed(None, cx);
                }
                // Who can read a channel may have changed with it, and roles.
                self.channel_members.readers_may_differ();
                self.panels.readers_may_differ();
                self.member_roles.forget();
                self.room_members_may_be_old(cx);
                self.workspace_apps.forget();
                self.channels_changed(cx);
                // The rooms your friends are in too: which you see, their names, and Join.
                self.friends_moved(cx);
                // Where you may make events and join their voice channels, too.
                self.show_events(cx);
                self.docs_changed(cx);
                if ev.is_none() {
                    self.live_doc_changed(None, cx);
                    self.doc_copies_changed(None, cx);
                }
                self.redraw_activity(cx);
                self.mind_what_is_heard(cx);
                self.channel_people_changed(cx);
                self.load_levels(cx);
                self.follow_time_alone(cx);
                self.observe_sounds(cx);
                self.tell_of_move(cx);
                self.notify_rings(cx);
                self.ring_room_bells(cx);
                // Events were dropped: your share's news among them, perhaps.
                if ev.is_none() {
                    self.channel_widgets.clear();
                    self.panels_after_reconnect(cx);
                    if let Some(channel) = self.channel {
                        self.load_channel_widgets(channel, cx);
                    }
                    self.your_share_changed();
                    self.your_sound_changed();
                    self.hearing_changed(cx);
                    self.your_camera_changed();
                    self.your_terminal_changed();
                    self.camera_dialog_follows_call(cx);
                    self.sound_picker_follows_call(cx);
                    self.terminal_dialog_follows_call(cx);
                    self.forget_unwatched_videos(cx);
                    self.forget_unwatched_terminals();
                }
            }
        }
        self.refusals_follow_the_call();
        cx.notify();
    }

    /// Open the channel the sign-up link named, when client-core gives it: once the
    /// workspace list is held here and only soon after signing up (beta slice 4). If it's
    /// gone by then, the channel already open stays.
    fn open_landing(&mut self, cx: &mut Context<Self>) {
        if let Some(channel) = self.client.take_landing()
            && self.known_channels().any(|c| c == channel)
        {
            self.select_channel(channel, cx);
        }
    }

    /// Reload the channel lists; leave the open channel if it is gone.
    pub(crate) fn channels_changed(&mut self, cx: &mut Context<Self>) {
        let (before, shown) = (self.workspaces.clone(), self.shown_workspace());
        let managed = self.panels_managed();
        self.reload_workspaces();
        self.panels_follow_your_rights(managed, cx);
        self.trying_out_ends_with_its_workspace();
        if let Some(ws) = (self.workspaces.iter()).position(|w| Some(w.id) == shown) {
            self.ws_ix = ws;
        }
        // Drop kept views of channels that are gone (their cache rows are purged).
        let known: HashSet<ChannelId> = self.known_channels().collect();
        self.views.retain(|id, _| known.contains(id));
        self.going_on.keep_only(|ch| known.contains(&ch));
        self.notice_gone(&before, |ch| known.contains(&ch), cx);
        self.reopen_if_back(|ch| known.contains(&ch), cx);
        self.tell_if_shut_out(cx);
        if self.channel.is_some() {
            self.refresh_list();
        } else if self.gone.is_none()
            && let Some((ws, ch)) = self.channel_by_itself()
        {
            self.ws_ix = ws;
            // Nobody asked for it, so For you stays, with it underneath.
            match self.activity_open() {
                true => self.show_channel(ch, cx),
                false => self.select_channel(ch, cx),
            }
        }
        self.open_landing(cx);
        self.tell_run_panel(cx, |p, cx| p.channels_changed(cx));
        self.refresh_card_roles(cx);
    }

    /// Every channel and conversation in the sidebar.
    pub(crate) fn known_channels(&self) -> impl Iterator<Item = ChannelId> + '_ {
        self.workspaces
            .iter()
            .flat_map(|w| w.channels.iter().map(|c| c.id))
            .chain(self.directs.iter().map(|d| d.id))
    }

    pub(crate) fn reload_workspaces(&mut self) {
        match self
            .client
            .workspaces()
            .and_then(|ws| Ok((ws, self.client.directs()?)))
        {
            Ok((ws, directs)) => {
                self.workspaces = ws;
                self.count_replies();
                self.welcome_shown.keep_only(&self.workspaces);
                self.directs = directs;
                self.yours.talked();
                self.ws_ix = self.ws_ix.min(self.workspaces.len().saturating_sub(1));
                self.channel_list.reload(&self.client, &self.workspaces);
                let there: HashSet<_> = self.known_channels().collect();
                self.first_click
                    .keep_only(|channel| there.contains(&channel));
            }
            Err(e) => self.load_error = Some(format!("Reading workspaces failed: {e}")),
        }
    }

    /// Where you left off; the first time (and in benchmarks and fixtures) `general`,
    /// or the first channel.
    pub(crate) fn initial_channel(&self) -> Option<(usize, ChannelId)> {
        if let Some(left) = self.left_in() {
            return Some(left);
        }
        let all = || {
            self.workspaces
                .iter()
                .enumerate()
                .flat_map(|(i, w)| w.channels.iter().map(move |c| (i, c)))
        };
        all()
            .find(|(_, c)| c.name == "general" && self.client.room(c.id).is_none())
            .or_else(|| all().next())
            .map(|(i, c)| (i, c.id))
    }

    pub(crate) fn select_channel(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.sidebar.chose();
        // A channel takes the main area back from For you, the requests or Friends page.
        self.close_pages(cx);
        self.show_channel(channel, cx);
    }

    /// Have `channel` open, under a page if one is.
    pub(crate) fn show_channel(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.gone = None;
        self.yours.has_channel();
        self.deck_follows(channel);
        // A channel opens on its chat.
        if self.channel == Some(channel) {
            self.leave_panel(cx);
        }
        if self.channel != Some(channel) {
            self.swap_drafts(self.channel, channel, cx);
        }
        if let Some(ws) = self.workspace_of(channel) {
            self.ensure_custom_emoji(ws, cx);
        }
        self.ensure_stickers_for(channel, cx);
        self.load_what_isnt_ready(channel, cx);
        self.load_member_roles(channel, cx);
        self.load_channel_commands(channel, cx);
        self.answer_cards_held = false;
        self.fade_answer_cards(cx);
        if let Some(ws) = self
            .workspaces
            .iter()
            .position(|w| w.channels.iter().any(|c| c.id == channel))
        {
            self.ws_ix = ws;
        }
        self.text_selection = None;
        if self.channel != Some(channel) {
            self.stage_look.chat_asked_for = false;
            self.leave_place(cx);
        }
        if self.channel != Some(channel) {
            self.keep_place();
        }
        self.note_left_at(channel);
        self.note_opened(channel);
        // Keep the view being left, so a revisit refreshes instead of rebuilding.
        if let (Some(prev), Some(list)) = (self.channel, self.list.take()) {
            self.views.insert(prev, list.view);
        }
        self.channel = Some(channel);
        self.landings.cut_short();
        self.still_sending.forget();
        self.ai_field_elsewhere(cx);
        let placeholder = self.composer_placeholder();
        (self.composer.input).update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        self.found = None;
        self.loading_older = false;
        let client = &self.client;
        match crate::views::take_or_open(
            &mut self.views,
            channel,
            || client.open_channel(channel),
            TimelineView::refresh,
        ) {
            Ok(view) => {
                let list = MessageList::new(view);
                list.state
                    .set_scroll_handler(crate::list_scroll::after_scroll(
                        cx.entity().downgrade(),
                        |s: &mut Self, ev, cx| s.messages_moved(ev.visible_range.start, cx),
                    ));
                self.list = Some(list);
                self.news_starts_here(channel);
                self.list_error = None;
                self.return_to_place(channel);
                self.note_new_after(channel);
                if self.is_dealt(channel) {
                    self.kept_unread = Some(channel);
                }
                self.mark_seen_if_watching(cx);
            }
            Err(e) => {
                self.list = None;
                self.list_error = Some(format!("Could not open this channel: {e}"));
            }
        }
        self.return_to_edit(Timeline::Channel(channel), cx);
        self.open_forum(channel, cx);
        self.typing_changed(channel, cx);
        self.load_pinned(channel, cx);
        self.look_again_at_links(channel);
        cx.notify();
    }

    /// Going somewhere else: the menus open belong to what's left or covered.
    pub(crate) fn close_menus(&mut self) {
        self.sidebar.chose();
        self.row_menu.dismiss();
        self.person_menu.dismiss();
        self.channel_menu.dismiss();
        self.poll_menu.dismiss();
        self.dismiss_event_menu();
        self.dismiss_play_menu();
        self.header.close_menu();
        self.send_menu.close();
        self.add_menu.close();
        self.format_menu.close();
        self.call_bar.menu.dismiss();
        self.status_menu.dismiss();
        self.aside.menu.dismiss();
        self.ask.menu.dismiss();
    }

    /// Put away what belongs to the channel being left.
    pub(crate) fn leave_place(&mut self, cx: &mut Context<Self>) {
        // An edit waits in the channel being left.
        self.leave_edit(cx);
        self.panels.leave();
        self.leave_work_in_chat(cx);
        // A thread is under one channel (a reply and files stay with the draft).
        self.leave_thread(cx);
        self.doc_beside_leaves(cx);
        self.let_boxes_rest();
        self.drop_problem();
        self.writing_in = ComposeTarget::Channel;
        self.pictures.forget();
        self.hovered_row = None;
        self.over_toolbar = None;
        self.quick_reactions.leave(ComposeTarget::Channel);
        self.kept_unread = None;
        self.close_menus();
        self.row_cursor = None;
        self.list_error = None;
        self.loading_older = false;
    }

    pub(crate) fn refresh_list(&mut self) {
        let Some(list) = &mut self.list else { return };
        match list.refresh() {
            Ok(Refreshed::Kept { prepended }) => {
                if let Some(sel) = &mut self.text_selection {
                    sel.shift_rows(prepended);
                }
                self.settle_cursor(ComposeTarget::Channel, prepended);
            }
            Ok(Refreshed::Reset) => {
                self.text_selection = None;
                self.settle_cursor(ComposeTarget::Channel, 0);
            }
            Err(e) => self.list_error = Some(format!("Could not refresh messages: {e}")),
        }
    }

    /// The open channel was scrolled by its bar. There's one only when more is there than fits,
    /// else the list has no first row to tell of.
    fn messages_dragged(&mut self, cx: &mut Context<Self>) {
        let top = self.list.as_ref().map(|l| l.state.logical_scroll_top());
        if let Some(top) = top {
            self.messages_moved(top.item_ix, cx);
        }
    }

    /// The open channel was scrolled, and `first` is the first row in view.
    fn messages_moved(&mut self, first: usize, cx: &mut Context<Self>) {
        if first <= LOAD_OLDER_WITHIN {
            self.load_older(cx);
        }
        // Scrolling back down to the newest messages reads them.
        self.mark_seen_if_watching(cx);
    }

    #[cfg(test)]
    pub(crate) fn is_loading_older(&self) -> bool {
        self.loading_older
    }

    pub(crate) fn load_older(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let Some(channel) = self.channel else {
            return;
        };
        if self.loading_older
            || self.history_complete.contains(&channel)
            || client.connection() != ConnectionState::Online
        {
            return;
        }
        self.loading_older = true;
        let job = self
            .rt
            .spawn(async move { client.load_older(channel).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if s.channel != Some(channel) {
                    return;
                }
                s.loading_older = false;
                match result {
                    Ok(Ok(0)) => {
                        s.history_complete.insert(channel);
                    }
                    Ok(Ok(_)) => s.refresh_list(),
                    Ok(Err(e)) => log::warn!("loading older messages: {e}"),
                    Err(e) => log::warn!("loading older messages: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn channels_in_workspace(&self) -> &[ChannelSummary] {
        self.workspaces
            .get(self.ws_ix)
            .map_or(&[], |w| w.channels.as_slice())
    }

    fn step_channel(&mut self, delta: isize, cx: &mut Context<Self>) {
        let (chans, here) = match self.in_your_place() {
            // From a page there, the first one, or the last.
            true => {
                let here = self.channel.filter(|_| !self.page_open());
                (self.conversation_rows(), here)
            }
            false => (self.channel_rows(), self.channel),
        };
        if chans.is_empty() {
            return;
        }
        let cur = here.and_then(|id| chans.iter().position(|c| *c == id));
        let cur = match cur {
            Some(cur) => cur as isize,
            None if self.in_your_place() => -delta.max(0),
            None => 0,
        };
        let n = chans.len() as isize;
        let next = chans[((cur + delta).rem_euclid(n)) as usize];
        self.select_channel(next, cx);
    }

    /// Open the next (or previous) row in the sidebar with something for you: the open
    /// workspace's channels, then conversations, as listed. In your place, conversations only.
    pub(crate) fn step_unread(&mut self, forward: bool, cx: &mut Context<Self>) {
        let waits = |d: &yapp_client_core::cache::DirectView| (d.id, d.unread > 0 && !d.muted);
        if self.in_your_place() {
            let rows: Vec<_> = (self.conversations_as_listed().into_iter())
                .map(waits)
                .collect();
            if let Some(next) = unread::next_unread(&rows, self.channel, forward) {
                self.go_and_read(next, cx);
            }
            return;
        }
        let channels = self.channels_as_listed().into_iter().map(|c| {
            (
                c.id,
                unread::row_badge(c.unread, c.mentions, c.muted).is_some(),
            )
        });
        let directs = self.directs.iter().map(waits);
        let rows: Vec<_> = channels.chain(directs).collect();
        if let Some(next) = unread::next_unread(&rows, self.channel, forward) {
            self.go_and_read(next, cx);
        }
    }

    pub(crate) fn switch_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.workspaces.len() {
            self.put_settings_away(cx);
        }
        let from_yours = self.in_your_place();
        if index < self.workspaces.len() && (index != self.ws_ix || from_yours) {
            self.ws_ix = index;
            self.yours.leave();
            match self.channel_left_in(index) {
                Some(channel) => self.select_channel(channel, cx),
                // Without a channel to show there, the page from before still goes, and so
                // does a conversation, or you'd be in your place again.
                None if self
                    .channel
                    .is_some_and(|id| self.directs.iter().any(|d| d.id == id)) =>
                {
                    self.show_no_channel(cx);
                    cx.notify();
                }
                None => {
                    self.close_pages(cx);
                    cx.notify();
                }
            }
            // Now you want to see the channels there.
            self.sidebar.stays();
            self.load_roles_in_voice(cx);
        }
    }

    /// Be in `workspace`, with its channel under the page that's open.
    pub(crate) fn be_in_workspace(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        let index = self.workspaces.iter().position(|w| w.id == workspace);
        let Some(index) = index.filter(|index| *index != self.ws_ix) else {
            return;
        };
        self.ws_ix = index;
        if let Some(channel) = self.channel_left_in(index) {
            self.show_channel(channel, cx);
        }
        self.load_roles_in_voice(cx);
        cx.notify();
    }

    pub(crate) fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_composer_of(ComposeTarget::Channel, window, cx);
    }

    /// Whether `layer` is open (for Escape).
    pub(crate) fn is_open(&self, layer: crate::escape::Layer, cx: &gpui::App) -> bool {
        use crate::escape::Layer;
        match layer {
            Layer::Panel => self.has_dialog(),
            Layer::Settings => self.modal_is(ModalKind::Settings),
            Layer::CatchUp => self.catching_up_in_view(),
            // A large dialog lies over it.
            Layer::ImageViewer => {
                self.image_viewer.is_some() && !self.open_dialogs().any(Modal::is_large)
            }
            Layer::Actions => self.actions.is_some(),
            Layer::SendMenu => self.send_menu.is_open(),
            Layer::AddMenu => self.add_menu.is_open(),
            Layer::FormatMenu => self.format_menu.is_open(),
            Layer::Carried => {
                self.carries_someone()
                    || self.carries_from_list()
                    || self.stage_look.carries_tile()
                    || self.docs_in_sight().is_some_and(|p| p.read(cx).carries())
            }
            Layer::ProfileCard => self.profile_card.is_open(),
            Layer::Request => self.reading_request(cx),
            Layer::CallDetails => {
                self.call_details.is_open() && self.connection_quality().is_some()
            }
            Layer::Sounds => self.sounds_open(),
            Layer::Sidebar => self.sidebar.is_over(),
            Layer::EnlargedShare => self.watching_large() && !self.chat_in_sight(),
            Layer::EnlargedBesideChat => self.watching_large() && self.chat_in_sight(),
            Layer::AppPanel => self.panel_over_the_chat(),
            Layer::Edit => self.editing.is_some(),
            Layer::QuickReactions => self.quick_reactions.is_open(),
            Layer::Confirm => self.confirming.is_some(),
            Layer::Recording => self.is_recording(),
            Layer::Suggestions => self
                .composer(self.writing_in)
                .is_some_and(|c| c.suggesting()),
            Layer::CommandForm => self.has_form(self.writing_in),
            Layer::Command => self
                .composer(self.writing_in)
                .is_some_and(|c| c.command().is_some()),
            // Not while it's being sent: it can't be taken back then.
            Layer::DraftGif => {
                !self.is_sending(self.writing_in) && self.draft_gif(self.writing_in).is_some()
            }
            Layer::Reply => self
                .composer(self.writing_in)
                .is_some_and(|c| c.replying_to().is_some()),
            Layer::AiField => {
                self.writing_in == ComposeTarget::Channel && self.asks_agent().is_some()
            }
            Layer::Thread => self.thread.is_some(),
            Layer::PageBeside => self.page_is_beside_the_chat(),
            Layer::Selection => self.text_selection.is_some(),
            Layer::Highlight => self.found.is_some(),
            Layer::TryingOut => self.trying_out.is_some(),
            Layer::AnswerCard => {
                self.composer.input.read(cx).text().is_empty() && self.has_answer_cards()
            }
        }
    }

    pub(crate) fn clear_text_selection(&mut self) {
        self.text_selection = None;
    }

    pub(crate) fn clear_highlight(&mut self) {
        self.found = None;
    }

    /// You close the open modal: at once, unless it asks about something first.
    pub(crate) fn leave_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.modal_asks(cx) {
            self.close_modal(window, cx);
        }
    }

    /// Whether the open modal asks about something before it goes. It closes on yes.
    pub(crate) fn modal_asks(&self, cx: &mut Context<Self>) -> bool {
        if let Some(settings) = self.settings_panel() {
            return settings.update(cx, |p, cx| p.asks_before_closing(cx));
        }
        let run = self.run_panel();
        run.is_some_and(|run| run.update(cx, |p, cx| p.asks_before_closing(cx)))
    }

    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The after-crash sheet closed by Escape or a click outside it: Don't send.
        if self.modal_is(ModalKind::CrashReport) {
            self.crash_answered(crate::crash_sheet::CrashSheetEvent::DontSend, cx);
        }
        let (mut from, mut settings) = (None, false);
        if let Some(modal) = self.modal.take() {
            from = modal.from;
            settings = modal.kind == ModalKind::Settings;
            if modal.kind == ModalKind::AddFriend
                && let Ok(dialog) = modal.view.downcast::<crate::friends::AddFriendDialog>()
            {
                self.keep_add_friend_answer(dialog, cx);
            }
        }
        let before_settings = self.before_settings.take_if(|_| settings);
        match (from, before_settings) {
            (Some(from), _) => self.back_to_modal(*from, window, cx),
            (None, Some(keys)) => {
                window.focus(&keys, cx);
                self.back_from_settings = Some(keys);
            }
            (None, None) => self.focus_where_you_were(window, cx),
        }
        self.mark_seen_if_watching(cx);
        cx.notify();
    }

    /// The keys go back to the page you were on, the place of your game, or the composer you
    /// were writing in.
    pub(crate) fn focus_where_you_were(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_page(window, cx) && !self.focus_game(window, cx) {
            self.focus_composer_of(self.writing_in, window, cx);
        }
    }

    /// The open modal and those it was opened from, the topmost first.
    pub(crate) fn open_dialogs(&self) -> impl Iterator<Item = &Modal> {
        std::iter::successors(self.modal.as_ref(), |modal| {
            modal.from.as_ref().map(|from| &from.modal)
        })
    }

    /// Take the settings away, also from under a dialog.
    pub(crate) fn drop_settings(&mut self) {
        self.before_settings = None;
        if self.modal_is(ModalKind::Settings) {
            self.modal = None;
            return;
        }
        let mut over = self.modal.as_mut();
        while let Some(modal) = over {
            (modal.from).take_if(|from| from.modal.kind == ModalKind::Settings);
            over = modal.from.as_mut().map(|from| &mut from.modal);
        }
    }

    /// Take the open modal away without closing it, for [`Self::bring_modal_back`]. Out of
    /// your sight it keeps no camera on.
    pub(crate) fn put_modal_aside(&mut self, cx: &mut Context<Self>) -> Option<Modal> {
        self.end_camera_previews(cx);
        self.modal.take()
    }

    pub(crate) fn bring_modal_back(
        &mut self,
        modal: Modal,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.modal = Some(modal);
        self.card_gives_way(window, cx);
        // The appearance may have changed meanwhile too.
        let theme = self.theme;
        if let Some(settings) = self.settings_popup() {
            settings.update(cx, |s, cx| s.set_theme(theme, cx));
        }
        self.tell_run_panel(cx, |run, cx| {
            run.set_theme(theme, cx);
            run.came_back(window, cx);
        });
        cx.notify();
    }

    /// Have `open` open a modal from the one that's open, which is back as you left it once
    /// that's closed, however it is.
    pub(crate) fn open_from_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        open: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) {
        let keys = window.focused(cx);
        let from = (self.put_modal_aside(cx)).map(|modal| LeftOpen { modal, keys });
        open(self, window, cx);
        match (&mut self.modal, from) {
            (Some(opened), from) => opened.from = from.map(Box::new),
            (None, Some(from)) => self.back_to_modal(from, window, cx),
            (None, None) => {}
        }
    }

    fn back_to_modal(&mut self, from: LeftOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.bring_modal_back(from.modal, window, cx);
        if let Some(keys) = from.keys {
            window.focus(&keys, cx);
        }
    }

    /// Show `view` as the modal, focused. `kind` lets the same key close it again.
    pub(crate) fn open_modal<V: Focusable + Render>(
        &mut self,
        kind: ModalKind,
        view: Entity<V>,
        sub: Subscription,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.card_gives_way(window, cx);
        self.close_menus();
        if kind == ModalKind::Settings {
            // Your call has its box in them too.
            self.close_what_hangs_in_the_sidebar(window, cx);
        }
        let keys = window.focused(cx);
        let over_settings = kind != ModalKind::Settings;
        let from = match self.modal.take() {
            // What opens over the settings leads back to them.
            Some(modal) if over_settings && modal.kind == ModalKind::Settings => {
                Some(Box::new(LeftOpen { modal, keys }))
            }
            Some(modal) if over_settings => modal.from,
            _ => None,
        };
        if !over_settings {
            self.before_settings = self.keys_before_settings(window, cx);
        }
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some(Modal {
            kind,
            view: view.into(),
            scroll: ScrollHandle::new(),
            from,
            _sub: sub,
        });
        cx.notify();
    }

    /// Take the theme again: the system's appearance or the one chosen here changed.
    /// Settings and the page that runs a workspace are told, with the pages in them; other
    /// dialogs take it as they're drawn.
    fn retheme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = crate::appearance::theme(window, cx);
        self.theme = theme;
        let (colors, rich) = (input_colors(&theme), rich_colors(&theme));
        for input in self.message_inputs() {
            input.update(cx, |i, cx| {
                i.set_colors(colors, cx);
                i.set_formatting(rich, cx);
            });
        }
        if let Some(settings) = self.settings_popup() {
            settings.update(cx, |s, cx| s.set_theme(theme, cx));
        }
        if let Some(run) = self.run_panel() {
            run.update(cx, |r, cx| r.set_theme(theme, cx));
        }
        self.profile_card.set_theme(theme, cx);
        self.retheme_requests(cx);
        self.retheme_question(cx);
        self.retheme_friends(cx);
        self.retheme_activity(cx);
        self.retheme_sounds(cx);
        self.retheme_events(cx);
        self.retheme_docs(cx);
        self.retheme_terminals(cx);
        cx.notify();
    }

    /// The Settings panel, while it's open.
    pub(crate) fn settings_panel(&self) -> Option<Entity<SettingsPanel>> {
        self.modal_view(ModalKind::Settings)
    }

    /// The view of the modal of `kind`, while it's open.
    pub(crate) fn modal_view<V: 'static>(&self, kind: ModalKind) -> Option<Entity<V>> {
        let modal = self.modal.as_ref().filter(|m| m.kind == kind)?;
        modal.view.clone().downcast::<V>().ok()
    }

    pub(crate) fn search_overlay(&self) -> Option<Entity<SearchOverlay>> {
        let modal = self.modal.as_ref()?;
        modal.view.clone().downcast::<SearchOverlay>().ok()
    }

    pub(crate) fn modal_is(&self, kind: ModalKind) -> bool {
        self.modal.as_ref().is_some_and(|m| m.kind == kind)
    }

    /// Whether an invite is asked about over the window: nothing opens by itself under it.
    pub(crate) fn set_invite_over(&mut self, over: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.invite_over, over) != over {
            cx.notify();
        }
    }

    pub(crate) fn invite_over(&self) -> bool {
        self.invite_over
    }

    /// Whether a panel (search, settings, a list) is open over the chat.
    pub(crate) fn has_modal(&self) -> bool {
        self.modal.is_some()
    }

    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Settings) || self.fixture {
            return self.leave_modal(window, cx);
        }
        // Back to them from what's over them.
        if self.settings_popup().is_some() {
            return self.leave_modal(window, cx);
        }
        if !self.modal_asks(cx) {
            self.show_settings(window, cx);
        }
    }

    /// The Apps page, on the app whose bot is `bot`.
    pub(crate) fn open_app_settings(
        &mut self,
        bot: yapp_domain::UserId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fixture {
            return;
        }
        if let Some(panel) = self.open_run(self.ws_ix, RunPage::Apps, window, cx) {
            panel.update(cx, |p, cx| p.show_app(bot, cx));
        }
    }

    /// Settings → Voice.
    pub(crate) fn open_voice_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fixture {
            let panel = self.show_settings(window, cx);
            panel.update(cx, |p, cx| p.go_to(SettingsTab::Voice, cx));
        }
    }

    /// The settings on `tab`, for the bench that scrolls it (`drawing_bench/pages.rs`).
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn show_settings_at(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = self.show_settings(window, cx);
        panel.update(cx, |p, cx| p.select_tab(tab, cx));
    }

    /// The settings, open where `found` is, marked for a moment.
    pub(crate) fn open_setting(
        &mut self,
        found: crate::settings::find::Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.fixture {
            let panel = self.show_settings(window, cx);
            panel.update(cx, |p, cx| p.show_found(found, cx));
        }
    }

    /// The settings, open in place of any other dialog. Those that are open stay as they are.
    fn show_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Entity<SettingsPanel> {
        if let Some(open) = self.settings_popup() {
            while !self.modal_is(ModalKind::Settings) {
                self.close_modal(window, cx);
            }
            return open;
        }
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let open = self.workspaces.get(self.ws_ix);
        let workspace = open.map(|w| (w.id, w.name.clone()));
        let call = self.sections.call.clone().into();
        let panel = cx
            .new(|cx| SettingsPanel::new(rt, client, theme, workspace, window, cx).with_call(call));
        self.reach_cards_from(&panel, cx);
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::Dismiss => this.leave_modal(window, cx),
                SettingsEvent::SignOut => this.ask_to_sign_out(window, cx),
                SettingsEvent::Confirm(confirmation) => this.ask(confirmation.clone(), window, cx),
                SettingsEvent::Restart(press) => this.restart_pressed(*press, window, cx),
                SettingsEvent::YourCamera => this.open_camera_dialog(window, cx),
                SettingsEvent::WhatsNew => this.open_from_modal(window, cx, Self::open_whats_new),
                SettingsEvent::TryAGame => this.try_a_game(window, cx),
                SettingsEvent::DeletingAccount => this.asking_to_leave(),
                SettingsEvent::AccountDeletionAsked { notice } => {
                    this.close_modal(window, cx);
                    this.left(notice.clone(), cx);
                }
                SettingsEvent::AccountDeletionRefused => this.stayed(cx),
                SettingsEvent::PreviewSound(sound) => this.sounds.preview(*sound, &this.client),
            },
        );
        self.open_modal(ModalKind::Settings, panel.clone(), sub, window, cx);
        panel
    }

    /// May you edit the open channel's name and topic? Owners and admins of its workspace.
    pub(crate) fn may_edit_channel(&self) -> bool {
        self.channel.is_some_and(|c| self.may_edit(c))
    }

    /// May you edit `channel`'s name and topic? Those who manage its workspace's channels.
    fn may_edit(&self, channel: ChannelId) -> bool {
        self.standing_in_workspace_of(channel)
            .is_some_and(|me| me.may(yapp_domain::Power::ManageChannels))
    }

    /// May you set `channel`'s slow mode? Moderators, admins and the owner, on a server
    /// that has it (beta slice 5b).
    pub(crate) fn may_slow(&self, channel: ChannelId) -> bool {
        self.client.server_has_moderation()
            && self
                .standing_in_workspace_of(channel)
                .is_some_and(|me| me.may(yapp_domain::Power::SetSlowMode))
    }

    /// The "Edit channel" dialog for the open channel, starting in the topic field if
    /// `focus_topic`.
    pub(crate) fn open_channel_editor(
        &mut self,
        focus_topic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Who may open it (renaming, or only slow mode) is `open_channel_editor_for`'s call.
        if let Some(channel) = self.channel {
            self.open_channel_editor_for(channel, focus_topic, window, cx);
        }
    }

    /// Where you stand in the workspace `channel` is in, if it's a workspace channel.
    pub(crate) fn standing_in_workspace_of(
        &self,
        channel: ChannelId,
    ) -> Option<yapp_domain::Standing> {
        self.workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| w.standing)
    }

    /// The "Edit channel" dialog for `channel`, if you may edit it or set its slow mode.
    pub(crate) fn open_channel_editor_for(
        &mut self,
        channel: ChannelId,
        focus_topic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::channel_access::{AccessTarget, words::summary_now};
        use crate::channel_editor::{
            ChannelEditor, ChannelEditorEvent, ChannelTarget, EditableAccess,
        };
        // A room's topic says what becomes of it; its name is its maker's to change too.
        let room = self.room_powers(channel);
        let renames = room.map_or_else(|| self.may_edit(channel), |r| r.rename);
        let slows = self.may_slow(channel);
        if self.fixture || (!renames && !slows) {
            return;
        }
        let channels = self.workspaces.iter().flat_map(|w| &w.channels);
        let Some(ch) = channels.into_iter().find(|c| c.id == channel) else {
            return;
        };
        // A room is its maker's, and ends when it's empty.
        let access = self.may_edit(channel) && room.is_none();
        let access = access && self.client.server_has_channel_access();
        let target = ChannelTarget {
            channel: ch.id,
            name: ch.name.clone(),
            topic: ch.topic.clone(),
            renames,
            room: room.is_some(),
            slow_mode: slows.then(|| self.client.channel_slow_mode(ch.id)),
            access: access.then(|| EditableAccess {
                summary: summary_now(&self.client, ch.id),
                target: AccessTarget {
                    workspace: ch.workspace_id,
                    channel: ch.id,
                    name: ch.name.clone(),
                    medium: ch.medium,
                },
            }),
            focus_topic,
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| ChannelEditor::new(rt, client, theme, target, window, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |this, _, _: &ChannelEditorEvent, window, cx| {
                this.close_modal(window, cx);
                this.reload_workspaces();
                cx.notify();
            },
        );
        self.open_modal(ModalKind::ChannelEditor, dialog, sub, window, cx);
    }

    /// Show a workspace just joined, in its landing channel if it names one.
    pub(crate) fn open_joined(
        &mut self,
        workspace: WorkspaceId,
        landing: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) {
        self.reload_workspaces();
        if let Some(i) = self.workspaces.iter().position(|w| w.id == workspace) {
            self.switch_workspace(i, cx);
        }
        if let Some(channel) = landing
            && self.known_channels().any(|c| c == channel)
        {
            self.select_channel(channel, cx);
        }
        cx.notify();
    }

    pub(crate) fn open_new_item(
        &mut self,
        item: NewItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| NewItemDialog::new(rt, client, theme, item, window, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &NewItemEvent, window, cx| {
                this.close_modal(window, cx);
                this.reload_workspaces();
                match event {
                    NewItemEvent::Dismiss => {}
                    NewItemEvent::CreatedChannel(channel) => this.select_channel(*channel, cx),
                    NewItemEvent::OpenWorkspace { workspace, landing } => {
                        this.open_joined(*workspace, *landing, cx)
                    }
                    NewItemEvent::SwitchTo(item) => this.open_new_item(item.clone(), window, cx),
                }
            },
        );
        self.open_modal(ModalKind::NewItem, dialog, sub, window, cx);
    }

    pub(crate) fn new_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(workspace) = self.workspaces.get(self.ws_ix).map(|w| w.id) {
            self.new_channel_in(workspace, window, cx);
        }
    }

    pub(crate) fn new_channel_in(
        &mut self,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(w) = self.workspaces.iter().find(|w| w.id == workspace) {
            let item = NewItem::Channel {
                workspace: w.id,
                workspace_name: w.name.clone(),
            };
            self.open_new_item(item, window, cx);
        }
    }

    pub(crate) fn new_direct(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let may = MayFind {
            add_friends: self.friends_shown,
            invite: (self.workspaces.get(self.ws_ix))
                .is_some_and(|w| w.standing.may(yapp_domain::Power::ManageInvites)),
        };
        let dialog = cx.new(|cx| NewDirectDialog::new(rt, client, theme, window, cx).offering(may));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &NewDirectEvent, window, cx| {
                this.close_modal(window, cx);
                match *event {
                    NewDirectEvent::Dismiss => {}
                    NewDirectEvent::Opened(channel) => this.show_conversation(channel, cx),
                    NewDirectEvent::AddFriend => this.add_friend(window, cx),
                    NewDirectEvent::InvitePeople => {
                        this.open_run(this.ws_ix, RunPage::Invites, window, cx);
                    }
                }
            },
        );
        self.open_modal(ModalKind::NewDirect, dialog, sub, window, cx);
    }

    /// How many report groups wait for you in the open workspace.
    pub(crate) fn reports_waiting(&self) -> u32 {
        self.workspaces
            .get(self.ws_ix)
            .map_or(0, |w| self.client.open_reports(w.id))
    }

    /// Members brings a moderator to Reports while some wait: the red count on it is what
    /// they came for.
    fn members_page(&self, ws: usize) -> RunPage {
        let waiting = (self.workspaces.get(ws)).map_or(0, |w| self.client.open_reports(w.id));
        match waiting {
            0 => RunPage::People,
            _ => RunPage::Reports,
        }
    }

    pub(crate) fn open_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.current_channel().map(|ch| ch.id) {
            Some(channel) => self.open_members_for(channel, false, window, cx),
            None => {
                self.open_run(self.ws_ix, self.members_page(self.ws_ix), window, cx);
            }
        }
    }

    /// The people of `channel`'s workspace, and a private channel's too. `invite`: from
    /// "Invite people", so a public text channel is the one the next invite link opens in.
    pub(crate) fn open_members_for(
        &mut self,
        channel: ChannelId,
        invite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self
            .workspaces
            .iter()
            .enumerate()
            .find_map(|(i, w)| w.channels.iter().find(|c| c.id == channel).map(|c| (i, c)));
        let Some((ws, ch)) = found else {
            return;
        };
        let private = ch.kind == ChannelKind::Private;
        let private_channel = private.then(|| (ch.id, ch.name.clone()));
        let landing =
            (invite && ch.kind == ChannelKind::Public && ch.medium == ChannelMedium::Text)
                .then_some(ch.id);
        let page = match (invite, private) {
            (true, false) => RunPage::Invites,
            // Those here already are added to it, on People.
            (true, true) => RunPage::People,
            (false, _) => self.members_page(ws),
        };
        self.open_run_with(ws, page, private_channel, landing, window, cx);
    }

    /// The page that runs the workspace at `ws`, on `page`.
    pub(crate) fn open_run(
        &mut self,
        ws: usize,
        page: RunPage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<RunPanel>> {
        self.open_run_with(ws, page, None, None, window, cx)
    }

    /// The open workspace's own page where `found` is, marked for a moment.
    fn open_running(
        &mut self,
        found: crate::paged::find::Found<RunPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(panel) = self.open_run(self.ws_ix, found.tab, window, cx) {
            panel.update(cx, |p, cx| p.show_found(found, cx));
        }
    }

    /// The open channel, for the page that runs `workspace`: if it's there, and you may keep
    /// people out of it.
    fn channel_behind(&self, workspace: WorkspaceId) -> Option<(ChannelId, String)> {
        let here = |open: &ChannelId| self.workspace_of(*open) == Some(workspace);
        let open = self.channel.filter(here)?;
        let name = self.channel_in_words(open)?;
        self.sees_kept_out(open).then_some((open, name))
    }

    /// `tell` the page that runs a workspace, if it's open, once it knows what is behind it.
    pub(crate) fn tell_run_panel(
        &self,
        cx: &mut Context<Self>,
        tell: impl FnOnce(&mut RunPanel, &mut Context<RunPanel>),
    ) {
        let Some(run) = self.run_panel() else {
            return;
        };
        let behind = self.channel_behind(run.read(cx).workspace());
        run.update(cx, |run, cx| {
            run.set_open_channel(behind);
            tell(run, cx);
        });
    }

    pub(crate) fn open_run_with(
        &mut self,
        ws: usize,
        page: RunPage,
        private_channel: Option<(ChannelId, String)>,
        landing: Option<ChannelId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<RunPanel>> {
        let w = self.workspaces.get(ws)?;
        let target = RunTarget {
            workspace: w.id,
            workspace_name: w.name.clone(),
            standing: w.standing,
            open_channel: self.channel_behind(w.id),
            private_channel,
            landing,
            page,
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let panel = cx.new(|cx| RunPanel::new(rt, client, theme, target, window, cx));
        let sub =
            cx.subscribe_in(
                &panel,
                window,
                |this, _, event: &RunEvent, window, cx| match event {
                    RunEvent::Confirm(confirmation) => this.ask(confirmation.clone(), window, cx),
                    RunEvent::TryOut(trial) => this.try_out(trial.clone(), window, cx),
                    RunEvent::AppsChanged => this.apps_changed(cx),
                    RunEvent::Dismiss => this.leave_modal(window, cx),
                    // The rest have a place of their own, which it gives way to.
                    other => {
                        this.close_modal(window, cx);
                        this.run_leads_to(other, window, cx);
                    }
                },
            );
        self.reach_cards_from(&panel, cx);
        self.open_modal(ModalKind::Run, panel.clone(), sub, window, cx);
        Some(panel)
    }

    /// Where something chosen on the page that runs a workspace leads.
    pub(crate) fn run_leads_to(
        &mut self,
        event: &RunEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RunEvent::Left => self.channels_changed(cx),
            RunEvent::OpenDirect(channel) => self.show_conversation(*channel, cx),
            // The page would cover the card. A card shows and sets roles in the workspace on
            // screen, so the page's comes there first.
            RunEvent::ViewProfile(workspace, user, at) => {
                if let Some(ix) = self.workspaces.iter().position(|w| w.id == *workspace) {
                    self.switch_workspace(ix, cx);
                    let opener = crate::profile_card::Opener::Author;
                    self.open_profile_card(user.clone(), opener, *at, window, cx)
                }
            }
            RunEvent::Report(subject) => self.open_report(subject.clone(), window, cx),
            RunEvent::OpenWelcome(workspace) => {
                if let Some(ix) = self.workspaces.iter().position(|w| w.id == *workspace) {
                    self.open_welcome_in(ix, window, cx);
                }
            }
            RunEvent::Call(user) => self.call_person(user, cx),
            // The answer is a toast, which the page would cover.
            RunEvent::Friend(action, user) => self.friend_action(*action, user.clone(), window, cx),
            RunEvent::OpenPanel(channel, key) => {
                self.open_panel_in(*channel, key.clone(), window, cx)
            }
            RunEvent::TryBot(channel, command) => self.try_bot_in(*channel, command, window, cx),
            RunEvent::EditChannel(channel) => {
                self.open_channel_editor_for(*channel, false, window, cx)
            }
            RunEvent::NewChannel(workspace) => self.new_channel_in(*workspace, window, cx),
            // Undo is on the toast, which the page would cover.
            RunEvent::LetBackIn(user, (channel, place)) => {
                self.let_back_into(user.clone(), *channel, place.clone(), cx)
            }
            RunEvent::KeepOutFor(user, (channel, place), term) => self.ask_how_long(
                user.clone(),
                *channel,
                place.clone(),
                term.clone(),
                window,
                cx,
            ),
            RunEvent::Confirm(_)
            | RunEvent::TryOut(_)
            | RunEvent::AppsChanged
            | RunEvent::Dismiss => {}
        }
    }

    pub(crate) fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Search) {
            return self.close_modal(window, cx);
        }
        // It goes over the settings, not in their place.
        if self.has_dialog() && self.modal_asks(cx) {
            return;
        }
        let client = self.client.clone();
        let channels = self.channel_entries();
        let theme = self.theme;
        let rt = self.rt.clone();
        let standing = self.workspaces.get(self.ws_ix).map(|w| w.standing);
        let pages = crate::settings::find::known_pages(&client);
        let (been, in_composer) = (self.been(), self.composers_actions(cx));
        let here = self.here(&in_composer, cx);
        let panels = self.panel_entries();
        let overlay = cx.new(|cx| {
            SearchOverlay::new(client, rt, channels, here, theme, window, cx)
                .with_panels(panels)
                .with_settings(pages)
                .with_running(standing)
                .with_places(been, cx)
        });
        let sub = cx.subscribe_in(&overlay, window, |this, _, ev: &SearchEvent, window, cx| {
            this.close_modal(window, cx);
            match crate::settings_popup::leaves_settings(ev) {
                true => {
                    let ev = ev.clone();
                    this.leave_settings_then(window, cx, move |this, window, cx| {
                        this.open_found(&ev, window, cx)
                    })
                }
                false => this.open_found(ev, window, cx),
            }
        });
        self.open_modal(ModalKind::Search, overlay, sub, window, cx);
    }

    /// What was picked in ⌘K.
    fn open_found(&mut self, picked: &SearchEvent, window: &mut Window, cx: &mut Context<Self>) {
        match picked {
            SearchEvent::Open { channel, message } => {
                self.select_channel(*channel, cx);
                match message {
                    Some(Target::Local(id)) => self.reveal_row(*id, cx),
                    Some(Target::Remote { message, seq }) => {
                        self.reveal_remote(*channel, *message, *seq, cx)
                    }
                    Some(Target::InThread { root, reply }) => {
                        self.open_thread_at(*channel, *root, *reply, window, cx)
                    }
                    None => self.bring_chat_back(cx),
                }
            }
            SearchEvent::OpenPanel(key) => self.go_to_panel(key.clone(), window, cx),
            SearchEvent::OpenPerson(user) => self.open_conversation_with(*user, cx),
            SearchEvent::Run(command) => self.run_command(*command, window, cx),
            SearchEvent::TalkAside(user) => self.begin_aside_to(*user, cx),
            SearchEvent::OpenSetting(found) => self.open_setting(*found, window, cx),
            SearchEvent::OpenRunning(found) => self.open_running(*found, window, cx),
            SearchEvent::Dismiss => {}
        }
    }

    /// Every channel and conversation, named as the sidebar names them.
    pub(crate) fn channel_entries(&self) -> Vec<ChannelEntry> {
        let directs = self.directs.iter().map(|d| ChannelEntry {
            id: d.id,
            label: conversation_name(&d.others),
            context: "Direct message".into(),
            kind: EntryKind::Conversation(d.others.clone()),
        });
        self.workspaces
            .iter()
            .flat_map(|w| {
                w.channels.iter().map(|c| ChannelEntry {
                    id: c.id,
                    label: voice::prose_name(c),
                    context: w.name.clone(),
                    kind: EntryKind::Channel(voice::channel_icon(c)),
                })
            })
            .chain(directs)
            .collect()
    }

    /// The same for a list from all of them: once you're in more than one community, a channel's
    /// label says which it's in, too ("#general, Acme").
    pub(crate) fn entries_across(&self) -> Vec<ChannelEntry> {
        let mut entries = self.channel_entries();
        if self.workspaces.len() > 1 {
            for entry in &mut entries {
                if matches!(entry.kind, EntryKind::Channel(_)) {
                    entry.label = format!("{}, {}", entry.label, entry.context);
                }
            }
        }
        entries
    }

    /// The list of messages that mention you, read off the UI thread.
    pub(crate) fn open_mentions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Mentions) {
            return self.close_modal(window, cx);
        }
        let (client, entries, tz) = (self.client.clone(), self.entries_across(), self.tz.clone());
        let job = self.rt.spawn_blocking(move || {
            client.mentions(message_panel::MENTIONS_LIMIT).map(|found| {
                found
                    .iter()
                    .map(|m| {
                        let place = entries.iter().find(|e| e.id == m.channel_id);
                        message_panel::mention_row(m, place, &tz)
                    })
                    .collect()
            })
        });
        let load = async move {
            match job.await {
                Ok(Ok(rows)) => Ok(rows),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            }
        };
        let keep = |_: &mut Shell, _, _, _: &mut Context<Shell>| {}; // not removable
        let kind = message_panel::MENTIONS;
        self.open_message_panel(ModalKind::Mentions, kind, load, keep, window, cx);
    }

    /// Open the one-to-one conversation with `user`, starting it if there is none.
    pub(crate) fn open_conversation_with(&mut self, user: UserId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.open_direct(&[user]).await });
        cx.spawn(async move |this, cx| {
            let opened = job.await;
            let _ = this.update(cx, |this, cx| {
                match opened {
                    Ok(Ok(channel)) => this.show_conversation(channel, cx),
                    Ok(Err(e)) => this.show_failure(None, &e, cx),
                    Err(e) => this.show_problem(format!("Couldn't open the conversation: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The server opened or started the conversation `channel` for you: read and write there.
    pub(crate) fn show_conversation(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.reload_workspaces();
        self.go_and_read(channel, cx);
    }

    /// Run an action picked in the ⌘K or ⇧⌘J palette.
    pub(crate) fn run_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            // Picked over them, they're there already.
            Command::Settings if self.settings_popup().is_some() => {}
            Command::Settings => self.toggle_settings(window, cx),
            Command::NewChannel => self.new_channel(window, cx),
            Command::NewConversation => self.new_direct(window, cx),
            Command::NewWorkspace => self.open_new_item(NewItem::Workspace, window, cx),
            Command::JoinWorkspace => self.open_new_item(NewItem::Join, window, cx),
            Command::Members => self.open_members(window, cx),
            Command::WelcomePage => self.open_welcome(window, cx),
            Command::YourPlace => self.open_your_place(window, cx),
            Command::Activity => self.open_activity(window, cx),
            Command::Events => self.open_events(window, cx),
            Command::Docs => self.open_docs(window, cx),
            Command::CatchUp => self.catch_up(window, cx),
            Command::Mentions => self.open_mentions(window, cx),
            Command::Saved => self.open_saved(window, cx),
            Command::Pins => self.open_pins(window, cx),
            Command::EditChannel => self.open_channel_editor(false, window, cx),
            Command::AddPanel => self.add_panel_here(window, cx),
            Command::ToggleMuted => self.toggle_muted(cx),
            Command::MarkWorkspaceRead => self.mark_workspace_read(self.ws_ix, cx),
            Command::ToggleMute => self.toggle_microphone(cx),
            Command::ToggleDeafen => self.toggle_deafen(cx),
            Command::Sounds => self.open_sounds(window, cx),
            Command::LeaveVoice => self.leave_call(cx),
            Command::OnlyPicture => self.toggle_only_picture(cx),
            Command::CaptureScreen => crate::quick_capture::start(cx),
            Command::Camera => self.open_camera_dialog(window, cx),
            Command::TurnCameraOn => self.turn_camera(CameraAction::TurnOn, window, cx),
            Command::TurnCameraOff => self.turn_camera(CameraAction::TurnOff, window, cx),
            Command::StopTerminal => self.client.stop_terminal(),
            Command::StopEverything => self.stop_everything(cx),
            Command::FoldCall => self.fold_or_show_call(cx),
            Command::PopOut => self.pop_out_next(cx),
            Command::PutBack => self.put_tiles_back(cx),
            Command::GoToTile => self.go_to_a_tile(cx),
            Command::ShowCallPicture => self.show_call_picture(cx),
            Command::EndAside => self.end_aside(cx),
            Command::StartRoom => self.start_room(false, window, cx),
            Command::StartPrivateRoom => self.start_room(true, window, cx),
            Command::InvitePeople => self.invite_people(self.ws_ix, window, cx),
            Command::Friends => self.open_friends(window, cx),
            Command::AddFriend => self.add_friend(window, cx),
            Command::Requests => self.open_requests(window, cx),
            Command::Threads => self.open_threads(window, cx),
            Command::Reminders => self.open_reminders(window, cx),
            Command::Sidebar => self.toggle_sidebar(window, cx),
            Command::Details => self.toggle_details(cx),
            Command::ShareScreen => self.start_sharing(window, cx),
            Command::ShareAnotherScreen => self.share_another(window, cx),
            Command::SwitchShare => self.switch_share(ShareSlot::First, window, cx),
            Command::SwitchSecondShare => self.switch_share(ShareSlot::Second, window, cx),
            Command::StopSharing => self.stop_share(ShareSlot::First, cx),
            Command::StopSecondShare => self.stop_share(ShareSlot::Second, cx),
            Command::ShareTerminal => self.start_terminal(window, cx),
            Command::ShareOnlySound | Command::ShareAnotherSound => {
                self.open_sound_picker(window, cx)
            }
            Command::StopOnlySound => self.stop_only_sound(cx),
            Command::Listen => self.listen_from_keys(window, cx),
            Command::StopListening => self.stop_hearing(cx),
            Command::Games => self.open_games(window, cx),
            Command::AskAgent => self.ask_an_agent(window, cx),
            Command::Status(presence) => self.set_presence(presence, cx),
            Command::StatusSentence => self.write_status(window, cx),
            Command::Theme(choice) => self.set_theme_to(choice, cx),
            Command::WhatsNew => self.open_whats_new(window, cx),
            Command::CheckForUpdates => self.check_for_updates(window, cx),
            Command::RestartToUpdate => self.restart_from_search(window, cx),
            Command::SignOut => self.ask_to_sign_out(window, cx),
            Command::InComposer(builtin) => {
                self.bring_writing_back(window, cx);
                self.run_builtin(self.writing_in(), builtin, window, cx)
            }
        }
    }

    /// The chat is in sight for one message in it, not to be read at its newest.
    fn bring_chat_for_one(&mut self, cx: &mut Context<Self>) {
        self.bring_chat_back(cx);
        // Coming back starts reading anew.
        self.catching_up.opened_for_one();
    }

    /// Scroll to the cached message `local_id` and mark it.
    pub(crate) fn reveal_row(&mut self, local_id: i64, cx: &mut Context<Self>) {
        // In the open thread if it's a reply there, else in the channel.
        let at = |list: &MessageList| list.view.position_of(local_id).ok().flatten();
        let in_thread = self.thread.as_ref().and_then(|t| at(&t.list));
        match in_thread {
            Some(_) => self.end_picture_alone(),
            None => self.bring_chat_for_one(cx),
        }
        self.scroll_to_row(local_id, cx);
    }

    /// Scroll to the cached message `local_id` where it's shown, and mark it.
    fn scroll_to_row(&mut self, local_id: i64, cx: &mut Context<Self>) {
        let at = |list: &MessageList| list.view.position_of(local_id).ok().flatten();
        let mut lists = (self.thread.iter().map(|t| &t.list)).chain(&self.list);
        let found = lists.find_map(|list| Some((list, at(list)?)));
        if let Some((list, ix)) = found {
            crate::list_scroll::reveal(&list.state, ix);
            self.mark_found(local_id, cx);
        }
    }

    /// Show a message the server told of, loading the channel's history back to it if it
    /// isn't here.
    pub(crate) fn reveal_remote(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        seq: Seq,
        cx: &mut Context<Self>,
    ) {
        self.bring_chat_for_one(cx);
        // Held here: before anything is drawn, as a glimpse of the newest messages would
        // count as having seen them.
        if let Ok(Some(local_id)) = self.client.revealed(channel, message, seq) {
            self.refresh_list();
            self.reveal_row(local_id, cx);
            return cx.notify();
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.reveal(channel, message, seq).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if s.channel != Some(channel) {
                    return;
                }
                match result {
                    Ok(Ok(Revealed::Here(local_id))) => {
                        s.refresh_list();
                        // The chat came back when you asked. A thread you opened over it
                        // since stays: you may be writing there.
                        if s.thread.is_some() && !s.chat_in_sight() {
                            s.scroll_to_row(local_id, cx);
                        } else {
                            s.reveal_row(local_id, cx);
                        }
                    }
                    Ok(Ok(Revealed::TooFarBack)) => {
                        s.show_problem("That message is too far back to show here yet.")
                    }
                    Ok(Ok(Revealed::NotHereYet)) => s.show_problem(
                        "That message hasn't arrived here yet. Try again in a moment.",
                    ),
                    Ok(Err(e)) => s.show_failure(Some("Couldn't load that message"), &e, cx),
                    Err(e) => s.show_problem(format!("Couldn't load that message: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// ⌘C in the channel's list: the selected text, or with none, the keyboard's row's
    /// text (#238).
    pub(crate) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if self.text_selection.is_none() {
            self.copy_cursor_row(ComposeTarget::Channel, cx);
            return;
        }
        let (Some(sel), Some(list)) = (&self.text_selection, &mut self.list) else {
            return;
        };
        // The text as shown, its formatting markup taken out: what the offsets are in.
        let shown = |row| list.row(row).map(|r| format::rendered(&r.body).text);
        if let Some(text) = sel.copied(shown) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(crate) fn on_select(&mut self, row: usize, event: SelectEvent, cx: &mut Context<Self>) {
        match (event, &mut self.text_selection) {
            (SelectEvent::Start(offset), _) => {
                self.text_selection = Some(TextSelection::start(TextPoint { row, offset }));
                self.found = None;
            }
            (SelectEvent::Select(range), _) => {
                self.text_selection = Some(TextSelection::range(row, range));
            }
            (SelectEvent::Extend(offset), Some(sel)) if sel.dragging => {
                sel.extend(TextPoint { row, offset })
            }
            (SelectEvent::Finish, Some(sel)) if sel.dragging => sel.finish(),
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn retry(&mut self, local_id: i64, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.retry(local_id).await });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(Ok(())) => s.refresh_list(),
                    Ok(Err(e)) => s.show_failure(Some("Retry failed"), &e, cx),
                    Err(e) => s.show_problem(format!("Retry failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Where you stand where the open channel lives, for moderation; `None` in a
    /// conversation.
    pub(crate) fn standing_here(&self) -> Option<yapp_domain::Standing> {
        let channel = self.channel?;
        self.workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| w.standing)
    }

    pub(crate) fn render_sidebar(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.in_your_place() {
            return self.render_your_sidebar(window, cx);
        }
        let t = self.theme;
        let c = t.colors;
        let update_notice = self.render_update_notice(window, cx);
        self.lit_faces.begin();
        let foot = self.render_foot(window, cx);
        let mut rosters = self.voice_rosters(cx);
        let landings = self.landings();
        let start_room = self.render_start_room(cx);
        let (banner, tint) = self.look_of_the_list(window, cx);
        let ws = self.workspaces.get(self.ws_ix);
        let group = || div().flex().flex_col().gap(px(1.0));
        let label = |text: &'static str| {
            section_label(text, &t)
                .debug_selector(|| format!("heading-{text}"))
                .px(Theme::space(2))
                .py(px(4.0))
        };
        let blocks = self.channel_blocks();
        let shown = crate::channel_sections::shown(&blocks);
        let channels = ws
            .into_iter()
            .flat_map(|w| w.channels.iter())
            .filter(|ch| shown.contains(&ch.id))
            .map(|ch| {
                let row = self.sidebar_item(
                    SidebarItem {
                        // Its place says nothing: a row that moves keeps the keys.
                        id: ("channel", 0),
                        channel: ch.id,
                        lead: Lead::Icon(voice::channel_icon(ch)),
                        aria: channel_said(ch, self.client.room(ch.id).is_some()),
                        label: ch.name.clone(),
                        unread: ch.unread,
                        mentions: ch.mentions,
                        muted: ch.muted,
                        bell: self.client.has_room_bell(ch.id),
                        // A voice room lists who's in it instead.
                        in_call: false,
                        playing: self.played_in(ch.id),
                        locked: voice::needs_lock(ch),
                        pinned: false,
                        person: None,
                        tint,
                        for_you: false,
                    },
                    cx,
                );
                let channel = ch.id;
                let voice = ch.medium == ChannelMedium::Voice;
                let row = div()
                    // By channel: a card or a press must not pass to the room that takes
                    // this one's place.
                    .id(SharedString::from(format!("room-{channel}")))
                    .group(crate::room_row::ROOM)
                    .when(ch.medium == ChannelMedium::Voice, |d| {
                        d.on_hover(cx.listener(move |this, over: &bool, _, _| {
                            this.point_at_room(channel, *over)
                        }))
                    })
                    .when(self.has_room_card(channel), |d| {
                        d.on_mouse_move(cx.listener(move |this, moved, _, cx| {
                            this.rests_on_room(channel, moved, cx)
                        }))
                        .capture_any_mouse_down(
                            cx.listener(move |this, _, _, cx| this.pressed_room(channel, cx)),
                        )
                    })
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .when(voice, |d| {
                        self.landing_place(d, channel, landings.get(&channel).copied(), cx)
                    })
                    .child({
                        // Its menu: a right-click, or the Menu key or ⇧F10 on the row.
                        let row = div()
                            .id("channel-row")
                            .debug_selector(|| format!("channel-row-{channel}"))
                            .relative()
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, press, window, cx| {
                                    this.channel_right_clicked(
                                        channel,
                                        Place::Sidebar,
                                        press,
                                        window,
                                        cx,
                                    )
                                }),
                            )
                            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                                this.channel_keyed(channel, window, cx)
                            }))
                            .child(row)
                            .children(self.render_room_join(channel, cx))
                            .children(self.render_channel_menu(channel, Place::Sidebar, cx));
                        let row = self.row_to_pick_up(row, ch, cx);
                        let id = SharedString::from(format!("room-in-view-{channel}"));
                        in_view::in_view(id, row)
                    })
                    .children(self.render_card_beside(channel, cx))
                    .children(rosters.remove(&ch.id))
                    .children(self.landing_note(landings.get(&channel).copied()));
                let row = self.arranged_row(row, ch, &blocks, cx);
                (channel, row.into_any_element())
            })
            .collect();
        let channels = self.render_channel_blocks(blocks, channels, start_room, cx);
        div()
            .flex_none()
            .w(px(t.layout.sidebar_width))
            .h_full()
            .bg(c.sidebar)
            .flex()
            .flex_col()
            .child(
                div()
                    // Level with the page's header.
                    .mt(px(sheet::AROUND))
                    .h(px(t.layout.header_height))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(Theme::space(2))
                    .gap(Theme::space(1))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .children(self.render_workspace_name(cx)),
                    )
                    .child(self.render_sidebar_button(cx)),
            )
            .child(
                div()
                    .on_children_prepainted(in_view::follow(&self.channels_scroll))
                    .id("channels")
                    .debug_selector(|| "channels".to_owned())
                    .role(Role::List)
                    .aria_label("Channels")
                    .on_drag_move(cx.listener(|this, e, _, cx| this.person_dragged(e, cx)))
                    .flex_1()
                    .px(Theme::space(2))
                    .py(Theme::space(3))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .children(banner)
                    .child(in_view::in_view("places-in-view", self.render_places(cx)))
                    .child(
                        group()
                            .child(in_view::in_view(
                                "channels-heading-in-view",
                                label("Channels").when(
                                    !self.fixture
                                        && ws.is_some_and(|w| {
                                            w.standing.may(yapp_domain::Power::ManageChannels)
                                        }),
                                    |d| {
                                        d.child(
                                            heading_button(
                                                "new-channel",
                                                Icon::Add,
                                                "New channel",
                                                &t,
                                            )
                                            .debug_selector(|| "new-channel".to_owned())
                                            .on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.new_channel(window, cx)
                                                }),
                                            ),
                                        )
                                    },
                                ),
                            ))
                            .child(channels),
                    )
                    .scrolls_with(&self.channels_scroll, &t),
            )
            .children(update_notice)
            .child(foot)
            .into_any_element()
    }

    /// The top of a community's sidebar: search (⌘K), its events and its docs, each a row that
    /// opens its page. What's yours is in your place (`your_place.rs`).
    fn render_places(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        // `name` is what a screen reader says: the words, plus the shortcut if any.
        let place = |id: &'static str, glyph: Icon, label: &'static str, name: SharedString| {
            Row::new(id, label)
                .lead(icon(glyph, t.layout.icon, c.muted))
                .build(&t)
                .role(Role::Button)
                .aria_label(name)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(
                place(
                    "open-search",
                    Icon::Search,
                    "Search",
                    crate::your_place::search_says().into(),
                )
                .child(
                    div()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(shortcut::label(crate::keys::SEARCH.shown())),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx))),
            )
            .when(self.offers_events(), |d| {
                d.child(self.render_events_place(cx))
            })
            .when(self.offers_docs(), |d| {
                // Chosen also when it's open already.
                let chosen = cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                    this.sidebar.chose();
                    cx.notify();
                });
                let by_key = cx.listener(|this, up: &gpui::KeyUpEvent, _, cx| {
                    if matches!(up.keystroke.key.as_str(), "enter" | "space") {
                        this.sidebar.chose();
                        cx.notify();
                    }
                });
                let docs = div().id("to-docs").on_click(chosen).on_key_up(by_key);
                d.child(docs.child(self.render_docs_place(cx)))
            })
    }

    /// The row of the conversation `d`: the other person and their status, or a group icon.
    pub(crate) fn direct_row(
        &mut self,
        d: &yapp_client_core::cache::DirectView,
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = conversation_name(&d.others);
        let mut aria = format!("Conversation with {name}");
        let (lead, person) = match d.others.as_slice() {
            [one] => {
                let size = AvatarSize::Row;
                let picture = self.render_avatar(one, size.px(), cx);
                let shown = self.client.status_of(one.id);
                aria = format!("{aria}, {}", status::label(shown));
                let ring = self.theme.colors.sidebar;
                let lead = avatar::with_status(picture, size, shown, ring, &self.theme);
                (Lead::Avatar(lead), Some(one.clone()))
            }
            _ => (Lead::Icon(Icon::Members), None),
        };
        let item = SidebarItem {
            id: ("direct", 0),
            channel: d.id,
            lead,
            aria,
            label: name,
            // In red those that were to reach you, as Home counts them.
            unread: match self.waits_in(d) {
                true => d.waiting,
                false => d.unread,
            },
            // Everything in a conversation is to you already.
            mentions: 0,
            muted: d.muted,
            bell: false,
            in_call: !self.client.voice_in(d.id).is_empty(),
            playing: self.played_in(d.id),
            locked: false,
            pinned,
            person,
            tint: None,
            for_you: self.waits_in(d),
        };
        // By conversation: a row that moves keeps the keys.
        div()
            .id(SharedString::from(format!("conversation-{}", d.id)))
            .debug_selector(|| format!("conversation-{}", d.id))
            .child(self.sidebar_item(item, cx))
            .into_any_element()
    }

    /// One channel or conversation in the sidebar list.
    fn sidebar_item(&self, item: SidebarItem, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let SidebarItem {
            id,
            channel,
            lead,
            aria,
            label,
            unread,
            mentions,
            muted,
            bell,
            in_call,
            playing,
            locked,
            pinned,
            person,
            tint,
            for_you,
        } = item;
        let tint = tint.filter(|_| self.channel == Some(channel));
        let t = self.theme;
        let c = t.colors;
        // Under For you, the requests or Friends page, the channel isn't on screen; beside For
        // you, that's the row you're at.
        let here = self.channel == Some(channel) && !self.page_open();
        let active = here && !self.for_you_is_beside();
        let aria = named(aria, active);
        let aria = match (unread::badge(unread), unread::badge(mentions)) {
            (Some(n), Some(m)) => format!("{aria}, {n} unread, {m} for you"),
            (Some(n), None) => format!("{aria}, {n} unread"),
            _ => aria,
        };
        let aria = match in_call {
            true => format!("{aria}, call going"),
            false => aria,
        };
        let aria = match &playing {
            Some(playing) => format!("{aria}, {playing}"),
            None => aria,
        };
        let aria = if muted {
            format!("{aria}, muted")
        } else {
            aria
        };
        let aria = match pinned {
            true => format!("{aria}, pinned"),
            false => aria,
        };
        let aria = match bell {
            true => format!("{aria}, tells you when someone's here"),
            false => aria,
        };
        // What's for you is red: mentions of you, in place of the plain count, and messages
        // in a conversation.
        let plain = match for_you {
            true => pill::Count::ForYou,
            false => pill::Count::Unread,
        };
        let badge = match unread::row_badge(unread, mentions, muted) {
            Some(unread::RowBadge::Mentions(m)) => Some(pill::count(m, pill::Count::ForYou, &t)),
            Some(unread::RowBadge::Unread(n)) => Some(pill::count(n, plain, &t)),
            None => None,
        };
        let lead = match lead {
            Lead::Icon(glyph) => {
                let mark = match (active, tint) {
                    (true, Some(tint)) => tint.mark,
                    (true, None) => c.text,
                    (false, _) => c.muted,
                };
                icon(glyph, t.layout.icon, mark).into_any_element()
            }
            Lead::Avatar(avatar) => avatar,
        };
        let selector = format!("row-{label}");
        let mut row = Row::new(id, label)
            .lead(lead)
            .selected(active)
            .chosen_on(tint.map(|tint| tint.background))
            .strong(badge.is_some())
            .faded(muted);
        if locked {
            row = row.after_label(icon(Icon::PrivateChannel, 12.0, c.muted));
        }
        if in_call {
            row = row.after_label(icon(Icon::Call, 12.0, c.success));
        }
        if playing.is_some() {
            row = row.after_label(crate::games::signs::sign(12.0, &t));
        }
        if muted {
            row = row.after_label(icon(Icon::BellOff, 12.0, c.muted));
        }
        if bell {
            row = row.after_label(icon(Icon::Bell, 12.0, c.muted));
        }
        match badge {
            Some(badge) => row = row.end(badge),
            None if pinned => row = row.end(icon(Icon::Pin, 14.0, c.muted)),
            None => {}
        }
        // The one you're at shows its menu to a mouse without a right button, too.
        if here && self.offers_pin(channel).is_some() {
            row = row.end(self.render_conversation_more(channel, person.clone(), cx));
        }
        row.build(&t)
            .when_some(self.channel_list.row_keys(channel), |row, keys| {
                row.track_focus(keys)
            })
            .debug_selector(|| selector)
            .role(Role::ListItem)
            .aria_label(SharedString::from(aria))
            .on_click(cx.listener(move |this, press, window, cx| {
                this.row_clicked(channel, press, window, cx)
            }))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                this.points_at(crate::ahead::Place::Channel(channel), *over, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.channel_ahead(channel, cx)),
            )
            .when_some(person, |row, person| {
                // The other person's menu: a right-click, or the Menu key or ⇧F10.
                let for_keys = person.clone();
                row.relative()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            cx.stop_propagation();
                            let person = person.clone();
                            this.person_right_clicked(
                                person,
                                MenuPlace::Conversation(channel),
                                press,
                                window,
                                cx,
                            )
                        }),
                    )
                    .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                        this.person_keyed(
                            for_keys.clone(),
                            MenuPlace::Conversation(channel),
                            window,
                            cx,
                        )
                    }))
                    .children(self.render_person_menu(MenuPlace::Conversation(channel), cx))
            })
            .map(|row| self.with_group_menu(row, channel, cx))
    }

    /// The open channel's name, or a conversation's people. A channel's heading puts
    /// its sidebar icon in front.
    pub(crate) fn current_title(&self) -> String {
        if let Some(ch) = self.current_channel() {
            return ch.name.clone();
        }
        self.channel
            .and_then(|id| self.directs.iter().find(|d| d.id == id))
            .map(|d| conversation_name(&d.others))
            .unwrap_or_default()
    }

    pub(crate) fn current_channel(&self) -> Option<&ChannelSummary> {
        let id = self.channel?;
        self.workspaces
            .iter()
            .flat_map(|w| w.channels.iter())
            .find(|c| c.id == id)
    }

    /// The open channel's topic beside its name, filling the header's free space; owners
    /// and admins click it (or "Add a topic") to edit it.
    /// In place of the composer, while something keeps you from writing here.
    pub(crate) fn composer_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.render_blocked_note()
            .or_else(|| self.render_rules_note(cx))
            .or_else(|| self.render_timed_out_note())
            .or_else(|| self.render_only_others_post_note())
    }

    pub(crate) fn render_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.begin_drawing_voice_messages(ComposeTarget::Channel);
        self.video_player.begin_drawing(ComposeTarget::Channel);
        if self.panel_over_the_chat()
            && let Some(panel) = self.render_panel(window, cx)
        {
            return panel;
        }
        let t = self.theme;
        if let Some(e) = &self.list_error {
            return failed_state(e.clone(), &t).into_any_element();
        }
        if let Some(forum) = self.render_forum(cx) {
            self.watch_forum(cx);
            return forum;
        }
        match &self.list {
            None => self.render_no_messages(cx),
            Some(l) if l.len() == 0 => self.render_no_messages(cx),
            Some(l) => {
                let state = l.state.clone();
                let all_here = (self.channel).is_some_and(|c| self.history_complete.contains(&c));
                let unloaded = if all_here { 0.0 } else { l.not_loaded() };
                self.begin_catching_up();
                let catching_up = self.render_catching_up(cx);
                let messages = div()
                    .id("messages")
                    .key_context("MessageList")
                    .track_focus(&self.list_focus)
                    .on_action(cx.listener(|this, _: &CopyMessage, _, cx| this.copy_selection(cx)));
                let messages = self.on_message_keys(messages, ComposeTarget::Channel, cx);
                self.on_row_keys(messages, ComposeTarget::Channel, cx)
                    .role(Role::List)
                    .aria_label("Messages")
                    .aria_description(crate::message_row::keys_hint(ComposeTarget::Channel))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        list(
                            state.clone(),
                            cx.processor(|this, ix, window, cx| {
                                let pane = ComposeTarget::Channel;
                                let row = this.render_moving_row(pane, ix, window, cx);
                                let row = this.watch_row(ix, row).into_any_element();
                                this.with_pictures_under(pane, ix, row, cx)
                            }),
                        )
                        .flex_1()
                        .pb(Theme::space(4))
                        .scrollbar("messages-bar", with_unloaded(&state, unloaded), &t)
                        .on_moved(cx, Self::messages_dragged),
                    )
                    .child(sheet::soft_top(&state, &t))
                    .children(catching_up)
                    .into_any_element()
            }
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.thrown.begin();
        self.toast_room.begin(Part::Shell, None);
        self.profile_images.set_scale(window.scale_factor());
        self.ready_your_card(window.scale_factor(), cx);
        self.watch_mute_ends(cx);
        self.settle_menus(window, cx);
        self.defer_crash_offer(window, cx);
        self.settle_watching(window, cx);
        self.settle_your_place();
        self.settle_for_you(window, cx);
        self.settle_settings(window);
        self.settle_sidebar(window, cx);
        self.settle_over_picture(window, cx);
        self.settle_news(window);
        self.settle_sounds(window, cx);
        self.settle_search(cx);
        self.keep_open_what_you_write_in(window, cx);
        self.follow_joining();
        self.return_keys(window, cx);
        self.settle_call_details(window, cx);
        self.settle_aside(window, cx);
        self.settle_ask(window, cx);
        self.settle_ai_field(window, cx);
        self.settle_at_work(window, cx);
        self.make_call_figures(cx.background_executor().now());
        self.look_at_panel(cx);
        self.settle_live_lines(window, cx);
        self.go_if_its_here(window, cx);
        self.settle_edit(window, cx);
        self.settle_game_inside(window, cx);
        self.settle_call_question();
        self.settle_call_in_view(window, cx);
        self.settle_beside_chat(window, cx);
        let t = self.theme;
        let c = t.colors;
        let root = crate::keys::tells(div())
            .key_context(match self.game_inside.hears() {
                true => crate::keys::GAME_HAS_THEM,
                false => crate::keys::SHELL,
            })
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, ev, _, cx| {
                this.game_inside.you_did_something();
                this.you_are_here(cx);
                this.talk_key_down(ev, cx);
            }))
            .capture_key_up(cx.listener(|this, ev, _, cx| {
                this.aside_key_up(ev, cx);
                this.ask_key_up(ev, cx);
                this.talk_key_up(ev, cx);
            }))
            .on_modifiers_changed(
                cx.listener(|this, ev: &gpui::ModifiersChangedEvent, _, cx| {
                    this.modifiers_changed(ev.modifiers, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &ToggleSearch, window, cx| this.toggle_search(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleActions, window, cx| this.toggle_actions(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleAi, window, cx| this.toggle_ai(window, cx)))
            .on_action(
                cx.listener(|this, _: &AttachFiles, window, cx| this.attach_by_key(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ThreadOnLast, window, cx| this.thread_key(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::message_row::FocusRows, window, cx| {
                    this.focus_rows(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseTopmost, window, cx| {
                this.escape_or_leave_page(window, cx)
            }))
            .on_key_down(cx.listener(Self::closer_key))
            .on_action(
                cx.listener(|this, _: &crate::tabbing::NextControl, window, cx| {
                    this.step_control(true, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::tabbing::PreviousControl, window, cx| {
                    this.step_control(false, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &NextChannel, window, cx| {
                this.go_and_write(window, cx, |this, cx| this.step_channel(1, cx))
            }))
            .on_action(cx.listener(|this, _: &PrevChannel, window, cx| {
                this.go_and_write(window, cx, |this, cx| this.step_channel(-1, cx))
            }))
            .on_action(cx.listener(|this, _: &NextUnread, window, cx| {
                this.go_and_write(window, cx, |this, cx| this.step_unread(true, cx))
            }))
            .on_action(cx.listener(|this, _: &PrevUnread, window, cx| {
                this.go_and_write(window, cx, |this, cx| this.step_unread(false, cx))
            }))
            .on_action(cx.listener(|this, _: &crate::panels::NextTab, window, cx| {
                this.step_tab(1, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &crate::panels::PreviousTab, window, cx| {
                    this.step_tab(-1, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &OpenGifs, window, cx| this.toggle_gifs(window, cx)))
            .on_action(
                cx.listener(|this, _: &LastPlace, window, cx| this.go_to_last_place(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::your_place::OpenYourPlace, window, cx| {
                    this.open_your_place(window, cx)
                }),
            )
            .on_action(cx.listener(|this, a: &SwitchWorkspace, window, cx| {
                let index = a.index;
                this.go_and_write(window, cx, move |this, cx| this.switch_workspace(index, cx))
            }))
            .on_action(cx.listener(|this, _: &ToggleInspector, _, cx| this.toggle_details(cx)))
            .on_action(
                cx.listener(|this, _: &crate::sidebar::ToggleSidebar, window, cx| {
                    this.toggle_sidebar(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::catching_up::MarkOpenRead, _, cx| {
                    this.mark_open_channel_read(cx)
                }),
            )
            .on_action(cx.listener(
                |this, _: &crate::watch_and_talk::ToggleOnlyPicture, _, cx| {
                    this.toggle_only_picture(cx)
                },
            ))
            // The keys are on nothing just after something was made large, or with that alone.
            .on_action(cx.listener(|this, _: &ShowMenu, window, cx| {
                if !this.large_menu_keyed(window, cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &UndoToast, window, cx| this.undo_toast(window, cx)))
            .on_action(cx.listener(
                |this, _: &crate::voice_message::RecordVoiceMessage, window, cx| {
                    this.toggle_voice_message(window, cx)
                },
            ))
            .on_action(
                cx.listener(|this, _: &way_back::GoBack, window, cx| this.leave_page(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::call_controls::ToggleMicrophone, _, cx| {
                    this.toggle_microphone(cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::call_controls::ToggleDeafen, _, cx| {
                    this.toggle_deafen(cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::soundboard::ToggleSounds, window, cx| {
                    this.toggle_sounds(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::call_controls::ToggleCamera, window, cx| {
                    this.camera_on_or_off(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::call_controls::ToggleShare, window, cx| {
                    this.share_from_keys(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::call_controls::SwitchShare, window, cx| {
                    this.switch_from_keys(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::call_controls::StopEverything, _, cx| {
                    this.stop_everything(cx)
                }),
            )
            .on_action(cx.listener(
                |this, _: &crate::listen_together::ToggleListening, window, cx| {
                    this.listen_from_keys(window, cx)
                },
            ))
            // Any input in the window means someone's here (for going idle on its own).
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                this.idle.touch(Instant::now());
                this.stirred(true, cx);
            }))
            .capture_key_down(cx.listener(|this, _, _, cx| {
                this.idle.touch(Instant::now());
                this.stirred(false, cx);
            }))
            .size_full()
            .relative()
            .flex()
            .bg(match self.picture_alone() {
                true => c.bg,
                false => c.sidebar,
            })
            .text_color(c.text)
            .font(crate::ui_font::ui_font())
            .text_size(px(t.size.body));

        let root = root.child(from_here(self.window_covered()));
        let root = match &self.load_error {
            Some(e) => {
                let error = centered(&t, problem(e.clone(), &t).text_color(c.muted));
                self.settle_sign_menu(window, cx);
                // A call goes on, and so does what you share in it.
                root.flex_col()
                    .children(self.render_your_sign(cx))
                    .child(div().flex_1().min_h_0().child(error))
            }
            None => {
                // Offline, then a lockdown (or its suggestion) where you are.
                let banner: Vec<AnyElement> =
                    crate::offline_banner::banner(&t, self.fixture, self.shown_connection())
                        .into_iter()
                        .chain(self.render_trying_out(cx))
                        .chain(self.render_peace_banner(cx))
                        .collect();
                self.keep_peace_ticking(cx);
                let header = self.render_header(window, cx);
                let panel_tabs = self.render_panel_tabs(window, cx);
                let catch_up = self.render_catch_up(cx);
                let ended_unseen = self.render_ended_unseen(cx);
                self.settle_sign_menu(window, cx);
                // Alone, the picture has a sign of its own (`over_picture.rs`).
                self.settle_line(window, cx);
                let sign = match self.line_is_away() {
                    _ if self.picture_alone() || self.line_lies_over() => None,
                    true => self.render_question_without_line(cx),
                    false => self.render_your_sign(cx),
                };
                let line_over = self.render_line_over(cx);
                let share_notes = self.render_share_notes(cx);
                let smaller_note = self.render_smaller_note(cx);
                let sound_note = self.render_sound_note(cx);
                let terminal_question = self.render_terminal_question(window, cx);
                let camera_note = self.render_camera_note(cx);
                let effect_note = self.render_camera_effect_note(cx);
                let listening_line = self.render_listening_line(cx);
                let alone_bar = self.render_alone_bar(cx);
                let bars = (terminal_question.into_iter())
                    .chain(alone_bar)
                    .chain(ended_unseen)
                    .chain(sign)
                    .chain(share_notes)
                    .chain(smaller_note)
                    .chain(sound_note)
                    .chain(camera_note)
                    .chain(effect_note)
                    .chain(listening_line)
                    .collect();
                self.catch_up_share_videos(cx);
                self.follow_your_preview(window);
                self.catch_up_camera_videos(cx);
                self.follow_cameras(window);
                self.pop_outs_ask(cx);
                // An enlarged share, camera or terminal takes the place of the stage with the
                // others along it (`stage/large.rs`), and the messages and composer go where
                // you want them (`chat_place.rs`).
                self.settle_tile_menu(window, cx);
                self.settle_place_menu(window, cx);
                self.settle_chat_place(window, cx);
                let fills = self.call_fills();
                let enlarged = self.render_large(!fills, window, cx);
                // Not drawn behind it either: a camera's one picture is fitted to one place.
                let stage = match enlarged {
                    Some(_) => None,
                    None => self.render_stage(fills, window, cx),
                };
                // The chat keeps its floor under a stage; alone, all of the room is its.
                let floor = match stage.as_ref().or(enlarged.as_ref()) {
                    Some(_) => crate::stage::chat_floor(f32::from(window.viewport_size().height)),
                    None => 0.0,
                };
                let under_stage = |chat: Vec<AnyElement>| {
                    div()
                        .flex_grow(1.0)
                        .flex_shrink_1()
                        .flex_basis(px(floor))
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .children(chat)
                };
                let gone = self.render_gone(window, cx);
                // Rules that wait for you open their page once, and close the composer.
                self.welcome_when_due(window, cx);
                let composer = match self.composer_note(cx) {
                    Some(note) => note,
                    None => {
                        let composer = self.render_composer(ComposeTarget::Channel, window, cx);
                        match self.render_post_title() {
                            // In a forum, the composer writes a new post under its title.
                            Some(title) => div()
                                .flex()
                                .flex_col()
                                .child(title)
                                .child(composer)
                                .into_any_element(),
                            None => composer,
                        }
                    }
                };
                let composer = div()
                    .flex_none()
                    .child(composer)
                    .child(self.toast_room.keeps_off(Part::Shell))
                    .into_any_element();
                let chat_is = self.chat_is();
                let under_picture = match chat_is.filter(|_| enlarged.is_some()) {
                    Some(chat) => self.render_under_picture(chat, cx),
                    None => Vec::new(),
                };
                let alone = self.picture_alone();
                let sections = self.sections.clone();
                let column =
                    |width: f32| StyleRefinement::default().flex_none().w(px(width)).h_full();
                let body = place(
                    &sections.messages,
                    StyleRefinement::default().flex_1().w_full().min_h_0(),
                    window,
                );
                let body = self.with_call_in_view(body, window, cx);
                // Who plays there is the chat's top line, wherever the chat is.
                let chat_here = !self.side_covers_the_chat() && !self.panel_over_the_chat();
                let playing = (chat_here.then(|| self.render_game_row(cx))).flatten();
                let (chat, beside) = match chat_is {
                    Some(Chat::Beside(width)) if self.thread.is_none() => {
                        let chat = match self.panel_over_the_chat() {
                            true => vec![body],
                            false => playing.into_iter().chain([body, composer]).collect(),
                        };
                        let beside = self.render_chat_beside(width, chat, cx);
                        (None, Some(beside))
                    }
                    Some(Chat::Beside(_) | Chat::LastMessage | Chat::Away) => (None, None),
                    // No room for both: what's opened is where the chat was.
                    _ if chat_is.is_some() && self.side_covers_the_chat() => {
                        let style = StyleRefinement::default().flex_1().w_full().min_h_0();
                        (Some(vec![place(&sections.side, style, window)]), None)
                    }
                    _ if self.beside.is_over_the_chat() => {
                        let covers = self.side_covers_the_chat() && !self.beside.moves();
                        let chat = playing.into_iter().chain([body, composer]);
                        let under = (!covers).then(|| chat.collect::<Vec<_>>());
                        let page = self.render_beside_chat(window);
                        let both = div().relative().flex_1().min_h_0().w_full();
                        let both = both.flex().flex_col().children(under.into_iter().flatten());
                        let both =
                            both.children(page.map(|page| div().absolute().inset_0().child(page)));
                        (Some(vec![both.into_any_element()]), None)
                    }
                    // What you write goes to the chat, so its box waits there.
                    _ if self.panel_over_the_chat() => (Some(vec![body]), None),
                    _ => {
                        let chat = playing.into_iter().chain([body, composer]);
                        (Some(chat.collect()), None)
                    }
                };
                // A game and its chat are one surface under the channel's header.
                let (with_the_game, beside) = match !alone && self.large_game_here().is_some() {
                    true => (beside, None),
                    false => (None, beside),
                };
                // For you, with this channel beside it.
                let for_you = self.for_you_with_room();
                let sidebar = self.sidebar_is();
                let rail =
                    (!alone).then(|| place(&sections.rail, column(t.layout.rail_width), window));
                let beside_the_page = (!alone && sidebar == Sits::Beside).then(|| {
                    [
                        self.render_sidebar_section(window, cx),
                        self.lit_faces.light.clone().into_any_element(),
                    ]
                });
                let over_the_page =
                    (!alone && sidebar == Sits::Over).then(|| self.render_sidebar_over(window, cx));
                root.children(rail)
                    .children(beside_the_page.into_iter().flatten())
                    .child(
                        div()
                            .id("main")
                            .relative()
                            .role(Role::Main)
                            .on_mouse_down(
                                MouseButton::Navigate(NavigationDirection::Back),
                                cx.listener(|this, _, window, cx| this.leave_page(window, cx)),
                            )
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                this.leave_panel(cx);
                                this.bring_chat_back(cx);
                                this.add_files(
                                    ComposeTarget::Channel,
                                    paths.paths().iter().cloned(),
                                    cx,
                                )
                            }))
                            .flex_1()
                            .min_w_0()
                            .map(|d| match alone {
                                true => d.h_full(),
                                false => (sheet::sheet(d, &t))
                                    .my(px(sheet::AROUND))
                                    .mr(px(sheet::AROUND)),
                            })
                            .flex()
                            .flex_col()
                            .child(self.toast_room.is_page())
                            .child(self.render_bars(bars, cx))
                            .map(|d| {
                                if self.activity_open() {
                                    d.children(banner).child(self.place_page(window, cx))
                                } else if self.events_open() || self.docs_open() {
                                    d.children(banner)
                                        .children(self.render_back_bar(cx))
                                        .child(self.place_page(window, cx))
                                } else if let Some(end) = self.render_caught_up(cx) {
                                    d.children(banner).child(self.with_way_to_sidebar(end, cx))
                                } else if self.requests_open() {
                                    d.children(banner)
                                        .children(self.render_back_bar(cx))
                                        .child(self.place_page(window, cx))
                                } else if self.friends_open() {
                                    d.children(banner).child(self.place_page(window, cx))
                                } else if crate::welcome::welcome_shown(
                                    self.workspaces.len(),
                                    self.channel.is_some(),
                                ) {
                                    let welcome =
                                        self.render_welcome(window, cx).into_any_element();
                                    d.children(banner)
                                        .child(self.with_way_to_sidebar(welcome, cx))
                                } else if let Some(wide) = for_you {
                                    let list = div()
                                        .debug_selector(|| "for-you-list".into())
                                        .flex_none()
                                        .w(px(wide))
                                        .h_full()
                                        .child(self.place_page(window, cx));
                                    let opened = div()
                                        .debug_selector(|| "beside-for-you".into())
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .border_l_1()
                                        .border_color(c.line)
                                        .flex()
                                        .flex_col();
                                    let opened = match gone {
                                        Some(gone) => {
                                            opened.child(self.render_beside_gone(cx)).child(gone)
                                        }
                                        None => opened
                                            .children(self.render_beside_header(cx))
                                            .children(panel_tabs)
                                            .children(catch_up)
                                            .children(stage)
                                            .children(chat.map(under_stage)),
                                    };
                                    let both = div().flex_1().min_h_0().flex();
                                    d.children(banner).child(both.child(list).child(opened))
                                } else if let Some(gone) = gone {
                                    d.children(banner)
                                        .children(self.render_back_bar(cx))
                                        .child(self.with_way_to_sidebar(gone, cx))
                                } else if let Some(large) = enlarged {
                                    let d = d
                                        .children((!alone).then_some(header))
                                        .children(banner)
                                        .children(catch_up);
                                    match alone {
                                        true => {
                                            d.child(self.render_picture_alone(large, under_picture))
                                        }
                                        // The panels are where the chat is, if it's here.
                                        false if with_the_game.is_some() => d.child(
                                            div()
                                                .flex_1()
                                                .min_h_0()
                                                .flex()
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .child(large),
                                                )
                                                .children(with_the_game),
                                        ),
                                        false => d
                                            .children(panel_tabs.filter(|_| chat.is_some()))
                                            .child(large)
                                            .children(under_picture)
                                            .children(chat.map(under_stage)),
                                    }
                                } else {
                                    d.child(header)
                                        .children(panel_tabs)
                                        .children(banner)
                                        .children(catch_up)
                                        .children(stage)
                                        .children(chat.map(under_stage))
                                }
                            })
                            .children(line_over)
                            .children((!alone).then(|| sheet::corners(&t)).into_iter().flatten()),
                    )
                    // For you, requests and Friends have neither a thread nor details, nor
                    // has a channel that went.
                    .when(!self.page_open() && self.gone.is_none(), |d| {
                        if let Some(beside) = self.render_side(window) {
                            self.side_panel.is_there(self.channel);
                            return d.child(beside);
                        }
                        // What's opened takes the details panel's place meanwhile.
                        let width = match (chat_is, &self.thread) {
                            // Beside the call, a thread is no wider than the chat.
                            (Some(Chat::Beside(width)), Some(_)) => Some(width),
                            _ if alone => None,
                            (Some(_), Some(_)) => self.width_beside_the_chat(),
                            _ => (self.left_at.details_open && self.room_for_details())
                                .then_some(t.layout.inspector_width),
                        };
                        let open = beside.is_some() || width.is_some();
                        self.side_panel.follow(self.channel, open);
                        // A thread is a sheet too; the details lie on the ground.
                        let on_sheet = beside.is_some() || self.thread.is_some();
                        let panel = beside.or_else(|| {
                            let width = width? - if on_sheet { sheet::AROUND } else { 0.0 };
                            Some(place(&sections.side, column(width), window))
                        });
                        let panel = panel.map(|panel| match on_sheet {
                            true => (sheet::sheet(div(), &t))
                                .h_full()
                                .child(panel)
                                .children(sheet::corners(&t)),
                            false => div().h_full().child(panel),
                        });
                        let panel = panel.map(|panel| {
                            let around = px(sheet::AROUND);
                            let panel = div().h_full().py(around).child(panel);
                            panel.when(on_sheet, |d| d.pr(around)).into_any_element()
                        });
                        d.children(panel.map(|p| sliding(p, self.side_panel.just_opened())))
                    })
                    .children(over_the_page)
            }
        };
        self.settle_listen_menu(window, cx);
        let listen_menu = self.render_listen_menu(cx);
        // Above the app, under a dialog opened over it (Settings, a question).
        let mut viewer = self.render_image_viewer(window, cx);
        let mut large: Vec<_> = (self.open_dialogs().filter(|m| m.is_large()))
            .map(|modal| self.render_modal(modal, window, cx))
            .collect();
        large.reverse();
        // Under what your call opens from them, and under a call that rings.
        let under_large = (!large.is_empty()).then(|| viewer.take()).flatten();
        let root = root
            .child(from_here(false))
            .children(under_large)
            .children(large)
            .children(self.render_incoming_calls(cx))
            .children(self.render_your_place_hint(cx))
            .children(self.render_profile_card(cx))
            .children(self.render_person_menu(MenuPlace::Window, cx))
            .children(listen_menu)
            // Drawn over all of it, and here as the toast keeps clear of it.
            .children(self.render_ask_card(window, cx))
            .children(self.render_toast(cx))
            .children(self.news.render())
            .children(self.render_lost_edits(cx))
            .children(self.render_selection_bar(window, cx));
        let confirm = self.render_confirm(window, cx);
        let dialog = self.modal.as_ref().filter(|modal| !modal.is_large());
        let dialog = dialog.map(|modal| self.render_modal(modal, window, cx));
        root.children(viewer)
            .children(dialog)
            .children(confirm)
            .children(self.render_call_notices(cx))
            // Never with a dialog open, so Tab needs no way to it from one.
            .children(self.render_call_question(cx))
            .child(self.watch_first_clicks(cx))
    }
}

impl Shell {
    /// `modal` over what's under it, dimmed. A click beside it closes it.
    fn render_modal(&self, modal: &Modal, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let name = match modal.kind {
            // Another dialog may be over them.
            ModalKind::Settings => "settings-scrim",
            _ => "modal-scrim",
        };
        let scrim = div()
            .on_children_prepainted(in_view::follow(&modal.scroll))
            .id(name)
            .debug_selector(move || name.into())
            .absolute()
            .inset_0()
            .bg(t.colors.scrim)
            .flex()
            .justify_center();
        let scrim = match modal.kind {
            // Never higher than the window (`paged::size_in`).
            _ if modal.is_large() => scrim.items_center(),
            // In a low window the whole dialog scrolls, and follows the keys.
            _ => scrim
                .items_start()
                .pt(modal_top(window))
                .pb(Theme::space(5)),
        };
        scrim
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, press: &gpui::MouseDownEvent, window, cx| {
                    // The second of two clicks is still about what opened it.
                    if press.click_count == 1 {
                        this.leave_modal(window, cx)
                    }
                }),
            )
            .child(
                div()
                    .id("modal-panel")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(modal.view.clone()),
            )
            .scrolls_with(&modal.scroll, &t)
            .into_any_element()
    }
}

pub fn centered(t: &Theme, text: impl IntoElement) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(Theme::space(6))
        .text_size(px(t.size.body))
        .text_color(t.colors.muted)
        // Without a box of its own the text would be as wide as it is on one line.
        .child(div().min_w_0().max_w(px(480.)).text_center().child(text))
}

/// Print a mark for a moment in the past (e.g. when a frame finished painting).
pub fn mark_at(name: &str, at: Instant) {
    let since_start = yapp_marks::since_process_start().saturating_sub(at.elapsed());
    println!("{}", yapp_marks::format_mark(name, since_start));
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
}

/// A list in the details panel, which scrolls with all of it.
fn beside_a_channel(scroll: &ScrollHandle, cx: &mut App) -> Rc<People> {
    Rc::new(People::new(scroll.clone(), Room::Narrow, cx).airy())
}

/// Call `f` with the paint time of the first frame painted after `after`, as seen at
/// the start of the next frame (frame callbacks run before that frame draws).
pub fn when_painted(
    window: &mut Window,
    probe: Rc<Cell<Option<Instant>>>,
    after: Instant,
    f: impl FnOnce(Instant, &mut Window, &mut App) + 'static,
) {
    window.on_next_frame(move |window, cx| match probe.get() {
        Some(at) if at > after => f(at, window, cx),
        _ => when_painted(window, probe, after, f),
    });
}

/// What a screen reader says for a channel in the sidebar. Where a lock shows that it's private,
/// that comes first: beside the "open" of the one on screen it would sound as if everybody could
/// come in.
fn channel_said(ch: &ChannelSummary, is_temporary: bool) -> String {
    let kind = match ch.medium {
        ChannelMedium::Voice if is_temporary => "Temporary voice room",
        ChannelMedium::Voice => "Voice channel",
        ChannelMedium::Forum => "Forum",
        ChannelMedium::Text | ChannelMedium::Unknown => "Channel",
    };
    match voice::needs_lock(ch) {
        true => format!("Private {} {}", kind.to_lowercase(), ch.name),
        false => format!("{kind} {}", ch.name),
    }
}

/// One channel or conversation in the sidebar list.
struct SidebarItem {
    id: (&'static str, usize),
    channel: ChannelId,
    lead: Lead,
    /// What a screen reader announces (before the unread count).
    aria: String,
    label: String,
    unread: u32,
    /// Unread messages that mention you or reply to you.
    mentions: u32,
    /// You muted it: dimmed, and only mentions show.
    muted: bool,
    /// A voice room you have a bell on: a small bell after its name.
    bell: bool,
    /// A conversation with a call going: a phone mark after its name.
    in_call: bool,
    /// What people play there: a small sign after its name.
    playing: Option<String>,
    /// A private channel whose icon doesn't say so: a small lock after its name.
    locked: bool,
    /// A conversation you pinned: a pin at the end, while nothing's new there.
    pinned: bool,
    /// The other person in a one-to-one conversation: a right-click opens their menu.
    person: Option<yapp_protocol::http::UserDto>,
    /// How it looks while it's the open one, if not as everywhere.
    tint: Option<Tint>,
    /// Everything new in it is for you, as in a conversation: its count is red.
    for_you: bool,
}

/// What starts a sidebar row.
enum Lead {
    /// A channel's kind, or a group conversation.
    Icon(Icon),
    /// The other person in a one-to-one conversation, with their status.
    Avatar(AnyElement),
}
