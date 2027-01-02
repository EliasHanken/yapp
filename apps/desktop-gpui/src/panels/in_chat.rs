//! An agent's work in the channel, in the agent's own message: the first one that answers the message
//! which began the job. Before that one is there, it stands under the message that began it.
//!
//! The page of the job's tab says how it stands, and the live word what goes on right now
//! ([`said`]); `at_work.rs` draws it. Without a page there's only the word.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderImage, Styled as _, Task, Window, canvas, div, px,
};
use time::OffsetDateTime;
use yapp_client_core::agent_doing::AgentDoing;
use yapp_client_core::cache::MessageView;
use yapp_client_core::cards;
use yapp_client_core::panels::{PanelKey, PanelPage, PanelShows, a_moment};
use yapp_client_core::{ClientError, ConnectionState, format};
use yapp_domain::{DocId, DocPictureId, MessageId, UserId, mentions_bot};
use yapp_protocol::agent_doing::AgentDoingKind;
use yapp_protocol::agent_tabs::{JobMadeDto, MadePageDto};
use yapp_protocol::http::UserDto;
use yapp_protocol::panels::{PanelAnswer, PanelDto};

use super::doing::doing;
use super::work::{self, StepIs};
use super::{ASK_EVERY, closed};
use crate::agent_word::{self, Whose, needs_a_yes};
use crate::ai_field::{JobEnd, Trip};
use crate::at_work::{
    AtWork, Ball, Is, Made, OnPress, Picture, Press, Question, Says, Stands, Step, Work,
};
use crate::ball::{Pattern, State, ball};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::pill;

/// By then a picture has faded into the next one.
const FADED: Duration = Duration::from_secs(1);

/// How high the large line is, with the room over it.
const LARGE_LINE: f32 = 30.0;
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
    pub(super) works: HashMap<Job, Option<Rc<RefCell<Work>>>>,
    /// When the channel was first drawn: what comes later comes as one looks.
    drawn: Option<Instant>,
    /// The balls that are on their way from the field to an entry.
    trips: HashMap<Job, Trip>,
    asked: HashMap<PanelKey, Asked>,
    /// Those who are known to be agents, as only agents have jobs.
    agents: HashSet<UserId>,
    pub(super) pictures: HashMap<(DocId, DocPictureId), Fetched>,
    /// Who was at work under each message when that was drawn last, before a first answer.
    under: HashMap<MessageId, Vec<UserDto>>,
    /// The jobs under way whose work is in sight in what's drawn now: at least its large line, whole.
    in_sight: Rc<RefCell<HashSet<Job>>>,
    /// The messages whose words the work stands for, by their rows, and what of those stays.
    stands_for: HashMap<i64, Option<String>>,
    /// Draws the chat now and then while a job in it isn't over, as each is asked for as it's drawn.
    pub(super) clock: Option<Task<()>>,
    /// Such a job was drawn since that last happened.
    goes: bool,
}

/// A page that's shown in the chat was asked for.
struct Asked {
    at: Instant,
    /// The answer isn't here yet.
    waits: bool,
    /// The job was over by then, so that its page says how it ended.
    over: bool,
    /// Such a page came: there's nothing more to ask for.
    ended: bool,
    /// The page changed since. It's asked for as it's drawn, and not out of sight.
    changed: bool,
    /// It waits a moment before asking, as everyone who sees the page is told at once.
    told: Option<Task<()>>,
}

pub(super) enum Fetched {
    Coming(#[expect(dead_code, reason = "dropped, it stops")] Task<()>),
    Here(Arc<RenderImage>),
    /// It can't be read.
    Not,
    /// It didn't come this time. It's asked for again in a while.
    Failed(Instant),
}

impl InChat {
    /// What was asked for may be old: each is asked for again as it's drawn.
    pub(super) fn may_be_old(&mut self) {
        self.asked.clear();
        (self.pictures).retain(|_, picture| !matches!(picture, Fetched::Failed(_)));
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
    /// How much room it has, and how much of its words is seen, where it comes as one looks.
    came: [f32; 2],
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
    /// You asked it just now, and it hasn't taken it up yet.
    pub sent: bool,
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
        let page = page?;
        Some((page, work::Work::of(page, is_over(tab))?))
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
        if word.is_none() && known.sent {
            says.stands = Stands::Sent;
            says.head.1 = format!("Sent to {}", says.agent);
            return Some(says);
        }
        // It took it up, and that's all that's known.
        word?;
        if waits {
            says.stands = Stands::Waits;
            says.question = Some(question(whose, None));
        }
        return Some(says);
    };
    let over = work.stands.is_over();
    // The page is from before the end, and how that was isn't known yet.
    let ended = !over && known.tab.is_some_and(|(tab, _)| is_over(tab));
    // A newer word was heard after all.
    let silent =
        (page.quiet_since).is_some_and(|since| live.is_none_or(|live| live.since <= since));
    let quiet = !over && (silent || !online);
    says.stands = match (work.stands, live) {
        _ if quiet || ended => Stands::Quiet,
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
        (Stands::Quiet, _) if ended => plain("It has ended".to_owned()),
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
        let why = work.why_cut_off().map(str::to_owned);
        says.sentence = work.sentence.clone().or(why);
        says.not_checked = work.not_checked.clone();
        if says.stands == Stands::Done {
            says.head.1.clone_from(&says.foot);
        }
    }
    says.made = page.job.as_ref().and_then(|job| made(&job.made));
    Some(says)
}

fn is_over(tab: &PanelDto) -> bool {
    tab.job.as_ref().is_some_and(|job| job.over)
}

/// What of the message that changes with a job isn't in its work: where its page is in Docs, and that
/// more was asked meanwhile. The agent's program writes both (`apps/agent/src/job/shown.rs`).
pub(super) fn what_stays(body: &str) -> Option<String> {
    const IN_DOCS: [&str; 4] = [
        "See it grow in Docs: ",
        "The result is at the top of ",
        "The result may not be in ",
        "It's in Docs: ",
    ];
    let in_docs = |line: &str| {
        let from = IN_DOCS.iter().find_map(|words| line.find(words))?;
        Some(format::rendered(&line[from..]).text.to_string())
    };
    let waits = |line: &str| {
        let waits = |part: &&str| {
            let words = part.trim_start_matches(|c: char| c.is_ascii_digit());
            let known = [" message of yours waits", " messages of yours wait"];
            words.len() < part.len() && known.contains(&words)
        };
        line.split(" · ").find(waits).map(str::to_owned)
    };
    let lines = || body.lines().rev();
    let stays: Vec<String> = [lines().find_map(waits), lines().find_map(in_docs)]
        .into_iter()
        .flatten()
        .collect();
    (!stays.is_empty()).then(|| stays.join(" · "))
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

fn made(made: &JobMadeDto) -> Option<Made> {
    let first = first_made(made)?;
    let others = made.pages.len() - 1;
    let others = (others > 0).then(|| format!("{others} more"));
    let hidden = (made.hidden > 0).then(|| format!("{} you can't see", made.hidden));
    let more: Vec<String> = others.into_iter().chain(hidden).collect();
    let name = match first.title.is_empty() {
        true => "A page without a title".to_owned(),
        false => first.title.clone(),
    };
    Some(Made {
        name,
        says: first.says.clone(),
        picture: None,
        more: (!more.is_empty()).then(|| more.join(", ")),
    })
}

/// What's shown of what came of it: the first with a picture, or else the first.
fn first_made(made: &JobMadeDto) -> Option<&MadePageDto> {
    let pictured = made.pages.iter().find(|page| page.picture.is_some());
    pictured.or_else(|| made.pages.first())
}

impl Shell {
    /// The tab of the job that `agent` does for the message `order`, in the open channel.
    fn tab_of_job(&self, (order, agent): Job) -> Option<&PanelDto> {
        self.panels_here().iter().find(|panel| {
            panel.bot.id == agent && panel.job.as_ref().is_some_and(|job| job.order == order)
        })
    }

    /// How the job that `agent` did for `order` in the open channel ended, by its page.
    pub(crate) fn job_ended(&self, order: MessageId, agent: UserId) -> JobEnd {
        let Some(tab) = self.tab_of_job((order, agent)) else {
            return JobEnd::NoPage;
        };
        let held = self.panels.held.get(&PanelKey::from(tab));
        let page = held
            .and_then(PanelShows::page)
            .filter(|_| is_over(tab))
            .and_then(|page| work::Work::read(&page.content, true));
        match page.map(|work| work.stands) {
            Some(work::Stands::Done) => JobEnd::Done,
            Some(stands) if stands.is_over() => JobEnd::Otherwise,
            _ => JobEnd::NotKnown,
        }
    }

    /// Whether `user` is known to be an agent, in this channel or anywhere.
    pub(crate) fn is_an_agent(&self, user: UserId) -> bool {
        self.client.is_agent(user) || self.panels.in_chat.agents.contains(&user)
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

    /// Whether `agent` answers `order` in a message that's here.
    fn has_answered(&self, (order, agent): Job) -> bool {
        let answers = |row: &MessageView| {
            row.author.id == agent && row.reply_to.as_ref().is_some_and(|to| to.id == order)
        };
        (self.list.as_ref()).is_some_and(|list| list.loaded_rows().any(answers))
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
            && !self.has_answered((order, agent));
        it_is.then(|| AgentDoing {
            order,
            kind: AgentDoingKind::Working,
            helpers: None,
            since: OffsetDateTime::now_utc(),
        })
    }

    /// The work that row `ix` is the message of, if it's an agent's first answer to what began a job.
    pub(crate) fn work_in_row(
        &mut self,
        ix: usize,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Option<WorkHere> {
        self.panels.in_chat.stands_for.remove(&row.local_id);
        let job = (row.reply_to.as_ref()?.id, row.author.id);
        let list = self.list.as_mut().filter(|_| row.author.bot)?;
        if !list.is_first_answer(ix, job.0, job.1) {
            return None;
        }
        let before = ix.checked_sub(1).and_then(|before| list.row(before));
        let is_under = before.is_some_and(|before| before.id == Some(job.0));
        let mut here = self.render_work_here(job, &row.author, Place::Chat { is_under }, cx)?;
        // Any other message says something of its own, as what came of the job.
        here.says_it_all &= self.names_its_tab(row);
        if here.says_it_all {
            let stays = what_stays(&row.body);
            let line = stays.clone().map(|words| {
                let t = self.theme;
                let line = div().debug_selector(|| "work-stays".into());
                let line = line
                    .text_size(px(t.size.caption))
                    .text_color(t.colors.muted);
                line.pb(Theme::space(1)).child(words)
            });
            here.work = div().child(here.work).children(line).into_any_element();
            self.panels.in_chat.stands_for.insert(row.local_id, stays);
        }
        Some(here)
    }

    /// `row` as it's read out: what the work in it says isn't said twice.
    pub(crate) fn as_read_out<'a>(&self, row: &'a MessageView) -> Cow<'a, MessageView> {
        match self.panels.in_chat.stands_for.get(&row.local_id) {
            Some(stays) => Cow::Owned(MessageView {
                body: stays.clone().unwrap_or_default(),
                ..row.clone()
            }),
            None => Cow::Borrowed(row),
        }
    }

    /// Under the message `row`: each agent that took it up and hasn't answered yet.
    pub(crate) fn render_taken_up(
        &mut self,
        ix: usize,
        row: &MessageView,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = cx.background_executor().now();
        self.panels.in_chat.drawn.get_or_insert(now);
        // They'd be drawn over that too.
        if self.window_covered() {
            self.panels.in_chat.trips.clear();
        }
        let (Some(channel), Some(order)) = (self.channel, row.id) else {
            return Vec::new();
        };
        let mut agents = self.client.agents_doing_for(channel, order);
        agents.extend(self.types_for(row));
        let mut agents = self.with_asked(row, agents, cx);
        let before = self.panels.in_chat.under.remove(&order).unwrap_or_default();
        if agents.is_empty() && before.is_empty() {
            return Vec::new();
        }
        let mut waits = |agent: &UserId| {
            let list = self.list.as_mut();
            list.is_some_and(|list| !list.is_answered(ix, order, *agent))
        };
        agents.retain(&mut waits);
        let gone = before.into_iter();
        let gone = gone.filter(|one| !agents.contains(&one.id) && waits(&one.id));
        let gone: Vec<UserDto> = gone.collect();
        self.ask_who_they_are(channel, &agents, cx);
        let who = |agent: &UserId| self.node_reader(channel).person(*agent).cloned();
        let here: Vec<UserDto> = agents.iter().filter_map(who).collect();
        let all = here.into_iter().map(|agent| (agent, true));
        let all: Vec<_> = all
            .chain(gone.into_iter().map(|one| (one, false)))
            .collect();
        let entry = |(agent, works): (UserDto, bool)| {
            let job = (order, agent.id);
            let here = match works {
                true => self.render_work_here(job, &agent, UNDER, cx)?,
                false => self.render_going(job, &agent, cx)?,
            };
            let under = self.panels.in_chat.under.entry(order).or_default();
            under.push(agent.clone());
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
            let [came, seen] = here.came;
            let words = div().flex_1().min_w_0().opacity(seen.min(came));
            let words = words.child(head).child(here.work);
            let entry = div().debug_selector(|| "work-taken-up".into());
            let entry = entry.mb(px(-ENTRY * (1.0 - came)));
            let entry = entry.flex().gap(Theme::space(3)).mx(Theme::space(2));
            let entry = entry.px(Theme::space(2)).pt(px(t.layout.message_group_gap));
            let id = format!("work-picture-{order}-{}", agent.id);
            let id = gpui::SharedString::from(id).into();
            let ball = self.opens_profile(id, &agent, here.ball, cx);
            // One that's on its way is seen all along.
            let ball = div().flex_none().opacity(came).child(ball);
            Some(entry.child(ball).child(words).into_any_element())
        };
        all.into_iter().filter_map(entry).collect()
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
            self.look_at_job(key, is_over(tab), cx);
        }
        let owner = tab.as_ref().and_then(|tab| Some(tab.job.as_ref()?.owner));
        // Without a tab it's whoever wrote what began it.
        let owner = owner.or_else(|| {
            let mut rows = self.list.as_ref()?.loaded_rows();
            Some(rows.find(|row| row.id == Some(order))?.author.id)
        });
        self.ask_who_they_are(channel, owner.as_slice(), cx);
        let sent = place == UNDER && self.is_only_sent(order, agent.id);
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
        let mut says = said(&Known {
            sent,
            place,
            agent,
            whose,
            tab: tab.as_ref().map(|tab| (tab, page)),
            live,
            online,
        })?;
        let over = !matches!(says.stands, Stands::Sent | Stands::Going | Stands::Waits);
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
        let read = tab.as_ref().zip(page);
        let says_it_all =
            read.is_some_and(|(tab, page)| work::Work::of(page, is_over(tab)).is_some());
        let made = page
            .and_then(|page| first_made(&page.job.as_ref()?.made))
            .cloned();
        if let (Some(here), Some(made)) = (&mut says.made, &made)
            && let Some(id) = made.picture
        {
            here.picture = match self.picture_made(made.doc, id, cx) {
                Some(picture) => picture,
                None => self.picture_until_then(job, place, (made.doc, id)),
            };
        }
        let now = cx.background_executor().now();
        let begins =
            place == UNDER && (self.panels.in_chat.drawn).is_some_and(|drawn| now >= drawn + OPENS);
        if place == UNDER
            && let Some(trip) = self.ball_sets_out(order, agent.id, cx)
        {
            self.panels.in_chat.trips.insert(job, trip);
        }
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
        work.borrow_mut().stays(true, now);
        let mut here = self.draw_work(job, work, does, (key, made.map(|made| made.doc)), cx);
        if live.is_some() && !over {
            here.work = (div().relative())
                .child(self.tells_in_sight(job))
                .child(here.work)
                .into_any_element();
        }
        here.says_it_all = says_it_all;
        Some(here)
    }

    /// The word of `agent`, which stopped without an answer, on its way out.
    fn render_going(
        &mut self,
        job: Job,
        agent: &UserDto,
        cx: &mut Context<Self>,
    ) -> Option<WorkHere> {
        let work = self.panels.in_chat.works.get(&job)?.clone()?;
        work.borrow_mut()
            .stays(false, cx.background_executor().now());
        let here = self.draw_work((job.0, agent.id), work, None, (None, None), cx);
        if here.came[0] <= 0.0 {
            self.panels.in_chat.works.remove(&job);
            return None;
        }
        Some(here)
    }

    /// Over the large line of the work of `job`: whether one sees that.
    fn tells_in_sight(&self, job: Job) -> impl IntoElement + use<> {
        let in_sight = self.panels.in_chat.in_sight.clone();
        let tells = move |at: gpui::Bounds<gpui::Pixels>, window: &mut Window, _: &mut App| {
            let seen = window.content_mask().bounds;
            if seen.contains(&at.origin) && at.bottom() <= seen.bottom() {
                in_sight.borrow_mut().insert(job);
            }
        };
        let place = canvas(tells, |_, _, _, _| {});
        place
            .absolute()
            .top_0()
            .left_0()
            .w(px(1.0))
            .h(px(LARGE_LINE))
    }

    pub(crate) fn forget_works_in_sight(&self) {
        self.panels.in_chat.in_sight.borrow_mut().clear();
    }

    /// Whether the work of `agent` for `order` is under way in sight; without one, any of its work.
    pub(crate) fn is_work_in_sight(&self, agent: UserId, order: Option<MessageId>) -> bool {
        let in_sight = self.panels.in_chat.in_sight.borrow();
        match order {
            Some(order) => in_sight.contains(&(order, agent)),
            None => in_sight.iter().any(|(_, who)| *who == agent),
        }
    }

    fn draw_work(
        &self,
        job @ (order, agent): Job,
        work: Rc<RefCell<Work>>,
        does: Option<State>,
        (key, made): (Option<PanelKey>, Option<DocId>),
        cx: &mut Context<Self>,
    ) -> WorkHere {
        let now = cx.background_executor().now();
        let came = work.borrow_mut().came(now, cx.reduce_motion());
        let on_press = self.on_work_pressed(work.clone(), key, made, cx);
        let t = self.theme;
        let side = t.layout.avatar_size;
        let element = AtWork {
            id: format!("work-{order}-{agent}").into(),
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
        WorkHere {
            ball: self.render_working_ball(job, does, now),
            work: div()
                .pt(px(UNDER_NAME - 22.0))
                .child(element)
                .into_any_element(),
            came,
            says_it_all: false,
        }
    }

    /// The agent's ball, as its picture beside its work.
    fn render_working_ball(&self, job: Job, does: Option<State>, now: Instant) -> AnyElement {
        let (order, agent) = job;
        let t = self.theme;
        let side = t.layout.avatar_size;
        let id = format!("work-ball-{order}-{agent}");
        let id = gpui::SharedString::from(id);
        let round = |wide: f32| {
            let dots = ball(id, Pattern::of(agent), does, wide - 2.0, &t.colors);
            let round = div().flex_none().size(px(wide)).rounded_full();
            let round = round.border_1().border_color(t.colors.line).child(dots);
            round.into_any_element()
        };
        let trip = self.panels.in_chat.trips.get(&job);
        match trip.filter(|trip| trip.goes_on(now)) {
            // Its place is empty until it's there.
            Some(trip) => {
                let place = div().relative().flex_none().size(px(side));
                place.child(trip.ball(side, now, round)).into_any_element()
            }
            None => round(side),
        }
    }

    fn on_work_pressed(
        &self,
        work: Rc<RefCell<Work>>,
        tab: Option<PanelKey>,
        made: Option<DocId>,
        cx: &mut Context<Self>,
    ) -> OnPress {
        let shell = cx.entity().downgrade();
        let workspace = self.channel.and_then(|channel| self.workspace_of(channel));
        Rc::new(move |press: Press, window: &mut Window, cx| {
            let _ = shell.update(cx, |shell, cx| {
                match (press, &tab, workspace.zip(made)) {
                    (Press::Job, Some(tab), _) => shell.go_to_panel(tab.clone(), window, cx),
                    (Press::Steps, ..) => {
                        work.borrow_mut().turn_steps(cx.background_executor().now());
                    }
                    (Press::Made, _, Some((workspace, doc))) => {
                        shell.open_doc_at(workspace, doc, None, window, cx);
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
    }

    /// The page of the job on tab `key` is drawn in the chat: it's asked for if it isn't here, once it
    /// changed, and now and then until it came after the job was `over`.
    fn look_at_job(&mut self, key: &PanelKey, over: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let chat = &mut self.panels.in_chat;
        let Some(asked) = chat.asked.get_mut(key) else {
            chat.goes = true;
            self.keep_looking(cx);
            return self.ask_for_job(key, over, cx);
        };
        chat.goes |= !asked.ended;
        if asked.waits || asked.told.is_some() {
            return;
        }
        if asked.changed {
            let key = key.clone();
            asked.told = Some(cx.spawn(async move |this, cx| {
                let wait: Duration = a_moment();
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| this.ask_for_job(&key, over, cx));
            }));
            return;
        }
        let just_over = over && !asked.over;
        let old = self.window_active && now - asked.at >= ASK_EVERY;
        let asks = !asked.ended && (just_over || old);
        if !asked.ended {
            self.keep_looking(cx);
        }
        if asks {
            self.ask_for_job(key, over, cx);
        }
    }

    /// Has the chat drawn every [`ASK_EVERY`], for as long as a job that isn't over is drawn in it: one
    /// that stands still draws nothing by itself, and nobody tells that an agent is gone.
    fn keep_looking(&mut self, cx: &mut Context<Self>) {
        if self.panels.in_chat.clock.is_some() {
            return;
        }
        self.panels.in_chat.clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(ASK_EVERY).await;
                let goes = this.update(cx, |this, cx| {
                    let chat = &mut this.panels.in_chat;
                    let goes = std::mem::take(&mut chat.goes);
                    match goes {
                        true => {
                            crate::wake::rings();
                            cx.notify();
                        }
                        false => chat.clock = None,
                    }
                    goes
                });
                if !goes.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    fn ask_for_job(&mut self, key: &PanelKey, over: bool, cx: &mut Context<Self>) {
        let online = self.client.connection() == ConnectionState::Online;
        let (Some(channel), true, false) = (self.channel, online, self.fixture) else {
            return;
        };
        let now = cx.background_executor().now();
        let asked = Asked {
            at: now,
            waits: true,
            over,
            ended: false,
            changed: false,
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
        asked.ended = asked.over && answer.is_ok();
        match answer {
            Ok(answer) => {
                let before = self.panels.held.remove(key);
                let had_one = before.is_some();
                match PanelShows::after(answer, before, OffsetDateTime::now_utc()) {
                    Some(shows) => {
                        self.panels.held.insert(key.clone(), shows);
                    }
                    None if had_one => asked.changed = true,
                    None => {}
                }
            }
            // It's asked for again in a while. The list says whether the tab is gone.
            Err(e) => log::warn!("loading the page of a job in the chat: {e}"),
        }
        cx.notify();
    }

    /// The server says that the page of tab `key` changed: where it's in sight it's asked for.
    pub(super) fn job_changed(&mut self, key: &PanelKey, cx: &mut Context<Self>) {
        if let Some(asked) = self.panels.in_chat.asked.get_mut(key) {
            asked.changed = true;
            cx.notify();
        }
    }

    /// Picture `id` of `doc`, or none if there is no such picture. Nothing while that isn't known.
    fn picture_made(
        &mut self,
        doc: DocId,
        id: DocPictureId,
        cx: &mut Context<Self>,
    ) -> Option<Option<Picture>> {
        let now = cx.background_executor().now();
        match self.panels.in_chat.pictures.get(&(doc, id)) {
            Some(Fetched::Here(image)) => {
                return Some(Some(Picture {
                    image: image.clone(),
                    id: id.as_uuid().as_u128(),
                }));
            }
            Some(Fetched::Not) => return Some(None),
            Some(Fetched::Coming(_)) => return None,
            Some(Fetched::Failed(at)) if now - *at < ASK_EVERY => return None,
            Some(Fetched::Failed(_)) => {}
            None => {}
        }
        let job = self
            .rt
            .spawn(crate::docs::still(self.client.clone(), doc, id));
        let task = cx.spawn(async move |this, cx| {
            let got = match job.await {
                Ok(Ok(Some(image))) => Fetched::Here(Arc::new(image)),
                Ok(Ok(None)) => Fetched::Not,
                Ok(Err(e)) => {
                    log::warn!("loading a picture of what was made: {e}");
                    Fetched::Failed(cx.background_executor().now())
                }
                Err(_) => Fetched::Failed(cx.background_executor().now()),
            };
            let _ = this.update(cx, |this, cx| {
                // This task ends as its picture takes its place, so that's another one's.
                this.let_go_once_faded(cx);
                if matches!(got, Fetched::Failed(_)) {
                    this.draw_after_a_while(cx);
                }
                this.panels.in_chat.pictures.insert((doc, id), got);
                cx.notify();
            });
        });
        self.panels
            .in_chat
            .pictures
            .insert((doc, id), Fetched::Coming(task));
        None
    }

    /// What didn't come is asked for again as it's drawn, and a job that's over may draw nothing by
    /// itself.
    fn draw_after_a_while(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ASK_EVERY).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// What stands in the work of `job` while picture `id` of `doc` isn't here: the one before it.
    /// One of another page only as long as `id` is on its way, or it would pass for a picture of `doc`.
    fn picture_until_then(
        &self,
        job: Job,
        place: Place,
        (doc, id): (DocId, DocPictureId),
    ) -> Option<Picture> {
        let before = self.picture_drawn(job, place)?;
        let pictures = &self.panels.in_chat.pictures;
        let of_it = DocPictureId::from_uuid(uuid::Uuid::from_u128(before.id));
        let comes = matches!(pictures.get(&(doc, id)), Some(Fetched::Coming(_)));
        (comes || pictures.contains_key(&(doc, of_it))).then_some(before)
    }

    /// The picture in the work of `job` as it's drawn in `place`.
    fn picture_drawn(&self, job: Job, place: Place) -> Option<Picture> {
        let work = match place {
            Place::Chat { .. } => self.panels.in_chat.works.get(&job)?.as_ref(),
            Place::Page => self.panels.open.as_ref()?.work.drawn.as_ref(),
        };
        work?.borrow().picture()
    }

    /// Lets go of old pictures, once the one before has faded out under the next.
    fn let_go_once_faded(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADED).await;
            let _ = this.update(cx, |this, cx| this.let_go_of_pictures(cx));
        })
        .detach();
    }

    /// Gives back the memory of the pictures that no page here names any more, and that aren't drawn
    /// while the next is on its way: a job may make a new one again and again.
    fn let_go_of_pictures(&mut self, cx: &mut Context<Self>) {
        let pages = self.panels.held.values().filter_map(PanelShows::page);
        let jobs = pages.filter_map(|page| page.job.as_ref());
        let made = jobs.flat_map(|job| &job.made.pages);
        let named: HashSet<_> = made
            .filter_map(|page| Some((page.doc, page.picture?)))
            .collect();
        let open = self.panels.open.as_ref();
        let open = open.and_then(|open| open.work.drawn.as_ref());
        let chat = &mut self.panels.in_chat;
        let works = chat.works.values().flatten().chain(open);
        let drawn: HashSet<u128> = works
            .filter_map(|work| Some(work.borrow().picture()?.id))
            .collect();
        let is_old = |picture: &(DocId, DocPictureId)| {
            !named.contains(picture) && !drawn.contains(&picture.1.as_uuid().as_u128())
        };
        for (_, picture) in chat.pictures.extract_if(|picture, _| is_old(picture)) {
            if let Fetched::Here(image) = picture {
                cx.drop_image(image, None);
            }
        }
    }

    /// The channel is left, and the memory of its pictures is given back.
    pub(crate) fn leave_work_in_chat(&mut self, cx: &mut Context<Self>) {
        for (_, picture) in std::mem::take(&mut self.panels.in_chat).pictures {
            if let Fetched::Here(image) = picture {
                cx.drop_image(image, None);
            }
        }
    }

    /// Picture `id` of `doc` is `image`, for pictures of the app.
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn picture_made_for_bench(
        &mut self,
        (doc, id): (DocId, DocPictureId),
        image: Arc<RenderImage>,
    ) {
        let pictures = &mut self.panels.in_chat.pictures;
        pictures.insert((doc, id), Fetched::Here(image));
    }
}
