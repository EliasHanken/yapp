//! "Agents" in the details panel, over the people: those that read the open channel, each as its
//! ball, its name, and in a word what it does there now. Pressing one opens its card, as an app
//! does, and one at work on a job with a tab has a way there.
//!
//! **Only what's known is said.** What an agent does is what the server tells live. Whether it's
//! ready is only as new as the last answer, so that's asked for again each minute while the panel
//! shows, and nothing is said of it without a connection. Until it's known who is an agent, the
//! bots here are listed as neither agents nor apps, so that none changes its place.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnimationExt as _, AnyElement, Context, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window,
    div, px,
};
use yapp_client_core::agent_doing::AgentDoing;
use yapp_client_core::panels::PanelKey;
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{ChannelId, UserId, WorkspaceId};
use yapp_protocol::agent_doing::{AgentDoingKind, MOST_HELPERS};
use yapp_protocol::agents::AgentDto;
use yapp_protocol::http::UserDto;

use super::listed;
use crate::ball::{Pattern, State, ball};
use crate::icons::Icon;
use crate::motion::{LEAVING, SMALL};
use crate::shell::Shell;
use crate::small_moves::glide::Gliding;
use crate::small_moves::{JustNow, time};
use crate::ui::avatar::AvatarSize;
use crate::ui::icon_button::IconButton;
use crate::ui::list::{AFTER_LEAD_AIRY, AIRY, Asked, Doing, PeopleKey, Person};
use crate::ui::section_label::section_label;

/// So often it's asked again whether they're connected. The server takes two minutes to tell.
const ASKED_AGAIN: Duration = Duration::from_secs(60);

/// The same for all of them here, where their names tell them apart: at rest they look at rest, and
/// whoever works stands out.
const PATTERN: Pattern = Pattern::Even;

/// The agents of each workspace, as far as they're known, and how those here came and went.
#[derive(Default)]
pub struct AgentsBeside {
    known: HashMap<WorkspaceId, Vec<AgentDto>>,
    /// The workspace they were asked for last, unless they may have changed since.
    asked: Option<WorkspaceId>,
    /// Waits for the answer, and then until it's time to ask again. A new ask stops it.
    asking: Option<Task<()>>,
    /// Those that were listed last, and where.
    listed: Option<(ChannelId, Vec<UserDto>)>,
    came: JustNow<UserId>,
    /// Those that just left: which line was theirs, and their name.
    left: JustNow<(usize, UserId, String)>,
}

impl AgentsBeside {
    /// They, or whether they're connected, may have changed.
    pub fn may_be_old(&mut self) {
        self.asked = None;
    }

    /// `agents` are in `channel` now. Those that were there when it opened didn't come.
    fn follow(&mut self, channel: ChannelId, agents: &[UserDto]) {
        if let Some((_, before)) = self.listed.take_if(|(was, _)| *was == channel) {
            let is_in = |list: &[UserDto], one: &UserDto| list.iter().any(|u| u.id == one.id);
            for new in agents.iter().filter(|one| !is_in(&before, one)) {
                self.came.note(new.id, time());
            }
            for (at, old) in before.iter().enumerate() {
                if !is_in(agents, old) {
                    let name = old.display_name.clone();
                    self.left.note((at, old.id, name), time());
                }
            }
        } else {
            (self.came, self.left) = Default::default();
        }
        self.listed = Some((channel, agents.to_vec()));
    }
}

/// What the ball does, and the word, for a kind of work.
fn at_work(doing: &AgentDoing, yours: bool) -> (State, Doing) {
    use AgentDoingKind as Kind;
    let same = |state, word: &'static str| (state, word.into(), word.into());
    let (state, word, said): (_, SharedString, SharedString) = match doing.kind {
        Kind::Reading => same(State::Reading, "Reading"),
        Kind::Editing => same(State::Editing, "Editing"),
        Kind::Running => (State::Using, "Running".into(), "Running a command".into()),
        Kind::Searching => same(State::Searching, "Searching"),
        Kind::LookingUp => {
            let said = "Looking something up";
            (State::Lighthouse, "Looking up".into(), said.into())
        }
        Kind::Thinking => same(State::Reasoning, "Thinking"),
        Kind::Compacting => {
            let said = "Making room in its memory";
            (State::Compacting, "Making room".into(), said.into())
        }
        Kind::Helpers => {
            let word = match doing.helpers {
                None => "Helpers".to_owned(),
                Some(1) => "1 helper".to_owned(),
                Some(n) if n >= MOST_HELPERS => format!("{n}+ helpers"),
                Some(n) => format!("{n} helpers"),
            };
            let said = format!("{word} at work");
            (State::Helpers, word.into(), said.into())
        }
        Kind::WaitingForYes if yours => {
            let said = "Waits for your yes";
            (State::YourYes, "Waits".into(), said.into())
        }
        Kind::WaitingForYes => {
            let said = "Waits for its owner's yes";
            (State::Waiting, "Waits".into(), said.into())
        }
        Kind::Working => same(State::Working, "Working"),
    };
    (state, Doing { word, said })
}

/// The word for one that does nothing here.
fn at_rest(agent: &AgentDto) -> Doing {
    let word = match (agent.off, agent.connected) {
        (true, _) => "Switched off",
        (false, true) => "Ready",
        (false, false) => "Not connected",
    };
    Doing {
        word: word.into(),
        said: word.into(),
    }
}

impl Shell {
    /// `bots` as agents and then apps. `None` while it isn't known which are which.
    pub(super) fn agents_and_apps(
        &mut self,
        bots: Vec<UserDto>,
        cx: &mut Context<Self>,
    ) -> Option<(Vec<UserDto>, Vec<UserDto>)> {
        let Some(workspace) = self.open_channel_workspace().filter(|_| !bots.is_empty()) else {
            return Some((Vec::new(), bots));
        };
        if self.client.server_has_agents() && self.agents_beside.asked != Some(workspace) {
            self.ask_for_agents_beside(workspace, cx);
        }
        match self.agents_beside.known.get(&workspace) {
            Some(known) => {
                let is_agent = |one: &UserDto| known.iter().any(|agent| agent.bot.id == one.id);
                Some(bots.into_iter().partition(is_agent))
            }
            None if self.agents_beside.asking.is_some() => None,
            None => Some((Vec::new(), bots)),
        }
    }

    fn ask_for_agents_beside(&mut self, workspace: WorkspaceId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = self.rt.spawn(async move { client.agents(workspace).await });
        self.agents_beside.asked = Some(workspace);
        self.agents_beside.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| this.agents_beside_are(workspace, answer, cx));
            cx.background_executor().timer(ASKED_AGAIN).await;
            let _ = this.update(cx, |this, cx| {
                let shows = this.left_at.details_open && this.room_for_details();
                let here = this.open_channel_workspace() == Some(workspace);
                match shows && here && this.connection == ConnectionState::Online {
                    true => this.ask_for_agents_beside(workspace, cx),
                    // Asked for when it shows again.
                    false => this.agents_beside.may_be_old(),
                }
            });
        }));
    }

    /// Draws only what changed: an answer that's the same as before is most of them.
    fn agents_beside_are(
        &mut self,
        workspace: WorkspaceId,
        answer: Result<Vec<AgentDto>, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let known = &mut self.agents_beside.known;
        let agents = match answer {
            Ok(mut agents) => {
                // That's new each time, and not shown.
                agents.iter_mut().for_each(|agent| agent.heard_at = None);
                agents
            }
            Err(e) => {
                log::info!("looking for the agents here: {e}");
                // Without any answer yet the bots are listed as they were before there were agents.
                known.get(&workspace).cloned().unwrap_or_default()
            }
        };
        if known.get(&workspace) != Some(&agents) {
            known.insert(workspace, agents);
            cx.notify();
        }
    }

    /// What `agent` does in `channel`, as its ball shows it and in words, if that's known.
    fn does_beside(&self, channel: ChannelId, agent: UserId) -> (State, Option<Doing>) {
        let known = self.open_channel_workspace();
        let known = known.and_then(|workspace| self.agents_beside.known.get(&workspace));
        let known = known.and_then(|all| all.iter().find(|one| one.bot.id == agent));
        let yours = known.is_some_and(|agent| agent.owner.id == self.client.user_id());
        if let Some(doing) = self.client.agent_doing(channel, agent).first() {
            let (state, doing) = at_work(doing, yours);
            return (state, Some(doing));
        }
        // One that says nothing of its work shows itself as typing until it answers.
        if self.client.typing_in(channel).contains(&agent) {
            let word = Doing {
                word: "Working".into(),
                said: "Working".into(),
            };
            return (State::Working, Some(word));
        }
        let online = self.connection == ConnectionState::Online;
        (State::Idle, known.filter(|_| online).map(at_rest))
    }

    /// The tab of the job that `agent` is at in `channel`: its key and what it's called.
    fn job_beside(&self, channel: ChannelId, agent: UserId) -> Option<(PanelKey, String)> {
        let doing = self.client.agent_doing(channel, agent);
        let order = doing.first()?.order;
        let tab = self.panels_here().iter().find(|panel| {
            let job = panel.job.as_ref();
            panel.bot.id == agent && job.is_some_and(|job| job.order == order && !job.over)
        })?;
        Some((PanelKey::from(tab), tab.title.clone()))
    }

    /// "Agents" and a line for each of `agents`; nothing when there are none.
    pub(super) fn render_agents(
        &mut self,
        mut agents: Vec<UserDto>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let channel = self.channel?;
        // By name and not by what they do, or they'd change places all the time.
        agents.sort_by_cached_key(|agent| agent.display_name.to_lowercase());
        self.agents_beside.follow(channel, &agents);
        if agents.is_empty() {
            return None;
        }
        let t = self.theme;
        let agents: Rc<[UserDto]> = agents.into();
        let ids = agents.iter().map(|agent| agent.id).collect();
        self.details_agents.tells_apart(agents.iter());
        self.details_agents.show(ids, &self.focus, window, cx);
        let list = self.details_agents.clone();
        let gliding = Gliding::default();
        let rows: Vec<AnyElement> = (agents.iter().enumerate())
            .map(|(at, agent)| {
                let id = agent.id;
                let (state, doing) = self.does_beside(channel, id);
                let person = Person::new(agent).agent().doing(doing);
                let row_id = SharedString::from(format!("details-agent-{id}"));
                let row = list.row(at, row_id, person, window, &t, |person| {
                    let side = AvatarSize::Beside.px();
                    let ball = ball("ball", PATTERN, Some(state), side, &t.colors);
                    let person = person
                        .picture(ball.into_any_element())
                        .chosen(self.profile_card.is_of(id));
                    match self.job_beside(channel, id) {
                        Some(job) => person.button(self.render_way_to_job(id, job, cx)),
                        None => person,
                    }
                });
                let (pressed, name) = (agent.clone(), agent.username.clone());
                let row = row
                    .debug_selector(move || format!("details-agent-{name}"))
                    .on_click(cx.listener(move |this, click, window, cx| {
                        this.listed_app_pressed(pressed.clone(), click, window, cx)
                    }));
                let comes = self.agents_beside.came.has(&id, time());
                let row = div().w_full().child(row).with_spring(
                    SharedString::from(format!("comes-{id}")),
                    SMALL.to(true).from(!comes),
                    |row, at| row.opacity(at.0.clamp(0.0, 1.0)),
                );
                let glides = SharedString::from(format!("glides-{id}"));
                gliding.row(glides.into(), at, row).into_any_element()
            })
            .collect();
        let shown = agents.clone();
        let hears =
            move |this: &mut Self, key: PeopleKey, window: &mut Window, cx: &mut Context<Self>| {
                // An agent has no menu, as an app has none.
                if let Some(Asked::Press(id, click)) = this.details_agents.hears(key, window, cx)
                    && let Some(agent) = shown.iter().find(|agent| agent.id == id)
                {
                    this.listed_app_pressed(agent.clone(), &click, window, cx);
                }
            };
        let rows = list
            .frame("details-agents", "Agents", window, cx, hears)
            .child(gliding.top_mark())
            .children(self.render_agents_leaving())
            .children(rows);
        Some(listed(section_label("Agents", &t), rows))
    }

    /// Each that just left fades where it was as the others close up.
    fn render_agents_leaving(&self) -> Vec<AnyElement> {
        let colors = self.theme.colors;
        let side = AvatarSize::Beside.px();
        let leaves = |(at, id, name): &(usize, UserId, String)| {
            div()
                .absolute()
                .flex()
                .items_center()
                .gap(px(AFTER_LEAD_AIRY))
                .whitespace_nowrap()
                .left(px(8.0))
                .top(px(*at as f32 * AIRY))
                .h(px(AIRY))
                .child(ball("ball", PATTERN, None, side, &colors))
                .child(name.clone())
                .with_spring(
                    SharedString::from(format!("leaves-{id}")),
                    LEAVING.once(),
                    |row, at| row.opacity(1.0 - at.0.clamp(0.0, 1.0)),
                )
                .into_any_element()
        };
        (self.agents_beside.left.all(time())).map(leaves).collect()
    }

    fn render_way_to_job(
        &self,
        agent: UserId,
        (key, title): (PanelKey, String),
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = SharedString::from(format!("details-agent-job-{agent}"));
        IconButton::new(id, Icon::Disclose, format!("Open the tab {title}"))
            .build(&self.theme)
            .debug_selector(|| "details-agent-job".into())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.go_to_panel(key.clone(), window, cx)
            }))
    }

    /// `agents` are those of the open channel's workspace, and `readers` read the channel.
    #[cfg(any(test, feature = "drawing-bench"))]
    pub(crate) fn pretend_beside(
        &mut self,
        readers: Vec<UserDto>,
        agents: Vec<AgentDto>,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.open_channel_workspace().expect("a workspace");
        let asks = self.channel_members.asks + 1;
        self.channel_members = super::ChannelMembers {
            channel: self.channel,
            members: crate::remote::Known::Here(readers),
            // What was asked for before this doesn't count any more.
            asks,
            ..Default::default()
        };
        self.agents_beside_are(workspace, Ok(agents), cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
