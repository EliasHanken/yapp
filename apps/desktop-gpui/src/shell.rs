//! The window's root view: rail, sidebar, header, message list, composer, optional
//! inspector and the search overlay (docs/design/README.md, "Shell anatomy").

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter,
    ExternalPaths, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Render, Role, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, actions, div, list, prelude::FluentBuilder, px, relative,
};
use jiff::tz::TimeZone;
use tokio::sync::broadcast::error::RecvError;
use yapp_client_core::cache::{
    ChannelSummary, DeliveryState, DirectView, MessageView, TimelineView, WorkspaceView,
};
use yapp_client_core::{ClientEvent, ClientHandle, ConnectionState, Revealed, format};
use yapp_domain::{AttachmentId, ChannelId, ChannelKind, ChannelMedium, MessageId, Seq, UserId};

use crate::attachments::LocalFile;
use crate::avatar::ProfileImages;
use crate::bench;
use crate::composer::ComposeTarget;
use crate::confirm::Confirmation;
use crate::editing::Editing;
use crate::form;
use crate::icons::{Icon, icon};
use crate::members::{MembersEvent, MembersPanel, MembersTarget};
use crate::mention_pills;
use crate::message_actions::{can_delete, can_edit};
use crate::message_list::{
    MessageList, Refreshed, layout_for, now_ms, row_before, shows_pending, time_label,
};
use crate::message_panel;
use crate::new_direct::{NewDirectDialog, NewDirectEvent};
use crate::new_item::{NewItem, NewItemDialog, NewItemEvent};
use crate::palette::Command;
use crate::people::conversation_name;
use crate::rich_text::RichColors;
use crate::search::{ChannelEntry, SearchEvent, SearchOverlay, Target};
use crate::selectable_text::{SelectEvent, SelectableText};
use crate::selection::{TextPoint, TextSelection};
use crate::settings::{SettingsEvent, SettingsPanel};
use crate::status;
use crate::text_input::{
    Cancel, CaretMoved, Changed, EmptyUp, InputColors, Navigate, PastedFiles, Submit, TextInput,
};
use crate::theme::Theme;
use crate::ui::avatar::{self, AvatarSize};
use crate::ui::empty_state::empty_state;
use crate::ui::icon_button::{IconButton, danger_icon_button, icon_button};
use crate::ui::pill;
use crate::ui::row::Row;
use crate::ui::section_label::section_label;
use crate::ui::shortcut;
use crate::unread;
use crate::voice;

actions!(
    yapp,
    [
        ToggleSearch,
        /// ⌘J: the composer's actions palette.
        ToggleActions,
        /// ⌘U: pick files to send with the message.
        AttachFiles,
        NextChannel,
        PrevChannel,
        NextUnread,
        PrevUnread,
        ToggleInspector,
        CopyMessage,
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
    Members,
    Mentions,
    Saved,
    Pins,
    ChannelEditor,
    SharePicker,
}

/// A panel over the chat (search, account). Clicking outside or Escape closes it.
struct Modal {
    kind: ModalKind,
    view: AnyView,
    _sub: Subscription,
}

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = yapp, no_json)]
pub struct SwitchWorkspace {
    pub index: usize,
}

/// Below this window width the inspector collapses.
const INSPECTOR_MIN_WINDOW: f32 = 900.0;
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
    pub(crate) rt: tokio::runtime::Handle,
    /// The chat can't be shown (reading the cache failed).
    load_error: Option<String>,
    pub(crate) client: ClientHandle,
    pub(crate) fixture: bool,
    signing_out: bool,
    /// The status menu above the user card is open.
    pub(crate) status_menu: crate::popover::PopoverToggle,
    /// The status menu's highlight and keys.
    pub(crate) status_menu_keys: crate::ui::menu::MenuState,
    /// A person's profile card, when one is open (#145).
    pub(crate) profile_card: crate::profile_card::ProfileCards,
    /// The poll whose author menu is open (#161).
    pub(crate) poll_menu: Option<MessageId>,
    /// The poll menu's highlight and keys.
    pub(crate) poll_menu_keys: crate::ui::menu::MenuState,
    /// The polls whose voters are shown ("See who voted").
    pub(crate) poll_voters: crate::poll_card::ShownVoters,
    /// The toast over the page ("Muted #general. Undo").
    pub(crate) toasts: crate::ui::toast::Toasts<Shell>,
    /// The call's details over the voice bar's connection bars.
    pub(crate) call_details: crate::popover::PopoverToggle,
    /// The call's report was just copied (cleared when the details open again).
    pub(crate) call_report_copied: bool,
    /// Why the last status change failed, shown in the menu.
    pub(crate) presence_error: Option<String>,
    /// Decides when this device has been left alone.
    pub(crate) idle: crate::idle::IdleWatch,
    pub(crate) workspaces: Vec<WorkspaceView>,
    /// Direct-message conversations, newest first; shown with every workspace.
    pub(crate) directs: Vec<DirectView>,
    /// The conversation whose call stage you folded down to a strip of faces: only that
    /// one, so another call (or this one, once you've moved on) starts unfolded.
    pub(crate) stage_folded: Option<ChannelId>,
    /// The call stage's height once you've dragged its edge (`None`: a share of the
    /// window).
    pub(crate) stage_height: Option<f32>,
    /// When you started a call, for who it's still ringing.
    pub(crate) ring_clock: crate::stage::RingClock,
    pub(crate) ws_ix: usize,
    pub(crate) channel: Option<ChannelId>,
    pub(crate) list: Option<MessageList>,
    list_error: Option<String>,
    /// Message jumped to from search, highlighted until the next click.
    highlighted: Option<i64>,
    /// Messages from people you blocked that you chose to see anyway (local ids).
    shown_anyway: HashSet<i64>,
    /// Text selected by mouse, possibly across several messages.
    text_selection: Option<TextSelection>,
    /// The channel's composer.
    pub(crate) composer: crate::composer::ComposerState,
    /// The thread open beside the channel, in place of the details panel.
    pub(crate) thread: Option<crate::thread_panel::ThreadPanel>,
    /// The composer focused last, which Escape and the emoji button act on.
    pub(crate) writing_in: crate::composer::ComposeTarget,
    pub(crate) drafts: crate::drafts::DraftStore,
    /// The line under the composer when something didn't work.
    pub(crate) composer_notice: Option<crate::composer_notice::ComposerNotice>,
    /// Counts a wait under the composer down, and clears it when it's over.
    pub(crate) notice_ticker: Option<Task<()>>,
    /// Redraws while someone in the open channel is typing, so they drop off in time.
    pub(crate) typing_ticker: Option<Task<()>>,
    /// Which messages are saved (to show the Save action's state).
    pub(crate) saved_ids: crate::saved::SavedIds,
    /// The open channel's pinned messages, if you may pin there.
    pub(crate) pinned: Option<crate::pins::PinnedHere>,
    /// The message being edited in place.
    pub(crate) editing: Option<Editing>,
    /// The selection bar was drawn: text was selected in a message input.
    pub(crate) selection_bar: bool,
    /// Hosts whose links you've said yes to opening, this session (`links.rs`).
    pub(crate) trusted_hosts: std::collections::HashSet<String>,
    /// Where you had read the open channel up to when you opened it (the "New
    /// messages" line goes after it); `None` if nothing was unread.
    pub(crate) new_after: Option<Seq>,
    /// Whether the window has focus: reading only counts while it does.
    pub(crate) window_active: bool,
    /// Files picked or dropped to go with the next message.
    /// The ⌘J palette, while it's open (#165).
    pub(crate) actions: Option<crate::composer_palette::ActionsPalette>,
    /// Where a press outside closed the palette, so the ⌘J button under it doesn't
    /// open it again on the same press.
    pub(crate) actions_closed_at: Option<gpui::Point<Pixels>>,
    /// Pasted images' temporary copies, by path, while a draft holds them.
    pub(crate) pasted: HashMap<PathBuf, tempfile::TempDir>,
    /// The channel composer's drafts in the channels you're not in (#165).
    pub(crate) parked_drafts: yapp_client_core::composer::Drafts,
    /// GIFs picked to go with the next message, one per channel.
    pub(crate) draft_gifs: crate::draft_gif::DraftGifs,
    /// A draft with files or a GIF is being sent (another send waits for it).
    pub(crate) sending: bool,
    /// Local copies of messages' files, as fetched.
    pub(crate) local_files: HashMap<AttachmentId, LocalFile>,
    /// Local copies of profile pictures and banners, as fetched.
    pub(crate) profile_images: ProfileImages,
    pub(crate) channel_members: crate::details::ChannelMembers,
    /// GIF files, in memory only, shared with the picker.
    pub(crate) gif_images: Entity<crate::gif_images::GifImages>,
    /// Favorite GIFs, in memory for drawing.
    pub(crate) gif_library: Entity<crate::gif_library::GifLibrary>,
    /// The question open in the confirm dialog, over everything else.
    pub(crate) confirming: Option<crate::confirming::Confirming>,
    /// The row (local id) whose quick reactions are open.
    pub(crate) reacting: Option<i64>,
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
    /// Apps' commands in each channel opened, for `/` suggestions (see `app_commands.rs`).
    pub(crate) channel_commands: HashMap<ChannelId, Vec<yapp_protocol::interactions::CommandDto>>,
    /// What you picked lately from the composer's suggestions: ranked higher next time.
    pub(crate) suggestion_recents: yapp_client_core::composer::Recents,
    /// The pointer is on the answer cards above the composer: they don't fade meanwhile.
    pub(crate) answer_cards_held: bool,
    /// Redraws when the next answer card fades (see `app_components.rs`).
    pub(crate) answer_card_fade: Option<Task<()>>,
    /// Apps' widgets in each channel opened, for the Details panel (see `app_widgets.rs`).
    pub(crate) channel_widgets: HashMap<ChannelId, Vec<yapp_protocol::widgets::WidgetDto>>,
    /// The select on a bot's message whose options are open: the message, its id.
    pub(crate) open_select: Option<(yapp_domain::MessageId, String)>,
    modal: Option<Modal>,
    pub(crate) connection: ConnectionState,
    inspector: bool,
    focus: FocusHandle,
    list_focus: FocusHandle,
    pub(crate) tz: TimeZone,
    loading_older: bool,
    history_complete: HashSet<ChannelId>,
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
    /// Your screen share, as the "You're sharing" bar follows it (see `share.rs`).
    pub(crate) your_share: crate::share::YourShare,
    /// The newest picture of each share you watch (see `share_video.rs`).
    pub(crate) share_videos: crate::share_video::ShareVideos,
    /// Whose share you enlarged to fill the main area (see `watching.rs`).
    pub(crate) enlarged_share: Option<UserId>,
    /// You hid your own share's tile; kept on this device.
    pub(crate) your_share_hidden: bool,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Shell {
    /// The chat for a signed-in (or fixture) client. Marks `interactive` at the first
    /// paint and then starts the benchmark, if one was asked for.
    pub fn new(
        rt: tokio::runtime::Handle,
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
                .accepts_files()
                .formatted(rich_colors(&theme))
        });
        let gif_images = cx.new(|_| crate::gif_images::GifImages::new(client.clone(), rt.clone()));
        let gif_library =
            cx.new(|_| crate::gif_library::GifLibrary::new(client.clone(), rt.clone()));
        let subs = vec![
            cx.observe(&gif_images, |_, _, cx| cx.notify()),
            cx.observe(&gif_library, |_, _, cx| cx.notify()),
            cx.observe_window_appearance(window, |this, window, cx| this.retheme(window, cx)),
            cx.observe_global_in::<crate::appearance::Chosen>(window, |this, window, cx| {
                this.retheme(window, cx)
            }),
            cx.subscribe_in(&composer, window, |this, _, _: &Submit, window, cx| {
                this.submit(window, cx)
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                if this.window_active {
                    crate::motion::refresh(&mut this.motion_checked, cx);
                } else {
                    this.let_go_of_talk_key();
                    this.note_mentions_seen();
                }
                this.mark_seen_if_watching(cx);
            }),
            cx.subscribe_in(&composer, window, |this, _, _: &EmptyUp, window, cx| {
                // In a command's form, ↑ in an empty field isn't "edit your last".
                if !this.has_form(ComposeTarget::Channel) {
                    this.edit_last(window, cx)
                }
            }),
            cx.subscribe(&composer, |this, _, pasted: &PastedFiles, cx| {
                this.add_pasted(pasted.0.clone(), cx)
            }),
            cx.subscribe(&composer, |this, _, _: &Changed, cx| {
                this.composer_typed(ComposeTarget::Channel, cx)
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
        let drafts = crate::drafts::DraftStore::new(&rt, client.clone());
        let your_share_hidden = client.your_share_hidden();
        let mut shell = Shell {
            theme,
            rt,
            load_error: None,
            connection: client.connection(),
            client,
            fixture,
            signing_out: false,
            status_menu: Default::default(),
            status_menu_keys: crate::ui::menu::MenuState::new(cx),
            profile_card: Default::default(),
            poll_menu: None,
            poll_menu_keys: crate::ui::menu::MenuState::new(cx),
            poll_voters: Default::default(),
            toasts: Default::default(),
            call_details: Default::default(),
            call_report_copied: false,
            presence_error: None,
            idle: crate::idle::IdleWatch::new(Instant::now()),
            workspaces: Vec::new(),
            directs: Vec::new(),
            stage_folded: None,
            stage_height: None,
            ring_clock: Default::default(),
            ws_ix: 0,
            channel: None,
            list: None,
            list_error: None,
            highlighted: None,
            shown_anyway: HashSet::new(),
            text_selection: None,
            composer: crate::composer::ComposerState::new(composer),
            writing_in: ComposeTarget::Channel,
            thread: None,
            drafts,
            composer_notice: None,
            notice_ticker: None,
            typing_ticker: None,
            saved_ids: Default::default(),
            pinned: None,
            editing: None,
            selection_bar: false,
            trusted_hosts: Default::default(),
            confirming: None,
            hovered_row: None,
            over_toolbar: None,
            reacting: None,
            channel_people: HashMap::new(),
            channel_commands: HashMap::new(),
            suggestion_recents: Default::default(),
            channel_widgets: HashMap::new(),
            open_select: None,
            answer_cards_held: false,
            answer_card_fade: None,
            custom_emoji: Default::default(),
            known_stickers: Default::default(),
            new_after: None,
            window_active: window.is_window_active(),
            motion_checked: None,
            actions: None,
            actions_closed_at: None,
            pasted: HashMap::new(),
            parked_drafts: Default::default(),
            draft_gifs: Default::default(),
            sending: false,
            local_files: HashMap::new(),
            profile_images: ProfileImages::default(),
            channel_members: Default::default(),
            gif_images,
            gif_library,
            modal: None,
            inspector: true,
            focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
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
            share_videos: Default::default(),
            enlarged_share: None,
            your_share_hidden,
            _subs: subs,
            _tasks: Vec::new(),
        };
        shell.listen(window, cx);
        if !fixture {
            shell.watch_idle(cx);
        }
        shell.reload_workspaces();
        // What sounds compare against: opening the app plays nothing, and mentions
        // from before it opened aren't news.
        shell.observe_sounds(cx);
        if !shell.window_active {
            shell.note_mentions_seen();
        }
        shell.start_notifications(cx);
        if let Some((ws, ch)) = shell.initial_channel() {
            shell.ws_ix = ws;
            shell.select_channel(ch, cx);
        }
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
        crate::motion::refresh(&mut shell.motion_checked, cx);
        shell
    }

    /// Sign out here: revoke the session, delete local data, back to sign-in.
    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.end_session(None, cx);
    }

    /// Delete this device's session and data, then hand back to the sign-in screen. Also
    /// used when the server ends the session (signed out elsewhere, password changed):
    /// a device that was signed out remotely keeps nothing.
    fn end_session(&mut self, notice: Option<String>, cx: &mut Context<Self>) {
        if self.signing_out || self.fixture {
            return;
        }
        self.signing_out = true;
        let client = self.client.clone();
        let username = client.user().username.clone();
        let job = self.rt.spawn(client.logout());
        cx.spawn(async move |this, cx| {
            if let Ok(Err(e)) = job.await {
                eprintln!("yapp-gpui: deleting local data on sign-out failed: {e}");
            }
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
                if this.update(cx, |s, cx| s.on_event(ev, cx)).is_err() {
                    break;
                }
            }
        });
        self._tasks.push(task);
    }

    /// `None`: events were dropped; refresh everything.
    fn on_event(&mut self, ev: Option<ClientEvent>, cx: &mut Context<Self>) {
        match ev {
            Some(ClientEvent::MessagesChanged { channel_id }) => {
                let unread_before = self.unread_of(channel_id);
                self.refresh_unread(channel_id);
                self.message_sound(channel_id, unread_before);
                self.notify_messages(channel_id, cx);
                if self.channel == Some(channel_id) {
                    self.refresh_list();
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
            }
            Some(ClientEvent::ReadChanged { channel_id }) => {
                self.refresh_unread(channel_id);
                self.notification_read(channel_id, cx);
            }
            Some(ClientEvent::ThreadChanged { channel_id, root }) => {
                if self
                    .thread
                    .as_ref()
                    .is_some_and(|t| t.shows(channel_id, root))
                {
                    self.refresh_thread_list();
                }
            }
            // Names and pictures on messages come from the cache: re-read what's shown.
            Some(ClientEvent::UserChanged { .. }) => {
                self.channel_members.forget();
                self.refresh_list();
            }
            // Statuses are read while rendering (the open panel redraws with us); yours
            // going Do Not Disturb silences a ring.
            Some(ClientEvent::PresenceChanged) => self.sounds.status_changed(&self.client),
            // Whose messages are hidden is read while rendering.
            Some(ClientEvent::BlocksChanged) => {}
            // Who is in voice is read while rendering; it may call for a sound. A share
            // that ended isn't watched any more: its last picture goes.
            Some(ClientEvent::VoiceChanged) => {
                self.observe_sounds(cx);
                self.forget_unwatched_videos(cx);
            }
            // The call's state (voice bar) and who is speaking (rings) are read while
            // rendering; a call that ends closes its details (below).
            Some(ClientEvent::CallChanged | ClientEvent::SpeakingChanged) => {
                if self.connection_quality().is_none() {
                    self.call_details.close();
                }
            }
            // The call details go with the connection bars: a call that ends or loses its
            // numbers closes them, so they don't come back by themselves next call.
            Some(ClientEvent::CallStatsChanged) => {
                if self.connection_quality().is_none() {
                    self.call_details.close();
                }
            }
            // Incoming calls (their cards, the stage) and who declined your call are
            // read while rendering; the ring itself is a sound.
            Some(ClientEvent::RingChanged { .. } | ClientEvent::DeclinesChanged { .. }) => {
                self.observe_sounds(cx);
                self.notify_rings(cx);
            }
            // Settings' Voice page reads the devices and noise suppression while
            // rendering: redraw it if open.
            Some(ClientEvent::AudioDevicesChanged | ClientEvent::NoiseSuppressionChanged) => {
                if let Some(modal) = &self.modal {
                    let page = modal.view.entity_id();
                    let app: &mut gpui::App = cx;
                    app.notify(page);
                }
            }
            Some(ClientEvent::TypingChanged { channel_id }) => self.typing_changed(channel_id, cx),
            // How apps are answering, and their answers only you see, are read while
            // rendering.
            // An answer card may have come: it fades by itself.
            Some(ClientEvent::InteractionsChanged { .. }) => self.fade_answer_cards(cx),
            Some(ClientEvent::WidgetsChanged { channel_id }) => {
                self.widgets_changed(channel_id, cx)
            }
            Some(ClientEvent::ShareChanged) => {
                self.your_share.changed(self.client.screen_share());
            }
            // Many a second: redraws only for a share on screen (it notifies itself).
            Some(ClientEvent::ShareFrame { user_id }) => {
                return self.share_frame_came(user_id, cx);
            }
            Some(ClientEvent::CustomEmojiChanged { workspace_id }) => {
                self.custom_emoji_changed(workspace_id, cx)
            }
            Some(ClientEvent::StickersChanged(which)) => self.stickers_changed(Some(which), cx),
            Some(ClientEvent::Connection(ConnectionState::AuthExpired)) => {
                self.connection = ConnectionState::AuthExpired;
                let notice = "You were signed out: your session ended or was signed out from another device.";
                self.end_session(Some(notice.into()), cx);
            }
            Some(ClientEvent::Connection(state)) => {
                // Stickers may have changed while we weren't listening.
                if state == ConnectionState::Online && self.connection != ConnectionState::Online {
                    self.stickers_changed(None, cx);
                    self.load_saved_ids(cx);
                    // Widgets may have changed while we weren't listening.
                    if let Some(channel) = self.channel {
                        self.load_channel_widgets(channel, cx);
                    }
                }
                self.notifications_connection(&state);
                self.connection = state;
            }
            Some(ClientEvent::ChannelsChanged) | None => {
                // Who can read a channel may have changed with it.
                self.channel_members.forget();
                self.channels_changed(cx);
                self.observe_sounds(cx);
                self.notify_rings(cx);
                // Events were dropped: your share's news among them, perhaps.
                if ev.is_none() {
                    self.channel_widgets.clear();
                    if let Some(channel) = self.channel {
                        self.load_channel_widgets(channel, cx);
                    }
                    self.your_share.changed(self.client.screen_share());
                    self.forget_unwatched_videos(cx);
                }
            }
        }
        cx.notify();
    }

    /// Reload the channel lists; leave the open channel if it is gone.
    fn channels_changed(&mut self, cx: &mut Context<Self>) {
        self.reload_workspaces();
        // Drop kept views of channels that are gone (their cache rows are purged).
        let known: HashSet<ChannelId> = self.known_channels().collect();
        self.views.retain(|id, _| known.contains(id));
        if self.channel.is_some_and(|ch| known.contains(&ch)) {
            self.refresh_list();
        } else if let Some((ws, ch)) = self.initial_channel() {
            self.ws_ix = ws;
            self.list = None; // the vanished channel's view is not kept
            self.select_channel(ch, cx);
        } else {
            self.channel = None;
            self.list = None;
        }
    }

    /// Every channel and conversation in the sidebar.
    fn known_channels(&self) -> impl Iterator<Item = ChannelId> + '_ {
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
                self.directs = directs;
                self.ws_ix = self.ws_ix.min(self.workspaces.len().saturating_sub(1));
            }
            Err(e) => self.load_error = Some(format!("Reading workspaces failed: {e}")),
        }
    }

    /// Benchmarks and fixtures open `general`; otherwise the first channel.
    fn initial_channel(&self) -> Option<(usize, ChannelId)> {
        let all = || {
            self.workspaces
                .iter()
                .enumerate()
                .flat_map(|(i, w)| w.channels.iter().map(move |c| (i, c)))
        };
        all()
            .find(|(_, c)| c.name == "general")
            .or_else(|| all().next())
            .map(|(i, c)| (i, c.id))
    }

    pub(crate) fn select_channel(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.channel != Some(channel) {
            self.swap_drafts(self.channel, channel, cx);
        }
        if let Some(ws) = self.workspace_of(channel) {
            self.ensure_custom_emoji(ws, cx);
        }
        self.ensure_stickers_for(channel, cx);
        self.load_channel_people(channel, cx);
        self.load_channel_commands(channel, cx);
        self.answer_cards_held = false;
        self.fade_answer_cards(cx);
        self.load_channel_widgets(channel, cx);
        if let Some(ws) = self
            .workspaces
            .iter()
            .position(|w| w.channels.iter().any(|c| c.id == channel))
        {
            self.ws_ix = ws;
        }
        self.text_selection = None;
        if self.channel != Some(channel) {
            // A thread is under one channel (a reply and files stay with the draft).
            self.leave_thread(cx);
            self.drop_problem();
            self.writing_in = ComposeTarget::Channel;
            self.hovered_row = None;
            self.over_toolbar = None;
        }
        let client = &self.client;
        // Keep the view being left, so a revisit refreshes instead of rebuilding.
        if let (Some(prev), Some(list)) = (self.channel, self.list.take()) {
            self.views.insert(prev, list.view);
        }
        self.channel = Some(channel);
        let placeholder = self.composer_placeholder();
        (self.composer.input).update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        self.highlighted = None;
        self.loading_older = false;
        // An edit belongs to the channel being left.
        self.editing = None;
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
                        |s: &mut Self, ev, cx| {
                            if ev.visible_range.start <= LOAD_OLDER_WITHIN {
                                s.load_older(cx);
                            }
                            // Scrolling back down to the newest messages reads them.
                            s.mark_seen_if_watching(cx);
                        },
                    ));
                self.list = Some(list);
                self.list_error = None;
                self.note_new_after(channel);
                self.mark_seen_if_watching(cx);
            }
            Err(e) => {
                self.list = None;
                self.list_error = Some(format!("Could not open this channel: {e}"));
            }
        }
        self.typing_changed(channel, cx);
        self.load_pinned(channel, cx);
        cx.notify();
    }

    pub(crate) fn refresh_list(&mut self) {
        let Some(list) = &mut self.list else { return };
        match list.refresh() {
            Ok(Refreshed::Kept { prepended }) => {
                if let Some(sel) = &mut self.text_selection {
                    sel.shift_rows(prepended);
                }
            }
            Ok(Refreshed::Reset) => self.text_selection = None,
            Err(e) => self.list_error = Some(format!("Could not refresh messages: {e}")),
        }
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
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

    fn channels_in_workspace(&self) -> &[ChannelSummary] {
        self.workspaces
            .get(self.ws_ix)
            .map_or(&[], |w| w.channels.as_slice())
    }

    fn step_channel(&mut self, delta: isize, cx: &mut Context<Self>) {
        let chans = self.channels_in_workspace();
        if chans.is_empty() {
            return;
        }
        let cur = self
            .channel
            .and_then(|id| chans.iter().position(|c| c.id == id))
            .unwrap_or(0);
        let n = chans.len() as isize;
        let next = chans[((cur as isize + delta).rem_euclid(n)) as usize].id;
        self.select_channel(next, cx);
    }

    /// Open the next (or previous) row in the sidebar with something for you: the open
    /// workspace's channels, then conversations, as listed.
    fn step_unread(&mut self, forward: bool, cx: &mut Context<Self>) {
        let channels = self.channels_in_workspace().iter().map(|c| {
            (
                c.id,
                unread::row_badge(c.unread, c.mentions, c.muted).is_some(),
            )
        });
        let directs = self
            .directs
            .iter()
            .map(|d| (d.id, d.unread > 0 && !d.muted));
        let rows: Vec<_> = channels.chain(directs).collect();
        if let Some(next) = unread::next_unread(&rows, self.channel, forward) {
            self.select_channel(next, cx);
        }
    }

    fn switch_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.workspaces.len() && index != self.ws_ix {
            self.ws_ix = index;
            if let Some(first) = self.channels_in_workspace().first().map(|c| c.id) {
                self.select_channel(first, cx);
            }
        }
    }

    pub(crate) fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_composer_of(ComposeTarget::Channel, window, cx);
    }

    /// Whether `layer` is open (for Escape).
    pub(crate) fn is_open(&self, layer: crate::escape::Layer, cx: &gpui::App) -> bool {
        use crate::escape::Layer;
        match layer {
            Layer::Panel => self.modal.is_some(),
            Layer::Actions => self.actions.is_some(),
            Layer::StatusMenu => self.status_menu.is_open(),
            Layer::ProfileCard => self.profile_card.is_open(),
            Layer::CallDetails => {
                self.call_details.is_open() && self.connection_quality().is_some()
            }
            Layer::EnlargedShare => self.enlarged_share_here().is_some(),
            Layer::Edit => self.editing.is_some(),
            Layer::QuickReactions => self.reacting.is_some(),
            Layer::Confirm => self.confirming.is_some(),
            Layer::Suggestions => self
                .composer(self.writing_in)
                .is_some_and(|c| c.suggesting()),
            Layer::CommandForm => self.has_form(self.writing_in),
            // Not while it's being sent: it can't be taken back then.
            Layer::DraftGif => {
                !self.sending
                    && self
                        .channel
                        .is_some_and(|c| self.draft_gifs.get(c).is_some())
            }
            Layer::Reply => self
                .composer(self.writing_in)
                .is_some_and(|c| c.replying_to().is_some()),
            Layer::Thread => self.thread.is_some(),
            Layer::Selection => self.text_selection.is_some(),
            Layer::Highlight => self.highlighted.is_some(),
            Layer::AnswerCard => {
                self.composer.input.read(cx).text().is_empty() && self.has_answer_cards()
            }
        }
    }

    pub(crate) fn clear_text_selection(&mut self) {
        self.text_selection = None;
    }

    pub(crate) fn clear_highlight(&mut self) {
        self.highlighted = None;
    }

    pub(crate) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        self.focus_composer(window, cx);
        cx.notify();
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
        window.focus(&view.focus_handle(cx), cx);
        self.modal = Some(Modal {
            kind,
            view: view.into(),
            _sub: sub,
        });
        cx.notify();
    }

    /// Take the theme again: the system's appearance or the one chosen here changed.
    /// The open Settings follow at once (a choice there is made with it open); other
    /// dialogs take the new theme when they next open.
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
        let settings = self
            .modal
            .as_ref()
            .filter(|m| m.kind == ModalKind::Settings)
            .and_then(|m| m.view.clone().downcast::<SettingsPanel>().ok());
        if let Some(settings) = settings {
            settings.update(cx, |s, cx| s.set_theme(theme, cx));
        }
        cx.notify();
    }

    pub(crate) fn modal_is(&self, kind: ModalKind) -> bool {
        self.modal.as_ref().is_some_and(|m| m.kind == kind)
    }

    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Settings) || self.fixture {
            return self.close_modal(window, cx);
        }
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let workspace = (self.workspaces.get(self.ws_ix)).map(|w| (w.id, w.name.clone()));
        let panel = cx.new(|cx| SettingsPanel::new(rt, client, theme, workspace, window, cx));
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::Dismiss => this.close_modal(window, cx),
                SettingsEvent::SignOut => {
                    let ask = crate::confirm::asks::sign_out();
                    let confirmation = Confirmation::new(ask, cx, |this: &mut Self, window, cx| {
                        this.close_modal(window, cx);
                        this.sign_out(cx);
                    });
                    this.ask(confirmation, window, cx);
                }
                SettingsEvent::Confirm(confirmation) => this.ask(confirmation.clone(), window, cx),
            },
        );
        self.open_modal(ModalKind::Settings, panel, sub, window, cx);
    }

    /// May you edit the open channel's name and topic? Owners and admins of its workspace.
    fn may_edit_channel(&self) -> bool {
        self.current_channel().is_some()
            && self.moderator_role().is_some_and(|r| r.manages_channels())
    }

    /// The "Edit channel" dialog for the open channel, starting in the topic field if
    /// `focus_topic`.
    pub(crate) fn open_channel_editor(
        &mut self,
        focus_topic: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::channel_editor::{ChannelEditor, ChannelEditorEvent, ChannelTarget};
        if !self.may_edit_channel() {
            return;
        }
        let Some(ch) = self.current_channel() else {
            return;
        };
        let target = ChannelTarget {
            channel: ch.id,
            name: ch.name.clone(),
            topic: ch.topic.clone(),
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
                    NewItemEvent::OpenWorkspace(workspace) => {
                        if let Some(i) = this.workspaces.iter().position(|w| w.id == *workspace) {
                            this.switch_workspace(i, cx);
                        }
                    }
                    NewItemEvent::SwitchTo(item) => this.open_new_item(item.clone(), window, cx),
                }
            },
        );
        self.open_modal(ModalKind::NewItem, dialog, sub, window, cx);
    }

    fn new_channel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(w) = self.workspaces.get(self.ws_ix) {
            let item = NewItem::Channel {
                workspace: w.id,
                workspace_name: w.name.clone(),
            };
            self.open_new_item(item, window, cx);
        }
    }

    fn new_direct(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let dialog = cx.new(|cx| NewDirectDialog::new(rt, client, theme, window, cx));
        let sub = cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &NewDirectEvent, window, cx| {
                this.close_modal(window, cx);
                if let NewDirectEvent::Opened(channel) = *event {
                    this.reload_workspaces();
                    this.select_channel(channel, cx);
                }
            },
        );
        self.open_modal(ModalKind::NewDirect, dialog, sub, window, cx);
    }

    fn open_members(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.workspaces.get(self.ws_ix) else {
            return;
        };
        let private_channel = self
            .current_channel()
            .filter(|ch| ch.kind == ChannelKind::Private)
            .map(|ch| (ch.id, ch.name.clone()));
        let target = MembersTarget {
            workspace: w.id,
            workspace_name: w.name.clone(),
            my_role: w.role,
            private_channel,
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let panel = cx.new(|cx| MembersPanel::new(rt, client, theme, target, cx));
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &MembersEvent, window, cx| match event {
                MembersEvent::Confirm(confirmation) => this.ask(confirmation.clone(), window, cx),
                MembersEvent::Dismiss => this.close_modal(window, cx),
                MembersEvent::Left => {
                    this.close_modal(window, cx);
                    this.channels_changed(cx);
                }
            },
        );
        self.open_modal(ModalKind::Members, panel, sub, window, cx);
    }

    fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Search) {
            return self.close_modal(window, cx);
        }
        let client = self.client.clone();
        let channels = self.channel_entries();
        let theme = self.theme;
        let rt = self.rt.clone();
        let overlay = cx.new(|cx| SearchOverlay::new(client, rt, channels, theme, window, cx));
        let sub = cx.subscribe_in(&overlay, window, |this, _, ev: &SearchEvent, window, cx| {
            this.close_modal(window, cx);
            match ev {
                SearchEvent::Open { channel, message } => {
                    this.select_channel(*channel, cx);
                    match message {
                        Some(Target::Local(id)) => this.reveal_row(*id),
                        Some(Target::Remote { message, seq }) => {
                            this.reveal_remote(*channel, *message, *seq, cx)
                        }
                        None => {}
                    }
                }
                SearchEvent::OpenPerson(user) => this.open_conversation_with(*user, cx),
                SearchEvent::Run(command) => this.run_command(*command, window, cx),
                SearchEvent::Dismiss => {}
            }
        });
        self.open_modal(ModalKind::Search, overlay, sub, window, cx);
    }

    /// Every channel and conversation, named as the sidebar names them.
    pub(crate) fn channel_entries(&self) -> Vec<ChannelEntry> {
        let directs = self.directs.iter().map(|d| ChannelEntry {
            id: d.id,
            label: conversation_name(&d.others),
            context: "Direct message".into(),
        });
        self.workspaces
            .iter()
            .flat_map(|w| {
                w.channels.iter().map(|c| ChannelEntry {
                    id: c.id,
                    label: voice::prose_name(c),
                    context: w.name.clone(),
                })
            })
            .chain(directs)
            .collect()
    }

    /// The list of messages that mention you, read off the UI thread.
    pub(crate) fn open_mentions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_is(ModalKind::Mentions) {
            return self.close_modal(window, cx);
        }
        let (client, entries, tz) = (self.client.clone(), self.channel_entries(), self.tz.clone());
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
                    Ok(Ok(channel)) => {
                        this.reload_workspaces();
                        this.select_channel(channel, cx);
                    }
                    Ok(Err(e)) => this.show_failure(None, &e, cx),
                    Err(e) => this.show_problem(format!("Couldn't open the conversation: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Run an action picked in the ⌘K palette.
    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Command::Settings => self.toggle_settings(window, cx),
            Command::NewChannel => self.new_channel(window, cx),
            Command::NewConversation => self.new_direct(window, cx),
            Command::NewWorkspace => self.open_new_item(NewItem::Workspace, window, cx),
            Command::JoinWorkspace => self.open_new_item(NewItem::Join, window, cx),
            Command::Members => self.open_members(window, cx),
            Command::Mentions => self.open_mentions(window, cx),
            Command::Saved => self.open_saved(window, cx),
            Command::Pins => self.open_pins(window, cx),
            Command::EditChannel => self.open_channel_editor(false, window, cx),
            Command::ToggleMuted => self.toggle_muted(cx),
            Command::MarkWorkspaceRead => self.mark_workspace_read(cx),
            Command::ToggleMute => self.toggle_microphone(cx),
            Command::ToggleDeafen => self.toggle_deafen(cx),
            Command::LeaveVoice => self.leave_call(cx),
        }
    }

    /// Scroll to the cached message `local_id` and highlight it.
    pub(crate) fn reveal_row(&mut self, local_id: i64) {
        // In the open thread if it's a reply there, else in the channel.
        let lists = [self.thread.as_ref().map(|t| &t.list), self.list.as_ref()];
        if let Some((list, ix)) = lists
            .into_iter()
            .flatten()
            .find_map(|l| Some((l, l.view.position_of(local_id).ok()??)))
        {
            crate::list_scroll::reveal(&list.state, ix);
            self.highlighted = Some(local_id);
        }
    }

    /// A search hit that isn't cached: load the channel's history back to it, then show it.
    pub(crate) fn reveal_remote(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        seq: Seq,
        cx: &mut Context<Self>,
    ) {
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
                        s.reveal_row(local_id);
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

    /// ⌘C: the text selected in the message list.
    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let (Some(sel), Some(list)) = (&self.text_selection, &mut self.list) else {
            return;
        };
        // The text as shown, its formatting markup taken out: what the offsets are in.
        let shown = |row| list.row(row).map(|r| format::rendered(&r.body).text);
        if let Some(text) = sel.copied(shown) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn on_select(&mut self, row: usize, event: SelectEvent, cx: &mut Context<Self>) {
        match (event, &mut self.text_selection) {
            (SelectEvent::Start(offset), _) => {
                self.text_selection = Some(TextSelection::start(TextPoint { row, offset }));
                self.highlighted = None;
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

    /// Row `ix` of the channel's list or the open thread's (`pane`). Thread rows offer
    /// quoting only, for now (ADR-0015); the rest comes with a later slice.
    pub(crate) fn render_row(
        &mut self,
        pane: ComposeTarget,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let in_channel = pane == ComposeTarget::Channel;
        let head = match pane {
            ComposeTarget::Channel => None,
            ComposeTarget::Thread => self.thread.as_ref().and_then(|t| t.root_row.clone()),
        };
        let list = match pane {
            ComposeTarget::Channel => self.list.as_mut(),
            ComposeTarget::Thread => self.thread.as_mut().map(|t| &mut t.list),
        };
        let Some(list) = list else {
            return div().into_any_element();
        };
        let Some(row) = list.row(ix) else {
            return div().h(px(t.size.body * 1.45)).into_any_element();
        };
        if let Some(call) = row.call {
            let time = time_label(row.created_at_ms, &self.tz);
            return self.render_call_record(&row, &call, time.into());
        }
        let prev = row_before(ix, head.as_ref(), |p| list.row(p));
        let layout = layout_for(prev.as_ref(), &row, &self.tz);
        let me = self.client.user_id();
        let new_line = in_channel
            && self
                .new_after
                .is_some_and(|after| unread::starts_new(prev.as_ref(), &row, after, me));
        let highlighted = self.highlighted == Some(row.local_id);
        let mentions_me =
            row.author.id != me && yapp_domain::mentions(&row.body, self.client.username());
        let time = time_label(row.created_at_ms, &self.tz);
        let name: SharedString = if row.author.display_name.is_empty() {
            row.author.username.clone().into()
        } else {
            row.author.display_name.clone().into()
        };
        let files = match row.attachments.len() {
            0 => String::new(),
            1 => " (1 file)".to_owned(),
            n => format!(" ({n} files)"),
        };
        // Someone you blocked: collapsed until you ask to see it.
        let collapsed =
            self.client.is_blocked(row.author.id) && !self.shown_anyway.contains(&row.local_id);
        let gif_label = match &row.gif {
            Some(g) if g.title.trim().is_empty() => " (GIF)".to_owned(),
            Some(g) => format!(" (GIF: {})", g.title.trim()),
            None => String::new(),
        };
        let label: String = if collapsed {
            format!("{name}, {time}: message from someone you blocked")
        } else {
            format!(
                "{name}, {time}: {}{files}{gif_label}",
                row.body.chars().take(280).collect::<String>()
            )
        };
        let being_edited = self.editing.as_ref().is_some_and(|e| e.is(row.id));
        let attachments = match (row.attachments.is_empty() || collapsed, being_edited) {
            (true, _) => None,
            (false, true) => Some(self.render_attachments_editing(&row.attachments, cx)),
            (false, false) => Some(
                self.render_attachments(&row.attachments, cx)
                    .into_any_element(),
            ),
        };
        let edit_box = being_edited.then(|| self.render_edit_box(cx));
        let gif = match (being_edited, &row.gif, collapsed) {
            (true, _, _) => Some(self.render_edit_gif(row.local_id, cx)),
            (false, Some(g), false) => Some(self.render_gif(g, row.local_id, cx)),
            _ => None,
        };
        let reactable = Self::can_react(&row) && !collapsed && !self.fixture;
        let reactions = (!collapsed)
            .then(|| self.render_reactions(&row, cx))
            .flatten();
        let quick_reactions = self.render_quick_reactions(&row, cx);
        let components = (!collapsed && !being_edited)
            .then(|| self.render_components(&row, cx))
            .flatten();
        let poll = (!collapsed && !being_edited)
            .then(|| self.render_poll(&row, pane, cx))
            .flatten();
        // A poll's question is its card's heading.
        let has_poll = poll.is_some();
        let thread_summary = (in_channel && !collapsed)
            .then(|| self.render_thread_summary(&row, cx))
            .flatten();
        let can = RowActions {
            react: in_channel && reactable,
            reply: reactable,
            save: in_channel && reactable,
            pin: in_channel && reactable && self.may_pin(),
            thread: in_channel
                && !collapsed
                && !self.fixture
                && crate::thread_summary::can_start_thread(&row, self.client.server_has_threads()),
            edit: in_channel && can_edit(&row, me),
            delete: in_channel && can_delete(&row, me, self.moderator_role()),
        };
        // A send still in flight looks sent until it has taken noticeably long.
        let state = match &row.state {
            DeliveryState::Pending if !shows_pending(row.created_at_ms, now_ms()) => {
                DeliveryState::Sent
            }
            other => other.clone(),
        };
        let body_color = match state {
            DeliveryState::Sent => c.text,
            DeliveryState::Pending => c.muted,
            DeliveryState::Failed { .. } => c.danger,
        };
        // With custom emoji in it, the text shows them as images (and isn't selectable).
        let rich_body = self.render_body_with_emoji(&row.body, body_color);
        let has_rich = rich_body.is_some();
        let local_id = row.local_id;
        // Selecting across rows is the channel's list's.
        let selection = self.text_selection.as_ref().filter(|_| in_channel);
        let highlight = selection.and_then(|sel| sel.range_in_row(ix, row.body.len()));
        let drag_active = selection.is_some_and(|sel| sel.dragging);
        let avatar = t.layout.avatar_size;
        let author_avatar = layout
            .header
            .then(|| self.render_avatar(&row.author, avatar, cx));
        div()
            .id(("msg", local_id as u64 as usize))
            .w_full()
            .flex()
            .flex_col()
            .when(new_line, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(3))
                        .px(Theme::space(4))
                        .pt(Theme::space(2))
                        .child(div().flex_1().h(px(1.0)).bg(c.danger))
                        .child(
                            div()
                                .text_size(px(t.size.caption))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.danger)
                                .child("New messages"),
                        ),
                )
            })
            .when_some(layout.day_separator, |d, day| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(3))
                        .px(Theme::space(4))
                        .pt(Theme::space(4))
                        .pb(Theme::space(1))
                        .child(div().flex_1().h(px(1.0)).bg(c.line))
                        .child(
                            div()
                                .text_size(px(t.size.caption))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.muted)
                                .child(day),
                        )
                        .child(div().flex_1().h(px(1.0)).bg(c.line)),
                )
            })
            .child(
                div()
                    .id(("msg-body", local_id as u64 as usize))
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        let now = if *over {
                            Some(local_id)
                        } else {
                            this.hovered_row.filter(|&r| r != local_id)
                        };
                        if now != this.hovered_row {
                            this.hovered_row = now;
                            cx.notify();
                        }
                    }))
                    .role(Role::ListItem)
                    .aria_label(SharedString::from(label))
                    .flex()
                    .gap(Theme::space(3))
                    .px(Theme::space(4))
                    .pt(if layout.header {
                        px(t.layout.message_group_gap / 2.0)
                    } else {
                        px(1.0)
                    })
                    .pb(px(1.0))
                    .relative()
                    // Lit while the pointer is on it, or on its toolbar (which blocks the
                    // row's own hover beneath it).
                    .when(
                        highlighted || being_edited || self.over_toolbar == Some(row.local_id),
                        |d| d.bg(c.hover),
                    )
                    // A message mentioning you: tinted, with a bar at its edge.
                    .when(mentions_me && !collapsed, |d| {
                        d.bg(c.mention_me).child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(2.0))
                                .bg(c.accent),
                        )
                    })
                    .hover(|s| s.bg(c.hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.highlighted = None;
                        window.focus(&this.list_focus, cx);
                        cx.notify();
                    }))
                    .child(match author_avatar {
                        Some(picture) => picture,
                        None => div().flex_none().w(px(avatar)).into_any_element(),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(layout.header, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_baseline()
                                        .gap(Theme::space(2))
                                        .child(
                                            div()
                                                .text_size(px(t.size.body))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(t.size.caption))
                                                .text_color(c.muted)
                                                .child(time.clone()),
                                        ),
                                )
                            })
                            .when(collapsed, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .gap(Theme::space(2))
                                        .text_size(px(t.size.small))
                                        .text_color(c.muted)
                                        .child("Message from someone you blocked.")
                                        .child(
                                            form::link(
                                                ("show-blocked", local_id as u64 as usize),
                                                "Show",
                                                c.accent_text,
                                                &t,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.shown_anyway.insert(local_id);
                                                    cx.notify();
                                                }),
                                            ),
                                        ),
                                )
                            })
                            .when_some(row.reply_to.as_ref().filter(|_| !collapsed), |d, quote| {
                                d.child(self.render_quote(local_id, quote, cx))
                            })
                            .child(
                                div()
                                    .text_size(px(t.size.body))
                                    .line_height(relative(1.45))
                                    .when(
                                        row.body.is_empty()
                                            || being_edited
                                            || collapsed
                                            || has_poll,
                                        |d| d.hidden(),
                                    )
                                    .children(rich_body)
                                    .when(!has_rich, |d| {
                                        let shown = format::rendered(&row.body);
                                        let pills = mention_pills::pills(
                                            &shown.text,
                                            self.client.username(),
                                        );
                                        d.child(
                                            SelectableText::new(shown.text, body_color, {
                                                let shell = cx.entity().downgrade();
                                                move |event, _, cx| {
                                                    if !in_channel {
                                                        return;
                                                    }
                                                    let _ = shell.update(cx, |s, cx| {
                                                        s.on_select(ix, event, cx)
                                                    });
                                                }
                                            })
                                            .highlight(highlight, input_colors(&t).selection)
                                            .formatted(
                                                shown.segments,
                                                RichColors::of(&t, body_color),
                                            )
                                            .mentions(pills, &t)
                                            .drag_active(drag_active)
                                            .on_mention(self.mention_opens_card(cx))
                                            .on_link(self.link_opener(cx)),
                                        )
                                    })
                                    .when(row.edited, |d| {
                                        d.child(
                                            div()
                                                .text_size(px(t.size.caption))
                                                .text_color(c.muted)
                                                .child("(edited)"),
                                        )
                                    }),
                            )
                            .children(edit_box)
                            .children(gif)
                            .children(attachments)
                            .children(components)
                            .children(poll)
                            .children(reactions)
                            .children(quick_reactions)
                            .children(thread_summary)
                            .map(|d| match &state {
                                DeliveryState::Sent => d,
                                DeliveryState::Pending => d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(Theme::space(1))
                                        .text_size(px(t.size.caption))
                                        .text_color(c.muted)
                                        .child(icon(Icon::Pending, 12.0, c.muted))
                                        .child("Sending…"),
                                ),
                                DeliveryState::Failed { reason } => d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(Theme::space(1))
                                        .text_size(px(t.size.caption))
                                        .text_color(c.danger)
                                        .child(icon(Icon::Failed, 12.0, c.danger))
                                        .child(format!("Not sent: {reason}"))
                                        .child(
                                            div()
                                                .id(("retry", local_id as u64 as usize))
                                                .role(Role::Button)
                                                .aria_label("Retry sending")
                                                .tab_stop(true)
                                                .underline()
                                                .cursor_pointer()
                                                .focus_visible(|s| {
                                                    s.border_1().border_color(c.focus_ring)
                                                })
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.retry(local_id, cx)
                                                }))
                                                .flex()
                                                .items_center()
                                                .gap(Theme::space(1))
                                                .child(icon(Icon::Retry, 12.0, c.danger))
                                                .child("Retry"),
                                        ),
                                ),
                            }),
                    )
                    // The row being edited has its own controls; the bar would cover its box.
                    .when(
                        !being_edited
                            && can.any()
                            && crate::message_actions::toolbar_shown(
                                local_id,
                                self.hovered_row,
                                self.over_toolbar,
                            ),
                        |d| d.child(self.row_actions(pane, &row, can, cx)),
                    ),
            )
            .into_any_element()
    }

    /// Your role where the open channel lives, for moderation; `None` in a conversation.
    pub(crate) fn moderator_role(&self) -> Option<yapp_domain::Role> {
        let channel = self.channel?;
        self.workspaces
            .iter()
            .find(|w| w.channels.iter().any(|c| c.id == channel))
            .map(|w| w.role)
    }

    /// React, Edit and Delete, top right of a row: shown while the pointer is over it.
    fn row_actions(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        can: RowActions,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let id = row.local_id as u64 as usize;
        let local_id = row.local_id;
        div()
            // It reaches above its row, over the one before: it blocks that row's hover
            // (the scroll wheel still goes through) and keeps itself shown while the
            // pointer is on it (docs/design/hover.md). It's only drawn while shown.
            .id(("msg-actions", id))
            .block_mouse_except_scroll()
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let now = if *over {
                    Some(local_id)
                } else {
                    this.over_toolbar.filter(|&r| r != local_id)
                };
                if now != this.over_toolbar {
                    this.over_toolbar = now;
                    cx.notify();
                }
            }))
            .absolute()
            .top(px(-14.0))
            .right(Theme::space(4))
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_size(px(t.size.caption))
            .when(can.react, |d| {
                let local_id = row.local_id;
                d.child(
                    icon_button(("msg-react", id), Icon::React, "React", &t).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_quick_reactions(local_id, cx)
                        }),
                    ),
                )
            })
            .when(can.reply, |d| {
                let row = row.clone();
                d.child(
                    icon_button(("msg-reply", id), Icon::Reply, "Reply", &t).on_click(cx.listener(
                        move |this, _, window, cx| this.start_reply(pane, &row, window, cx),
                    )),
                )
            })
            .when(can.thread, |d| {
                let row = row.clone();
                d.child(
                    icon_button(("msg-thread", id), Icon::Thread, "Reply in thread", &t).on_click(
                        cx.listener(move |this, _, window, cx| this.open_thread(&row, window, cx)),
                    ),
                )
            })
            .when_some(row.id.filter(|_| can.save), |d, message| {
                let saved = self.is_saved(message);
                let (glyph, label) = if saved {
                    (Icon::Saved, "Unsave")
                } else {
                    (Icon::Save, "Save")
                };
                d.child(
                    icon_button(("msg-save", id), glyph, label, &t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(channel) = this.channel {
                                this.set_saved(channel, message, !saved, cx)
                            }
                        },
                    )),
                )
            })
            .when_some(row.id.filter(|_| can.pin), |d, message| {
                let pinned = self.channel.is_some_and(|ch| self.is_pinned(ch, message));
                let (glyph, label) = if pinned {
                    (Icon::Unpin, "Unpin")
                } else {
                    (Icon::Pin, "Pin")
                };
                d.child(
                    icon_button(("msg-pin", id), glyph, label, &t).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(channel) = this.channel {
                                this.set_pinned(channel, message, !pinned, cx)
                            }
                        },
                    )),
                )
            })
            .when(can.edit, |d| {
                let row = row.clone();
                d.child(
                    icon_button(("msg-edit", id), Icon::Edit, "Edit", &t).on_click(
                        cx.listener(move |this, _, window, cx| this.start_edit(&row, window, cx)),
                    ),
                )
            })
            .when(can.delete, |d| {
                let row = row.clone();
                d.child(
                    danger_icon_button(("msg-delete", id), Icon::Delete, "Delete", &t).on_click(
                        cx.listener(move |this, _, window, cx| this.delete_row(&row, window, cx)),
                    ),
                )
            })
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        div()
            .id("rail")
            .role(Role::Navigation)
            .aria_label("Workspaces")
            .flex_none()
            .w(px(t.layout.rail_width))
            .h_full()
            .bg(c.rail)
            .border_r_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .items_center()
            .gap(Theme::space(2))
            .pt(Theme::space(2))
            .children(self.workspaces.iter().enumerate().map(|(i, w)| {
                let active = i == self.ws_ix;
                let initials: String = w
                    .name
                    .split_whitespace()
                    .filter_map(|p| p.chars().next())
                    .take(2)
                    .collect();
                let attention = unread::workspace_attention(&w.channels);
                let aria = match &attention {
                    unread::Attention::None => format!("Workspace {}", w.name),
                    unread::Attention::Unread => format!("Workspace {}, unread", w.name),
                    unread::Attention::Mentions(m) => {
                        format!(
                            "Workspace {}, {} mentioning you",
                            w.name,
                            m.trim_start_matches('@')
                        )
                    }
                };
                let tile = div()
                    .id(("ws", i))
                    .role(Role::Button)
                    .aria_label(SharedString::from(aria))
                    .tab_stop(true)
                    .size(px(t.layout.rail_tile))
                    .rounded(px(t.radius.md))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(if active { c.bg } else { c.hover })
                    .border_2()
                    .border_color(if active { c.accent } else { c.rail })
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.switch_workspace(i, cx)))
                    .child(initials);
                // Unread: a dot on the tile's corner; mentions: their count there instead.
                let marker = match attention {
                    unread::Attention::None => None,
                    unread::Attention::Unread => Some(
                        div()
                            .size(px(10.0))
                            .rounded_full()
                            .border_2()
                            .border_color(c.rail)
                            .bg(c.text),
                    ),
                    unread::Attention::Mentions(m) => Some(
                        pill::count(m, pill::Count::Mentions, &t)
                            .border_2()
                            .border_color(c.rail),
                    ),
                };
                div().relative().child(tile).children(
                    marker.map(|m| div().absolute().top(px(-3.0)).right(px(-3.0)).child(m)),
                )
            }))
            .when(!self.fixture, |d| {
                d.child(
                    icon_button("new-workspace", Icon::Add, "New workspace", &t)
                        .size(px(t.layout.rail_tile))
                        .rounded(px(t.radius.md))
                        .border_color(c.line)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_new_item(NewItem::Workspace, window, cx)
                        })),
                )
            })
    }

    fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let card = self.render_user_card(cx);
        let voice_bar = self.render_voice_bar(cx);
        let mut rosters = self.voice_rosters(cx);
        let direct_leads = self.direct_leads(cx);
        let ws = self.workspaces.get(self.ws_ix);
        let group = || div().flex().flex_col().gap(px(1.0));
        let label = |text: &'static str| section_label(text, &t).px(Theme::space(2)).py(px(4.0));
        let channels = ws
            .into_iter()
            .flat_map(|w| w.channels.iter())
            .enumerate()
            .map(|(i, ch)| {
                let row = self.sidebar_item(
                    SidebarItem {
                        id: ("channel", i),
                        channel: ch.id,
                        lead: Lead::Icon(voice::channel_icon(ch)),
                        aria: match ch.medium {
                            ChannelMedium::Voice => format!("Voice channel {}", ch.name),
                            ChannelMedium::Text => format!("Channel {}", ch.name),
                        },
                        label: ch.name.clone(),
                        unread: ch.unread,
                        mentions: ch.mentions,
                        muted: ch.muted,
                        // A voice room lists who's in it instead.
                        in_call: false,
                    },
                    cx,
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(row)
                    .children(rosters.remove(&ch.id))
            })
            .collect::<Vec<_>>();
        let directs = self
            .directs
            .iter()
            .zip(direct_leads)
            .enumerate()
            .map(|(i, (d, lead))| {
                let name = conversation_name(&d.others);
                let aria = match d.others.as_slice() {
                    [one] => format!(
                        "Conversation with {name}, {}",
                        status::label(self.client.status_of(one.id))
                    ),
                    _ => format!("Conversation with {name}"),
                };
                self.sidebar_item(
                    SidebarItem {
                        id: ("direct", i),
                        channel: d.id,
                        lead,
                        aria,
                        label: name,
                        unread: d.unread,
                        // Everything in a conversation is to you already.
                        mentions: 0,
                        muted: d.muted,
                        in_call: !self.client.voice_in(d.id).is_empty(),
                    },
                    cx,
                )
            })
            .collect::<Vec<_>>();
        div()
            .flex_none()
            .w(px(t.layout.sidebar_width))
            .h_full()
            .bg(c.sidebar)
            .border_r_1()
            .border_color(c.line)
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(t.layout.header_height))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(Theme::space(4))
                    .border_b_1()
                    .border_color(c.line)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(ws.map(|w| w.name.clone()).unwrap_or_default()),
                    ),
            )
            .child(
                div()
                    .id("channels")
                    .role(Role::List)
                    .aria_label("Channels")
                    .flex_1()
                    .overflow_y_scroll()
                    .px(Theme::space(2))
                    .py(Theme::space(3))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(self.render_places(cx))
                    .child(
                        group()
                            .child(label("Channels").when(
                                !self.fixture && ws.is_some_and(|w| w.role.manages_channels()),
                                |d| {
                                    d.child(
                                        icon_button("new-channel", Icon::Add, "New channel", &t)
                                            .size(px(20.0))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.new_channel(window, cx)
                                            })),
                                    )
                                },
                            ))
                            .children(channels),
                    )
                    .child(
                        group()
                            .child(label("Direct messages").when(!self.fixture, |d| {
                                d.child(
                                    icon_button("new-direct", Icon::NewMessage, "New message", &t)
                                        .size(px(20.0))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.new_direct(window, cx)
                                        })),
                                )
                            }))
                            .children(directs),
                    ),
            )
            .children(voice_bar)
            .child(card)
    }

    /// The top of the sidebar: search (⌘K), your mentions and your saved messages, each
    /// a row that opens its panel.
    fn render_places(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        // `name` is what a screen reader says: the words, plus the shortcut if any.
        let place = |id: &'static str, glyph: Icon, label: &'static str, name: &'static str| {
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
                place("open-search", Icon::Search, "Search", "Search (Command K)")
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(shortcut::label("mod-k")),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx))),
            )
            // Mentions and saved messages come from the server; the offline fixture
            // has neither.
            .when(!self.fixture, |d| {
                d.child(
                    place(
                        "open-mentions",
                        Icon::AtSign,
                        "Your mentions",
                        "Your mentions",
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.open_mentions(window, cx))),
                )
                .child(
                    place("open-saved", Icon::Save, "Saved messages", "Saved messages")
                        .on_click(cx.listener(|this, _, window, cx| this.open_saved(window, cx))),
                )
            })
    }

    /// One channel or conversation in the sidebar list.
    /// The start of each conversation's row: the other person and their status, or a
    /// group icon.
    fn direct_leads(&mut self, cx: &mut Context<Self>) -> Vec<Lead> {
        let ring = self.theme.colors.sidebar;
        let directs = self.directs.clone();
        directs
            .iter()
            .map(|d| match d.others.as_slice() {
                [one] => {
                    let size = AvatarSize::Row;
                    let picture = self.render_avatar(one, size.px(), cx);
                    let shown = self.client.status_of(one.id);
                    Lead::Avatar(avatar::with_status(picture, size, shown, ring, &self.theme))
                }
                _ => Lead::Icon(Icon::Members),
            })
            .collect()
    }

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
            in_call,
        } = item;
        let t = self.theme;
        let c = t.colors;
        let active = self.channel == Some(channel);
        let aria = match (unread::badge(unread), unread::badge(mentions)) {
            (Some(n), Some(m)) => format!("{aria}, {n} unread, {m} mentioning you"),
            (Some(n), None) => format!("{aria}, {n} unread"),
            _ => aria,
        };
        let aria = match in_call {
            true => format!("{aria}, call going"),
            false => aria,
        };
        let aria = if muted {
            format!("{aria}, muted")
        } else {
            aria
        };
        // Mentions of you show instead of the plain count, in the danger colour.
        let badge = match unread::row_badge(unread, mentions, muted) {
            Some(unread::RowBadge::Mentions(m)) => Some(pill::count(m, pill::Count::Mentions, &t)),
            Some(unread::RowBadge::Unread(n)) => Some(pill::count(n, pill::Count::Unread, &t)),
            None => None,
        };
        let lead = match lead {
            Lead::Icon(glyph) => {
                icon(glyph, t.layout.icon, if active { c.text } else { c.muted }).into_any_element()
            }
            Lead::Avatar(avatar) => avatar,
        };
        let mut row = Row::new(id, label)
            .lead(lead)
            .selected(active)
            .strong(badge.is_some())
            .faded(muted);
        if in_call {
            row = row.after_label(icon(Icon::Call, 12.0, c.accent));
        }
        if muted {
            row = row.after_label(icon(Icon::ChannelMuted, 12.0, c.muted));
        }
        if let Some(badge) = badge {
            row = row.end(badge);
        }
        row.build(&t)
            .role(Role::ListItem)
            .aria_label(SharedString::from(aria))
            .on_click(cx.listener(move |this, _, _, cx| this.select_channel(channel, cx)))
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
    fn render_topic(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let topic = self
            .current_channel()
            .map(|ch| ch.topic.clone())
            .unwrap_or_default();
        let editable = !self.fixture && self.may_edit_channel();
        let text = match (topic.is_empty(), editable) {
            (false, _) => Some(topic),
            (true, true) => Some("Add a topic".to_owned()),
            (true, false) => None,
        };
        div()
            .id("channel-topic")
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .children(text)
            .when(editable, |d| {
                d.role(Role::Button)
                    .aria_label("Edit the channel topic")
                    .tab_stop(true)
                    .cursor_pointer()
                    .hover(|s| s.text_color(c.text))
                    .focus_visible(|s| s.text_color(c.text))
                    .on_click(
                        cx.listener(|this, _, window, cx| {
                            this.open_channel_editor(true, window, cx)
                        }),
                    )
            })
    }

    /// Across the top of the page: where you are (`Workspace / # channel`), the topic,
    /// and the page's actions as icon buttons.
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let title = self.current_title();
        let glyph = self.current_channel().map(voice::channel_icon);
        // A channel sits in its workspace; a conversation among your direct messages.
        let place = match self.current_channel() {
            Some(_) => self.workspaces.get(self.ws_ix).map(|w| w.name.clone()),
            None => self.channel.map(|_| "Direct messages".to_owned()),
        };
        div()
            .flex_none()
            .h(px(t.layout.header_height))
            .px(Theme::space(4))
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .children(place.map(|place| {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .text_color(c.muted)
                    .child(div().max_w(px(160.0)).truncate().child(place))
                    .child("/")
            }))
            .child(
                div()
                    .id("channel-title")
                    .role(Role::Heading)
                    .aria_label(title.clone())
                    .flex_none()
                    .max_w(px(240.0))
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .font_weight(FontWeight::MEDIUM)
                    .children(glyph.map(|g| icon(g, 14.0, c.muted)))
                    .child(div().truncate().child(title)),
            )
            .child(self.render_topic(cx))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(Theme::space(1))
                    .children(self.render_call_button(cx))
                    .children(self.render_block_toggle(cx))
                    .when_some(self.channel.filter(|_| !self.fixture), |d, channel| {
                        let (glyph, label) = if self.is_muted(channel) {
                            (Icon::ChannelMuted, "Unmute notifications")
                        } else {
                            (Icon::ChannelUnmuted, "Mute notifications")
                        };
                        d.child(
                            icon_button("toggle-muted", glyph, label, &t)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_muted(cx))),
                        )
                    })
                    .when(!self.fixture && self.channel.is_some(), |d| {
                        d.child(
                            icon_button("open-pins", Icon::Pin, "Pinned messages", &t).on_click(
                                cx.listener(|this, _, window, cx| this.open_pins(window, cx)),
                            ),
                        )
                    })
                    .when(!self.fixture && self.current_channel().is_some(), |d| {
                        d.child(
                            icon_button("open-members", Icon::Members, "Members", &t).on_click(
                                cx.listener(|this, _, window, cx| this.open_members(window, cx)),
                            ),
                        )
                    })
                    .when(self.channel.is_some(), |d| {
                        d.child(
                            IconButton::new("toggle-details", Icon::Details, "Details panel")
                                .shortcut("mod-i")
                                .toggled(self.inspector)
                                .build(&t)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.inspector = !this.inspector;
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }

    fn render_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let notice =
            |glyph: Icon, text: String| empty_state(glyph, text, None, &t).into_any_element();
        if let Some(e) = &self.list_error {
            return notice(Icon::Failed, e.clone());
        }
        match &self.list {
            None => notice(Icon::Channel, "No channel selected".into()),
            Some(l) if l.len() == 0 => match self.current_channel() {
                Some(ch) => notice(
                    voice::channel_icon(ch),
                    format!("No messages in {} yet", voice::prose_name(ch)),
                ),
                None => notice(
                    Icon::NewMessage,
                    format!(
                        "This is the start of your conversation with {}",
                        self.current_title()
                    ),
                ),
            },
            Some(l) => {
                let state = l.state.clone();
                div()
                    .id("messages")
                    .key_context("MessageList")
                    .track_focus(&self.list_focus)
                    .on_action(cx.listener(|this, _: &CopyMessage, _, cx| this.copy_selection(cx)))
                    .role(Role::List)
                    .aria_label("Messages")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        list(
                            state,
                            cx.processor(|this, ix, _window, cx| {
                                this.render_row(ComposeTarget::Channel, ix, cx)
                            }),
                        )
                        .flex_1()
                        .pb(Theme::space(2)),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_banner(&self) -> Option<impl IntoElement + use<>> {
        let t = self.theme;
        let c = t.colors;
        let text = if self.fixture {
            "Offline fixture: nothing is sent; new messages stay pending.".to_string()
        } else {
            match &self.connection {
                ConnectionState::Offline { .. } => {
                    "You're offline. Showing cached messages; sends will go out when reconnected."
                        .to_string()
                }
                ConnectionState::AuthExpired => "Signing out…".to_string(),
                _ => return None,
            }
        };
        Some(
            div()
                .id("banner")
                .role(Role::Status)
                .px(Theme::space(4))
                .py(Theme::space(2))
                .bg(c.sidebar)
                .border_b_1()
                .border_color(c.line)
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(text),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.profile_images.set_scale(window.scale_factor());
        let t = self.theme;
        let c = t.colors;
        let root = div()
            .key_context("Shell")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, ev, _, cx| this.talk_key_down(ev, cx)))
            .capture_key_up(cx.listener(|this, ev, _, cx| this.talk_key_up(ev, cx)))
            .on_action(
                cx.listener(|this, _: &ToggleSearch, window, cx| this.toggle_search(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleActions, window, cx| this.toggle_actions(window, cx)),
            )
            .on_action(cx.listener(|this, _: &AttachFiles, _, cx| this.pick_files(cx)))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.toggle_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CloseTopmost, window, cx| {
                this.escape(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextChannel, _, cx| this.step_channel(1, cx)))
            .on_action(cx.listener(|this, _: &PrevChannel, _, cx| this.step_channel(-1, cx)))
            .on_action(cx.listener(|this, _: &NextUnread, _, cx| this.step_unread(true, cx)))
            .on_action(cx.listener(|this, _: &PrevUnread, _, cx| this.step_unread(false, cx)))
            .on_action(
                cx.listener(|this, a: &SwitchWorkspace, _, cx| this.switch_workspace(a.index, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleInspector, _, cx| {
                this.inspector = !this.inspector;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &UndoToast, window, cx| this.undo_toast(window, cx)))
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
            // Any input in the window means someone's here (for going idle on its own).
            .on_mouse_move(cx.listener(|this, _, _, _| this.idle.touch(Instant::now())))
            .capture_key_down(cx.listener(|this, _, _, _| this.idle.touch(Instant::now())))
            .size_full()
            .relative()
            .flex()
            .bg(c.bg)
            .text_color(c.text)
            .font_family(".SystemUIFont")
            .text_size(px(t.size.body));

        let root = match &self.load_error {
            Some(e) => root.child(centered(&t, e.clone())),
            None => {
                let wide = window.viewport_size().width >= px(INSPECTOR_MIN_WINDOW);
                let banner = self.render_banner();
                let header = self.render_header(cx);
                let sharing_bar = self.render_sharing_bar(cx);
                self.catch_up_share_videos(cx);
                self.follow_your_preview(window);
                // An enlarged share takes the place of the stage, messages and composer.
                let enlarged =
                    (self.enlarged_share_here()).map(|tile| self.render_enlarged_share(tile, cx));
                let stage = self.render_stage(window, cx);
                let body = self.render_body(cx);
                let composer = match self.render_blocked_note() {
                    Some(note) => note,
                    None => self.render_composer(window, cx).into_any_element(),
                };
                root.child(self.render_rail(cx))
                    .child(self.render_sidebar(cx))
                    .child(
                        div()
                            .id("main")
                            .role(Role::Main)
                            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                this.add_files(paths.paths().iter().cloned(), cx)
                            }))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .children(sharing_bar)
                            .map(|d| {
                                if crate::welcome::welcome_shown(
                                    self.workspaces.len(),
                                    self.channel.is_some(),
                                ) {
                                    d.child(self.render_welcome(cx))
                                } else if let Some(share) = enlarged {
                                    d.child(header).children(banner).child(share)
                                } else {
                                    d.child(header)
                                        .children(banner)
                                        .children(stage)
                                        .child(body)
                                        .child(composer)
                                }
                            }),
                    )
                    .map(|d| match self.render_thread_panel(window, cx) {
                        // The thread takes the details panel's place while open.
                        Some(thread) => d.child(thread),
                        None => {
                            d.when(self.inspector && wide, |d| d.child(self.render_details(cx)))
                        }
                    })
            }
        };
        let root = root
            .children(self.render_incoming_calls(cx))
            .children(self.render_profile_card(cx))
            .children(self.render_toast(cx))
            .children(self.render_selection_bar(window, cx));
        let confirm = self.render_confirm(cx);
        root.when_some(self.modal.as_ref(), |d, modal| {
            d.child(
                div()
                    .id("modal-scrim")
                    .absolute()
                    .inset_0()
                    .bg(c.scrim)
                    .flex()
                    .justify_center()
                    .pt(px(96.0))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.close_modal(window, cx)),
                    )
                    .child(
                        div()
                            .id("modal-panel")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(modal.view.clone()),
                    ),
            )
        })
        .children(confirm)
    }
}

pub fn centered(t: &Theme, text: String) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(Theme::space(6))
        .text_size(px(t.size.body))
        .text_color(t.colors.muted)
        .child(text)
}

/// Print a mark for a moment in the past (e.g. when a frame finished painting).
pub fn mark_at(name: &str, at: Instant) {
    let since_start = yapp_marks::since_process_start().saturating_sub(at.elapsed());
    println!("{}", yapp_marks::format_mark(name, since_start));
    use std::io::Write as _;
    let _ = std::io::stdout().flush();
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

/// One channel or conversation in the sidebar list.
struct SidebarItem {
    id: (&'static str, usize),
    channel: ChannelId,
    lead: Lead,
    /// What a screen reader announces (before the unread count).
    aria: String,
    label: String,
    unread: u32,
    /// Unread messages that mention you.
    mentions: u32,
    /// You muted it: dimmed, and only mentions show.
    muted: bool,
    /// A conversation with a call going: a phone mark after its name.
    in_call: bool,
}

/// What starts a sidebar row.
enum Lead {
    /// A channel's kind, or a group conversation.
    Icon(Icon),
    /// The other person in a one-to-one conversation, with their status.
    Avatar(AnyElement),
}

/// Which hover actions a message row offers.
#[derive(Clone, Copy)]
struct RowActions {
    react: bool,
    reply: bool,
    save: bool,
    pin: bool,
    /// Reply in a thread under it (ADR-0015).
    thread: bool,
    edit: bool,
    delete: bool,
}

impl RowActions {
    fn any(&self) -> bool {
        self.react || self.reply || self.save || self.pin || self.thread || self.edit || self.delete
    }
}
