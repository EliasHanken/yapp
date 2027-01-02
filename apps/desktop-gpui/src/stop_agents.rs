//! "Stop all your agents" (`agents.stop.v1`, ADR-0022, 20): what each of them does ends, in every
//! community, until you write its next order. It's in the search, on your own card and on a key,
//! which asks first, as a key may be hit by a slip. [`here`] is for a community's.
//!
//! The sheet says how it stands with each, and **never more than is known**: that an agent
//! stopped is its program's own word, and one that stays silent may still be at work.

pub(crate) mod here;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::WorkspaceId;
use yapp_protocol::agent_stops::{AgentStopHow, MyAgentDto};
use yapp_protocol::http::UserDto;

use crate::ball::{Pattern, State, ball};
use crate::blocking::shown_name;
use crate::confirm::{Ask, Confirmation};
use crate::errors;
use crate::form;
use crate::icons::Icon;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::avatar::AvatarSize;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::note::note;
use crate::ui::problem::problem;

pub(crate) const LABEL: &str = "Stop all your agents";

/// How often it's asked how they stand, and how often once that has taken a while.
const LOOKS: Duration = Duration::from_secs(1);
const LOOKS_LATER: Duration = Duration::from_secs(5);
const A_WHILE: Duration = Duration::from_secs(60);
const WIDE: f32 = 460.0;

pub(crate) struct Dismiss;

/// How it stands, as it's said at the end of an agent's line.
pub(crate) fn word(how: AgentStopHow) -> &'static str {
    match how {
        AgentStopHow::Asked => "Telling it…",
        AgentStopHow::Stopping => "Stopping…",
        AgentStopHow::SaysStopped => "Says it stopped",
        AgentStopHow::NoAnswer => "Hasn't answered",
        AgentStopHow::NoComputer => "Has no computer",
        AgentStopHow::Off => "Switched off, not known",
        AgentStopHow::Unknown => "Not known",
    }
}

/// The same for a screen reader, which gets to what's under the list only later.
pub(crate) fn said(how: AgentStopHow) -> &'static str {
    match how {
        AgentStopHow::NoAnswer => "Hasn't answered, it may still be at work",
        _ => word(how),
    }
}

/// Nothing of it runs, as far as anyone can say.
fn is_over(how: &AgentStopHow) -> bool {
    matches!(how, AgentStopHow::SaysStopped | AgentStopHow::NoComputer)
}

fn is_on_its_way(how: &AgentStopHow) -> bool {
    matches!(how, AgentStopHow::Asked | AgentStopHow::Stopping)
}

/// What the sheet says over the list: of all of them together, by the worst.
fn title(all: &[AgentStopHow]) -> &'static str {
    if all.is_empty() {
        "You have no agents"
    } else if all.iter().all(|how| *how == AgentStopHow::NoComputer) {
        "No agent of yours has a computer"
    } else if all.iter().all(is_over) {
        "Your agents say they've stopped"
    } else if all.iter().any(is_on_its_way) {
        "Stopping your agents…"
    } else {
        "Not every agent has stopped"
    }
}

/// What to know of those that haven't.
fn what_now(all: &[AgentStopHow]) -> Option<&'static str> {
    if all.contains(&AgentStopHow::NoAnswer) {
        Some(
            "One that hasn't answered may still be at work. It's told as soon as it's heard from. \
             To be sure now, end yapp-agent on its computer.",
        )
    } else if all.contains(&AgentStopHow::Off) {
        Some("One that is switched off can't be told. To be sure, end yapp-agent on its computer.")
    } else if all.contains(&AgentStopHow::SaysStopped) && all.iter().all(is_over) {
        Some("What they made so far is still there. Each begins again with your next order.")
    } else {
        None
    }
}

/// One that was never told isn't known to have stopped.
fn how(agent: &MyAgentDto) -> AgentStopHow {
    (agent.stop.as_ref()).map_or(AgentStopHow::Unknown, |stop| stop.how)
}

/// A line for `bot`, with `under` its name. `called` is who it is for a screen reader. Nothing is said
/// at the end of it without `how`.
fn row(
    bot: &UserDto,
    called: String,
    under: Option<String>,
    how: Option<AgentStopHow>,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let line = match how {
        Some(how) => format!("{called}: {}", said(how)),
        None => called,
    };
    let colour: Hsla = match how {
        Some(AgentStopHow::NoAnswer | AgentStopHow::Off | AgentStopHow::Unknown) => c.danger,
        Some(AgentStopHow::SaysStopped) => c.text,
        _ => c.muted,
    };
    let side = AvatarSize::Beside.px();
    let moves = match how.as_ref().is_some_and(is_on_its_way) {
        true => State::Working,
        false => State::Idle,
    };
    div()
        .id(SharedString::from(format!("stops-{}", bot.id)))
        .role(Role::ListItem)
        .aria_label(SharedString::from(line))
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .py(Theme::space(2))
        .child(ball("ball", Pattern::Even, Some(moves), side, &c))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(shown_name(bot).to_owned()),
                )
                .children(under.map(|under| {
                    div()
                        .truncate()
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(under)
                })),
        )
        .children(how.map(|how| div().flex_none().text_color(colour).child(word(how))))
}

/// The card of a sheet, with its `title`, which is said again as it changes, and its `rows`.
fn card(
    label: &'static str,
    title: SharedString,
    rows: Vec<Stateful<Div>>,
    close: Stateful<Div>,
    focus: &FocusHandle,
    t: &Theme,
) -> Stateful<Div> {
    let c = t.colors;
    let header = div()
        .id("stop-agents-title")
        .role(Role::Status)
        .aria_label(title.clone())
        .child(form::dialog_header(title, None, close, t));
    form::trap_focus(div().id("stop-agents"), focus)
        .debug_selector(|| "stop-agents".into())
        .role(Role::Dialog)
        .aria_label(label)
        .w(px(WIDE))
        .p(Theme::space(5))
        .flex()
        .flex_col()
        .gap(Theme::space(4))
        .rounded(px(t.radius.md))
        .border_1()
        .border_color(c.line)
        .bg(c.bg)
        .text_color(c.text)
        .text_size(px(t.size.small))
        .child(header)
        .when(!rows.is_empty(), |sheet| {
            sheet.child(
                div()
                    .id("stop-agents-list")
                    .role(Role::List)
                    .aria_label("Agents")
                    .children(rows),
            )
        })
}

enum Now {
    /// The server hasn't answered that it heard.
    Asking,
    Told {
        agents: Vec<MyAgentDto>,
        since: Instant,
        /// Why how they stand can't be looked up now.
        stale: Option<String>,
    },
    Failed(String),
}

/// The sheet: it tells them as it opens, and then shows how each stands.
pub(crate) struct StopAgents {
    rt: crate::job::Jobs,
    client: ClientHandle,
    theme: Theme,
    places: HashMap<WorkspaceId, String>,
    now: Now,
    /// Gone with the sheet, and with it the asking.
    follows: Option<Task<()>>,
    focus: FocusHandle,
}

impl EventEmitter<Dismiss> for StopAgents {}

impl Focusable for StopAgents {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl StopAgents {
    fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        places: HashMap<WorkspaceId, String>,
        cx: &mut Context<Self>,
    ) -> StopAgents {
        let mut sheet = StopAgents {
            rt,
            client,
            theme,
            places,
            now: Now::Asking,
            follows: None,
            focus: cx.focus_handle(),
        };
        sheet.tell(cx);
        sheet
    }

    /// Tell them all, and then look how they stand until none is on its way any more.
    fn tell(&mut self, cx: &mut Context<Self>) {
        self.now = Now::Asking;
        let (rt, client) = (self.rt.clone(), self.client.clone());
        self.follows = Some(cx.spawn(async move |this, cx| {
            let asks = client.clone();
            let told = rt.spawn(async move { asks.stop_my_agents().await });
            let told = told.await.unwrap_or(Err(ClientError::Closed));
            let was_told = told.is_ok();
            let _ = this.update(cx, |this, cx| this.was_told(told, cx));
            if !was_told {
                return;
            }
            loop {
                let waited = this.read_with(cx, |this, cx| this.waits(cx)).ok().flatten();
                let Some(waited) = waited else { return };
                let pause = if waited < A_WHILE { LOOKS } else { LOOKS_LATER };
                cx.background_executor().timer(pause).await;
                let asks = client.clone();
                let stand = rt.spawn(async move { asks.my_agents().await });
                let stand = stand.await.unwrap_or(Err(ClientError::Closed));
                let _ = this.update(cx, |this, cx| this.stand(stand, cx));
            }
        }));
        cx.notify();
    }

    fn was_told(&mut self, told: Result<Vec<MyAgentDto>, ClientError>, cx: &mut Context<Self>) {
        self.now = match told {
            Ok(agents) => Now::Told {
                agents,
                since: cx.background_executor().now(),
                stale: None,
            },
            Err(e) => Now::Failed(errors::user_message(&e, "the server")),
        };
        cx.notify();
    }

    /// What was looked up. What was known stays if that failed: one that stopped has.
    fn stand(&mut self, stand: Result<Vec<MyAgentDto>, ClientError>, cx: &mut Context<Self>) {
        if let Now::Told { agents, stale, .. } = &mut self.now {
            match stand {
                Ok(now) => (*agents, *stale) = (now, None),
                Err(e) => *stale = Some(errors::user_message(&e, "the server")),
            }
            cx.notify();
        }
    }

    /// For how long they've been asked, if there's still something to hear.
    fn waits(&self, cx: &App) -> Option<Duration> {
        let Now::Told { agents, since, .. } = &self.now else {
            return None;
        };
        // One that hasn't answered may still do so.
        let moves = |one: &MyAgentDto| {
            let how = how(one);
            is_on_its_way(&how) || how == AgentStopHow::NoAnswer
        };
        let waited = (cx.background_executor().now()).saturating_duration_since(*since);
        agents.iter().any(moves).then_some(waited)
    }
}

impl Render for StopAgents {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let (title, rows, line, trouble): (_, Vec<_>, _, _) = match &self.now {
            Now::Asking => ("Stopping your agents…", Vec::new(), None, None),
            Now::Failed(why) => (
                "Couldn't tell your agents to stop",
                Vec::new(),
                None,
                Some(format!("{why} They may still be at work.")),
            ),
            Now::Told { agents, stale, .. } => {
                let hows: Vec<_> = agents.iter().map(how).collect();
                let rows = agents.iter().map(|agent| {
                    let name = shown_name(&agent.bot);
                    let place = self.places.get(&agent.workspace_id).cloned();
                    let called = match &place {
                        Some(place) => format!("{name} in {place}"),
                        None => name.to_owned(),
                    };
                    row(&agent.bot, called, place, Some(how(agent)), &t)
                });
                let rows = rows.collect();
                let stale =
                    (stale.as_ref()).map(|why| format!("{why} This is how they stood before."));
                (title(&hows), rows, what_now(&hows), stale)
            }
        };
        let failed = matches!(self.now, Now::Failed(_));
        let close = icon_button("stop-agents-close", Icon::Close, "Close (Esc)", &t)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismiss)));
        let done = button::secondary_button("stop-agents-done", "Close", &t)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Dismiss)));
        let again = failed.then(|| {
            button::primary_button("stop-agents-again", "Try again", true, &t)
                .on_click(cx.listener(|this, _, _, cx| this.tell(cx)))
        });
        card(LABEL, title.into(), rows, close, &self.focus, &t)
            .children(trouble.map(|why| problem(why, &t)))
            .children(line.map(|line| note(line, &t)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(done)
                    .children(again),
            )
    }
}

impl Shell {
    /// Whether this server can stop them all. That's offered without knowing of any agent of yours:
    /// those of a community that you haven't opened yet aren't known here.
    pub(crate) fn can_stop_agents(&self) -> bool {
        self.client.server_agents_stop() && self.trying_out.is_none()
    }

    /// From the key: ask first. Enter says yes.
    pub(crate) fn ask_to_stop_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_stop_agents() {
            return self.show_toast("Your server can't stop all your agents yet.", None, cx);
        }
        let ask = Ask {
            title: format!("{LABEL}?"),
            detail:
                "What they do now ends, in every community, and nothing that waits begins. What \
                     they made so far stays."
                    .into(),
            action: "Stop them",
        };
        let stop = Confirmation::new(ask, cx, |this, window, cx| this.stop_agents(window, cx));
        self.ask(stop, window, cx);
    }

    /// Stop all your agents now, and show how each stands.
    pub(crate) fn stop_agents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let places = self.workspaces.iter();
        let places = places.map(|ws| (ws.id, ws.name.clone())).collect();
        let sheet = cx.new(|cx| StopAgents::new(rt, client, theme, places, cx));
        let sub = cx.subscribe_in(&sheet, window, |this, _, _: &Dismiss, window, cx| {
            this.close_modal(window, cx)
        });
        self.open_modal(ModalKind::StopAgents, sheet, sub, window, cx);
    }
}

#[cfg(test)]
mod tests;
