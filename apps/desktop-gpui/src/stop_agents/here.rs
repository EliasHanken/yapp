//! "Agents here" (`agents.stop.v1`): all agents of a community, whoever's they are, for those who manage
//! its apps. They stop them all with one button, and turn them on again with it; until then none begins
//! anything there. It follows both while it's open, as somebody else may press it too.
//!
//! Everyone else reads beside the chat that they're stopped, and by whom ([`who_and_when`]).

use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
};
use jiff::tz::TimeZone;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::{AgentStopId, Power, UserId, WorkspaceId};
use yapp_protocol::agent_stops::{AgentStopHow, AgentsStoppedDto};
use yapp_protocol::agents::AgentsResponse;

use super::{card, is_on_its_way, is_over, row, what_now};
use crate::blocking::shown_name;
use crate::errors;
use crate::icons::Icon;
use crate::shell::{ModalKind, Shell};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::icon_button::icon_button;
use crate::ui::note::note;
use crate::ui::problem::problem;

pub(crate) const LABEL: &str = "Stop all agents in this community…";

/// Nobody is told when something changes, so it's looked up so often.
const LOOKS: Duration = Duration::from_secs(2);

/// The button that stops them turns into the one that turns them on, in the same place: the second
/// press of a double click was for the first.
const COUNTS_AFTER: Duration = Duration::from_secs(1);

pub(crate) enum HereEvent {
    Dismiss,
    /// They were stopped or turned on.
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Stop,
    /// After this one, which was on screen.
    TurnOn(AgentStopId),
}

/// Who stopped them, for `me`, and when.
pub(crate) fn who_and_when(stopped: &AgentsStoppedDto, me: UserId) -> String {
    let who = match &stopped.by {
        Some(by) if by.id == me => "You",
        Some(by) => shown_name(by),
        None => "Somebody",
    };
    let when = jiff::Timestamp::from_second(stopped.since.unix_timestamp());
    let when = when.map(|at| at.to_zoned(TimeZone::system()).strftime("%-d %b, %H:%M"));
    match when {
        Ok(when) => format!("{who} stopped all agents here, {when}"),
        Err(_) => format!("{who} stopped all agents here"),
    }
}

fn title(stopped: bool, hows: &[AgentStopHow], place: &str) -> String {
    if !stopped {
        format!("Agents in {place}")
    } else if hows.is_empty() {
        "There are no agents here".into()
    } else if hows.iter().any(is_on_its_way) {
        "Stopping all agents here…".into()
    } else if hows.iter().all(|how| *how == AgentStopHow::NoComputer) {
        "No agent here has a computer".into()
    } else if hows.iter().all(is_over) {
        "The agents here say they've stopped".into()
    } else {
        "Not every agent here has stopped".into()
    }
}

pub(crate) struct AgentsStopHere {
    rt: crate::job::Jobs,
    client: ClientHandle,
    theme: Theme,
    workspace: WorkspaceId,
    place: String,
    known: Option<AgentsResponse>,
    /// On its way to the server.
    pressed: Option<Press>,
    /// When the last press was answered.
    answered: Option<Instant>,
    /// Why a press did nothing, as far as is known.
    trouble: Option<String>,
    /// Why it couldn't be looked up last.
    stale: Option<String>,
    /// Gone with the sheet, and with it the asking.
    follows: Option<Task<()>>,
    focus: FocusHandle,
}

impl EventEmitter<HereEvent> for AgentsStopHere {}

impl Focusable for AgentsStopHere {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AgentsStopHere {
    /// Do what was `pressed`, if anything, and then look how they stand for as long as it's open. An
    /// answer that was asked for before the press doesn't count any more.
    fn follow(&mut self, pressed: Option<Press>, cx: &mut Context<Self>) {
        self.pressed = pressed;
        let (rt, client, place) = (self.rt.clone(), self.client.clone(), self.workspace);
        self.follows = Some(cx.spawn(async move |this, cx| {
            if let Some(press) = pressed {
                let asks = client.clone();
                let job = rt.spawn(async move {
                    match press {
                        Press::Stop => asks.stop_agents_here(place).await,
                        Press::TurnOn(stop) => asks.agents_go_on(place, stop).await,
                    }
                });
                let answer = job.await.unwrap_or(Err(ClientError::Closed));
                let _ = this.update(cx, |this, cx| this.answered(press, answer, cx));
            }
            loop {
                let asks = client.clone();
                let job = rt.spawn(async move { asks.agents_here(place).await });
                let answer = job.await.unwrap_or(Err(ClientError::Closed));
                let Ok(()) = this.update(cx, |this, cx| this.stand(answer, cx)) else {
                    return;
                };
                cx.background_executor().timer(LOOKS).await;
            }
        }));
        cx.notify();
    }

    fn press(&mut self, press: Press, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let is_second =
            (self.answered).is_some_and(|then| now.saturating_duration_since(then) < COUNTS_AFTER);
        if self.pressed.is_none() && !is_second {
            self.trouble = None;
            self.follow(Some(press), cx);
        }
    }

    fn answered(
        &mut self,
        press: Press,
        answer: Result<AgentsResponse, ClientError>,
        cx: &mut Context<Self>,
    ) {
        self.pressed = None;
        self.answered = Some(cx.background_executor().now());
        match answer {
            Ok(now) => self.known = Some(now),
            Err(e) => {
                let why = errors::user_message(&e, "the server");
                self.trouble = Some(match press {
                    Press::Stop => format!("Couldn't stop them: {why} They may still be at work."),
                    Press::TurnOn(_) => format!("Couldn't turn them on: {why}"),
                });
            }
        }
        // Also if it failed: the answer may have got lost.
        cx.emit(HereEvent::Changed);
        cx.notify();
    }

    fn stand(&mut self, answer: Result<AgentsResponse, ClientError>, cx: &mut Context<Self>) {
        let (before, was) = (self.known.clone(), self.stale.take());
        match answer {
            Ok(now) => self.known = Some(now),
            Err(e) => self.stale = Some(errors::user_message(&e, "the server")),
        }
        if self.known != before || self.stale != was {
            cx.notify();
        }
    }
}

impl Render for AgentsStopHere {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let me = self.client.user_id();
        let agents = self.known.iter().flat_map(|known| &known.agents);
        let hows: Vec<AgentStopHow> = (agents.clone())
            .filter_map(|agent| agent.stop.as_ref().map(|stop| stop.how))
            .collect();
        let rows = agents.map(|agent| {
            let whose = match agent.owner.id == me {
                true => "Yours".to_owned(),
                false => format!("{}'s", shown_name(&agent.owner)),
            };
            let called = format!("{}, {}", shown_name(&agent.bot), whose.to_lowercase());
            let how = agent.stop.as_ref().map(|stop| stop.how);
            row(&agent.bot, called, Some(whose), how, &t)
        });
        let rows: Vec<_> = rows.collect();
        let stopped = self.known.as_ref().and_then(|known| known.stopped.as_ref());
        let title = match self.pressed {
            Some(Press::Stop) => "Stopping all agents here…".to_owned(),
            _ => title(stopped.is_some(), &hows, &self.place),
        };
        let says = match (&self.known, stopped) {
            (None, _) => None,
            (Some(_), Some(stopped)) => Some(format!(
                "{}. None begins anything here until they're turned on again.",
                who_and_when(stopped, me)
            )),
            (Some(known), None) if known.agents.is_empty() => {
                Some("There are no agents here.".to_owned())
            }
            (Some(_), None) => Some(
                "Stop ends what they all do here, whoever's they are, and none begins anything \
                 until they're turned on again. Everybody here sees it, and it's in the log."
                    .to_owned(),
            ),
        };
        let more = what_now(&hows).filter(|_| !hows.iter().all(is_over));
        let stale = self.stale.as_ref().map(|why| match self.known {
            Some(_) => format!("{why} This is how they stood before."),
            None => why.clone(),
        });
        let close = icon_button("stop-agents-close", Icon::Close, "Close (Esc)", &t)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(HereEvent::Dismiss)));
        let done = button::secondary_button("stop-agents-done", "Close", &t)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(HereEvent::Dismiss)));
        // Without knowing how they stand it can stop them all the same.
        let free = self.pressed.is_none();
        let act = match stopped.map(|stopped| stopped.stop) {
            Some(stop) => button::primary_button("agents-turn-on", "Turn on again", free, &t)
                .on_click(cx.listener(move |this, _, _, cx| this.press(Press::TurnOn(stop), cx))),
            None => button::danger_button_if(free, "agents-stop-here", "Stop all agents here", &t)
                .on_click(cx.listener(|this, _, _, cx| this.press(Press::Stop, cx))),
        };
        card("Agents here", title.into(), rows, close, &self.focus, &t)
            .children(self.trouble.clone().or(stale).map(|why| problem(why, &t)))
            .children(says.map(|says| note(says, &t)))
            .children(more.map(|more| note(more, &t)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(done)
                    .child(act),
            )
    }
}

impl Shell {
    /// Whether you may stop all agents in `workspace`, and turn them on again.
    pub(crate) fn may_stop_agents_in(&self, workspace: WorkspaceId) -> bool {
        let here = self.workspaces.iter().find(|ws| ws.id == workspace);
        self.can_stop_agents() && here.is_some_and(|ws| ws.standing.may(Power::ManageApps))
    }

    /// The agents of `workspace`, with the button that stops them all.
    pub(crate) fn open_agents_here(
        &mut self,
        workspace: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspaces.iter().find(|ws| ws.id == workspace) else {
            return;
        };
        let place = ws.name.clone();
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let sheet = cx.new(|cx| {
            let mut sheet = AgentsStopHere {
                rt,
                client,
                theme,
                workspace,
                place,
                known: None,
                pressed: None,
                answered: None,
                trouble: None,
                stale: None,
                follows: None,
                focus: cx.focus_handle(),
            };
            sheet.follow(None, cx);
            sheet
        });
        let sub = cx.subscribe_in(&sheet, window, |this, _, event, window, cx| match event {
            HereEvent::Dismiss => this.close_modal(window, cx),
            HereEvent::Changed => this.look_at_agents(cx),
        });
        self.open_modal(ModalKind::AgentsHere, sheet, sub, window, cx);
    }
}

#[cfg(test)]
mod tests;
