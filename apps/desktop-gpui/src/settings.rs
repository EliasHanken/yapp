//! Account panel (⌘, or click your name): change your password, turn two-step sign-in
//! on or off, export your data or delete your account, see and sign out the devices signed in to your account, see who
//! you blocked (`safety`), this device's voice,
//! screen sharing, sounds and notifications, and, for instance admins, invite people and
//! see who hit rate limits.

use gpui::{
    AnyElement, AnyView, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter,
    FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    px,
};
use jiff::tz::TimeZone;
use yapp_client_core::ClientHandle;
use yapp_domain::{InviteId, SessionId, WorkspaceId};
use yapp_protocol::http::{InviteDto, RateLimitHitDto, SessionDto, UserDto};

use crate::avatar::ProfileImages;
use crate::confirm::{Confirmation, asks};
use crate::errors;
use crate::form;
use crate::icons::{Icon, icon};
use crate::paged::{self, Frame, Paged, SaveChanges, Shown, TabGroup};
use crate::profile_editor::ProfileEditor;
use crate::remote::Remote;
use crate::shell::{CloseTopmost, input_colors};
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::list::{People, Room};
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::note::note;
use crate::ui::problem::outcome;
use crate::ui::section_label::section_label;
use crate::ui::waiting::loading;

mod about;
pub(crate) mod ai_tools;
mod appearance;
mod aside;
mod capture;
mod check;
mod delete_account;
mod developer;
mod direct_calls;
pub(crate) mod find;
mod friend_requests;
mod game_programs;
mod in_view;
mod licences;
mod messages;
mod notifications;
mod passkeys;
pub(crate) mod privacy;
mod recovery;
mod safety;
mod sharing;
pub(crate) mod sounds;
mod still_sign_in;
mod two_factor;
mod video;
mod voice;
mod your_data;

pub(crate) use ai_tools::day;
use find::Findable as _;
pub(crate) use two_factor::{CopySetupKey, KEY_CONTEXT as SETUP_KEY_CONTEXT};
pub(crate) use voice::device_error;
pub(crate) use voice::devices::{device_rows, device_to_open};

/// The settings window's tabs, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Profile,
    Account,
    Devices,
    Blocked,
    /// Your personal AI tokens (`mcp.v1`).
    AiTools,
    Developer,
    Appearance,
    Messages,
    Voice,
    Video,
    Sharing,
    Sounds,
    Notifications,
    Privacy,
    Invites,
    RateLimits,
    About,
}

impl SettingsTab {
    /// The menu's sections for this person, without empty ones: `ai_tools` adds your AI
    /// tokens' page, and `developer` the Developer page (where the server has it). What a
    /// workspace has is on its own pages ([`crate::running`]).
    pub fn groups(
        instance_admin: bool,
        ai_tools: bool,
        developer: bool,
        camera: bool,
    ) -> Vec<TabGroup<SettingsTab>> {
        let mut you = vec![
            SettingsTab::Profile,
            SettingsTab::Account,
            SettingsTab::Devices,
            SettingsTab::Blocked,
        ];
        if ai_tools {
            you.push(SettingsTab::AiTools);
        }
        if developer {
            you.push(SettingsTab::Developer);
        }
        let mut device = vec![
            SettingsTab::Appearance,
            SettingsTab::Messages,
            SettingsTab::Voice,
        ];
        if camera {
            device.push(SettingsTab::Video);
        }
        device.extend([
            SettingsTab::Sharing,
            SettingsTab::Sounds,
            SettingsTab::Notifications,
            SettingsTab::Privacy,
            SettingsTab::About,
        ]);
        let groups = [
            TabGroup {
                title: "You",
                tabs: you,
            },
            TabGroup {
                title: "This device",
                tabs: device,
            },
            TabGroup {
                title: "This server",
                tabs: if instance_admin {
                    vec![SettingsTab::Invites, SettingsTab::RateLimits]
                } else {
                    Vec::new()
                },
            },
        ];
        groups.into_iter().filter(|g| !g.tabs.is_empty()).collect()
    }

    pub(crate) fn icon(self) -> Icon {
        match self {
            SettingsTab::Profile => Icon::Profile,
            SettingsTab::Account => Icon::Account,
            SettingsTab::Devices => Icon::Devices,
            SettingsTab::Blocked => Icon::Block,
            SettingsTab::AiTools => Icon::Actions,
            SettingsTab::Developer => Icon::Code,
            SettingsTab::Appearance => Icon::Appearance,
            SettingsTab::Messages => Icon::Message,
            SettingsTab::Voice => Icon::Mic,
            SettingsTab::Video => Icon::Camera,
            SettingsTab::Sharing => Icon::Share,
            SettingsTab::Sounds => Icon::Voice,
            SettingsTab::Notifications => Icon::Bell,
            SettingsTab::Privacy => Icon::PrivateChannel,
            SettingsTab::Invites => Icon::Invites,
            SettingsTab::RateLimits => Icon::RateLimits,
            SettingsTab::About => Icon::Info,
        }
    }

    /// What the tab is for, in a line under its title.
    pub fn description(self) -> &'static str {
        match self {
            SettingsTab::Profile => "How others see you: your picture, banner, name and bio.",
            SettingsTab::Account => "Your password, recovery codes, your data and your account.",
            SettingsTab::Devices => "Where you're signed in, and signing a device out.",
            SettingsTab::Blocked => "People you've blocked, and unblocking them.",
            SettingsTab::AiTools => "Tokens that let your own AI tools read a workspace.",
            SettingsTab::Developer => {
                "Bots you make: their secrets, where they run, and what they got."
            }
            SettingsTab::Appearance => "How YAPP looks on this device.",
            SettingsTab::Messages => "How your messages go from this device.",
            SettingsTab::Voice => "Your microphone and speakers, and how you talk in calls.",
            SettingsTab::Video => "Your camera, what's behind you, and others' cameras.",
            SettingsTab::Sharing => "What sharing your screen can do on this device.",
            SettingsTab::Sounds => "Which sounds play on this device, and how loud.",
            SettingsTab::Notifications => "What notifies you on this device, and what it shows.",
            SettingsTab::Privacy => "Who can message you or ask to be friends, and crash reports.",
            SettingsTab::Invites => "Invite links that let people join this server.",
            SettingsTab::RateLimits => "Who ran into this server's limits lately.",
            SettingsTab::About => "New versions, this one, and the server it talks to.",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SettingsTab::Profile => "Profile",
            SettingsTab::Account => "Account",
            SettingsTab::Devices => "Devices",
            SettingsTab::Blocked => "Blocked",
            SettingsTab::AiTools => "AI tools",
            SettingsTab::Developer => "Developer",
            SettingsTab::Appearance => "Appearance",
            SettingsTab::Messages => "Messages",
            SettingsTab::Voice => "Voice",
            SettingsTab::Video => "Video",
            SettingsTab::Sharing => "Sharing",
            SettingsTab::Sounds => "Sounds",
            SettingsTab::Notifications => "Notifications",
            SettingsTab::Privacy => "Privacy",
            SettingsTab::Invites => "Invites",
            SettingsTab::RateLimits => "Rate limits",
            SettingsTab::About => "About and updates",
        }
    }
}

pub enum SettingsEvent {
    Dismiss,
    /// Sign this device out (the shell owns the session, and asks first).
    SignOut,
    /// Ask this before doing it (the shell shows the question).
    Confirm(Confirmation),
    /// The button of the restart into the update that's in place was pressed (the shell
    /// restarts, and keeps the drafts first).
    Restart(crate::updates::RestartPress),
    /// Show this version's notes again (Settings › About and updates).
    WhatsNew,
    /// Open the camera's window (Settings › Video).
    YourCamera,
    /// Play a game from a file (development builds, `play.rs`).
    TryAGame,
    /// Deleting the account was asked for: the server ends this session as it answers,
    /// so the shell waits for that answer before signing out.
    DeletingAccount,
    /// It was asked for: sign out, and the sign-in screen says `notice`.
    AccountDeletionAsked {
        notice: String,
    },
    /// The server said no (why is shown in Settings): this session goes on.
    AccountDeletionRefused,
    /// Play this sound once, as Settings › Sounds previews it.
    PreviewSound(crate::sounds::Sound),
}

impl EventEmitter<SettingsEvent> for SettingsPanel {}

/// How long a new invite link works, and for how many people.
const INVITE_HOURS: u32 = 7 * 24;
const INVITE_USES: u32 = 1;

pub struct SettingsPanel {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    tz: TimeZone,
    /// The workspace invites made here join (the one open in the chat).
    workspace: Option<(WorkspaceId, String)>,
    sessions: Remote<Vec<SessionDto>>,
    /// Usable invites; `None` unless this user is an instance admin.
    invites: Option<Remote<Vec<InviteDto>>>,
    /// Recent rate-limit hits; `None` unless this user is an instance admin.
    rate_limits: Option<Remote<Vec<RateLimitHitDto>>>,
    blocked: Remote<Vec<UserDto>>,
    blocked_list: People,
    blocked_images: ProfileImages,
    /// Outcome of the last invite action. The link itself is never kept: it goes
    /// straight to the clipboard.
    invite_result: Option<Result<String, String>>,
    current: Entity<TextInput>,
    new: Entity<TextInput>,
    confirm: Entity<TextInput>,
    /// Outcome of the last password change: a confirmation or an error.
    password_result: Option<Result<String, String>>,
    changing: bool,
    /// Two-step sign-in: whether it's on, and turning it on or off.
    two_factor: two_factor::TwoFactorSection,
    /// Your passkeys, and which ones a password change keeps.
    passkeys: Entity<passkeys::PasskeysSection>,
    /// The bots and webhooks that work with what you made.
    still_sign_in: Entity<still_sign_in::StillSignIn>,
    /// Recovery codes: how many are left, and making new ones.
    recovery: recovery::RecoveryCodesState,
    /// Exporting your data.
    your_data: your_data::ExportSection,
    /// Deleting your account.
    delete_account: delete_account::DeleteSection,
    voice: voice::VoicePage,
    capture: capture::CaptureSection,
    video: Entity<video::VideoPage>,
    /// Why the last sound setting didn't save.
    sounds_result: Option<String>,
    /// Why the last notification setting didn't save.
    notifications_result: Option<String>,
    /// Just before the rooms with a bell: the keys go there when one's bell goes, and its
    /// button with it.
    before_bells: FocusHandle,
    /// Why the last appearance choice didn't save.
    appearance_result: Option<String>,
    /// About's "What's new", which has the keys again once the notes are closed.
    whats_new: FocusHandle,
    /// Crash reports on this device (beta slice 8).
    privacy: privacy::PrivacyPage,
    /// Why the last choice on the Messages page didn't save.
    undo_send_result: Option<String>,
    /// The window: which page is shown, and the field that finds a setting.
    frame: Frame<SettingsTab>,
    /// Your call, which goes on at the foot of their list.
    call: Option<AnyView>,
    profile: Entity<ProfileEditor>,
    /// The apps you made; `None` unless the server has the Developer page.
    developer: Option<Entity<developer::DeveloperPage>>,
    /// What YAPP is built with, in About.
    licences: licences::Licences,
    /// Your AI tokens (`None` only in tests that leave it out). Its tab shows once the
    /// server has something to show ([`ai_tools::mine::AiToolsPage::offered`]).
    ai_tools: Option<Entity<ai_tools::mine::AiToolsPage>>,
    /// The app's updater, for About and updates (none in most tests).
    updates: Option<Entity<crate::updates::Updates>>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

/// What asking the server about this account says about the admin-only lists.
enum AdminLookup {
    /// The account couldn't be fetched (why), so whether this is an instance admin is
    /// unknown.
    Unknown(String),
    NotAdmin,
    Admin {
        invites: Remote<Vec<InviteDto>>,
        rate_limits: Remote<Vec<RateLimitHitDto>>,
    },
}

/// Put `lookup` into the panel's admin-only lists, whose presence shows the "This server"
/// tabs. Only a confirmed admin gets them: an unknown answer keeps what was known before,
/// so a failed lookup neither shows them to someone else (#116) nor takes them away from
/// an admin who's using them.
fn apply_admin_lookup(
    lookup: AdminLookup,
    invites: &mut Option<Remote<Vec<InviteDto>>>,
    rate_limits: &mut Option<Remote<Vec<RateLimitHitDto>>>,
) {
    match lookup {
        // A list a retry left loading says why it still couldn't load (#117).
        AdminLookup::Unknown(why) => {
            if let Some(list) = invites {
                list.fail_if_loading(&why);
            }
            if let Some(hits) = rate_limits {
                hits.fail_if_loading(&why);
            }
        }
        AdminLookup::NotAdmin => {
            *invites = None;
            *rate_limits = None;
        }
        AdminLookup::Admin {
            invites: list,
            rate_limits: hits,
        } => {
            *invites = Some(list);
            *rate_limits = Some(hits);
        }
    }
}

impl SettingsPanel {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        workspace: Option<(WorkspaceId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let colors = input_colors(&theme);
        let current = cx.new(|cx| TextInput::new("Current password", colors, cx).masked());
        let new = cx.new(|cx| TextInput::new("At least 8 characters", colors, cx).masked());
        let confirm = cx.new(|cx| TextInput::new("Repeat the new password", colors, cx).masked());
        let profile = cx.new(|cx| {
            let mut editor = ProfileEditor::new(rt.clone(), client.clone(), theme, window, cx);
            editor.pin_save_bar();
            editor
        });
        let updates = crate::updates::updates(cx);
        let frame = Frame::new::<Self>(SettingsTab::Profile, &theme, window, cx);
        let mut subs = vec![
            // Its save bar is drawn here, under the page: redraw as it changes.
            cx.observe(&profile, |_, _, cx| cx.notify()),
        ];
        for input in [&current, &new, &confirm] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.change_password(window, cx)
                }),
            );
        }
        if let Some(updates) = &updates {
            subs.push(cx.observe(updates, |_, _, cx| cx.notify()));
        }
        // Only where the server has its routes (`apps.dev.v1`); it checks every call again.
        // Settings is made anew each time it opens, so a server that gains them shows the
        // tab the next time; watching for `ready` while it's open isn't worth the plumbing.
        let developer = client.server_has_apps_dev().then(|| {
            cx.new(|cx| developer::DeveloperPage::new(rt.clone(), client.clone(), theme, cx))
        });
        if let Some(developer) = &developer {
            subs.push(cx.subscribe(
                developer,
                |this, _, event: &developer::DeveloperEvent, cx| match event {
                    developer::DeveloperEvent::Confirm(c) => {
                        cx.emit(SettingsEvent::Confirm(c.clone()))
                    }
                    developer::DeveloperEvent::Opened => this.frame.inner.opened(),
                    developer::DeveloperEvent::TryAGame => cx.emit(SettingsEvent::TryAGame),
                },
            ));
        }
        // Made for everyone, and shown once the server says there's something to show:
        // without `mcp.v1` your tokens can still be listed and revoked (and an admin can
        // turn AI tools off), so none is stranded when the operator switches them off. The
        // server checks every call again. Settings is made anew each time it opens.
        let ai_tools =
            cx.new(|cx| ai_tools::mine::AiToolsPage::new(rt.clone(), client.clone(), theme, cx));
        {
            let page = &ai_tools;
            subs.push(
                cx.subscribe(
                    page,
                    |_, _, event: &ai_tools::mine::AiToolsEvent, cx| match event {
                        ai_tools::mine::AiToolsEvent::Confirm(c) => {
                            cx.emit(SettingsEvent::Confirm(c.clone()))
                        }
                    },
                ),
            );
            // Its tab shows once the page knows a workspace allows AI tools.
            subs.push(cx.observe(page, |_, _, cx| cx.notify()));
        }
        // It may have been turned off in Windows since.
        crate::startup::look(cx);
        let voice = voice::VoicePage::new(theme, cx);
        let video = cx.new(|_| video::VideoPage::new(client.clone(), theme));
        subs.push(cx.subscribe(&video, |_, _, _: &video::OpenCamera, cx| {
            cx.emit(SettingsEvent::YourCamera)
        }));
        let recovery = recovery::RecoveryCodesState::new(&theme, cx);
        subs.push(cx.subscribe_in(
            &recovery.password,
            window,
            |this, _, _: &Submit, window, cx| this.make_new_codes(window, cx),
        ));
        let your_data = your_data::ExportSection::new(&theme, cx);
        subs.push(cx.subscribe_in(
            &your_data.password,
            window,
            |this, _, _: &Submit, window, cx| this.request_export(window, cx),
        ));
        let two_factor = two_factor::TwoFactorSection::new(&theme, cx);
        for input in [&two_factor.password, &two_factor.code] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.two_factor_submit(window, cx)
                }),
            );
        }
        subs.push(cx.subscribe_in(
            &two_factor.code,
            window,
            |this, _, _: &Changed, window, cx| this.two_factor_code_changed(window, cx),
        ));
        let passkeys = cx.new(|cx| {
            let page = frame.scroll.clone();
            passkeys::PasskeysSection::new(rt.clone(), client.clone(), page, theme, window, cx)
        });
        // The password change lists them too.
        subs.push(cx.observe(&passkeys, |_, _, cx| cx.notify()));
        let still_sign_in =
            cx.new(|cx| still_sign_in::StillSignIn::new(rt.clone(), client.clone(), theme, cx));
        subs.push(cx.subscribe(
            &still_sign_in,
            |_, _, event: &still_sign_in::StillEvent, cx| match event {
                still_sign_in::StillEvent::Confirm(c) => cx.emit(SettingsEvent::Confirm(c.clone())),
            },
        ));
        let delete_account = delete_account::DeleteSection::new(&theme, cx);
        for input in [&delete_account.username, &delete_account.password] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.delete_account(window, cx)
                }),
            );
            // The button wakes as the username is typed.
            subs.push(cx.observe(input, |_, _, cx| cx.notify()));
        }
        let blocked_list = People::new(frame.scroll.clone(), Room::Middle, cx);
        let mut panel = SettingsPanel {
            theme,
            rt,
            client,
            tz: TimeZone::system(),
            workspace,
            sessions: Remote::Loading,
            invites: None,
            rate_limits: None,
            blocked: Remote::Loading,
            blocked_list,
            blocked_images: ProfileImages::default(),
            invite_result: None,
            current,
            new,
            confirm,
            password_result: None,
            changing: false,
            two_factor,
            passkeys,
            still_sign_in,
            recovery,
            your_data,
            delete_account,
            whats_new: cx.focus_handle().tab_stop(true),
            voice,
            capture: capture::CaptureSection::new(cx),
            video,
            sounds_result: None,
            notifications_result: None,
            before_bells: cx.focus_handle(),
            appearance_result: None,
            undo_send_result: None,
            privacy: privacy::PrivacyPage::new(),
            frame,
            call: None,
            profile,
            developer,
            licences: licences::Licences::new(cx),
            ai_tools: Some(ai_tools),
            updates,
            _subs: subs,
            _tasks: Vec::new(),
        };
        panel.load_sessions(cx);
        panel.load_codes_left(cx);
        panel.load_two_factor(cx);
        panel.load_invites_if_admin(cx);
        panel.load_blocked(cx);
        panel.load_dm_from(cx);
        panel.load_requests_from(cx);
        panel.load_direct_calls(cx);
        panel.load_aside(cx);
        panel.load_games_that_know(cx);
        panel.load_export(cx);
        panel.listen_for_export(cx);
        if let Some(page) = &panel.ai_tools {
            page.update(cx, |p, cx| p.reload(cx));
        }
        panel
    }

    /// Draw in `theme` from now on, with everything this panel holds: the appearance
    /// changed while it's open.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        let colors = input_colors(&theme);
        for input in self.fields() {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        for input in [
            &self.two_factor.password,
            &self.two_factor.code,
            &self.recovery.password,
            &self.your_data.password,
            &self.delete_account.username,
            &self.delete_account.password,
        ] {
            input.update(cx, |i, cx| i.set_colors(colors, cx));
        }
        self.frame.finder.set_theme(&theme, cx);
        self.profile.update(cx, |p, cx| p.set_theme(theme, cx));
        self.passkeys.update(cx, |p, cx| p.set_theme(theme, cx));
        (self.still_sign_in).update(cx, |s, cx| s.set_theme(theme, cx));
        self.voice.set_theme(theme, cx);
        self.video.update(cx, |p, cx| p.set_theme(theme, cx));
        self.licences.set_theme(theme, cx);
        if let Some(developer) = &self.developer {
            developer.update(cx, |d, cx| d.set_theme(theme, cx));
        }
        if let Some(page) = &self.ai_tools {
            page.update(cx, |p, cx| p.set_theme(theme, cx));
        }
        cx.notify();
    }

    /// `unix_seconds` as a date and time in the system time zone.
    fn local_time(&self, unix_seconds: i64) -> String {
        jiff::Timestamp::from_second(unix_seconds)
            .map(|ts| {
                ts.to_zoned(self.tz.clone())
                    .strftime("%-d %b %Y, %H:%M")
                    .to_string()
            })
            .unwrap_or_default()
    }

    fn load_invites_if_admin(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            match client.account().await {
                Err(e) => {
                    log::warn!("couldn't check whether this is an instance admin: {e}");
                    AdminLookup::Unknown(errors::user_message(&e, "the server"))
                }
                Ok(account) if !account.instance_admin => AdminLookup::NotAdmin,
                Ok(_) => {
                    let hits = client.rate_limit_hits().await;
                    match client.invites().await {
                        Ok(list) => AdminLookup::Admin {
                            invites: Remote::Loaded(list),
                            rate_limits: Remote::from_result(Ok(hits)),
                        },
                        // Both admin pages show why, each with Try again (#117).
                        Err(e) => {
                            let why = errors::user_message(&e, "the server");
                            AdminLookup::Admin {
                                invites: Remote::Failed(why.clone()),
                                rate_limits: Remote::Failed(why),
                            }
                        }
                    }
                }
            }
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let lookup = job
                .await
                .unwrap_or_else(|e| AdminLookup::Unknown(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                apply_admin_lookup(lookup, &mut this.invites, &mut this.rate_limits);
                // A retry found out this isn't an admin: their pages are gone.
                if this.invites.is_none()
                    && matches!(
                        this.frame.tab,
                        SettingsTab::Invites | SettingsTab::RateLimits
                    )
                {
                    this.frame.tab = SettingsTab::Profile;
                }
                cx.notify();
            });
        }));
    }

    fn create_invite(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let workspace = self.workspace.as_ref().map(|(id, _)| *id);
        let job = self.rt.spawn(async move {
            client
                .create_invite(workspace, INVITE_USES, INVITE_HOURS)
                .await
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let created = job.await;
            let _ = this.update(cx, |this, cx| {
                this.invite_result = Some(match created {
                    Ok(Ok(created)) => {
                        let local = local_link_note(&created.link);
                        cx.write_to_clipboard(ClipboardItem::new_string(created.link));
                        Ok(format!(
                            "Invite link copied. Send it to the person you're inviting: it \
                            works once, for 7 days, and isn't shown again.{local}"
                        ))
                    }
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.load_invites_if_admin(cx);
                cx.notify();
            });
        }));
    }

    /// Revoke `invite`, once you've said yes.
    fn ask_to_revoke_invite(&mut self, invite: &InviteDto, cx: &mut Context<Self>) {
        let ask = asks::revoke_invite(
            invite.workspace_name.as_deref(),
            invite.uses,
            invite.max_uses,
        );
        let id = invite.id;
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            this.revoke_invite(id, cx)
        });
        cx.emit(SettingsEvent::Confirm(confirmation));
    }

    fn revoke_invite(&mut self, id: InviteId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.revoke_invite(id).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                this.invite_result = Some(match done {
                    Ok(Ok(())) => Ok("Invite revoked.".into()),
                    Ok(Err(e)) => Err(errors::user_message(&e, "the server")),
                    Err(e) => Err(e.to_string()),
                });
                this.load_invites_if_admin(cx);
                cx.notify();
            });
        }));
    }

    fn fields(&self) -> [Entity<TextInput>; 3] {
        [self.current.clone(), self.new.clone(), self.confirm.clone()]
    }

    fn load_sessions(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.sessions().await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let sessions = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.sessions = sessions;
                cx.notify();
            });
        }));
    }

    /// Sign out the device `session`, once you've said yes.
    fn ask_to_revoke(&mut self, session: &SessionDto, cx: &mut Context<Self>) {
        let ask = asks::sign_out_device(&session_title(session));
        let id = session.id;
        let confirmation =
            Confirmation::new(ask, cx, move |this: &mut Self, _, cx| this.revoke(id, cx));
        cx.emit(SettingsEvent::Confirm(confirmation));
    }

    fn revoke(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.revoke_session(id).await });
        self._tasks.push(cx.spawn(async move |this, cx| {
            let failed = match job.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(errors::user_message(&e, "the server")),
                Err(e) => Some(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| match failed {
                None => this.load_sessions(cx),
                Some(e) => {
                    this.sessions = Remote::Failed(e);
                    cx.notify();
                }
            });
        }));
    }

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changing {
            return;
        }
        let current = self.current.read(cx).text().to_owned();
        let new = self.new.read(cx).text().to_owned();
        let confirm = self.confirm.read(cx).text().to_owned();
        if current.is_empty() {
            self.password_result = Some(Err("Enter your current password.".into()));
            cx.notify();
            return;
        }
        if let Err(problem) = form::check_new_password(&new, &confirm) {
            self.password_result = Some(Err(problem));
            cx.notify();
            return;
        }
        let keep_passkeys = match self.passkeys.read(cx).kept() {
            Ok(keep) => keep,
            Err(why) => {
                self.password_result = Some(Err(why.into()));
                cx.notify();
                return;
            }
        };
        self.changing = true;
        self.password_result = None;
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            client
                .change_password(&current, &new, keep_passkeys)
                .await?;
            // The server ended the codes the old password could have made.
            Ok(client.recovery_codes_needed().await)
        });
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result: Result<Option<bool>, String> = match job.await {
                Ok(r) => r.map_err(|e: yapp_client_core::ClientError| {
                    errors::user_message(&e, "the server")
                }),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.changing = false;
                match result {
                    Ok(codes_needed) => {
                        for f in this.fields() {
                            f.update(cx, |f, cx| f.clear(window, cx));
                        }
                        let still = this.still_sign_in.read(cx).going_on();
                        this.password_result =
                            Some(Ok(recovery::password_changed_note(codes_needed, still)));
                        (this.still_sign_in).update(cx, |still, cx| still.reload(cx));
                        this.load_sessions(cx);
                        this.password_changed_codes(codes_needed, cx);
                    }
                    Err(e) => this.password_result = Some(Err(e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_sessions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let body = match &self.sessions {
            Remote::Loading => div().child(loading("Loading…", &t)),
            Remote::Failed(e) => div().child(load_failed(
                e.clone(),
                retry_button("devices-retry", &t).on_click(
                    cx.listener(|this, _, _, cx| this.retry_if_failed(SettingsTab::Devices, cx)),
                ),
                &t,
            )),
            Remote::Loaded(list) => {
                let rows = list.iter().enumerate().map(|(i, s)| {
                    let session = s.clone();
                    let signed_in = jiff::Timestamp::from_second(s.created_at.unix_timestamp())
                        .map(|ts| {
                            ts.to_zoned(self.tz.clone())
                                .strftime("%-d %b %Y, %H:%M")
                                .to_string()
                        })
                        .unwrap_or_default();
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(3))
                        .py(px(2.0))
                        .child(icon(Icon::Devices, 16.0, c.muted))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(session_title(s)),
                                )
                                .child(
                                    div()
                                        .text_size(px(t.size.caption))
                                        .text_color(c.muted)
                                        .child(format!("Signed in {signed_in}")),
                                ),
                        )
                        .child(if s.current {
                            crate::ui::pill::tag("This device", &t).id(("session", i))
                        } else {
                            div()
                                .id(("session", i))
                                .role(Role::Button)
                                .aria_label(format!("Sign out {}", session_title(s)))
                                .focusable()
                                .tab_stop(true)
                                .text_size(px(t.size.small))
                                .text_color(c.danger)
                                .cursor_pointer()
                                .focus_visible(|s| s.underline())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.ask_to_revoke(&session, cx)
                                }))
                                .child("Sign out")
                        })
                        .into_any_element()
                });
                div()
                    .flex()
                    .flex_col()
                    .gap(Theme::space(2))
                    .children(form::with_dividers(rows, &t))
            }
        };
        section(&t, "Signed-in devices").child(body)
    }
}

impl SettingsPanel {
    /// Shown to instance admins only.
    fn render_invites(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let invites = self.invites.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let joins = match &self.workspace {
            Some((_, name)) => format!(" New invites join {name}."),
            None => String::new(),
        };
        let list =
            match invites {
                Remote::Loading => div().child(loading("Loading…", &t)),
                Remote::Failed(e) => {
                    div().child(load_failed(
                        e.clone(),
                        retry_button("invites-retry", &t).on_click(cx.listener(
                            |this, _, _, cx| this.retry_if_failed(SettingsTab::Invites, cx),
                        )),
                        &t,
                    ))
                }
                Remote::Loaded(list) if list.is_empty() => {
                    div().text_color(c.muted).child("No open invites.")
                }
                Remote::Loaded(list) => div().flex().flex_col().gap(Theme::space(2)).children(
                    list.iter().enumerate().map(|(i, inv)| {
                        let invite = inv.clone();
                        let place = inv.workspace_name.clone().unwrap_or("No workspace".into());
                        let detail = format!(
                            "{}/{} used · expires {}",
                            inv.uses,
                            inv.max_uses,
                            self.local_time(inv.expires_at.unix_timestamp())
                        );
                        let revoke = format!("Revoke the invite to {place}, {detail}");
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(Theme::space(3))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().font_weight(FontWeight::MEDIUM).child(place))
                                    .child(
                                        div()
                                            .text_size(px(t.size.caption))
                                            .text_color(c.muted)
                                            .child(detail),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("revoke-invite", i))
                                    .role(Role::Button)
                                    .aria_label(revoke)
                                    .focusable()
                                    .tab_stop(true)
                                    .text_size(px(t.size.small))
                                    .text_color(c.danger)
                                    .cursor_pointer()
                                    .focus_visible(|s| s.underline())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.ask_to_revoke_invite(&invite, cx)
                                    }))
                                    .child("Revoke"),
                            )
                    }),
                ),
            };
        let result = self.invite_result.clone().map(|r| outcome(r, &t));
        // The page's title already says "Invites": no section heading under it.
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(3))
                .child(note(
                    format!(
                        "People can only join with an invite link. A link you make here is for 1 \
                         person who is new to YAPP: they make their account with it, within {} \
                         days.{joins}",
                        INVITE_HOURS / 24
                    ),
                    &t,
                ))
                .child(
                    div().flex().child(
                        button::primary_button("create-invite", "Copy a new invite link", true, &t)
                            .focusable()
                            .on_click(cx.listener(|this, _, _, cx| this.create_invite(cx))),
                    ),
                )
                .children(result)
                .child(list),
        )
    }
}

/// A group of choices on a page, in a quiet card instead of a wall of rows.
pub(crate) fn choice_card(t: &Theme) -> gpui::Div {
    let c = t.colors;
    div()
        .flex()
        .flex_col()
        .gap(Theme::space(2))
        .p(Theme::space(3))
        .rounded(px(t.radius.lg))
        .border_1()
        .border_color(c.line)
        .bg(c.panel)
}

/// The live preview on top of a page that changes how something looks or sounds:
/// `label` names it for a screen reader.
pub(crate) fn preview_frame(
    id: &'static str,
    label: impl Into<SharedString>,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(label.into())
        .flex()
        .flex_col()
        .gap(Theme::space(3))
        .p(Theme::space(4))
        .rounded(px(t.radius.xl))
        .border_1()
        .border_color(c.line)
        .bg(c.sidebar)
        .child(section_label("Preview", t))
}

/// A titled card of settings ([`choice_card`]): `title` as its small heading, and as its
/// name for a screen reader.
pub(crate) fn section(t: &Theme, title: &'static str) -> gpui::Stateful<gpui::Div> {
    choice_card(t)
        .id(title)
        .role(Role::Group)
        .aria_label(title)
        .gap(Theme::space(3))
        .child(section_label(title, t))
        .findable(title)
}

/// A quiet line under a control saying what it does or what to know about it.
#[track_caller]
pub(crate) fn helper_text(text: impl Into<SharedString>, t: &Theme) -> gpui::Stateful<gpui::Div> {
    note(text, t).text_size(px(t.size.small))
}

/// The same, only drawn: inside something whose own name says it already.
pub(crate) fn drawn_helper_text(text: impl Into<SharedString>, t: &Theme) -> gpui::Div {
    div()
        .text_size(px(t.size.small))
        .text_color(t.colors.muted)
        .child(text.into())
}

fn session_title(s: &SessionDto) -> String {
    s.label.clone().unwrap_or_else(|| "Unknown device".into())
}

impl Focusable for SettingsPanel {
    /// The dialog itself, on every page: Tab goes on from there (#118).
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.frame.focus.clone()
    }
}

impl SettingsPanel {
    fn render_password(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = self.theme;
        let button: SharedString = if self.changing {
            "Changing…".into()
        } else {
            "Change password".into()
        };
        let result = self.password_result.clone().map(|r| outcome(r, &t));
        section(&t, "Change password")
            .child(form::field(
                "Current password",
                &self.current,
                &t,
                window,
                cx,
            ))
            .child(form::field("New password", &self.new, &t, window, cx))
            .child(form::field(
                "Repeat new password",
                &self.confirm,
                &t,
                window,
                cx,
            ))
            .children(self.passkeys.read(cx).keep_list(cx))
            .children(result)
            .child(
                div().flex().child(
                    button::primary_button("change-password", button, !self.changing, &t)
                        .focusable()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.change_password(window, cx)),
                        ),
                ),
            )
    }

    /// The button on the Video page.
    #[cfg(test)]
    pub(crate) fn open_your_camera(&mut self, cx: &mut Context<Self>) {
        self.video.update(cx, |_, cx| cx.emit(video::OpenCamera));
    }

    fn show_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if tab == self.frame.tab {
            return;
        }
        if self.frame.tab == SettingsTab::Voice {
            self.voice.closed();
        }
        // Another page's keys are its own.
        self.stop_picking_capture_keys(cx);
        self.licences.left();
        // Leaving AI tools forgets a token on screen and what was typed.
        if let (SettingsTab::AiTools, Some(page)) = (self.frame.tab, &self.ai_tools) {
            page.update(cx, |p, cx| p.left(cx));
        }
        // Leaving Developer forgets any secret it had on screen.
        if let (SettingsTab::Developer, Some(developer)) = (self.frame.tab, &self.developer) {
            developer.update(cx, |d, cx| d.left(cx));
        }
        self.frame.turn_to(tab);
        if tab == SettingsTab::Voice {
            self.voice_page_opened(cx);
        }
        if tab == SettingsTab::Privacy {
            self.privacy.reload();
        }
        if let (SettingsTab::Developer, Some(developer)) = (tab, &self.developer) {
            developer.update(cx, |d, cx| d.reload(cx));
        }
        if let (SettingsTab::AiTools, Some(page)) = (tab, &self.ai_tools) {
            page.update(cx, |p, cx| p.reload(cx));
        }
        // Coming back to a page that couldn't load tries again: the server may be back.
        self.retry_if_failed(tab, cx);
        cx.notify();
    }

    /// Load `tab`'s page again if its last load failed (#117), from its Try again or on
    /// opening the tab. A page that is loading or loaded is left alone.
    fn retry_if_failed(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        match tab {
            SettingsTab::Profile => self.profile.update(cx, |p, cx| p.retry_if_failed(cx)),
            SettingsTab::Devices => {
                if self.sessions.retry() {
                    self.load_sessions(cx);
                }
            }
            SettingsTab::Blocked => {
                if self.blocked.retry() {
                    self.load_blocked(cx);
                }
            }
            SettingsTab::Invites | SettingsTab::RateLimits => {
                // One request loads both pages: retry both (`|`, not `||`).
                let invites = self.invites.as_mut().is_some_and(Remote::retry);
                let hits = self.rate_limits.as_mut().is_some_and(Remote::retry);
                if invites | hits {
                    self.load_invites_if_admin(cx);
                }
            }
            SettingsTab::Account
            | SettingsTab::Developer
            | SettingsTab::Appearance
            | SettingsTab::Messages
            | SettingsTab::Voice
            | SettingsTab::Video
            | SettingsTab::Sharing
            | SettingsTab::Sounds
            | SettingsTab::Notifications
            | SettingsTab::Privacy
            | SettingsTab::AiTools
            | SettingsTab::About => {}
        }
        cx.notify();
    }

    /// Who you are and Sign out, under the menu.
    fn render_foot(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px(Theme::space(2))
                    .pb(Theme::space(1))
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .truncate()
                    .child(format!("@{}", self.client.user().username)),
            )
            .child(
                div()
                    .id("settings-sign-out")
                    .role(Role::Button)
                    .aria_label("Sign out")
                    .focusable()
                    .tab_stop(true)
                    .px(Theme::space(2))
                    .py(px(5.0))
                    .rounded(px(t.radius.sm))
                    .flex()
                    .items_center()
                    .gap(Theme::space(2))
                    .text_color(c.danger)
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hover))
                    .focus_visible(|s| s.bg(c.hover))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::SignOut)))
                    .child(icon(Icon::SignOut, 15.0, c.danger))
                    .child("Sign out"),
            )
            .into_any_element()
    }
}

impl Paged for SettingsPanel {
    type Tab = SettingsTab;
    const NAME: &'static str = "settings";
    const FIND: &'static str = "Find a setting";
    const NONE_FOUND: &'static str = "No setting by that name.";

    fn frame(&self) -> &Frame<SettingsTab> {
        &self.frame
    }

    fn frame_mut(&mut self) -> &mut Frame<SettingsTab> {
        &mut self.frame
    }

    fn theme(&self) -> Theme {
        self.theme
    }

    fn menu(&self, cx: &App) -> Vec<TabGroup<SettingsTab>> {
        let ai_tools = self.ai_tools.as_ref().is_some_and(|p| p.read(cx).offered());
        SettingsTab::groups(
            self.invites.is_some(),
            ai_tools,
            self.developer.is_some(),
            crate::camera::camera_shown(),
        )
    }

    fn is_there(&self, tab: SettingsTab, name: &str, cx: &App) -> bool {
        find::offered(&self.client, tab, name, cx)
    }

    fn call(&self) -> Option<AnyView> {
        self.call.clone()
    }

    fn select_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.show_tab(tab, cx);
    }

    fn dismiss(cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Dismiss);
    }

    fn search(&self) -> Option<&Entity<TextInput>> {
        self.licences.search()
    }

    fn inner_page(&self, cx: &App) -> Option<SharedString> {
        if let Some((name, _)) = self.licences.names(cx) {
            return Some(name);
        }
        let developer = self.developer.as_ref();
        let developer = developer.filter(|_| self.frame.tab == SettingsTab::Developer);
        developer?.read(cx).inner_page()
    }

    fn around_inner_page(&self, cx: &App) -> Option<SharedString> {
        self.licences.names(cx)?.1
    }

    fn leave_inner_page(&mut self, cx: &mut Context<Self>) {
        if self.licences.page().is_some() {
            self.licences.go_back(cx);
        } else if let Some(developer) = &self.developer {
            developer.update(cx, |page, cx| page.go_back(cx));
        }
    }

    fn has_uncopied(&self, cx: &App) -> bool {
        (self.developer.as_ref()).is_some_and(|page| page.read(cx).has_uncopied())
    }

    fn forget_uncopied(&mut self, cx: &mut Context<Self>) {
        if let Some(developer) = &self.developer {
            developer.update(cx, |page, cx| page.forget_handover(cx));
        }
    }

    fn ask(confirmation: Confirmation, cx: &mut Context<Self>) {
        cx.emit(SettingsEvent::Confirm(confirmation));
    }

    fn unfold(&mut self, found: find::Found, _: &mut Context<Self>) {
        if found.name == find::SENSITIVITY {
            self.voice.show_advanced();
        }
    }

    fn more_of(&self, tab: SettingsTab) -> Option<&'static str> {
        let no_codes = tab == SettingsTab::Account && self.recovery.needs_codes();
        no_codes.then_some("No saved recovery codes")
    }

    fn beside(&self, tab: SettingsTab, cx: &App) -> Option<AnyElement> {
        match tab {
            // A quiet reminder: the account has no saved recovery codes.
            SettingsTab::Account if self.recovery.needs_codes() => Some(
                div()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(self.theme.colors.accent)
                    .into_any_element(),
            ),
            SettingsTab::About if crate::updates::dot(cx) => {
                Some(crate::updates::quiet_dot(&self.theme).into_any_element())
            }
            _ => None,
        }
    }
}

impl SettingsPanel {
    /// Have `call` at the foot of the list.
    pub(crate) fn with_call(mut self, call: AnyView) -> Self {
        self.call = Some(call);
        self
    }

    /// Whether the next key pressed is chosen for something.
    pub(crate) fn waits_for_a_key(&self) -> bool {
        self.waits_for_talk_key() || self.picks_capture_keys()
    }

    /// ⌘S: what the save bar of the page on screen would do.
    fn save_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.frame.tab == SettingsTab::Profile {
            self.profile
                .update(cx, |profile, cx| profile.save_by_key(window, cx));
        }
    }
}

impl Render for SettingsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settle_blocked(window, cx);
        self.licences.hand_keys(window, cx);
        let footer = match self.frame.tab {
            SettingsTab::Profile => self.profile.update(cx, |profile, cx| profile.save_bar(cx)),
            _ => None,
        };
        let content: AnyElement = match self.frame.tab {
            SettingsTab::Profile => self.profile.clone().into_any_element(),
            SettingsTab::Account => div()
                .flex()
                .flex_col()
                .gap(Theme::space(4))
                .child(self.render_password(window, cx))
                .children(self.render_two_factor(window, cx))
                .children(
                    find::available(&self.client, SettingsTab::Account, "Passkeys")
                        .then(|| self.passkeys.clone()),
                )
                .children(
                    find::available(&self.client, SettingsTab::Account, still_sign_in::NAME)
                        .then(|| self.still_sign_in.clone()),
                )
                .child(self.render_recovery(window, cx))
                .child(self.render_your_data(window, cx))
                .child(self.render_delete_account(window, cx))
                .into_any_element(),
            SettingsTab::Devices => self.render_sessions(cx).into_any_element(),
            SettingsTab::Blocked => self.render_blocked(window, cx).into_any_element(),
            SettingsTab::Appearance => self.render_appearance(cx).into_any_element(),
            SettingsTab::Messages => self.render_messages(cx).into_any_element(),
            SettingsTab::Voice => self.render_voice(cx).into_any_element(),
            SettingsTab::Video => self.video.clone().into_any_element(),
            SettingsTab::Sharing => div()
                .flex()
                .flex_col()
                .gap(Theme::space(4))
                .child(self.render_sharing(cx))
                .children(self.render_quick_capture(cx))
                .into_any_element(),
            SettingsTab::Sounds => self.render_sounds(cx).into_any_element(),
            SettingsTab::Notifications => self.render_notifications(cx).into_any_element(),
            SettingsTab::Privacy => self.render_privacy(cx).into_any_element(),
            SettingsTab::RateLimits => self.render_rate_limits(cx).into_any_element(),
            SettingsTab::About => match self.licences.page() {
                Some(page) => page.clone().into_any_element(),
                None => self.render_about(cx).into_any_element(),
            },
            SettingsTab::Developer => match &self.developer {
                Some(developer) => developer.clone().into_any_element(),
                None => div().into_any_element(),
            },
            SettingsTab::AiTools => match &self.ai_tools {
                Some(page) => page.clone().into_any_element(),
                None => div().into_any_element(),
            },
            SettingsTab::Invites => match self.render_invites(cx) {
                Some(invites) => invites.into_any_element(),
                None => div().into_any_element(),
            },
        };
        let shown = Shown {
            name: "Settings".into(),
            heading: None,
            page: content,
            pinned: None,
            footer: footer.map(IntoElement::into_any_element),
            foot: Some(self.render_foot(cx)),
        };
        paged::window(self, shown, window, cx)
            .on_action(cx.listener(|this, _: &SaveChanges, window, cx| this.save_page(window, cx)))
            .capture_key_down(cx.listener(|this, ev, _, cx| {
                this.capture_talk_key(ev, cx);
                this.pick_capture_keys(ev, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTopmost, _, cx| {
                if !this.stop_picking_capture_keys(cx) {
                    this.escape_talk_key(cx);
                }
            }))
    }
}

/// What to add to "link copied" when `link` names this computer (`127.0.0.1`), which
/// happens when the app runs on the server's machine and the server wasn't told its
/// public address (#91); empty otherwise.
pub(crate) fn local_link_note(link: &str) -> &'static str {
    let local = yapp_protocol::invite::parse(link)
        .and_then(|l| l.server)
        .is_some_and(|s| yapp_protocol::invite::is_loopback(&s));
    if local {
        " It names this computer, so others can only use the code at the end. To fix the \
         link, start the server with --public-origin set to the address others use."
    } else {
        ""
    }
}

#[cfg(test)]
mod save_bar_tests;
#[cfg(test)]
mod walk_tests;

#[cfg(test)]
pub(crate) use tests::show_a_secret;

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{MouseButton, TestAppContext, VisualTestContext, size};

    use yapp_protocol::http::ProfileDto;

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::ClosesWindow;

    pub(super) const ALL_TABS: [SettingsTab; 17] = [
        SettingsTab::Profile,
        SettingsTab::Account,
        SettingsTab::Devices,
        SettingsTab::Blocked,
        SettingsTab::AiTools,
        SettingsTab::Developer,
        SettingsTab::Appearance,
        SettingsTab::Messages,
        SettingsTab::Voice,
        SettingsTab::Video,
        SettingsTab::Sharing,
        SettingsTab::Sounds,
        SettingsTab::Notifications,
        SettingsTab::Privacy,
        SettingsTab::Invites,
        SettingsTab::RateLimits,
        SettingsTab::About,
    ];

    #[test]
    fn every_tab_says_what_it_is_for_in_one_line() {
        for tab in ALL_TABS {
            let line = tab.description();
            assert!(line.ends_with('.'), "{tab:?}: {line}");
            assert!(!line.contains('\n'), "{tab:?}");
            assert!(
                line.len() <= 80,
                "{tab:?}: one short line, not {}",
                line.len()
            );
        }
    }

    /// The runtime of [`panel`], and what closes its window before that goes.
    pub(super) struct Runs {
        _closes: ClosesWindow,
        rt: tokio::runtime::Runtime,
    }

    impl std::ops::Deref for Runs {
        type Target = tokio::runtime::Runtime;
        fn deref(&self) -> &Self::Target {
            &self.rt
        }
    }

    /// Settings open at `tab` in a window, with an offline client in a workspace with two
    /// voice rooms, and the runtime its jobs run on (never driven: nothing reaches a server).
    pub(super) fn panel(
        cx: &mut TestAppContext,
        tab: SettingsTab,
    ) -> (
        Entity<SettingsPanel>,
        &mut VisualTestContext,
        Runs,
        ClientHandle,
    ) {
        cx.update(crate::keys::bind_keys);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let client = rt
            .block_on(ClientHandle::open_offline(
                &dir.path().join("c.sqlite3"),
                yapp_domain::UserId::new(),
            ))
            .unwrap();
        let mut home = crate::shell_fixture::workspace(
            "Home",
            yapp_domain::Role::Member,
            &["hangout", "studio"],
        );
        for room in &mut home.channels {
            room.medium = yapp_domain::ChannelMedium::Voice;
        }
        let cache = client.cache_for_tests();
        rt.block_on(cache.upsert_directory(vec![home], Vec::new()))
            .unwrap();
        let (handle, panel_client) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let (view, cx) = cx.add_window_view(move |window, cx| {
            SettingsPanel::new(handle, panel_client, Theme::load(false), None, window, cx)
        });
        cx.update(|_, cx| view.update(cx, |p, cx| p.select_tab(tab, cx)));
        cx.run_until_parked();
        let _closes = ClosesWindow::of(cx);
        (view, cx, Runs { _closes, rt }, client)
    }

    /// What each page is for, and what its settings do, isn't only drawn: and a sentence a
    /// control says already isn't there a second time.
    #[gpui::test]
    fn a_screen_reader_finds_what_a_page_explains_once(cx: &mut TestAppContext) {
        for tab in ALL_TABS {
            let (_view, cx, _rt, _client) = panel(cx, tab);
            let tree = a11y_tree::tree(cx);
            assert!(tree.has("Note", tab.description()), "{tab:?}");
            assert_eq!(tree.notes_said_twice(), Vec::<&str>::new(), "{tab:?}");
        }
    }

    /// And what a page says once it knows more: that there's nothing, or what to do.
    #[gpui::test]
    fn and_what_it_says_where_there_is_nothing(cx: &mut TestAppContext) {
        type Filled = fn(&mut SettingsPanel);
        let pages: [(SettingsTab, Filled, &[&str]); 4] = [
            (
                SettingsTab::Blocked,
                |p| p.blocked = Remote::Loaded(Vec::new()),
                &[
                    "You haven't blocked anyone.",
                    "People you block can't message you one-to-one, and their messages in \
                     channels stay collapsed. In voice they're muted for you, but they can still \
                     hear you. They aren't told.",
                ],
            ),
            (
                SettingsTab::RateLimits,
                |p| p.rate_limits = Some(Remote::Loaded(Vec::new())),
                &[
                    "No one has hit a limit since the server started.",
                    "Who was slowed down lately, newest first. Kept in memory until the server \
                     restarts.",
                ],
            ),
            (
                SettingsTab::Invites,
                |p| p.invites = Some(Remote::Loaded(Vec::new())),
                &[
                    "People can only join with an invite link. A link you make here is for 1 \
                     person who is new to YAPP: they make their account with it, within 7 days.",
                ],
            ),
            (
                SettingsTab::Account,
                |p| p.recovery.pretend_left(Remote::Loaded(Some(0))),
                &["None left. Make new ones so you can set a new password if you forget it."],
            ),
        ];
        for (tab, fill, says) in pages {
            let (view, cx, _rt, _client) = panel(cx, tab);
            view.update(cx, |p, cx| {
                fill(p);
                p.select_tab(tab, cx);
                cx.notify();
            });
            let tree = a11y_tree::tree(cx);
            tree.explains(says);
            assert_eq!(tree.notes_said_twice(), Vec::<&str>::new(), "{tab:?}");
            // The dot beside Account, read after the tab's name.
            let dot = "No saved recovery codes";
            let account = tree.with_role("Tab").into_iter();
            let mut account = account.filter(|n| n.label.as_deref() == Some("Account"));
            let says = account.next().and_then(|n| n.description.as_deref());
            let there = tab == SettingsTab::Account;
            assert_eq!(says, there.then_some(dot), "{tab:?}");
            assert_eq!(tree.times_said(dot), usize::from(there));
        }
    }

    /// And what it only says once the server has all there is, and a microphone is there.
    #[gpui::test]
    fn and_what_it_says_with_everything_on(cx: &mut TestAppContext) {
        let pages: [(SettingsTab, &[&str]); 3] = [
            (
                SettingsTab::Account,
                &[
                    "Off. With it on, signing in also asks for a code from an authenticator app on \
                     your phone, so a stolen password alone isn't enough.",
                    "Sign in with Touch ID, Windows Hello or a security key, without your password \
                     or a code. You can still use your password.",
                ],
            ),
            (
                SettingsTab::Voice,
                &[
                    "The meter listens to your microphone while this page is open, so your system \
                     may show it in use.",
                    "Hear yourself live, as others will, through your noise suppression.",
                ],
            ),
            (SettingsTab::Notifications, &[notifications::system_note()]),
        ];
        for (tab, says) in pages {
            let (view, cx, rt, client) = panel(cx, tab);
            everything_on(&view, cx, &rt, &client);
            let tree = a11y_tree::tree(cx);
            tree.explains(says);
            assert_eq!(tree.notes_said_twice(), Vec::<&str>::new(), "{tab:?}");
        }
    }

    #[gpui::test]
    fn who_hit_a_limit_is_read_with_when(cx: &mut TestAppContext) {
        use yapp_protocol::http::{RateLimitHitDto, RateLimitKind};
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::RateLimits);
        let at = time::macros::datetime!(2026-12-18 12:00 UTC);
        let hit = RateLimitHitDto {
            user: crate::shell_fixture::person("Mira"),
            limit: RateLimitKind::Uploads,
            count: 3,
            first_at: at,
            last_at: at,
        };
        let when = view.update(cx, |p, cx| {
            p.rate_limits = Some(Remote::Loaded(vec![hit]));
            cx.notify();
            p.local_time(at.unix_timestamp())
        });
        let says = format!("Mira hit the upload limit 3 times, {when}");
        a11y_tree::tree(cx).explains(&[&says]);
    }

    #[gpui::test]
    fn when_a_limit_was_hit_is_in_sight_in_the_smallest_window(cx: &mut TestAppContext) {
        use yapp_protocol::http::{RateLimitHitDto, RateLimitKind};
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::RateLimits);
        cx.simulate_resize(gpui::size(px(crate::NARROWEST_WINDOW), px(400.0)));
        let at = time::macros::datetime!(2026-12-18 12:00 UTC);
        let hit = RateLimitHitDto {
            user: crate::shell_fixture::person("Maximiliana Featherstonehaugh"),
            limit: RateLimitKind::NewConversations,
            count: 30,
            first_at: at,
            last_at: at,
        };
        view.update(cx, |p, cx| {
            p.rate_limits = Some(Remote::Loaded(vec![hit]));
            cx.notify();
        });
        cx.run_until_parked();
        let when = cx.debug_bounds("rate-limit-when").expect("drawn");
        let page = view.read_with(cx, |p, _| p.frame.scroll.bounds());
        assert!(when.right() <= page.right(), "{when:?} in {page:?}");
    }

    /// Once there were five letters in a line of it, beside who it's about.
    #[gpui::test]
    fn what_happens_to_whom_can_be_read_in_the_smallest_window(cx: &mut TestAppContext) {
        use yapp_domain::DmFrom;
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Privacy);
        cx.simulate_resize(gpui::size(px(crate::NARROWEST_WINDOW), px(400.0)));
        privacy_choosing(&view, cx, DmFrom::Requests);
        let what = cx.debug_bounds("preview-what").expect("drawn");
        assert!(what.size.width >= px(120.0), "{what:?}");
    }

    #[gpui::test]
    fn why_it_isnt_known_how_many_codes_are_left_is_said_at_once(cx: &mut TestAppContext) {
        const WHY: &str = "Can't reach the server.";
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Account);
        view.update(cx, |p, cx| {
            p.recovery.pretend_left(Remote::Failed(WHY.into()));
            cx.notify();
        });
        let tree = a11y_tree::tree(cx);
        assert!(
            tree.said().contains(&("Assertive", WHY)),
            "{:?}",
            tree.said()
        );
        assert_eq!(tree.times_said(WHY), 1);
    }

    fn has_label(cx: &mut VisualTestContext, label: &str) -> bool {
        let tree = a11y_tree::tree(cx);
        tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
    }

    fn redraw(view: &Entity<SettingsPanel>, cx: &mut VisualTestContext) {
        cx.update(|_, cx| view.update(cx, |_, cx| cx.notify()));
        cx.run_until_parked();
    }

    /// Each by itself, off and on again.
    #[gpui::test]
    fn how_workspaces_look_can_be_turned_off(cx: &mut TestAppContext) {
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Appearance);
        let hidden = || {
            let shown = client.looks_shown();
            (shown.hides_banners, shown.hides_colours)
        };
        assert_eq!(hidden(), (false, false));
        for (label, then) in [
            (appearance::SHOW_BANNERS, (true, false)),
            (appearance::SHOW_COLOURS, (true, true)),
            (appearance::SHOW_BANNERS, (false, true)),
            (appearance::SHOW_COLOURS, (false, false)),
        ] {
            cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
            let is_on = |cx: &mut VisualTestContext| {
                let tree = a11y_tree::tree(cx);
                let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
                on.and_then(|n| n.label.as_deref())
                    .is_some_and(|said| said.starts_with(label))
            };
            for _ in 0..80 {
                cx.update(|window, cx| window.focus_next(cx));
                if is_on(cx) {
                    break;
                }
            }
            assert!(is_on(cx), "Tab never reached {label}");
            crate::reach_tests::press(cx, "enter");
            cx.run_until_parked();
            assert_eq!(hidden(), then, "{label}");
        }
    }

    #[gpui::test]
    fn appearance_shows_a_preview_and_its_themes_as_tiles(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Appearance);
        let tree = a11y_tree::tree(cx);
        tree.labelled("Preview of messages");
        assert_eq!(tree.labelled("Theme").role, "RadioGroup");
        for theme in ["System", "Light", "Dark"] {
            let tile = tree.labelled(theme);
            assert_eq!(tile.role, "RadioButton", "{theme}");
            assert!(tile.accepts("Click"), "{theme}");
        }
    }

    #[gpui::test]
    fn the_sample_message_follows_undo_send(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Messages);
        assert!(
            has_label(cx, "Sample message: Sending in 5 s · Undo"),
            "5 seconds by default"
        );
        rt.block_on(client.set_undo_send(yapp_client_core::UndoSend::Off))
            .unwrap();
        redraw(&view, cx);
        assert!(has_label(cx, "Sample message: Sent at once"));
    }

    #[gpui::test]
    fn short_emoji_are_turned_off_and_on(cx: &mut TestAppContext) {
        let (_view, cx, rt, client) = panel(cx, SettingsTab::Messages);
        assert!(client.short_emoji(), "on at first");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        for on in [false, true] {
            let at = cx.debug_bounds("short-emoji").unwrap().center();
            cx.simulate_click(at, Default::default());
            let done =
                crate::form::testing::run_jobs_until(&rt, cx, |_| client.short_emoji() == on);
            assert!(done, "{on}");
        }
    }

    #[gpui::test]
    fn the_sample_notification_follows_its_options(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Notifications);
        let shown =
            "Sample notification: Mira in #general (Friends), Are you around for a quick call?";
        assert!(has_label(cx, shown));
        let prefs = client.notification_prefs();
        rt.block_on(
            client.set_notification_prefs(yapp_client_core::NotificationPrefs {
                previews: false,
                ..prefs
            }),
        )
        .unwrap();
        redraw(&view, cx);
        assert!(has_label(
            cx,
            "Sample notification: Mira in #general (Friends), New message"
        ));
        rt.block_on(
            client
                .set_notification_prefs(yapp_client_core::NotificationPrefs { on: false, ..prefs }),
        )
        .unwrap();
        redraw(&view, cx);
        assert!(has_label(cx, "Sample notification: Notifications are off"));
    }

    #[gpui::test]
    fn when_new_messages_are_said_is_chosen_and_kept_beside_the_rest(cx: &mut TestAppContext) {
        use yapp_client_core::{NotificationPrefs, SayMessages};
        let (view, cx, rt, client) = panel(cx, SettingsTab::Notifications);
        let chosen = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let mut strips = tree.with_role("RadioGroup").into_iter();
            let strip = strips.find(|n| n.label.as_deref() == Some(find::SAY_MESSAGES));
            let choices = tree.children_of(strip.expect("the choice"));
            let on = choices
                .into_iter()
                .filter(|n| n.toggled.as_deref() == Some("True"));
            on.filter_map(|n| n.label.clone()).collect::<Vec<_>>()
        };
        assert_eq!(chosen(cx), ["Not in a call"], "until you choose");
        let before = NotificationPrefs {
            previews: false,
            ..client.notification_prefs()
        };
        rt.block_on(client.set_notification_prefs(before)).unwrap();
        for (press, label, say_messages) in [
            ("say-messages-Never", "Never", SayMessages::Never),
            ("say-messages-Always", "Always", SayMessages::Always),
        ] {
            crate::form::testing::press(cx, press);
            let now = NotificationPrefs {
                say_messages,
                ..before
            };
            let kept = crate::form::testing::run_jobs_until(&rt, cx, |_| {
                client.notification_prefs() == now
            });
            assert!(kept, "{label}");
            redraw(&view, cx);
            assert_eq!(chosen(cx), [label]);
        }
    }

    #[gpui::test]
    fn yapp_staying_by_the_clock_is_turned_off_and_on_where_it_can(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Notifications);
        let row = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let labels = tree.nodes.iter().filter_map(|n| n.label.clone());
            labels.into_iter().find(|l| l.starts_with(find::STAYS))
        };
        assert_eq!(row(cx), None, "nothing to choose where it can't");
        cx.update(|_, cx| crate::staying::tests::pretend(cx));
        redraw(&view, cx);
        assert!(row(cx).is_some());
        for on in [false, true] {
            view.update(cx, |panel, cx| panel.choose_to_stay(on, cx));
            let kept =
                crate::form::testing::run_jobs_until(&rt, cx, |_| client.stay_prefs().on == on);
            assert!(kept, "{on}");
        }
    }

    #[gpui::test]
    fn starting_with_windows_is_off_until_chosen_and_stays_off_if_windows_says_so(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Notifications);
        let row = |cx: &mut VisualTestContext| {
            let tree = a11y_tree::tree(cx);
            let mut nodes = tree.nodes.iter();
            let node = nodes.find(|n| {
                n.label
                    .as_ref()
                    .is_some_and(|l| l.starts_with(find::STARTS))
            })?;
            Some((node.label.clone()?, node.toggled.as_deref() == Some("True")))
        };
        let choose = |on, view: &Entity<SettingsPanel>, cx: &mut VisualTestContext| {
            view.update(cx, |panel, cx| panel.choose_to_start(on, cx));
            redraw(view, cx);
        };
        assert_eq!(row(cx), None, "nothing to choose where it can't");
        let list = cx.update(|_, cx| crate::startup::tests::pretend(cx));
        redraw(&view, cx);
        assert_eq!(row(cx).map(|r| r.1), Some(false));
        choose(true, &view, cx);
        assert!(list.on.get());
        assert_eq!(row(cx).map(|r| r.1), Some(true));

        list.off_in_windows.set(true);
        cx.update(|_, cx| crate::startup::look(cx));
        redraw(&view, cx);
        let (says, on) = row(cx).expect("still there");
        assert!(
            says.contains("You turned this off in Windows") && !on,
            "{says}"
        );

        list.off_in_windows.set(false);
        list.refuses.set(true);
        cx.update(|_, cx| crate::startup::look(cx));
        redraw(&view, cx);
        choose(true, &view, cx);
        assert!(has_label(
            cx,
            "Couldn't change what starts with Windows: no"
        ));
    }

    #[gpui::test]
    fn a_headset_dulled_by_its_microphone_is_explained_with_a_way_out(cx: &mut TestAppContext) {
        use yapp_client_core::call::{
            AudioDevice, AudioDeviceId, AudioDeviceLists, DeviceConnection, PlaysOn,
        };
        let device = |id: &str, name: &str, connection, is_default| AudioDevice {
            id: AudioDeviceId::new(id),
            name: name.into(),
            is_default,
            connection,
            plays_on: PlaysOn::NotKnown,
        };
        let (view, cx, rt, client) = panel(cx, SettingsTab::Voice);
        let note = "Headset plays in mono and sounds duller while its own microphone is in use.";
        assert!(!has_label(cx, note), "no headset, nothing to say");

        let bluetooth = DeviceConnection::Bluetooth;
        client.pretend_audio_devices(AudioDeviceLists {
            inputs: vec![
                device("1", "Laptop Microphone", DeviceConnection::BuiltIn, false),
                device("2", "Headset", bluetooth, true),
            ],
            outputs: vec![device("3", "Headset", bluetooth, true)],
        });
        redraw(&view, cx);
        assert!(has_label(cx, note));
        let button = a11y_tree::tree(cx);
        let button = button.labelled("Use Laptop Microphone");
        assert_eq!(button.role, "Button");

        click_at(cx, "voice-computer-microphone");
        rt.block_on(async {
            while client.audio_devices().input.chosen.is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        });
        redraw(&view, cx);
        assert!(!has_label(cx, note), "the headset only plays now");
        assert!(!has_label(cx, "Use Laptop Microphone"));
    }

    /// Whether the page has a card named `title`, as a screen reader finds it.
    fn has_card(cx: &mut VisualTestContext, title: &str) -> bool {
        let tree = a11y_tree::tree(cx);
        tree.nodes
            .iter()
            .any(|n| n.role == "Group" && n.label.as_deref() == Some(title))
    }

    #[gpui::test]
    fn account_comes_in_named_cards(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Account);
        for card in [
            "Change password",
            "Recovery codes",
            "Your data",
            "Delete account",
        ] {
            assert!(has_card(cx, card), "{card}");
        }
        assert!(has_label(
            cx,
            "Also delete my messages: Otherwise they stay, shown as from \u{201c}Deleted account\u{201d}."
        ));
    }

    #[gpui::test]
    fn deleting_your_messages_says_that_docs_stay(cx: &mut TestAppContext) {
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Account);
        client.pretend_docs(true);
        redraw(&view, cx);
        assert!(has_label(
            cx,
            "Also delete my messages: Otherwise they stay, shown as from \u{201c}Deleted account\u{201d}. \
             Pages and comments in Docs stay either way."
        ));
    }

    #[gpui::test]
    fn deleting_your_messages_says_that_comments_go_too_where_they_do(cx: &mut TestAppContext) {
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Account);
        client.pretend_docs(true);
        client.pretend_comments_can_go(true);
        redraw(&view, cx);
        assert!(has_label(
            cx,
            "Also delete my messages and comments: Otherwise they stay, shown as from \
             \u{201c}Deleted account\u{201d}. Pages in Docs stay either way."
        ));
    }

    #[gpui::test]
    fn devices_are_listed_in_a_card(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Devices);
        assert!(has_card(cx, "Signed-in devices"));
    }

    #[gpui::test]
    fn privacy_keeps_crash_reports_in_a_card(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Privacy);
        assert!(has_card(cx, "Crash reports"));
    }

    #[gpui::test]
    fn who_can_message_me_hides_on_a_server_without_requests(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Privacy);
        assert!(!has_label(cx, "Who can message me"));
    }

    /// Privacy with "Who can message me" as loaded from a server: `from`.
    fn privacy_choosing(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
        from: yapp_domain::DmFrom,
    ) {
        cx.update(|_, cx| {
            view.update(cx, |p, cx| {
                p.client.pretend_server_has(false, true);
                p.privacy.dm_from = Some(Remote::Loaded(from));
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    fn dm_from_shown(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
    ) -> Option<yapp_domain::DmFrom> {
        cx.update(|_, cx| match view.read(cx).privacy.dm_from {
            Some(Remote::Loaded(from)) => Some(from),
            _ => None,
        })
    }

    fn click_at(cx: &mut VisualTestContext, selector: &'static str) {
        let at = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} drawn"));
        cx.simulate_click(at.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn who_can_message_me_offers_three_choices_and_picks_one(cx: &mut TestAppContext) {
        use yapp_domain::DmFrom;
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Privacy);
        privacy_choosing(&view, cx, DmFrom::Workspaces);
        let tree = a11y_tree::tree(cx);
        assert!(has_card(cx, "Who can message me"));
        let group = tree
            .with_role("RadioGroup")
            .into_iter()
            .find(|n| n.label.as_deref() == Some("Who can message me"))
            .expect("the choice");
        let options: Vec<_> = tree
            .children_of(group)
            .iter()
            .filter_map(|n| n.label.clone())
            .collect();
        assert_eq!(
            options,
            [
                "Anyone in my workspaces",
                "Ask me first",
                "Only people I already talk to"
            ]
        );
        // The runtime isn't driven: the pick shows at once while it's being saved.
        click_at(cx, "dm-from-requests");
        assert_eq!(dm_from_shown(&view, cx), Some(DmFrom::Requests));
    }

    /// Privacy as on a server with friends: who can send you requests loaded as
    /// `requests`, and who can message you as `dm`.
    fn privacy_with_friends(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
        requests: yapp_domain::FriendRequestsFrom,
        dm: yapp_domain::DmFrom,
    ) {
        cx.update(|_, cx| {
            view.update(cx, |p, cx| {
                p.client.pretend_server_has(true, true);
                p.privacy.requests_from = Some(Remote::Loaded(requests));
                p.privacy.dm_from = Some(Remote::Loaded(dm));
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    /// Whatever a page only has once something else is there, there: your profile, friends
    /// and two-step sign-in on the server, and a microphone and speakers.
    pub(super) fn everything_on(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
        rt: &tokio::runtime::Runtime,
        client: &ClientHandle,
    ) {
        server_has(view, cx, rt, client, find::tests::Has::ALL);
    }

    /// Quick capture is there, taking made-up pictures. Returns the keys it registers.
    fn pretend_capture(
        client: &ClientHandle,
        rt: &tokio::runtime::Runtime,
        cx: &mut App,
    ) -> yapp_global_keys::FakeKeys {
        use yapp_media_livekit::capture::still::TestStills;

        let keys = yapp_global_keys::FakeKeys::default();
        let ports = crate::quick_capture::Ports {
            stills: std::sync::Arc::new(TestStills::default()),
            keys: Some(std::rc::Rc::new(keys.clone())),
            float: |_| None,
            cover: |_| None,
        };
        crate::quick_capture::install(ports, cx);
        crate::quick_capture::begin(client.clone(), crate::job::Jobs::on(rt.handle()), cx).unwrap();
        keys
    }

    /// The first voice room has a bell on it, or not.
    fn pretend_room_bell(client: &ClientHandle, on: bool) {
        let room = client.workspaces().unwrap()[0].channels[0].id;
        client.set_room_bell(room, on).unwrap();
    }

    /// Your profile loaded, and what `has` says on the server and this computer.
    pub(super) fn server_has(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
        rt: &tokio::runtime::Runtime,
        client: &ClientHandle,
        has: find::tests::Has,
    ) {
        client.pretend_server_has(has.friends, has.dm_requests);
        client.pretend_server_has_direct_calls(has.direct_calls);
        client.pretend_server_has_asides(has.asides);
        client.pretend_server_has_game_programs(has.game_programs);
        client.pretend_server_has_two_factor(has.two_factor);
        client.pretend_passkeys(has.passkeys, Some(Vec::new()));
        client.pretend_server_has_keys(has.keys);
        client.pretend_server_has_profile_extras(has.profile_extras);
        client.pretend_server_has_soundboard(has.soundboard);
        client.pretend_audio_devices(has.devices());
        pretend_room_bell(client, has.room_bell);
        has.pretend_engine(client, cx);
        cx.update(|_, cx| match has.capture {
            true => drop(pretend_capture(client, rt, cx)),
            false => crate::quick_capture::end(cx),
        });
        let me = ProfileDto::default_for(client.user());
        cx.update(|_, cx| {
            view.update(cx, |p, cx| {
                p.two_factor.pretend_off();
                p.passkeys.update(cx, |p, cx| p.pretend_read(cx));
                p.profile.update(cx, |e, cx| e.pretend_saved(me, cx));
                p.privacy.requests_from = (has.friends)
                    .then_some(Remote::Loaded(yapp_domain::FriendRequestsFrom::Everyone));
                p.privacy.direct = (has.direct_calls)
                    .then_some(Remote::Loaded(yapp_domain::DirectConnections::Talk));
                p.privacy.aside = (has.asides).then_some(Remote::Loaded(true));
                p.privacy.games = (has.game_programs).then_some(Remote::Loaded(Vec::new()));
                p.privacy.dm_from =
                    (has.dm_requests).then_some(Remote::Loaded(yapp_domain::DmFrom::Workspaces));
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    /// The options of the radio group named `name`, in order.
    fn options_of(cx: &mut VisualTestContext, name: &str) -> Vec<String> {
        let tree = a11y_tree::tree(cx);
        let group = tree
            .with_role("RadioGroup")
            .into_iter()
            .find(|n| n.label.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("{name}"));
        tree.children_of(group)
            .iter()
            .filter_map(|n| n.label.clone())
            .collect()
    }

    fn requests_from_shown(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
    ) -> Option<yapp_domain::FriendRequestsFrom> {
        cx.update(|_, cx| match view.read(cx).privacy.requests_from {
            Some(Remote::Loaded(from)) => Some(from),
            _ => None,
        })
    }

    fn pick_requests_from(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
        from: yapp_domain::FriendRequestsFrom,
    ) {
        assert!(
            cx.debug_bounds(super::friend_requests::requests_from_text(from).3)
                .is_some(),
            "its card is drawn"
        );
        cx.update(|_, cx| view.update(cx, |p, cx| p.choose_requests_from(from, cx)));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn friend_settings_hide_on_a_server_without_friends(cx: &mut TestAppContext) {
        use yapp_domain::DmFrom;
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Privacy);
        assert!(!has_label(cx, "Who can send me friend requests"));
        privacy_choosing(&view, cx, DmFrom::Requests);
        let options = options_of(cx, "Who can message me");
        assert!(
            !options.iter().any(|o| o.contains("friends")),
            "{options:?}"
        );
        // The old wording: there are no friends to mention.
        assert!(has_label(
            cx,
            "Someone new in your workspaces: Waits in your Requests until you accept"
        ));
        assert!(!has_label(cx, "A friend: Comes straight in"));
    }

    #[gpui::test]
    fn settings_opened_before_connecting_show_the_cards_once_connected(cx: &mut TestAppContext) {
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Privacy);
        assert!(!has_card(cx, "Who can send me friend requests"));
        assert!(!has_card(cx, "Who can message me"));
        // The first connection says the server has both.
        client.pretend_server_has(true, true);
        cx.update(|_, cx| view.update(cx, |p, cx| p.connected(cx)));
        cx.run_until_parked();
        assert!(has_card(cx, "Who can send me friend requests"));
        assert!(has_card(cx, "Who can message me"));
    }

    #[gpui::test]
    fn who_can_send_me_friend_requests_offers_three_choices_with_a_live_preview(
        cx: &mut TestAppContext,
    ) {
        use yapp_domain::{DmFrom, FriendRequestsFrom};
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Privacy);
        privacy_with_friends(&view, cx, FriendRequestsFrom::Everyone, DmFrom::Workspaces);
        assert!(has_card(cx, "Who can send me friend requests"));
        assert_eq!(
            options_of(cx, "Who can send me friend requests"),
            [
                "Anyone who knows my username",
                "People in my workspaces",
                "Nobody"
            ]
        );
        assert!(has_label(
            cx,
            "Anyone else who knows your username: Their request reaches you, unless you've blocked or declined them"
        ));
        // The runtime isn't driven: the pick shows at once, and the preview follows.
        // (Picked as its card's click does: the card is below the test window's fold.)
        pick_requests_from(&view, cx, FriendRequestsFrom::Workspaces);
        assert_eq!(
            requests_from_shown(&view, cx),
            Some(FriendRequestsFrom::Workspaces)
        );
        assert!(has_label(
            cx,
            "Anyone else who knows your username: Told no request went to that username"
        ));
        assert!(has_label(
            cx,
            "Someone in your workspaces: Their request reaches you, unless you've blocked or declined them"
        ));
    }

    #[gpui::test]
    fn a_friend_requests_choice_goes_through_client_core_and_offline_goes_back(
        cx: &mut TestAppContext,
    ) {
        use yapp_domain::{DmFrom, FriendRequestsFrom};
        let (view, cx, rt, _client) = panel(cx, SettingsTab::Privacy);
        privacy_with_friends(&view, cx, FriendRequestsFrom::Everyone, DmFrom::Workspaces);
        pick_requests_from(&view, cx, FriendRequestsFrom::Nobody);
        assert_eq!(
            requests_from_shown(&view, cx),
            Some(FriendRequestsFrom::Nobody)
        );
        // Client-core can't reach a server: the choice goes back, and says why.
        let refused = crate::form::testing::run_jobs_until(&rt, cx, |cx| {
            cx.update(|_, cx| view.read(cx).privacy.requests_from_error.is_some())
        });
        assert!(refused, "client-core answered");
        assert_eq!(
            requests_from_shown(&view, cx),
            Some(FriendRequestsFrom::Everyone)
        );
        let want = format!("Couldn't save that: {}", crate::friends::OFFLINE);
        let tree = a11y_tree::tree(cx);
        assert_eq!(tree.labelled(&want).role, "Alert");
    }

    /// Privacy where calls can go direct, with `choice` loaded.
    fn privacy_with_direct_calls(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
        choice: yapp_domain::DirectConnections,
    ) {
        cx.update(|_, cx| {
            view.update(cx, |p, cx| {
                p.client.pretend_server_has_direct_calls(true);
                p.privacy.direct = Some(Remote::Loaded(choice));
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    fn direct_shown(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
    ) -> Option<yapp_domain::DirectConnections> {
        cx.update(|_, cx| view.read(cx).privacy.direct.as_ref()?.loaded().copied())
    }

    /// Whatever else the server has: this app doesn't speak it, so nothing is asked of it.
    #[gpui::test]
    fn who_can_connect_to_me_directly_hides_where_calls_cant(cx: &mut TestAppContext) {
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Privacy);
        client.pretend_server_has(true, true);
        cx.update(|_, cx| view.update(cx, |p, cx| p.connected(cx)));
        cx.run_until_parked();
        assert!(!has_label(cx, "Who can connect to me directly"));
        assert!(cx.update(|_, cx| view.read(cx).privacy.direct.is_none()));
        client.pretend_server_has_direct_calls(true);
        cx.update(|_, cx| view.update(cx, |p, cx| p.connected(cx)));
        cx.run_until_parked();
        assert!(has_card(cx, "Who can connect to me directly"));
    }

    #[gpui::test]
    fn who_can_connect_to_me_directly_is_picked_and_offline_goes_back(cx: &mut TestAppContext) {
        use yapp_domain::DirectConnections;
        let (view, cx, rt, _client) = panel(cx, SettingsTab::Privacy);
        privacy_with_direct_calls(&view, cx, DirectConnections::Talk);
        assert_eq!(
            options_of(cx, "Who can connect to me directly"),
            ["Friends and people I talk to", "Friends only", "Never"]
        );
        let friend = "A friend: Straight between your computers, where the network allows it";
        assert!(has_label(cx, friend));
        click_at(cx, "direct-calls-never");
        assert_eq!(direct_shown(&view, cx), Some(DirectConnections::Never));
        assert!(has_label(cx, "A friend: Through the server"));
        let refused = crate::form::testing::run_jobs_until(&rt, cx, |cx| {
            cx.update(|_, cx| view.read(cx).privacy.direct_error.is_some())
        });
        assert!(refused, "client-core answered");
        assert_eq!(direct_shown(&view, cx), Some(DirectConnections::Talk));
    }

    #[gpui::test]
    fn two_quick_choices_that_both_fail_go_back_to_what_the_server_had(cx: &mut TestAppContext) {
        use yapp_domain::{DmFrom, FriendRequestsFrom};
        let (view, cx, rt, _client) = panel(cx, SettingsTab::Privacy);
        privacy_with_friends(&view, cx, FriendRequestsFrom::Everyone, DmFrom::Workspaces);
        // Nobody, then Workspaces before Nobody's answer: neither saves (offline).
        pick_requests_from(&view, cx, FriendRequestsFrom::Nobody);
        pick_requests_from(&view, cx, FriendRequestsFrom::Workspaces);
        cx.update(|_, cx| {
            view.update(cx, |p, cx| {
                p.choose_dm_from(DmFrom::Existing, cx);
                p.choose_dm_from(DmFrom::Requests, cx);
            })
        });
        let settled = crate::form::testing::run_jobs_until(&rt, cx, |cx| {
            cx.update(|_, cx| {
                let p = &view.read(cx).privacy;
                matches!(
                    p.requests_from,
                    Some(Remote::Loaded(FriendRequestsFrom::Everyone))
                ) && matches!(p.dm_from, Some(Remote::Loaded(DmFrom::Workspaces)))
            })
        });
        assert!(
            settled,
            "back to what was loaded, not to the first choice that never saved: {:?} {:?}",
            requests_from_shown(&view, cx),
            dm_from_shown(&view, cx)
        );
    }

    #[gpui::test]
    fn with_friends_who_can_message_me_offers_friends_only_and_shows_what_it_says(
        cx: &mut TestAppContext,
    ) {
        use yapp_domain::{DmFrom, FriendRequestsFrom};
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Privacy);
        privacy_with_friends(&view, cx, FriendRequestsFrom::Everyone, DmFrom::Requests);
        assert_eq!(
            options_of(cx, "Who can message me"),
            [
                "Anyone in my workspaces",
                "Ask me first",
                "Only people I already talk to",
                "Only friends and people I already talk to"
            ]
        );
        assert!(has_label(cx, "A friend: Comes straight in"));
        click_at(cx, "dm-from-friends");
        assert_eq!(dm_from_shown(&view, cx), Some(DmFrom::Friends));
        let me = crate::blocking::shown_name(&client.user()).to_owned();
        assert!(has_label(
            cx,
            &format!(
                "Someone new in your workspaces: Told “{me} only takes messages from friends \
                 and people they already talk to”"
            )
        ));
    }

    #[gpui::test]
    fn a_choice_that_doesnt_save_goes_back_and_says_why(cx: &mut TestAppContext) {
        use yapp_domain::DmFrom;
        let (view, cx, rt, _client) = panel(cx, SettingsTab::Privacy);
        privacy_choosing(&view, cx, DmFrom::Workspaces);
        click_at(cx, "dm-from-existing");
        // Offline, the client refuses it (this server has no requests).
        let refused = crate::form::testing::run_jobs_until(&rt, cx, |cx| {
            cx.update(|_, cx| view.read(cx).privacy.dm_from_error.is_some())
        });
        assert!(refused, "the client answered");
        assert_eq!(dm_from_shown(&view, cx), Some(DmFrom::Workspaces));
        let tree = a11y_tree::tree(cx);
        let alert = tree.one("Alert");
        assert!(
            alert
                .label
                .as_deref()
                .is_some_and(|l| l.starts_with("Couldn't save that: ")),
            "{alert:?}"
        );
    }

    #[gpui::test]
    fn sharing_lists_what_it_can_do_in_a_card_of_named_rows(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Sharing);
        assert!(has_card(cx, "Screen sharing"));
        assert!(
            has_card(cx, "What you can share"),
            "each row keeps its name"
        );
    }

    #[gpui::test]
    fn the_capture_shortcut_is_turned_on_and_its_keys_changed_here(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Sharing);
        let group = "Send part of your screen";
        assert!(!has_card(cx, group), "no such shortcut here");
        let keys = cx.update(|_, cx| pretend_capture(&client, &rt, cx));
        redraw(&view, cx);
        assert!(has_card(cx, group));
        assert!(keys.registered().is_empty(), "off");
        cx.update(|_, cx| {
            let current = crate::quick_capture::current(cx).unwrap();
            current.update(cx, |q, cx| q.turn_shortcut(true, cx));
            view.update(cx, |p, cx| {
                p.start_picking_capture_keys(cx);
            });
        });
        redraw(&view, cx);
        cx.update(|window, cx| window.focus(&view.read(cx).frame.focus.clone(), cx));
        cx.simulate_keystrokes("shift-x");
        let tree = a11y_tree::tree(cx);
        let why = match cfg!(target_os = "macos") {
            true => "Use ⌘ or Ctrl",
            false => "Use Ctrl and Shift",
        };
        let said = tree.one("Alert").label.as_deref();
        assert!(said.unwrap().starts_with(why), "{said:?}");
        cx.simulate_keystrokes("ctrl-shift-x");
        assert_eq!(keys.registered(), ["ctrl-shift-x"]);
        redraw(&view, cx);
        assert!(a11y_tree::tree(cx).with_role("Alert").is_empty());
        cx.simulate_keystrokes("ctrl-shift-y");
        assert_eq!(
            keys.registered(),
            ["ctrl-shift-x"],
            "only while it waits for them"
        );
    }

    /// They can't be focused, but a screen reader still comes by them and hears what they do.
    #[gpui::test]
    fn choices_that_wait_for_another_say_they_cant_be_used(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Notifications);
        let rows = [
            "Show message text in notifications: Off: they say only who wrote and where.",
            "Calls: Someone calling you, with Answer and Decline.",
        ];
        let prefs = client.notification_prefs();
        for on in [true, false] {
            let prefs = yapp_client_core::NotificationPrefs { on, ..prefs };
            rt.block_on(client.set_notification_prefs(prefs)).unwrap();
            redraw(&view, cx);
            let tree = a11y_tree::tree(cx);
            for row in rows {
                let row = tree.labelled(row);
                assert_eq!((row.disabled, row.accepts("Focus")), (!on, on), "{row:?}");
            }
        }
    }

    #[gpui::test]
    fn every_kind_of_sound_can_be_played_from_its_row(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Sounds);
        let tree = a11y_tree::tree(cx);
        for kind in ["Calls", "People in your call", "Your voice", "Messages"] {
            let play = tree.labelled(&format!("Play the {kind} sound"));
            assert_eq!(play.role, "Button", "{kind}");
        }
    }

    #[gpui::test]
    fn the_sounds_people_play_can_be_quieter_or_off_on_their_own(cx: &mut TestAppContext) {
        let (view, cx, _rt, client) = panel(cx, SettingsTab::Sounds);
        client.pretend_server_has_soundboard(true);
        // It's the last card: scroll to it, as the search does.
        let card = find::Found::on(SettingsTab::Sounds, find::SOUNDBOARD);
        cx.update(|_, cx| view.update(cx, |p, cx| p.show_found(card, cx)));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let apps_own = client.sound_prefs();
        // The rest of the card may still be under the edge.
        let on = cx.debug_bounds("soundboard-on").expect("drawn").center();
        cx.simulate_event(gpui::ScrollEvent {
            position: on,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-400.0))),
            ..Default::default()
        });
        cx.run_until_parked();
        click_at(cx, "soundboard-volume-50");
        assert_eq!(client.soundboard_prefs().volume, 50);
        click_at(cx, "soundboard-on");
        assert!(!client.soundboard_prefs().on);
        assert_eq!(
            client.sound_prefs(),
            apps_own,
            "the app's own stay as they are"
        );
        let tree = a11y_tree::tree(cx);
        assert!(tree.labelled("Soundboard volume: Low").disabled);
        assert!(!tree.labelled("Volume: Low").disabled);
    }

    #[gpui::test]
    fn all_of_it_is_in_the_smallest_window(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Sounds);
        let room = size(px(crate::NARROWEST_WINDOW), px(400.0));
        cx.simulate_resize(room);
        cx.run_until_parked();
        let drawn = cx.debug_bounds("settings").expect("drawn").size;
        let around = px(32.0);
        assert_eq!(drawn, size(room.width - around, room.height - around));
    }

    #[test]
    fn tabs_come_in_sections_and_admin_tabs_only_for_admins() {
        use SettingsTab::*;
        let you = TabGroup {
            title: "You",
            tabs: vec![Profile, Account, Devices, Blocked],
        };
        let device = TabGroup {
            title: "This device",
            tabs: vec![
                Appearance,
                Messages,
                Voice,
                Sharing,
                Sounds,
                Notifications,
                Privacy,
                About,
            ],
        };
        let server = TabGroup {
            title: "This server",
            tabs: vec![Invites, RateLimits],
        };
        assert_eq!(
            SettingsTab::groups(false, false, false, false),
            vec![you.clone(), device.clone()]
        );
        assert_eq!(
            SettingsTab::groups(true, false, false, false),
            vec![you.clone(), device.clone(), server]
        );
        let you_with_ai = TabGroup {
            title: "You",
            tabs: vec![Profile, Account, Devices, Blocked, AiTools],
        };
        assert_eq!(
            SettingsTab::groups(false, true, false, false),
            vec![you_with_ai, device.clone()]
        );
        // Video comes after Voice, where this app offers the camera.
        let with_video = SettingsTab::groups(false, false, false, true);
        assert_eq!(with_video[1].tabs[2..5], [Voice, Video, Sharing]);
        // Developer is the last of "You", where the server has it.
        let mut you_making = you;
        you_making.tabs.push(Developer);
        assert_eq!(
            SettingsTab::groups(false, false, true, false),
            vec![you_making, device]
        );
    }

    #[gpui::test]
    fn leaving_developer_forgets_a_secret_on_screen(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
        let handle = crate::job::Jobs::on(rt.handle());
        view.update(cx, |p, cx| {
            let page = cx.new(|cx| {
                let mut d = developer::DeveloperPage::new(handle, client, Theme::load(false), cx);
                developer::show_a_secret(&mut d, cx);
                d
            });
            p.developer = Some(page);
            p.select_tab(SettingsTab::Developer, cx);
        });
        cx.run_until_parked();
        assert!(has_label(cx, "Copy webhook secret"), "shown while there");

        view.update(cx, |p, cx| p.select_tab(SettingsTab::Profile, cx));
        view.update(cx, |p, cx| p.select_tab(SettingsTab::Developer, cx));
        cx.run_until_parked();
        assert!(
            !has_label(cx, "Copy webhook secret"),
            "gone after a tab switch"
        );
    }

    #[gpui::test]
    fn the_header_leads_back_from_an_app_to_your_apps(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
        let handle = crate::job::Jobs::on(rt.handle());
        view.update(cx, |p, cx| {
            p.developer = Some(cx.new(|cx| {
                let mut d = developer::DeveloperPage::new(handle, client, Theme::load(false), cx);
                developer::show_a_secret(&mut d, cx);
                d.copy_webhook_secret(cx);
                d
            }));
            p.select_tab(SettingsTab::Developer, cx);
        });
        cx.run_until_parked();
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Heading", "Dice"));
        let buttons = tree.with_role("Button");
        assert!(buttons.iter().all(|b| b.label.is_some()), "{buttons:?}");
        let back = cx.debug_bounds("settings-back").expect("the way back");
        cx.simulate_click(back.center(), Default::default());
        cx.run_until_parked();
        assert!(view.read_with(cx, |p, cx| p.inner_page(cx)).is_none());
        assert!(!has_label(cx, "Copy webhook secret"), "forgotten");
        // Elsewhere there's nothing to go back to.
        view.update(cx, |p, cx| p.select_tab(SettingsTab::Profile, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("settings-back").is_none());
    }

    /// Settings on the page of your app Dice, with a new secret of its on screen.
    pub(crate) fn show_a_secret(panel: &mut SettingsPanel, cx: &mut Context<SettingsPanel>) {
        let (rt, client) = (panel.rt.clone(), panel.client.clone());
        panel.developer = Some(cx.new(|cx| {
            let mut d = developer::DeveloperPage::new(rt, client, Theme::load(false), cx);
            developer::show_a_secret(&mut d, cx);
            d
        }));
        panel.select_tab(SettingsTab::Developer, cx);
        cx.notify();
    }

    #[gpui::test]
    fn leaving_a_secret_you_havent_copied_asks_once(cx: &mut TestAppContext) {
        type Leave = fn(&Entity<SettingsPanel>, &mut VisualTestContext);
        let ways: [(&str, Leave); 6] = [
            ("the header", |_, cx| {
                let back = cx.debug_bounds("settings-back").expect("the way back");
                cx.simulate_click(back.center(), Default::default());
            }),
            ("the key", |_, cx| cx.simulate_keystrokes("cmd-[")),
            ("the mouse", |_, cx| {
                let back = cx.debug_bounds("settings-back").expect("the way back");
                let button = MouseButton::Navigate(gpui::NavigationDirection::Back);
                cx.simulate_mouse_down(back.center(), button, Default::default());
            }),
            ("its entry in the list", |view, cx| {
                view.update(cx, |p, cx| p.go_to(SettingsTab::Developer, cx))
            }),
            ("another page", |view, cx| {
                view.update(cx, |p, cx| p.go_to(SettingsTab::Profile, cx))
            }),
            ("a setting found", |view, cx| {
                let who = find::Found::on(SettingsTab::Privacy, "Who can message me");
                view.update(cx, |p, cx| p.show_found(who, cx))
            }),
        ];
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Profile);
        let asked: Rc<RefCell<Vec<crate::confirm::Confirmation>>> = Rc::default();
        let log = asked.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &SettingsEvent, _| {
                if let SettingsEvent::Confirm(question) = event {
                    log.borrow_mut().push(question.clone());
                }
            })
            .detach();
        });
        const COPY: &str = "Copy webhook secret";
        for (way, leave) in ways {
            view.update(cx, show_a_secret);
            cx.run_until_parked();
            cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
            leave(&view, cx);
            cx.run_until_parked();
            assert_eq!(asked.borrow().len(), 1, "{way}");
            assert!(has_label(cx, COPY), "{way}: still there");
            let question = asked.borrow_mut().pop().expect("a question");
            assert_eq!(question.ask.title, "You haven't copied this");
            assert_eq!(question.ask.detail, "It won't be shown again.");
            cx.update(|window, cx| (question.on_yes)(window, cx));
            cx.run_until_parked();
            assert!(!has_label(cx, COPY), "{way}: left");
            assert!(asked.borrow().is_empty(), "{way}: once");

            // Copied: nothing to ask.
            view.update(cx, show_a_secret);
            view.update(cx, |p, cx| {
                let page = p.developer.as_ref().expect("made here");
                page.update(cx, |page, cx| page.copy_webhook_secret(cx));
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.focus(&view.focus_handle(cx), cx));
            leave(&view, cx);
            cx.run_until_parked();
            assert!(asked.borrow().is_empty(), "{way}: copied");
            assert!(!has_label(cx, COPY), "{way}: left");
        }
    }

    #[gpui::test]
    fn closing_settings_on_a_secret_you_havent_copied_asks_too(cx: &mut TestAppContext) {
        let mut o = crate::shell_fixture::open(cx, vec![], vec![]);
        for close in ["escape", "cmd-,"] {
            o.shell(|s, window, cx| s.toggle_settings(window, cx));
            o.shell(|s, _, cx| {
                let panel = s.settings_panel().expect("open");
                panel.update(cx, show_a_secret);
            });
            o.cx.simulate_keystrokes(close);
            let tree = a11y_tree::tree(o.cx);
            let asks = tree.one("AlertDialog").label.clone();
            assert_eq!(asks.as_deref(), Some("You haven't copied this"));
            assert_eq!(
                tree.buttons_in("You haven't copied this"),
                ["Stay", "Leave"]
            );
            // Enter stays, as the first button says.
            o.cx.simulate_keystrokes("enter");
            assert!(o.shell(|s, _, _| s.settings_panel().is_some() && s.confirming.is_none()));
            o.cx.simulate_keystrokes(close);
            o.tab_to("Leave");
            o.press("enter");
            assert!(o.shell(|s, _, _| s.settings_panel().is_none()), "{close}");
        }
    }

    #[gpui::test]
    fn developer_hides_on_a_server_without_its_routes(cx: &mut TestAppContext) {
        let (_view, cx, _rt, _client) = panel(cx, SettingsTab::Profile);
        let tree = a11y_tree::tree(cx);
        let tabs: Vec<_> = tree
            .with_role("Tab")
            .iter()
            .filter_map(|n| n.label.clone())
            .collect();
        assert!(tabs.iter().any(|t| t == "Blocked"), "{tabs:?}");
        assert!(!tabs.iter().any(|t| t == "Developer"), "{tabs:?}");
    }

    fn server_groups(invites: &Option<Remote<Vec<InviteDto>>>) -> usize {
        SettingsTab::groups(invites.is_some(), false, false, false)
            .iter()
            .filter(|g| g.title == "This server")
            .count()
    }

    #[test]
    fn a_failed_account_lookup_never_shows_the_server_tabs_to_a_non_admin() {
        let (mut invites, mut rate_limits) = (None, None);
        apply_admin_lookup(
            AdminLookup::Unknown("Can't reach the server.".into()),
            &mut invites,
            &mut rate_limits,
        );
        assert_eq!(server_groups(&invites), 0, "unknown is not admin");
        assert!(rate_limits.is_none());

        apply_admin_lookup(AdminLookup::NotAdmin, &mut invites, &mut rate_limits);
        assert_eq!(server_groups(&invites), 0);
    }

    #[test]
    fn an_admin_keeps_the_server_tabs_when_a_later_account_lookup_fails() {
        let (mut invites, mut rate_limits) = (None, None);
        apply_admin_lookup(
            AdminLookup::Admin {
                invites: Remote::Loaded(Vec::new()),
                rate_limits: Remote::Loaded(Vec::new()),
            },
            &mut invites,
            &mut rate_limits,
        );
        assert_eq!(server_groups(&invites), 1);

        apply_admin_lookup(
            AdminLookup::Unknown("Can't reach the server.".into()),
            &mut invites,
            &mut rate_limits,
        );
        assert_eq!(server_groups(&invites), 1, "what was known stays");
        assert!(matches!(invites, Some(Remote::Loaded(_))));
        assert!(matches!(rate_limits, Some(Remote::Loaded(_))));

        apply_admin_lookup(AdminLookup::NotAdmin, &mut invites, &mut rate_limits);
        assert_eq!(server_groups(&invites), 0, "no longer an admin");
        assert!(rate_limits.is_none());
    }

    #[test]
    fn an_admin_whose_invites_failed_to_load_still_sees_the_server_tabs() {
        let (mut invites, mut rate_limits) = (None, None);
        apply_admin_lookup(
            AdminLookup::Admin {
                invites: Remote::Failed("Couldn't reach the server.".into()),
                rate_limits: Remote::Failed("Couldn't reach the server.".into()),
            },
            &mut invites,
            &mut rate_limits,
        );
        assert_eq!(server_groups(&invites), 1, "the error shows on Invites");
        assert!(matches!(invites, Some(Remote::Failed(_))));
        assert!(
            matches!(rate_limits, Some(Remote::Failed(_))),
            "and on Rate limits"
        );
    }

    #[test]
    fn a_retry_whose_account_lookup_fails_says_why_instead_of_loading_forever() {
        let why = "Can't reach the server.";
        let mut invites: Option<Remote<Vec<InviteDto>>> = Some(Remote::Failed(why.into()));
        let mut rate_limits: Option<Remote<Vec<RateLimitHitDto>>> =
            Some(Remote::Failed(why.into()));
        // Try again puts both back to loading before asking.
        assert!(invites.as_mut().is_some_and(Remote::retry));
        assert!(rate_limits.as_mut().is_some_and(Remote::retry));
        apply_admin_lookup(
            AdminLookup::Unknown("Still can't reach the server.".into()),
            &mut invites,
            &mut rate_limits,
        );
        assert_eq!(server_groups(&invites), 1, "still an admin's pages");
        assert!(matches!(&invites, Some(Remote::Failed(why)) if why.starts_with("Still")));
        assert!(matches!(&rate_limits, Some(Remote::Failed(why)) if why.starts_with("Still")));
    }

    // ---- AI tools ----------------------------------------------------------------------

    /// How many menu entries are called `label`.
    fn tabs_called(cx: &mut VisualTestContext, label: &str) -> usize {
        a11y_tree::tree(cx)
            .with_role("Tab")
            .iter()
            .filter(|n| n.label.as_deref() == Some(label))
            .count()
    }

    /// Your AI tools page, as the panel makes it on a server that has them, with a
    /// workspace that allows them.
    fn offer_ai_tools(
        view: &Entity<SettingsPanel>,
        cx: &mut VisualTestContext,
        rt: &tokio::runtime::Runtime,
        client: &ClientHandle,
    ) -> Entity<ai_tools::mine::AiToolsPage> {
        let (handle, client) = (crate::job::Jobs::on(rt.handle()), client.clone());
        let page = view.update(cx, |p, cx| {
            let page = cx.new(|cx| {
                let mut page =
                    ai_tools::mine::AiToolsPage::new(handle, client, Theme::load(false), cx);
                page.can_make = true;
                page
            });
            page.update(cx, |page, cx| {
                page.loaded(
                    Remote::Loaded(yapp_protocol::ai_tokens::AiTokensResponse {
                        tokens: Vec::new(),
                        workspaces: vec![WorkspaceId::new()],
                    }),
                    cx,
                )
            });
            p.ai_tools = Some(page.clone());
            cx.notify();
            page
        });
        cx.run_until_parked();
        page
    }

    /// A token as just made, with a stand-in shaped like one, never a real one.
    fn made_token() -> yapp_client_core::ai_tokens::NewAiToken {
        yapp_client_core::ai_tokens::NewAiToken::new(
            yapp_protocol::ai_tokens::AiTokenDto {
                id: yapp_domain::AccessTokenId::new(),
                workspace_id: WorkspaceId::new(),
                name: "Claude".into(),
                scopes: vec![yapp_protocol::ai_tokens::AiScope::ChannelsRead],
                private_channels: false,
                created_at: time::OffsetDateTime::UNIX_EPOCH,
                expires_at: time::OffsetDateTime::UNIX_EPOCH,
                last_used_at: None,
            },
            "yapp_mcp_test-not-a-real-token".into(),
            "https://chat.example",
        )
    }

    #[gpui::test]
    fn the_ai_tools_tab_waits_for_the_server_to_have_something_to_show(cx: &mut TestAppContext) {
        let (view, cx, _rt, _client) = panel(cx, SettingsTab::Profile);
        // The page is made, to list and revoke whatever tokens exist; nothing is known yet
        // (the runtime isn't driven), so its tab doesn't show.
        assert!(view.read_with(cx, |p, _| p.ai_tools.is_some()));
        assert_eq!(tabs_called(cx, "AI tools"), 0);
    }

    #[gpui::test]
    fn the_ai_tools_tab_shows_once_offered_and_leaving_it_forgets_the_token(
        cx: &mut TestAppContext,
    ) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
        assert_eq!(tabs_called(cx, "AI tools"), 0);
        let page = offer_ai_tools(&view, cx, &rt, &client);
        assert_eq!(tabs_called(cx, "AI tools"), 1, "under You");

        view.update(cx, |p, cx| p.select_tab(SettingsTab::AiTools, cx));
        let visit = page.read_with(cx, |p, _| p.visit);
        page.update(cx, |p, cx| {
            p.token_answered(visit, "Friends".into(), Ok(made_token()), cx)
        });
        cx.run_until_parked();
        assert!(has_label(cx, "Copy token"), "shown while there");

        view.update(cx, |p, cx| p.select_tab(SettingsTab::Profile, cx));
        view.update(cx, |p, cx| p.select_tab(SettingsTab::AiTools, cx));
        cx.run_until_parked();
        assert!(!has_label(cx, "Copy token"), "gone after a tab switch");
        assert!(page.read_with(cx, |p, _| p.shown.is_none()));
    }

    /// What a screen reader hears focused now.
    fn heard(cx: &mut VisualTestContext) -> String {
        let tree = a11y_tree::tree(cx);
        tree.focus
            .as_ref()
            .and_then(|key| tree.nodes.iter().find(|n| &n.key == key))
            .and_then(|n| n.label.clone())
            .unwrap_or_default()
    }

    /// Press Tab `presses` times inside Settings, and say what was heard after each.
    fn tab_walk(cx: &mut VisualTestContext, dialog: &FocusHandle, presses: usize) -> Vec<String> {
        (0..presses)
            .map(|_| {
                cx.simulate_keystrokes("tab");
                assert!(
                    cx.update(|window, cx| dialog.contains_focused(window, cx)),
                    "Tab stays inside Settings"
                );
                heard(cx)
            })
            .collect()
    }

    #[gpui::test]
    fn tab_walks_the_new_token_form_and_the_token_box_inside_settings(cx: &mut TestAppContext) {
        let (view, cx, rt, client) = panel(cx, SettingsTab::Profile);
        let page = offer_ai_tools(&view, cx, &rt, &client);
        view.update(cx, |p, cx| p.select_tab(SettingsTab::AiTools, cx));
        page.update(cx, |p, cx| p.open_form(cx));
        let dialog = view.read_with(cx, |p, _| p.frame.focus.clone());
        cx.update(|window, cx| window.focus(&dialog, cx));
        cx.run_until_parked();

        let walk = tab_walk(cx, &dialog, 50);
        let at = |label: &str| {
            walk.iter()
                .position(|h| h == label)
                .unwrap_or_else(|| panic!("Tab reaches {label:?}: {walk:?}"))
        };
        let order = [
            "Name",
            "Messages: search and read them",
            "Members: who's in the workspace",
            "Private channels I'm in",
            "7 days",
            "30 days",
            "90 days",
            "Password",
            "Make token",
        ];
        let places: Vec<usize> = order.iter().map(|l| at(l)).collect();
        assert!(
            places.windows(2).all(|w| w[0] < w[1]),
            "in the form's order: {walk:?}"
        );

        // Space on the private-channels box flips that choice alone.
        for _ in 0..50 {
            if heard(cx) == "Private channels I'm in" {
                break;
            }
            cx.simulate_keystrokes("tab");
        }
        // GPUI presses a control on the key up.
        let space = gpui::Keystroke::parse("space").expect("a key");
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: space.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke: space });
        cx.run_until_parked();
        assert_eq!(
            page.read_with(cx, |p, _| (p.messages, p.members, p.private_channels)),
            (true, false, true)
        );

        // The token's box: each copy button and Done.
        let visit = page.read_with(cx, |p, _| p.visit);
        page.update(cx, |p, cx| {
            p.token_answered(visit, "Friends".into(), Ok(made_token()), cx)
        });
        cx.update(|window, cx| window.focus(&dialog, cx));
        cx.run_until_parked();
        let walk = tab_walk(cx, &dialog, 50);
        for button in [
            "Copy HTTP config",
            "Copy stdio config",
            "Copy token",
            "Done",
        ] {
            assert!(
                walk.iter().any(|h| h == button),
                "Tab reaches {button}: {walk:?}"
            );
        }
    }
}
