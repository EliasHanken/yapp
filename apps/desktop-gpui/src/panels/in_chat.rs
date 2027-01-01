//! An agent's work in the channel, in the agent's own message: the first one that answers the message
//! which began the job. Before that one is there, it stands under the message that began it.
//!
//! The page of the job's tab says how it stands, and the live word what goes on right now
//! ([`said`]); `at_work.rs` draws it. Without a page there's only the word.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, Task, Window, div, px,
};
use time::OffsetDateTime;
use yapp_client_core::agent_doing::AgentDoing;
use yapp_client_core::cache::MessageView;
use yapp_client_core::cards;
use yapp_client_core::panels::{PanelKey, PanelPage, PanelShows, a_moment};
use yapp_client_core::{ClientError, ConnectionState};
use yapp_domain::{MessageId, UserId, mentions_bot};
use yapp_protocol::agent_doing::AgentDoingKind;
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::{PanelAnswer, PanelDto};

use super::doing::doing;
use super::work::{self, StepIs};
use super::{ASK_EVERY, closed};
use crate::agent_word::{self, Whose, needs_a_yes};
use crate::at_work::{AtWork, Ball, Is, OnPress, Press, Question, Says, Stands, Step, Work};
use crate::ball::{Pattern, State, ball};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::pill;

/// From the top of the agent's message to the top of its work, past its name.
const UNDER_NAME: f32 = 30.0;

/// Under what began it, where it waits for the agent's first answer.
const UNDER: Place = Place::Chat { is_under: true };

/// What's there this soon after the channel was opened, was there before.
const OPENS: Duration = Duration::from_millis(600);

/// How high an agent's word is with its name, which makes room for itself as it comes.
const ENTRY: f32 = 90.0;

/// A job: the message that began it, and the agent that does it.
type Job = (MessageId, UserId);

/// What's kept of the work that's drawn in the open channel.
#[derive(Default)]
pub(super) struct InChat {
    works: HashMap<Job, Option<Rc<RefCell<Work>>>>,
    /// When the channel was first drawn: what comes later comes as one looks.
    drawn: Option<Instant>,
    asked: HashMap<PanelKey, Asked>,
    /// Those who are known to be agents, as only agents have jobs.
    agents: HashSet<UserId>,
}

/// A page that's shown in the chat was asked for.
struct Asked {
    at: Instant,
    /// The answer isn't here yet.
    waits: bool,
    /// Something happened since: ask once more after the answer.
    again: bool,
    /// It was told that the page changed, and waits a moment before asking.
    told: Option<Task<()>>,
}

impl InChat {
    /// What was asked for may be old: each is asked for again as it's drawn.
    pub(super) fn may_be_old(&mut self) {
        self.asked.clear();
    }
}

/// Where a job's work is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// In the chat: right under what began it, or further down.
    Chat { is_under: bool },
    /// On the job's own page, which is open.
    Page,
}

/// An agent's work, to be put in its message.
pub(crate) struct WorkHere {
    /// In the place of the agent's picture.
    pub(crate) ball: AnyElement,
    pub(crate) work: AnyElement,
    /// How much of it is there, where it comes as one looks.
    came: f32,
    /// It says all that the message does, which changes as the job goes on.
    pub(crate) says_it_all: bool,
}

/// What's known of a job.
pub(super) struct Known<'a> {
    pub place: Place,
    pub agent: &'a UserDto,
    pub whose: Whose<'a>,
    /// What the job is called, and its page if that's here; whether it's over.
    pub tab: Option<(&'a PanelDto, Option<&'a PanelPage>)>,
    pub live: Option<AgentDoing>,
    pub online: bool,
}

/// All that there's to say of a job, by what the server said of it. Nothing if that's nothing.
pub(super) fn said(known: &Known<'_>) -> Option<Says> {
    let Known {
        agent,
        whose,
        live,
        online,
        place,
        ..
    } = *known;
    let name = cards::name(agent).to_owned();
    let page = known.tab.and_then(|(tab, page)| {
        let over = tab.job.as_ref().is_some_and(|job| job.over);
        let page = page?;
        Some((page, work::Work::read(&page.content, over)?))
    });
    let word = live.as_ref().map(|live| agent_word::word(live, whose));
    let asked = match whose {
        // One sees it.
        Whose::Yours if place == (Place::Chat { is_under: true }) => String::new(),
        Whose::Yours => "You asked for it".to_owned(),
        Whose::Of(Some(name)) => format!("{name} asked for it"),
        Whose::Of(None) => String::new(),
    };
    let title = known.tab.map(|(tab, _)| tab.title.clone());
    let who = [title, Some(asked)].into_iter().flatten();
    let who: Vec<String> = who.filter(|words| !words.is_empty()).collect();
    let mut says = Says {
        stands: Stands::Going,
        head: (None, word.clone().unwrap_or_default()),
        agent: name,
        helpers: Pattern::of_helpers(agent.id),
        who: who.join(" · "),
        has_page: known.tab.is_some() && place != Place::Page,
        far: None,
        steps: Vec::new(),
        question: None,
        made: None,
        foot: String::new(),
        sentence: None,
        not_checked: None,
    };
    let waits = live.is_some_and(|live| live.kind == AgentDoingKind::WaitingForYes);
    let Some((page, work)) = page else {
        // It took it up, and that's all that's known.
        word?;
        if waits {
            says.stands = Stands::Waits;
            says.question = Some(question(whose, None));
        }
        return Some(says);
    };
    let over = work.stands.is_over();
    let quiet = !over && (page.quiet_since.is_some() || !online);
    says.stands = match (work.stands, live) {
        _ if quiet => Stands::Quiet,
        (work::Stands::Done, _) => Stands::Done,
        (work::Stands::Stopped, _) => Stands::Ended { trouble: false },
        (work::Stands::Trouble, _) => Stands::Ended { trouble: true },
        // The word is newer than the page.
        (_, Some(_)) if waits => Stands::Waits,
        (work::Stands::Waits, None) => Stands::Waits,
        _ => Stands::Going,
    };
    let plain = |words: String| (None, words);
    says.head = match (says.stands, word) {
        (Stands::Quiet, _) if online => plain("Not heard from".to_owned()),
        (Stands::Quiet, _) => plain("Not connected".to_owned()),
        (Stands::Waits, _) => plain(needs_a_yes(whose)),
        (Stands::Going, word) => headline(&work, live, word),
        _ => plain(work.word.clone()),
    };
    says.far = work.count.filter(|_| !over);
    says.steps = (work.steps.iter())
        .filter_map(|one| step(one, &work.steps))
        .collect();
    if says.stands == Stands::Waits {
        let place = work
            .more
            .clone()
            .filter(|_| work.stands == work::Stands::Waits);
        says.question = Some(question(whose, place));
    }
    let all = work.count.map_or(says.steps.len() as u32, |(_, all)| all);
    if over {
        says.foot = foot(&work.word, work.more.as_deref(), all);
        says.sentence = work.sentence.clone();
        says.not_checked = work.not_checked.clone();
        if says.stands == Stands::Done {
            says.head.1.clone_from(&says.foot);
        }
    }
    Some(says)
}

/// What goes on, on top: the newest step under way. Only what no step is called, as thinking, is said
/// by the live `word`, and what goes on between two steps.
fn headline(
    work: &work::Work,
    live: Option<AgentDoing>,
    word: Option<String>,
) -> (Option<u32>, String) {
    use AgentDoingKind::{Compacting, Thinking};
    let inward = live.is_some_and(|live| matches!(live.kind, Thinking | Compacting));
    let now = work.steps.iter().rfind(|step| step.is == StepIs::Now);
    if let Some(step) = now.filter(|_| !inward) {
        return match step.count {
            Some((done, of)) => (Some(done), format!("of {of} · {}", step.title)),
            None => (None, step.title.clone()),
        };
    }
    let newest = work.steps.iter().rfind(|step| step.is != StepIs::Open);
    let failed = newest.filter(|step| step.failed);
    let failed = failed.map(|_| "That didn't work".to_owned());
    let words = failed.filter(|_| !inward).or(word);
    (None, words.unwrap_or_else(|| work.word.clone()))
}

/// A step that was begun. What's still to come is on the job's page.
fn step(step: &work::Step, all: &[work::Step]) -> Option<Step> {
    let is = match step.is {
        StepIs::Past if step.failed => Is::Failed,
        StepIs::Past => Is::Done,
        StepIs::Now => Is::Going,
        StepIs::Unfinished => Is::Stopped,
        StepIs::Open => return None,
    };
    Some(Step {
        key: step.key.clone(),
        name: step.title.clone(),
        is,
        by: step.by,
        count: step.count.map(|(done, of)| (done, Some(of))),
        round: (all.iter())
            .find(|failed| failed.failed && failed.instead == Some(step.n))
            .map(|failed| failed.key.clone()),
    })
}

fn question(whose: Whose<'_>, place: Option<String>) -> Question {
    let asks = match whose {
        Whose::Yours => "Waiting for your yes".to_owned(),
        Whose::Of(Some(name)) => format!("Waiting for a yes from {name}"),
        Whose::Of(None) => "Waiting for a yes from its owner".to_owned(),
    };
    let place = place.map(|place| match whose {
        Whose::Yours => "The question is at your computer".to_owned(),
        Whose::Of(_) => place,
    });
    Question { asks, place }
}

/// "Done in 24 minutes, 7 steps".
fn foot(word: &str, more: Option<&str>, steps: u32) -> String {
    let took = more.and_then(|more| more.strip_prefix("It took "));
    let how = match (took, more) {
        (Some(took), _) => format!("{word} in {}", took.trim_end_matches('.')),
        (None, Some(more)) => format!("{word}. {}", more.trim_end_matches('.')),
        (None, None) => word.to_owned(),
    };
    match steps {
        0 => how,
        1 => format!("{how}, 1 step"),
        _ => format!("{how}, {steps} steps"),
    }
}

impl Shell {
    /// The tab of the job that `agent` does for the message `order`, in the open channel.
    fn tab_of_job(&self, (order, agent): Job) -> Option<&PanelDto> {
        self.panels_here().iter().find(|panel| {
            panel.bot.id == agent && panel.job.as_ref().is_some_and(|job| job.order == order)
        })
    }

    /// Whether `user` is known to be an agent: it has, or had since this channel was opened, a job
    /// here. Any other bot may be one too.
    pub(crate) fn is_known_agent(&mut self, user: UserId) -> bool {
        let Some(channel) = self.channel else {
            return false;
        };
        let has_job = |panel: &PanelDto| panel.bot.id == user && panel.job.is_some();
        let is_one = self.panels.in_chat.agents.contains(&user)
            || self.is_your_agent(user)
            || self.panels_here().iter().any(has_job)
            || !self.client.agent_doing(channel, user).is_empty();
        if is_one {
            self.panels.in_chat.agents.insert(user);
        }
        is_one
    }

    /// The first message of those here with which `agent` answers `order`.
    fn first_answer(&self, (order, agent): Job) -> Option<i64> {
        let mut rows = self.list.as_ref()?.loaded_rows();
        let answers = |row: &&MessageView| {
            row.author.id == agent && row.reply_to.as_ref().is_some_and(|to| to.id == order)
        };
        rows.find(answers).map(|row| row.local_id)
    }

    /// Your agents that only show themselves as typing, and can only mean `row`: the newest that you
    /// asked them, without an answer yet.
    fn types_for(&self, row: &MessageView) -> Vec<UserId> {
        let (Some(channel), Some(order)) = (self.channel, row.id) else {
            return Vec::new();
        };
        let mut typing = self.client.typing_in(channel);
        typing.retain(|agent| {
            let says_it = !self.client.agent_doing(channel, *agent).is_empty();
            !says_it && self.newest_asked(*agent) == Some(order)
        });
        typing
    }

    /// The newest message with which you ask `agent`, one of yours, for something.
    fn newest_asked(&self, agent: UserId) -> Option<MessageId> {
        if !self.is_your_agent(agent) {
            return None;
        }
        let me = self.client.user_id();
        let agent = self.node_reader(self.channel?).person(agent)?;
        let asks = |row: &&MessageView| {
            row.author.id == me && !row.deleted && mentions_bot(&row.body, &agent.username)
        };
        self.list.as_ref()?.loaded_rows().filter(asks).last()?.id
    }

    /// An agent that only types for `order` is at work on it, and that's all it says.
    fn only_types(&self, agent: UserId, order: MessageId) -> Option<AgentDoing> {
        let types = self.client.typing_in(self.channel?).contains(&agent);
        let it_is = types
            && self.client.agent_doing(self.channel?, agent).is_empty()
            && self.newest_asked(agent) == Some(order)
            && self.first_answer((order, agent)).is_none();
        it_is.then(|| AgentDoing {
            order,
            kind: AgentDoingKind::Working,
            helpers: None,
            since: OffsetDateTime::now_utc(),
        })
    }

    /// The work that `row` is the message of, if it's an agent's first answer to what began a job.
    pub(crate) fn work_in_row(
        &mut self,
        row: &MessageView,
        before: Option<&MessageView>,
        cx: &mut Context<Self>,
    ) -> Option<WorkHere> {
        let job = (row.reply_to.as_ref()?.id, row.author.id);
        if !row.author.bot || self.first_answer(job) != Some(row.local_id) {
            return None;
        }
        let is_under = before.is_some_and(|before| before.id == Some(job.0));
        self.render_work_here(job, &row.author, Place::Chat { is_under }, cx)
    }

    /// Under the message `row`: each agent that took it up and hasn't answered yet.
    pub(crate) fn render_taken_up(
        &mut self,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = cx.background_executor().now();
        self.panels.in_chat.drawn.get_or_insert(now);
        let (Some(channel), Some(order)) = (self.channel, row.id) else {
            return Vec::new();
        };
        let mut agents = self.client.agents_doing_for(channel, order);
        agents.extend(self.types_for(row));
        agents.retain(|agent| self.first_answer((order, *agent)).is_none());
        self.ask_who_they_are(channel, &agents, cx);
        let who = |agent: &UserId| self.node_reader(channel).person(*agent).cloned();
        let agents: Vec<UserDto> = agents.iter().filter_map(who).collect();
        let entry = |agent: UserDto| {
            let here = self.render_work_here((order, agent.id), &agent, UNDER, cx)?;
            let t = self.theme;
            let official = self.is_official(&agent, cx);
            let head = div()
                .h(px(22.0))
                .flex()
                .items_baseline()
                .gap(Theme::space(2));
            let name = div().text_size(px(t.size.body));
            let name = name.font_weight(gpui::FontWeight::SEMIBOLD);
            let head = head.child(name.child(cards::name(&agent).to_owned()));
            let head = head.child(pill::agent_tag(official, &t));
            let words = div().flex_1().min_w_0().child(head).child(here.work);
            let came = here.came;
            let entry = div().debug_selector(|| "work-taken-up".into());
            let entry = entry.opacity(came).mb(px(-ENTRY * (1.0 - came)));
            let entry = entry.flex().gap(Theme::space(3)).mx(Theme::space(2));
            let entry = entry.px(Theme::space(2)).pt(px(t.layout.message_group_gap));
            Some(entry.child(here.ball).child(words).into_any_element())
        };
        agents.into_iter().filter_map(entry).collect()
    }

    pub(super) fn render_work_here(
        &mut self,
        job: Job,
        agent: &UserDto,
        place: Place,
        cx: &mut Context<Self>,
    ) -> Option<WorkHere> {
        let channel = self.channel?;
        let (order, _) = job;
        let tab = self.tab_of_job(job).cloned();
        let me = self.client.user_id();
        let tab = tab.filter(|tab| !closed(tab, me));
        let key = tab.as_ref().map(PanelKey::from);
        // The open page is asked for by itself.
        if let (Some(key), Some(tab), Place::Chat { .. }) = (&key, &tab, place) {
            self.look_at_job(key, tab.job.as_ref().is_some_and(|job| job.over), cx);
        }
        let owner = tab.as_ref().and_then(|tab| Some(tab.job.as_ref()?.owner));
        // Without a tab it's whoever wrote what began it.
        let owner = owner.or_else(|| {
            let mut rows = self.list.as_ref()?.loaded_rows();
            Some(rows.find(|row| row.id == Some(order))?.author.id)
        });
        self.ask_who_they_are(channel, owner.as_slice(), cx);
        let reader = self.node_reader(channel);
        let whose = match owner {
            Some(owner) if owner == me => Whose::Yours,
            owner => Whose::Of(owner.and_then(|o| reader.person(o)).map(cards::name)),
        };
        let held = key.as_ref().and_then(|key| self.panels.held.get(key));
        let page = held.and_then(PanelShows::page);
        let online = self.connection == ConnectionState::Online;
        let live = self.doing_for(channel, agent.id, order);
        let live = live.or_else(|| self.only_types(agent.id, order));
        let live = live.filter(|_| online);
        let says = said(&Known {
            place,
            agent,
            whose,
            tab: tab.as_ref().map(|tab| (tab, page)),
            live,
            online,
        })?;
        let over = says.stands != Stands::Going && says.stands != Stands::Waits;
        let does = match (live.filter(|_| !over), &tab) {
            _ if says.stands == Stands::Done => Some(State::Finished),
            (Some(live), _) => Some(agent_word::state(&live, whose)),
            (None, Some(tab)) => {
                let yours = whose == Whose::Yours;
                // A page from before the connection was lost may say what isn't so any more.
                let open = self.panels.open.as_ref();
                let old = place == Place::Page && open.is_some_and(|open| open.old);
                doing(
                    tab,
                    page.filter(|_| online && !old),
                    yours,
                    OffsetDateTime::now_utc(),
                )
            }
            (None, None) => None,
        };
        let says_it_all = page.is_some();
        let now = cx.background_executor().now();
        let begins =
            place == UNDER && (self.panels.in_chat.drawn).is_some_and(|drawn| now >= drawn + OPENS);
        let kept = match place {
            Place::Chat { .. } => self.panels.in_chat.works.entry(job).or_default(),
            Place::Page => &mut self.panels.open.as_mut()?.work.drawn,
        };
        if let Some(work) = kept {
            work.borrow_mut().say(says.clone(), now);
        }
        let new = || match begins {
            true => Work::comes(says, now),
            false => Work::new(says, now),
        };
        let work = kept.get_or_insert_with(|| Rc::new(RefCell::new(new())));
        let work = work.clone();
        let came = work.borrow_mut().came(now, cx.reduce_motion());
        let on_press = self.on_work_pressed(work.clone(), key, cx);
        let t = self.theme;
        let side = t.layout.avatar_size;
        let element = AtWork {
            id: format!("work-{order}-{}", agent.id).into(),
            work,
            ball: Ball {
                middle: [
                    -(f32::from(Theme::space(3)) + side / 2.0),
                    side / 2.0 - UNDER_NAME,
                ],
                half: side / 2.0,
            },
            ground: t.colors.bg,
            theme: t,
            on_press,
        };
        Some(WorkHere {
            ball: self.render_working_ball(job, does),
            work: div()
                .pt(px(UNDER_NAME - 22.0))
                .child(element)
                .into_any_element(),
            came,
            says_it_all,
        })
    }

    /// The agent's ball, as its picture beside its work.
    fn render_working_ball(&self, (order, agent): Job, does: Option<State>) -> AnyElement {
        let t = self.theme;
        let side = t.layout.avatar_size;
        let id = format!("work-ball-{order}-{agent}");
        let dots = ball(
            gpui::SharedString::from(id),
            Pattern::of(agent),
            does,
            side - 2.0,
            &t.colors,
        );
        let round = div().flex_none().size(px(side)).rounded_full();
        let round = round.border_1().border_color(t.colors.line);
        round.child(dots).into_any_element()
    }

    fn on_work_pressed(
        &self,
        work: Rc<RefCell<Work>>,
        tab: Option<PanelKey>,
        cx: &mut Context<Self>,
    ) -> OnPress {
        let shell = cx.entity().downgrade();
        Rc::new(move |press: Press, window: &mut Window, cx| {
            let _ = shell.update(cx, |shell, cx| {
                match (press, &tab) {
                    (Press::Job, Some(tab)) => shell.go_to_panel(tab.clone(), window, cx),
                    (Press::Steps, _) => {
                        work.borrow_mut().turn_steps(cx.background_executor().now());
                    }
                    // Nobody says yet what was made (#1231).
                    (Press::Job, None) | (Press::Made, _) => {}
                }
                cx.notify();
            });
        })
    }

    /// The page of the job on tab `key` is shown in the chat: it's asked for if it isn't here, and
    /// again after a while for as long as the job isn't `over`.
    fn look_at_job(&mut self, key: &PanelKey, over: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let old = match self.panels.in_chat.asked.get(key) {
            None => true,
            Some(asked) => !over && !asked.waits && now - asked.at > ASK_EVERY,
        };
        if old {
            self.ask_for_job(key, cx);
        }
    }

    fn ask_for_job(&mut self, key: &PanelKey, cx: &mut Context<Self>) {
        let online = self.client.connection() == ConnectionState::Online;
        let (Some(channel), true, false) = (self.channel, online, self.fixture) else {
            return;
        };
        let now = cx.background_executor().now();
        let asked = Asked {
            at: now,
            waits: true,
            again: false,
            told: None,
        };
        self.panels.in_chat.asked.insert(key.clone(), asked);
        let held = self.panels.held.get(key).and_then(PanelShows::page);
        let rev = held.map(|page| page.rev);
        let (client, of) = (self.client.clone(), key.clone());
        let job = (self.rt).spawn(async move { client.panel(channel, &of, rev).await });
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let answer = job.await.unwrap_or(Err(ClientError::Closed));
            let _ = this.update(cx, |this, cx| {
                if this.channel == Some(channel) {
                    this.job_answered(&key, answer, cx);
                }
            });
        })
        .detach();
    }

    fn job_answered(
        &mut self,
        key: &PanelKey,
        answer: Result<PanelAnswer, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let Some(asked) = self.panels.in_chat.asked.get_mut(key) else {
            return;
        };
        asked.waits = false;
        let mut again = asked.again;
        match answer {
            Ok(answer) => {
                let before = self.panels.held.remove(key);
                let had_one = before.is_some();
                match PanelShows::after(answer, before, OffsetDateTime::now_utc()) {
                    Some(shows) => {
                        self.panels.held.insert(key.clone(), shows);
                    }
                    None => again |= had_one,
                }
            }
            // It's asked for again in a while. The list says whether the tab is gone.
            Err(e) => log::warn!("loading the page of a job in the chat: {e}"),
        }
        if again {
            self.ask_for_job(key, cx);
        }
        cx.notify();
    }

    /// The server says that the page of tab `key` changed: if it's shown in the chat it's asked for,
    /// after a moment, as everyone who sees it is told at once.
    pub(super) fn job_changed(&mut self, key: &PanelKey, cx: &mut Context<Self>) {
        let Some(asked) = self.panels.in_chat.asked.get_mut(key) else {
            return;
        };
        if asked.waits {
            asked.again = true;
            return;
        }
        if asked.told.is_some() {
            return;
        }
        let key = key.clone();
        asked.told = Some(cx.spawn(async move |this, cx| {
            let wait: Duration = a_moment();
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| this.ask_for_job(&key, cx));
        }));
    }

    /// The channel is left.
    pub(crate) fn leave_work_in_chat(&mut self) {
        self.panels.in_chat = InChat::default();
    }
}
