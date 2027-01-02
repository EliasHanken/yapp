//! Make your own (docs/plans/2026-12-23-app-panels.md, section 7): a page inside Apps for someone
//! who can't write a manifest. First they say what it's called, where it goes and which kind of
//! computer keeps it going; then the page walks them through starting it, and ticks each step
//! off by itself as it happens. It's a panel or a bot that answers ([`bot`]). A [`game`] is for
//! playing together, and isn't made on the server.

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

use self::bot::{Bot, News, Others, news};
use self::game::Game;
use self::line::System;
use crate::confirm::{Confirmation, asks, first_prove};
use crate::dropdown::{Dropdown, DropdownOption, Picked};
use crate::errors;
use crate::job::{Job, Jobs};
use crate::panel_helper::PanelHelper;
use crate::password_sheet::Given;
use crate::running::webhooks::channel_choices;
use crate::shell::input_colors;
use crate::text_input::{Changed, Submit, TextInput};
use crate::theme::Theme;

mod bot;
mod bot_view;
mod brief;
mod game;
mod game_view;
mod here;
mod here_view;
mod line;
mod naming;
#[cfg(test)]
mod tests;
mod view;

pub(super) use bot::Kind;
pub(super) use view::WRITES;

/// How often the server is asked whether the computer is linked yet.
const ASK_EVERY: Duration = Duration::from_secs(3);
/// Every so many times it's asked too whether a bot may answer: that takes the list of all apps.
const CLOSELY: usize = 5;

pub(super) enum MakingEvent {
    /// An app was made.
    Made,
    /// Go to the panel.
    Open(ChannelId, PanelKey),
    /// Go to the channel, with this command begun.
    Try(ChannelId, String),
    /// It's for everyone now.
    Changed,
    /// Ask this before doing it.
    Confirm(Confirmation),
    /// Remove the one called this, once they said yes.
    Remove(InstallationId, String),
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
    /// Any name may be used: whoever runs the server is asking.
    any_name: bool,
    behind: Option<ChannelId>,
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
    /// Everyone may use the bot, they said while something else was being asked.
    yes_waits: bool,
    /// Another page is on screen: nothing is asked again until this one is back.
    paused: bool,
    /// How it's started from this page, if this YAPP can.
    here: Option<here::Here>,
    /// A folder is being picked or looked into.
    choosing: Option<Task<()>>,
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
    kind: Kind,
    /// It's to be a game instead.
    game: Option<Game>,
    /// There's a bot that answers to choose too.
    bots: bool,
    /// And a game.
    games: bool,
    name: Entity<TextInput>,
    /// What people write to a bot, if that isn't its name.
    command: Entity<TextInput>,
    /// They want to say what people write.
    own_command: bool,
    others: Others,
    /// The channels it can go in.
    channels: Vec<Place>,
    picker: Entity<Dropdown>,
    channel: Option<ChannelId>,
    /// It may write messages in the chat too: a bot's answers may be for everyone.
    writes: bool,
    _subs: Vec<Subscription>,
}

/// It's made: a computer is to start it.
struct Start {
    installation: InstallationId,
    /// What it's called.
    name: String,
    /// How it is, if it's a bot that answers.
    bot: Option<Bot>,
    /// It was made on this page a moment ago.
    just_made: bool,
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
    /// Whoever runs the server may use any name.
    pub any_name: bool,
    /// The channel open behind the page, where that's known.
    pub behind: Option<ChannelId>,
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
            any_name: here.any_name,
            behind: here.behind,
            system: System::this_one(),
            helper: Helper::Coming { _task: None },
            problem: None,
            focus: cx.focus_handle(),
            keys_here: false,
            asking: None,
            yes_waits: false,
            paused: false,
            here: here::Here::new(cx),
            choosing: None,
        }
    }

    /// One to be made, a panel at first, in one of `channels`: `first` if it's among them.
    pub(super) fn new(
        here: Here,
        channels: Vec<Place>,
        first: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = here.theme;
        let name = cx.new(|cx| TextInput::new("Thursday, Scores…", input_colors(&theme), cx));
        let command = cx.new(|cx| TextInput::new("plants", input_colors(&theme), cx));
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
        let mut subs = vec![cx.subscribe(&picker, |this, _, Picked(i): &Picked, cx| {
            if let Step::Say(say) = &mut this.step {
                say.channel = say.channels.get(*i).map(|place| place.channel);
            }
            this.learn_others(cx);
            cx.notify();
        })];
        for field in [&name, &command] {
            subs.push(cx.subscribe(field, |this, _, _: &Submit, cx| this.make(cx)));
            subs.push(cx.subscribe(field, |this, _, _: &Changed, cx| {
                this.problem = None;
                cx.notify();
            }));
        }
        let say = Say {
            kind: Kind::Panel,
            game: None,
            games: here.client.server_has_games(),
            bots: here.client.server_makes_bots(),
            name,
            command,
            own_command: false,
            others: Others::default(),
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
        kind: Kind,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut start = Start::new(installation, name);
        start.bot = (kind == Kind::Bot).then(|| Bot::new(None, None));
        let mut making = Making::at(here, Step::Start(start), cx);
        making.get_helper(cx);
        making.watch(cx);
        making
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        if let Step::Say(say) = &self.step {
            let colors = input_colors(&theme);
            for field in [&say.name, &say.command] {
                field.update(cx, |field, cx| field.set_colors(colors, cx));
            }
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

    /// Have the server do `job` with what was `given` for it, one at a time, and `then` with what
    /// came of it.
    fn ask<T: Send + 'static>(
        &mut self,
        given: Given,
        job: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.is_asking() {
            return given.over(cx);
        }
        self.problem = None;
        let job = self.rt.spawn(job);
        let stops = Job(job.abort_handle());
        let task = cx.spawn(async move |this, cx| {
            let came = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                if !given.asks_again(&came, cx) {
                    match came {
                        Ok(Ok(came)) => then(this, came, cx),
                        Ok(Err(e)) => {
                            let why = errors::user_message(&e, "the server");
                            this.problem = Some(errors::sentence(&why));
                        }
                        Err(e) => this.problem = Some(e.to_string()),
                    }
                }
                if std::mem::take(&mut this.yes_waits) {
                    // What went wrong before is still to be read.
                    let problem = this.problem.take();
                    this.open_bot(cx);
                    this.problem = problem;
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
        if self.is_asking() || say.game.is_some() {
            return;
        }
        if say.kind == Kind::Bot {
            return self.make_bot(cx);
        }
        let name = say.name.read(cx).text().trim().to_owned();
        let channel = match (name.is_empty(), say.channel) {
            (true, _) => return self.fail("Give it a name.", cx),
            (false, None) => return self.fail("Pick a channel for it.", cx),
            (false, Some(channel)) => channel,
        };
        if let Some(why) = naming::too_long(&name) {
            return self.fail(&why, cx);
        }
        if let Some(why) = line::refused(&self.client.address_for_others()) {
            return self.fail(why, cx);
        }
        let ask = asks::make_your_own(&name, &self.workspace_name);
        let client = self.client.clone();
        let asks = first_prove(ask, &client, self, cx, move |this: &mut Self, given, cx| {
            this.make_it(name.clone(), channel, given, cx)
        });
        self.first(asks, cx);
    }

    /// Ask `question`, if there's one, before going on.
    fn first(&mut self, question: Option<Confirmation>, cx: &mut Context<Self>) {
        if let Some(question) = question {
            self.problem = None;
            cx.emit(MakingEvent::Confirm(question));
            cx.notify();
        }
    }

    fn make_it(
        &mut self,
        name: String,
        channel: ChannelId,
        mut given: Given,
        cx: &mut Context<Self>,
    ) {
        let Step::Say(say) = &self.step else {
            return given.over(cx);
        };
        let req = MakePanelRequest {
            name: name.clone(),
            bot: None,
            writes: say.writes,
            proof: given.proof(),
        };
        let client = self.client.clone();
        self.ask(
            given,
            async move { client.make_panel(channel, &req).await },
            move |this, made, cx| {
                let panel = MadeWhereDto {
                    channel_id: channel,
                    panel_id: made.panel_id,
                };
                let mut start = Start::new(made.installation_id, name);
                start.just_made = true;
                start.link = Some(AppLinkDto {
                    panel: Some(panel),
                    ..AppLinkDto::default()
                });
                start.waits_for(made.link);
                this.starts(start, cx);
            },
            cx,
        );
    }

    /// It's made: go on to starting it.
    fn starts(&mut self, start: Start, cx: &mut Context<Self>) {
        self.step = Step::Start(start);
        self.keys_here = true;
        self.get_helper(cx);
        self.watch(cx);
        cx.emit(MakingEvent::Made);
    }

    fn flip_writes(&mut self, cx: &mut Context<Self>) {
        if let Step::Say(say) = &mut self.step {
            say.writes = !say.writes;
        }
        cx.notify();
    }

    pub(super) fn fail(&mut self, why: &str, cx: &mut Context<Self>) {
        self.problem = Some(why.to_owned());
        cx.notify();
    }

    fn new_code(&mut self, cx: &mut Context<Self>) {
        let Step::Start(start) = &self.step else {
            return;
        };
        if self.is_asking() {
            return;
        }
        let ask = asks::new_link_code(&start.name, &self.workspace_name);
        let client = self.client.clone();
        let asks = first_prove(ask, &client, self, cx, |this: &mut Self, given, cx| {
            this.make_code(given, cx)
        });
        self.first(asks, cx);
    }

    fn make_code(&mut self, mut given: Given, cx: &mut Context<Self>) {
        let Some(installation) = self.installation() else {
            return given.over(cx);
        };
        let (client, proof) = (self.client.clone(), given.proof());
        self.ask(
            given,
            async move { client.new_link_code(installation, proof).await },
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
        let runs_on = (self.system, self.helper_here());
        let text = match &start.bot {
            None => {
                let place = self.place_of(start);
                brief::for_a_panel(&start.name, place.as_deref(), runs_on)
            }
            // What people write to it is known in a moment.
            Some(Bot { made: None, .. }) => return,
            Some(Bot {
                made: Some(made), ..
            }) => brief::for_a_bot(&start.name, &made.command, runs_on),
        };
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
        if self.paused {
            return;
        }
        let Step::Start(start) = &mut self.step else {
            return;
        };
        let (which, kind) = ((self.workspace, start.installation), start.kind());
        start.watching = Some(cx.spawn(async move |this, cx| {
            for time in 0.. {
                let closely = time % CLOSELY == 0;
                let Ok(asked) = this.update(cx, |this: &mut Making, _| {
                    (this.rt).spawn(news(this.client.clone(), which, kind, closely))
                }) else {
                    return;
                };
                let news = asked.await.unwrap_or(Err(ClientError::Closed));
                let over = matches!(news, Err(ClientError::NotFound));
                if this.update(cx, |this, cx| this.came(news, cx)).is_err() || over {
                    return;
                }
                cx.background_executor().timer(ASK_EVERY).await;
            }
        }));
    }

    /// The page is on screen again.
    pub(super) fn resume(&mut self, cx: &mut Context<Self>) {
        self.paused = false;
        self.watch(cx);
    }

    /// The page isn't on screen, until [`Self::resume`].
    pub(super) fn pause(&mut self) {
        self.paused = true;
        if let Step::Start(start) = &mut self.step {
            start.watching = None;
        }
    }

    fn came(&mut self, news: Result<News, ClientError>, cx: &mut Context<Self>) {
        let Step::Start(start) = &mut self.step else {
            return;
        };
        start.asked = match news {
            Ok(news) => {
                start.link = Some(news.link);
                if let (Some(bot), Some(made)) = (&mut start.bot, news.made) {
                    bot.heard(made, news.standing, cx.background_executor().now());
                }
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

    /// `at` on your clock, with its day if that isn't today: "30 Dec, 20:52".
    fn day_and_clock(&self, at: OffsetDateTime) -> String {
        let day = |at: OffsetDateTime| {
            let at = jiff::Timestamp::from_second(at.unix_timestamp()).unwrap_or_default();
            at.to_zoned(self.tz.clone())
        };
        let then = day(at);
        match then.date() == day(OffsetDateTime::now_utc()).date() {
            true => self.clock(at),
            false => then.strftime("%-d %b, %H:%M").to_string(),
        }
    }
}

impl Say {
    fn place(&self) -> Option<&Place> {
        let mut places = self.channels.iter();
        places.find(|place| Some(place.channel) == self.channel)
    }
}

impl Start {
    fn new(installation: InstallationId, name: String) -> Self {
        Start {
            installation,
            name,
            bot: None,
            just_made: false,
            code: None,
            copied: None,
            briefed: None,
            link: None,
            asked: Asked::Fine,
            watching: None,
        }
    }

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

    /// The computer that is linked, and that a new one cuts off.
    fn linked_to(&self) -> Option<&LinkedComputerDto> {
        self.link.as_ref()?.computer.as_ref()
    }

    /// The computer its page came from, once one did. Whether it runs now, the panel says.
    fn came_from(&self) -> Option<&LinkedComputerDto> {
        self.linked_to().filter(|computer| computer.sent_a_page)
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
