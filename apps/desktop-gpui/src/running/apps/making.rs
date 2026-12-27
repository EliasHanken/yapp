//! Make your own (docs/plans/2026-12-23-app-panels.md, section 7): a page inside Apps for someone
//! who can't write a manifest. First they say what it's called, where it goes and which kind of
//! computer keeps it going; then the page walks them through starting it, and ticks each step
//! off by itself as it happens.

use std::time::Duration;

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    SharedString, Subscription, Task,
};
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{ChannelId, ChannelKind, InstallationId, WorkspaceId};
use yapp_helper_program::copy::NoHelper;
use yapp_protocol::making::{
    AppLinkDto, LinkCodeDto, LinkedComputerDto, MadeWhereDto, MakePanelRequest,
};

use self::line::System;
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::job::{Job, Jobs};
use crate::panel_helper::PanelHelper;
use crate::running::webhooks::channel_choices;
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;

mod brief;
mod line;
#[cfg(test)]
mod tests;
mod view;

pub(super) use view::WRITES;

/// How often the server is asked whether the computer is linked yet.
const ASK_EVERY: Duration = Duration::from_secs(3);

pub(super) enum MakingEvent {
    /// An app was made.
    Made,
    /// Go to the panel.
    Open(ChannelId, PanelKey),
}

impl EventEmitter<MakingEvent> for Making {}

pub(super) struct Making {
    theme: Theme,
    rt: Jobs,
    client: ClientHandle,
    tz: TimeZone,
    workspace: WorkspaceId,
    workspace_name: String,
    step: Step,
    /// Which kind of computer runs it.
    system: System,
    /// What the line on this computer starts.
    helper: Helper,
    /// Why the last thing you asked for didn't work.
    problem: Option<String>,
    /// The page: the keys go here when it turns to the next step.
    focus: FocusHandle,
    keys_here: bool,
    asking: Option<Asking>,
}

enum Helper {
    /// It's being put in place; given up when this is dropped.
    Coming {
        _task: Option<Task<()>>,
    },
    There(line::Helper),
    /// It didn't come with this app.
    Missing,
    Failed(String),
}

enum Step {
    Say(Say),
    Start(Start),
}

/// What it's to be.
struct Say {
    name: Entity<TextInput>,
    /// The channels it can go in.
    channels: Vec<Place>,
    picker: Entity<Dropdown>,
    channel: Option<ChannelId>,
    /// It may write messages in the chat too.
    writes: bool,
    _subs: Vec<Subscription>,
}

/// It's made: a computer is to start it.
struct Start {
    installation: InstallationId,
    /// What it's called.
    name: String,
    /// The code in the line.
    code: Option<LinkCodeDto>,
    /// The line that was copied last.
    copied: Option<String>,
    /// What your AI needs was copied, for this kind of computer.
    briefed: Option<System>,
    /// How the linking goes, once the server said.
    link: Option<AppLinkDto>,
    /// How asking about it went last.
    asked: Asked,
    /// While the page is on screen.
    watching: Option<Task<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Fine,
    /// No answer came: it's asked again.
    NoAnswer,
    /// It isn't there any more, or not for you.
    Gone,
}

/// A text channel here, and how it's said: `#games`, or `plans` for a private one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub channel: ChannelId,
    pub name: String,
    pub private: bool,
}

/// The channels of `workspace` a panel can go in, the open ones first.
pub(super) fn places(client: &ClientHandle, workspace: WorkspaceId) -> Vec<Place> {
    let all = client.workspaces().unwrap_or_default();
    let here = all.into_iter().find(|w| w.id == workspace);
    let channels = here.map(|w| w.channels).unwrap_or_default();
    let mut places: Vec<Place> = channel_choices(&channels)
        .into_iter()
        .map(|(channel, name)| {
            let summary = channels.iter().find(|c| c.id == channel);
            let private = summary.is_some_and(|c| c.kind == ChannelKind::Private);
            Place {
                channel,
                name: if private { name } else { format!("#{name}") },
                private,
            }
        })
        .collect();
    places.sort_by_key(|place| place.private);
    places
}

/// It's being asked of the server; given up when this is dropped.
struct Asking {
    _job: Job,
    _task: Task<()>,
}

/// Where the page is, for [`Making::new`].
pub(super) struct Here {
    pub rt: Jobs,
    pub client: ClientHandle,
    pub theme: Theme,
    pub workspace: (WorkspaceId, String),
}

impl Making {
    fn at(here: Here, step: Step, cx: &mut Context<Self>) -> Self {
        Making {
            theme: here.theme,
            rt: here.rt,
            client: here.client,
            tz: TimeZone::system(),
            workspace: here.workspace.0,
            workspace_name: here.workspace.1,
            step,
            system: System::this_one(),
            helper: Helper::Coming { _task: None },
            problem: None,
            focus: cx.focus_handle(),
            keys_here: false,
            asking: None,
        }
    }

    /// One to be made, in one of `channels`: `first` if it's among them.
    pub(super) fn new(
        here: Here,
        channels: Vec<Place>,
        first: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = here.theme;
        let name = cx.new(|cx| TextInput::new("Thursday, Scores…", input_colors(&theme), cx));
        let picker = cx.new(|cx| Dropdown::new("make-channel", "Where does it go?", theme, cx));
        let at = (channels
            .iter()
            .position(|place| Some(place.channel) == first))
        .or((!channels.is_empty()).then_some(0));
        let options = channels
            .iter()
            .map(|place| DropdownOption::new(place.name.clone()));
        let options = options.collect();
        picker.update(cx, |picker, cx| picker.set_options(options, at, cx));
        let subs = vec![
            cx.subscribe(&name, |this, _, _: &Submit, cx| this.make(cx)),
            cx.subscribe(&name, |this, _, _: &Changed, cx| {
                this.problem = None;
                cx.notify();
            }),
            cx.subscribe(&picker, |this, _, Picked(i): &Picked, cx| {
                if let Step::Say(say) = &mut this.step {
                    say.channel = say.channels.get(*i).map(|place| place.channel);
                }
                cx.notify();
            }),
        ];
        let say = Say {
            name,
            channel: at.map(|i| channels[i].channel),
            channels,
            picker,
            writes: false,
            _subs: subs,
        };
        Making::at(here, Step::Say(say), cx)
    }

    /// One the server made for you before: how to start it, here or on another computer.
    pub(super) fn made(
        here: Here,
        (installation, name): (InstallationId, String),
        cx: &mut Context<Self>,
    ) -> Self {
        let start = Start {
            installation,
            name,
            code: None,
            copied: None,
            briefed: None,
            link: None,
            asked: Asked::Fine,
            watching: None,
        };
        let mut making = Making::at(here, Step::Start(start), cx);
        making.get_helper(cx);
        making.watch(cx);
        making
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        if let Step::Say(say) = &self.step {
            let colors = input_colors(&theme);
            say.name.update(cx, |name, cx| name.set_colors(colors, cx));
            say.picker
                .update(cx, |picker, cx| picker.set_theme(theme, cx));
        }
        cx.notify();
    }

    /// What the page is called, over it.
    pub(super) fn title(&self) -> SharedString {
        match &self.step {
            Step::Say(_) => "Make your own".into(),
            Step::Start(start) => start.name.clone().into(),
        }
    }

    /// The app it's about, once there is one.
    pub(super) fn installation(&self) -> Option<InstallationId> {
        match &self.step {
            Step::Say(_) => None,
            Step::Start(start) => Some(start.installation),
        }
    }

    // ---- what you ask for ----------------------------------------------------------

    pub(super) fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    /// Have the server do `job`, one at a time, and `then` with what came of it.
    fn ask<T: Send + 'static>(
        &mut self,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.is_asking() {
            return;
        }
        self.problem = None;
        let job = self.rt.spawn(job);
        let stops = Job(job.abort_handle());
        let task = cx.spawn(async move |this, cx| {
            let came = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match came {
                    Ok(Ok(came)) => then(this, came, cx),
                    Ok(Err(e)) => {
                        let why = errors::user_message(&e, "the server");
                        this.problem = Some(errors::sentence(&why));
                    }
                    Err(e) => this.problem = Some(e.to_string()),
                }
                cx.notify();
            });
        });
        self.asking = Some(Asking {
            _job: stops,
            _task: task,
        });
        cx.notify();
    }

    fn make(&mut self, cx: &mut Context<Self>) {
        let Step::Say(say) = &self.step else {
            return;
        };
        let name = say.name.read(cx).text().trim().to_owned();
        let channel = match (name.is_empty(), say.channel) {
            (true, _) => return self.fail("Give it a name.", cx),
            (false, None) => return self.fail("Pick a channel for it.", cx),
            (false, Some(channel)) => channel,
        };
        if let Some(why) = line::refused(&self.client.address_for_others()) {
            return self.fail(why, cx);
        }
        let req = MakePanelRequest {
            name: name.clone(),
            bot: None,
            writes: say.writes,
        };
        let client = self.client.clone();
        self.ask(
            async move { client.make_panel(channel, &req).await },
            move |this, made, cx| {
                let panel = MadeWhereDto {
                    channel_id: channel,
                    panel_id: made.panel_id,
                };
                let mut start = Start {
                    installation: made.installation_id,
                    name,
                    code: None,
                    copied: None,
                    briefed: None,
                    link: Some(AppLinkDto {
                        panel: Some(panel),
                        ..AppLinkDto::default()
                    }),
                    asked: Asked::Fine,
                    watching: None,
                };
                start.waits_for(made.link);
                this.step = Step::Start(start);
                this.keys_here = true;
                this.get_helper(cx);
                this.watch(cx);
                cx.emit(MakingEvent::Made);
            },
            cx,
        );
    }

    fn flip_writes(&mut self, cx: &mut Context<Self>) {
        if let Step::Say(say) = &mut self.step {
            say.writes = !say.writes;
        }
        cx.notify();
    }

    fn fail(&mut self, why: &str, cx: &mut Context<Self>) {
        self.problem = Some(why.to_owned());
        cx.notify();
    }

    fn new_code(&mut self, cx: &mut Context<Self>) {
        let Some(installation) = self.installation() else {
            return;
        };
        let client = self.client.clone();
        self.ask(
            async move { client.new_link_code(installation).await },
            |this, code, cx| {
                if let Step::Start(start) = &mut this.step {
                    start.waits_for(code);
                }
                // An answer on its way knows only the code before.
                this.watch(cx);
            },
            cx,
        );
    }

    /// Copy what your AI needs to write it.
    fn brief(&mut self, cx: &mut Context<Self>) {
        let Step::Start(start) = &self.step else {
            return;
        };
        if self.helper_is_coming() {
            return;
        }
        let place = self.place_of(start);
        let runs_on = (self.system, self.helper_here());
        let text = brief::for_an_ai(&start.name, place.as_deref(), runs_on);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if let Step::Start(start) = &mut self.step {
            start.briefed = Some(self.system);
        }
        cx.notify();
    }

    /// The channel its panel is in, as it's said.
    fn place_of(&self, start: &Start) -> Option<String> {
        let there = start.link.as_ref()?.panel.as_ref()?;
        self.name_of(there.channel_id)
    }

    fn copy_line(&mut self, cx: &mut Context<Self>) {
        let Some(line) = self.line() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
        if let Step::Start(start) = &mut self.step {
            start.copied = Some(line);
        }
        cx.notify();
    }

    /// The line that starts it on this computer: with its code while that waits, and without
    /// one once a computer is linked.
    fn line(&self) -> Option<String> {
        let (Step::Start(start), Some(helper)) = (&self.step, self.helper_here()) else {
            return None;
        };
        match start.code_now() {
            Code::Waits(_) => {
                let code = start.code.as_ref()?;
                line::start(helper, &self.client.address_for_others(), &code.code)
            }
            Code::Linked(_) => Some(line::again(helper)),
            Code::None | Code::Over | Code::Used(_) => None,
        }
    }

    /// The helper, if it's this kind of computer that is to run the program.
    fn helper_here(&self) -> Option<&line::Helper> {
        match &self.helper {
            Helper::There(helper) if self.system == System::this_one() => Some(helper),
            _ => None,
        }
    }

    /// It's known in a moment how this computer checks the program.
    fn helper_is_coming(&self) -> bool {
        self.system == System::this_one() && matches!(self.helper, Helper::Coming { .. })
    }

    /// Put the helper where the line says it is.
    fn get_helper(&mut self, cx: &mut Context<Self>) {
        let Some(helper) = cx.try_global::<PanelHelper>().cloned() else {
            self.helper = Helper::Missing;
            return cx.notify();
        };
        let ready = cx
            .background_executor()
            .spawn(async move { helper.ready() });
        let task = cx.spawn(async move |this, cx| {
            let ready = ready.await;
            let _ = this.update(cx, |this, cx| {
                this.helper = match ready {
                    Ok(helper) => Helper::There(line::Helper::at(&helper)),
                    Err(NoHelper::Missing) => Helper::Missing,
                    Err(e) => Helper::Failed(e.to_string()),
                };
                cx.notify();
            });
        });
        self.helper = Helper::Coming { _task: Some(task) };
        cx.notify();
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let Step::Start(start) = &self.step else {
            return;
        };
        if let Some(there) = start.link.as_ref().and_then(|link| link.panel.clone()) {
            let key = PanelKey {
                installation: start.installation,
                panel: there.panel_id,
            };
            cx.emit(MakingEvent::Open(there.channel_id, key));
        }
    }

    // ---- how it goes ---------------------------------------------------------------

    /// Ask the server how it goes, now and again and again, until [`Self::pause`].
    pub(super) fn watch(&mut self, cx: &mut Context<Self>) {
        let Step::Start(start) = &mut self.step else {
            return;
        };
        let installation = start.installation;
        start.watching = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(asked) = this.update(cx, |this: &mut Making, _| {
                    let client = this.client.clone();
                    (this.rt).spawn(async move { client.app_link(installation).await })
                }) else {
                    return;
                };
                let link = asked.await.unwrap_or(Err(ClientError::Closed));
                let over = matches!(link, Err(ClientError::NotFound));
                if this.update(cx, |this, cx| this.came(link, cx)).is_err() || over {
                    return;
                }
                cx.background_executor().timer(ASK_EVERY).await;
            }
        }));
    }

    /// The page isn't on screen.
    pub(super) fn pause(&mut self) {
        if let Step::Start(start) = &mut self.step {
            start.watching = None;
        }
    }

    fn came(&mut self, link: Result<AppLinkDto, ClientError>, cx: &mut Context<Self>) {
        let Step::Start(start) = &mut self.step else {
            return;
        };
        start.asked = match link {
            Ok(link) => {
                start.link = Some(link);
                Asked::Fine
            }
            Err(ClientError::NotFound) => Asked::Gone,
            Err(_) => Asked::NoAnswer,
        };
        cx.notify();
    }

    /// `channel` as it's said, if you see it.
    fn name_of(&self, channel: ChannelId) -> Option<String> {
        let mut places = places(&self.client, self.workspace).into_iter();
        places
            .find(|place| place.channel == channel)
            .map(|place| place.name)
    }

    /// `at` on your clock: "20:52".
    fn clock(&self, at: OffsetDateTime) -> String {
        let at = jiff::Timestamp::from_second(at.unix_timestamp()).unwrap_or_default();
        at.to_zoned(self.tz.clone()).strftime("%H:%M").to_string()
    }
}

impl Say {
    fn place(&self) -> Option<&Place> {
        let mut places = self.channels.iter();
        places.find(|place| Some(place.channel) == self.channel)
    }
}

impl Start {
    /// What there's to say of the code in the line. The server's word counts, not this
    /// computer's clock: that may be off by more than a code lives.
    fn code_now(&self) -> Code<'_> {
        let link = self.link.as_ref();
        let computer = link.and_then(|link| link.computer.as_ref());
        let Some(code) = &self.code else {
            return match computer {
                Some(computer) => Code::Linked(computer),
                None => Code::None,
            };
        };
        let made = code.runs_out_at - CODE_LIVES;
        match (link.and_then(|link| link.code_runs_out_at), computer) {
            (Some(waits), _) if same_moment(waits, code.runs_out_at) => Code::Waits(waits),
            (None, Some(computer)) if computer.linked_at >= made => Code::Used(computer),
            _ => Code::Over,
        }
    }

    /// The computer its page came from, once one did. Whether it runs now, the panel says.
    fn came_from(&self) -> Option<&LinkedComputerDto> {
        let computer = self.link.as_ref()?.computer.as_ref();
        computer.filter(|computer| computer.sent_a_page)
    }

    /// It's this code that waits: known before the server is asked again.
    fn waits_for(&mut self, code: LinkCodeDto) {
        self.link.get_or_insert_default().code_runs_out_at = Some(code.runs_out_at);
        self.code = Some(code);
        self.copied = None;
    }
}

/// How long a code lives.
const CODE_LIVES: time::Duration = time::Duration::minutes(10);

/// The database keeps a moment less exactly than the server that made it.
fn same_moment(a: OffsetDateTime, b: OffsetDateTime) -> bool {
    (a - b).abs() < time::Duration::SECOND
}

/// The code in the line, as it is now.
#[derive(Debug, PartialEq, Eq)]
enum Code<'a> {
    /// There's none here, and no computer is linked.
    None,
    /// There's none here: this computer is linked already.
    Linked(&'a LinkedComputerDto),
    /// It works until then.
    Waits(OffsetDateTime),
    /// This computer used it.
    Used(&'a LinkedComputerDto),
    /// It ran out, or a newer one ended it.
    Over,
}

impl Focusable for Making {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.step {
            Step::Say(say) => say.name.focus_handle(cx),
            Step::Start(_) => self.focus.clone(),
        }
    }
}
