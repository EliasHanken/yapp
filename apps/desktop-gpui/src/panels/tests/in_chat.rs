//! An agent's work in its message in the channel: what's said of it, which message it's in, and what
//! of it can be pressed.

use gpui::Modifiers;
use yapp_client_core::agent_doing::AgentDoing;
use yapp_client_core::panels::{PanelPage, PanelShows};
use yapp_domain::{DocId, DocPictureId, MessageId};
use yapp_protocol::agent_doing::{self, AgentDoingDto, AgentDoingKind};
use yapp_protocol::agent_tabs::{
    JobDto, JobMadeDto, JobStepDto, MadePageDto, PanelJobDto, StepCountDto, StepStands,
};
use yapp_protocol::http::{MessageDto, ReplyRef};

use super::super::in_chat::{Fetched, Known, Place, said as said_of, what_stays};
use super::*;
use crate::agent_word::Whose;
use crate::at_work::{Is, Says, Stands};

mod at_rest;

fn forge() -> UserDto {
    UserDto {
        bot: true,
        ..person("Forge")
    }
}

fn tab_of(agent: &UserDto, order: MessageId, over: bool) -> PanelDto {
    PanelDto {
        bot: agent.clone(),
        job: Some(PanelJobDto {
            order,
            owner: UserId::new(),
            over,
            kept: false,
            goes_at: None,
        }),
        ..panel("Dark theme")
    }
}

fn one(title: &str, how: StepStands) -> JobStepDto {
    JobStepDto {
        title: title.into(),
        how,
        by: None,
        failed: false,
        instead: None,
        count: None,
    }
}

/// A page whose job has these `steps`, and says that it's `says`.
fn held((says, tone): (&str, RowTone), steps: Vec<JobStepDto>) -> PanelPage {
    let past = steps
        .iter()
        .filter(|s| s.how == StepStands::Past && !s.failed);
    let top = PanelRow {
        note: Some("Ida asked for it. It took 12 minutes".into()),
        value: Some(says.into()),
        value_note: Some(format!("{} of {} done", past.count(), steps.len())),
        tone: Some(tone),
        ..PanelRow::new("job")
    };
    let now = OffsetDateTime::now_utc();
    PanelPage {
        rev: 1,
        content: vec![WidgetNode::Rows { rows: vec![top] }],
        changed_at: now,
        sent_at: now,
        quiet_since: None,
        ahead: time::Duration::ZERO,
        job: Some(JobDto {
            steps,
            made: JobMadeDto {
                pages: Vec::new(),
                hidden: 0,
            },
        }),
    }
}

const WORKING: (&str, RowTone) = ("Working", RowTone::Busy);

fn plan() -> Vec<JobStepDto> {
    vec![
        one("Read it", StepStands::Past),
        one("Write it", StepStands::Now),
        one("Test it", StepStands::Open),
    ]
}

/// What's said of a job with this page while its agent does `kind`.
fn of(page: Option<&PanelPage>, kind: Option<AgentDoingKind>, over: bool) -> Option<Says> {
    let (agent, order) = (forge(), MessageId::new());
    let tab = tab_of(&agent, order, over);
    said_of(&Known {
        place: Place::Chat { is_under: true },
        agent: &agent,
        whose: Whose::Yours,
        tab: page.map(|page| (&tab, Some(page))),
        live: kind.map(|kind| AgentDoing {
            kind,
            helpers: None,
            order,
            since: OffsetDateTime::now_utc(),
        }),
        online: true,
        sent: false,
    })
}

#[test]
fn the_large_line_is_the_step_under_way() {
    let page = held(WORKING, plan());
    let head = |kind| of(Some(&page), kind, false).expect("a job").head.1;
    assert_eq!(head(None), "Write it");
    assert_eq!(head(Some(AgentDoingKind::Running)), "Write it");
    // No step is called what it does now.
    assert_eq!(head(Some(AgentDoingKind::Thinking)), "Thinking");
    assert_eq!(
        head(Some(AgentDoingKind::Compacting)),
        "Making room in its memory"
    );
    assert_eq!(head(Some(AgentDoingKind::WaitingForYes)), "Needs your yes");
    let between = held(WORKING, vec![one("Read it", StepStands::Past)]);
    let says = of(Some(&between), Some(AgentDoingKind::Running), false).unwrap();
    assert_eq!(says.head.1, "Running a command");
}

#[test]
fn a_step_that_counts_says_how_far_it_is() {
    let mut steps = plan();
    steps[1].count = Some(StepCountDto { done: 18, of: 40 });
    let says = of(Some(&held(WORKING, steps)), None, false).unwrap();
    assert_eq!(says.head, (Some(18), "of 40 · Write it".to_owned()));
    assert_eq!(says.steps[1].count, Some((18, Some(40))));
}

#[test]
fn only_steps_that_were_begun_are_shown() {
    let says = of(Some(&held(WORKING, plan())), None, false).unwrap();
    let names: Vec<(&str, Is)> = says.steps.iter().map(|s| (s.name.as_str(), s.is)).collect();
    assert_eq!(names, [("Read it", Is::Done), ("Write it", Is::Going)]);
    assert_eq!(says.far, Some((1, 3)));
    assert!(says.question.is_none() && says.made.is_none());
}

#[test]
fn a_step_that_failed_is_told_with_the_one_done_for_it() {
    let mut steps = plan();
    (steps[0].failed, steps[0].instead) = (true, Some(2));
    let says = of(Some(&held(WORKING, steps.clone())), None, false).unwrap();
    assert_eq!(says.steps[0].is, Is::Failed);
    assert_eq!(says.steps[1].round.as_ref(), Some(&says.steps[0].key));
    steps[1].how = StepStands::Open;
    let says = of(Some(&held(WORKING, steps)), None, false).unwrap();
    assert_eq!(says.head.1, "That didn't work");
}

#[test]
fn it_says_how_it_ended() {
    let done = held(
        ("Done", RowTone::Good),
        vec![one("Read it", StepStands::Past)],
    );
    let says = of(Some(&done), None, true).unwrap();
    assert_eq!(says.stands, Stands::Done);
    assert_eq!(says.head.1, "Done in 12 minutes, 1 step");
    let cut = held(("Cut off", RowTone::Bad), plan());
    let says = of(Some(&cut), None, true).unwrap();
    assert_eq!(says.stands, Stands::Ended { trouble: true });
}

#[test]
fn nothing_is_said_where_nothing_is_known() {
    assert!(of(None, None, false).is_none());
    let says = of(None, Some(AgentDoingKind::Thinking), false).unwrap();
    assert_eq!((says.head.1.as_str(), says.who.as_str()), ("Thinking", ""));
    assert!(says.steps.is_empty() && !says.has_page);
}

fn arrives(o: &mut Opened<'_>, message: MessageDto) {
    let channel_id = message.channel_id;
    let kept = o.cache.apply_messages(vec![message]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx));
    o.run_jobs();
}

fn answer(to: &MessageDto, n: i64, agent: &UserDto, body: &str) -> MessageDto {
    MessageDto {
        reply_to: Some(ReplyRef {
            id: to.id,
            seq: to.seq,
            thread_seq: None,
        }),
        ..message(to.channel_id, n, agent, body)
    }
}

fn does(o: &mut Opened<'_>, order: &MessageDto, agent: &UserDto, kind: Option<AgentDoingKind>) {
    let channel_id = order.channel_id;
    o.shell(|s, _, cx| {
        s.client.pretend_agent_doing(agent_doing::AgentDoing {
            channel_id,
            agent_id: agent.id,
            order: order.id,
            doing: kind.map(|kind| AgentDoingDto {
                kind,
                helpers: None,
                since: OffsetDateTime::now_utc(),
            }),
        });
        s.on_event(Some(ClientEvent::AgentDoingChanged { channel_id }), cx);
    });
    o.cx.run_until_parked();
}

fn has_page(o: &mut Opened<'_>, tab: &PanelDto, page: PanelPage) {
    let channel = o.shell(|s, _, _| s.channel.unwrap());
    o.shell(|s, _, cx| {
        s.panels
            .held
            .insert(PanelKey::from(tab), PanelShows::Page(page));
        s.panels_listed(channel, vec![tab.clone()], cx);
        cx.notify();
    });
    crate::motion::frames::a_second(o.cx);
}

const PROMISE: &str = "I'll add it, on the tab **Dark theme**";

/// From the moment an agent takes something up to its first answer, and then in that one alone.
#[gpui::test]
fn the_work_is_in_the_agents_first_answer(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    arrives(&mut o, order.clone());
    assert!(o.cx.debug_bounds("work-taken-up").is_none());
    let here = vec![agent.clone()];
    o.shell(|s, _, _| s.channel_people.insert(channel, here));
    does(&mut o, &order, &agent, Some(AgentDoingKind::Thinking));
    assert!(o.cx.debug_bounds("work-taken-up").is_some());
    assert!(says(&mut o, "Forge is at work"));
    arrives(&mut o, answer(&order, 3, &agent, PROMISE));
    assert!(
        o.cx.debug_bounds("work-taken-up").is_none(),
        "it's in the message"
    );
    assert!(says(&mut o, "Forge is at work"));
    arrives(&mut o, answer(&order, 4, &agent, "One more thing"));
    let works = |o: &mut Opened<'_>| {
        let all = said(o).into_iter();
        all.filter(|label| label == "Forge is at work").count()
    };
    assert_eq!(works(&mut o), 1);
    does(&mut o, &order, &agent, None);
    assert_eq!(works(&mut o), 0, "it's only a message");
}

#[gpui::test]
fn a_jobs_steps_stand_in_the_message_and_lead_to_its_page(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    has_page(&mut o, &tab, held(WORKING, plan()));
    assert!(says(&mut o, "Write it, going on") && says(&mut o, "Read it, done"));
    assert!(says(&mut o, "Forge (agent)"));
    let row = o.cx.debug_bounds("text-1").map(|at| at.size.height);
    assert!(
        row.is_none_or(|high| high == px(0.0)),
        "the steps say it all"
    );
    let job = o.cx.debug_bounds("work-job").expect("the way to its page");
    o.cx.simulate_click(job.center(), Modifiers::default());
    assert!(tabs(&mut o)[1].1, "its page is open");
}

/// It stays within a narrow window, and all that can be pressed is there for the keys.
#[gpui::test]
fn it_fits_a_narrow_window_and_works_by_the_keys(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, (640.0, 700.0));
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    let long = "A step with very many words that no narrow window has the room for at all, ever";
    let past = (0..5).map(|n| one(&format!("{n} {long}"), StepStands::Past));
    has_page(
        &mut o,
        &tab,
        held(WORKING, past.chain([one(long, StepStands::Now)]).collect()),
    );
    for part in ["work-head", "work-job", "work-steps"] {
        let at = o.cx.debug_bounds(part).expect(part);
        assert!(at.right() <= px(640.0), "{part} ends at {:?}", at.right());
    }
    assert!(says(&mut o, "3 steps done"));
    o.tab_to("3 steps done");
    o.press("enter");
    crate::motion::frames::a_second(o.cx);
    assert!(says(&mut o, "Only the last ones"));
}

/// An agent whose program says no more than that it types is at work on the newest it was asked.
#[gpui::test]
fn one_that_only_types_is_at_work_on_the_newest(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    let me = UserDto {
        id: o.shell(|s, _, _| s.client.user_id()),
        ..person("Ida")
    };
    let atlas = crate::ai_field::made_up::agent("Atlas", me.id, true);
    o.shell(|s, _, cx| s.pretend_agents(vec![atlas.clone()], cx));
    let asks = format!("@{} one", atlas.bot.username);
    let first = message(channel, 1, &me, &asks);
    let second = message(channel, 2, &me, &asks);
    arrives(&mut o, first);
    arrives(&mut o, second.clone());
    let types = |o: &mut Opened<'_>, types| {
        o.shell(|s, _, cx| {
            s.client.pretend_typing(channel, atlas.bot.id, types);
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    let entries = |o: &mut Opened<'_>| {
        let all = said(o).into_iter();
        all.filter(|label| label == "Atlas is at work").count()
    };
    assert_eq!(entries(&mut o), 0);
    types(&mut o, true);
    assert_eq!(entries(&mut o), 1);
    arrives(&mut o, answer(&second, 3, &atlas.bot, "Here it is."));
    assert_eq!(entries(&mut o), 0, "it answered");
}

/// The answer takes the place of what stood there, and nothing over it moves.
#[gpui::test]
fn nothing_jumps_as_the_first_answer_comes(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    let here = vec![agent.clone()];
    o.shell(|s, _, _| s.channel_people.insert(channel, here));
    does(&mut o, &order, &agent, Some(AgentDoingKind::Editing));
    has_page(&mut o, &tab, held(WORKING, plan()));
    let before = o.cx.debug_bounds("work-head").expect("the work");
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    crate::motion::frames::a_second(o.cx);
    let after = o.cx.debug_bounds("work-head").expect("the work");
    let moved = f32::from(after.top() - before.top()).abs();
    assert!(moved < 4.0, "{moved} points");
}

/// An agent that takes it up as one looks comes in softly; with less motion it's there at once.
#[gpui::test]
fn its_first_word_comes_in_softly(cx: &mut TestAppContext) {
    for less in [false, true] {
        let (mut o, channel) = games(cx, &[]);
        o.cx.update(|_, cx| cx.set_reduce_motion(less));
        resize(&mut o, WIDE);
        let agent = forge();
        let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
        arrives(&mut o, order.clone());
        let here = vec![agent.clone()];
        o.shell(|s, _, _| s.channel_people.insert(channel, here));
        crate::motion::frames::a_second(o.cx);
        does(&mut o, &order, &agent, Some(AgentDoingKind::Thinking));
        let mut tops = Vec::new();
        for _ in 0..60 {
            crate::motion::frames::frame(o.cx);
            let at = o.cx.debug_bounds("work-taken-up").expect("its entry");
            tops.push(f32::from(at.top()));
        }
        let steps: Vec<f32> = tops.windows(2).map(|two| (two[1] - two[0]).abs()).collect();
        let moved = steps.iter().filter(|step| **step > 0.1).count();
        assert_eq!(moved > 5, !less, "{tops:?}");
        assert!(steps.iter().all(|step| *step < 30.0), "{tops:?}");
    }
}

/// The tab says that the job is over, and the page that's here is from before that.
#[test]
fn a_job_that_is_over_isnt_said_to_go_on() {
    let says = of(Some(&held(WORKING, plan())), None, true).expect("a job");
    assert_ne!(says.stands, Stands::Going);
}

/// A page that can't be read as a job's says nothing, so the message keeps its words.
#[gpui::test]
fn a_page_that_isnt_understood_hides_no_words(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    assert!(is_seen(&mut o, "text-1"), "before its page is here");
    has_page(&mut o, &tab, held(("Later", RowTone::Unsure), plan()));
    does(&mut o, &order, &agent, Some(AgentDoingKind::Thinking));
    assert!(is_seen(&mut o, "text-1"));
}

/// Whether the words called `selector` are drawn.
fn is_seen(o: &mut Opened<'_>, selector: &'static str) -> bool {
    let at = o.cx.debug_bounds(selector);
    at.is_some_and(|at| at.size.height > px(0.0))
}

const RESULT: &str = "All of it is there. Checked: the whole suite, by yapp-agent";

/// The agent's first answer isn't loaded: the result is no first answer, and its words stay.
#[gpui::test]
fn a_result_keeps_its_words_while_the_first_answer_isnt_loaded(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, true);
    arrives(&mut o, message(channel, 90, &person("Kim"), "Good morning"));
    arrives(&mut o, answer(&order, 91, &agent, RESULT));
    assert!(is_seen(&mut o, "text-1"), "before its page is here");
    has_page(&mut o, &tab, held(("Done", RowTone::Good), plan()));
    assert!(is_seen(&mut o, "text-1"));
}

/// The same with all of it here, and much said in between: only what's near the screen is read.
#[gpui::test]
fn a_result_keeps_its_words_far_below_the_first_answer(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let (agent, kim) = (forge(), person("Kim"));
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, true);
    let first = answer(&order, 2, &agent, PROMISE);
    let result = answer(&order, 203, &agent, RESULT);
    let between = (3..203).map(|n| message(channel, n, &kim, "And what else?"));
    let all = [order, first].into_iter().chain(between).chain([result]);
    let kept = o.cache.apply_messages(all.collect());
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| {
        s.on_event(
            Some(ClientEvent::MessagesChanged {
                channel_id: channel,
            }),
            cx,
        );
    });
    o.run_jobs();
    assert!(is_seen(&mut o, "text-202"), "before its page is here");
    has_page(&mut o, &tab, held(("Done", RowTone::Good), plan()));
    assert!(is_seen(&mut o, "text-202"));
}

/// Somebody deletes the agent's first word. Its result isn't that, and stays.
#[gpui::test]
fn a_result_keeps_its_words_once_the_first_answer_is_deleted(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, true);
    let first = answer(&order, 2, &agent, PROMISE);
    arrives(&mut o, order.clone());
    arrives(&mut o, first.clone());
    arrives(&mut o, answer(&order, 3, &agent, RESULT));
    has_page(&mut o, &tab, held(("Done", RowTone::Good), plan()));
    assert!(is_seen(&mut o, "text-2"), "with the first one there");
    arrives(
        &mut o,
        MessageDto {
            deleted: true,
            body: String::new(),
            rev: 1,
            ..first
        },
    );
    let rows = o.shell(|s, _, _| s.list.as_ref().unwrap().len());
    assert_eq!(rows, 2, "the order and the result");
    assert!(is_seen(&mut o, "text-1"));
}

/// What isn't drawn of the message, as the work says it, isn't read out either.
#[gpui::test]
fn words_that_the_work_stands_for_arent_read_out(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    has_page(&mut o, &tab, held(WORKING, plan()));
    assert!(!is_seen(&mut o, "text-1"));
    let all = said(&mut o);
    let read: Vec<_> = all.iter().filter(|l| l.contains("I'll add it")).collect();
    assert!(read.is_empty(), "{read:?}");
}

/// A server that has the page of one job, and counts how often it was asked for it.
struct Serves {
    page: std::sync::Arc<std::sync::Mutex<PanelPage>>,
    asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Each picture, once it has one.
    picture: std::sync::Arc<std::sync::Mutex<Option<Vec<u8>>>>,
}

impl Serves {
    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The open channel of an app that's connected to such a server, with `tab` and its `page`.
fn served<'a>(cx: &'a mut TestAppContext, first: PanelPage) -> (Opened<'a>, ChannelId, Serves) {
    let serves = Serves {
        page: std::sync::Arc::new(std::sync::Mutex::new(first)),
        asked: std::sync::Arc::default(),
        picture: std::sync::Arc::default(),
    };
    let (page, asked) = (serves.page.clone(), serves.asked.clone());
    let picture = serves.picture.clone();
    let answer = move |request: crate::form::testing::Asked| {
        let is_page = request.path.contains("/panels/");
        let is_picture = request.path.contains("/pictures/");
        let picture = picture.lock().unwrap().clone().filter(|_| is_picture);
        let body = match is_page {
            true => {
                asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let page = page.lock().unwrap().clone();
                let answer = PanelAnswer::Page {
                    rev: page.rev,
                    content: page.content,
                    changed_at: page.changed_at,
                    sent_at: page.sent_at,
                    quiet_since: page.quiet_since,
                    now: None,
                    job: page.job,
                };
                (200, serde_json::to_vec(&answer).expect("an answer"))
            }
            false => match picture {
                Some(picture) => (200, picture),
                None => (
                    403,
                    br#"{"error": {"code": "forbidden", "message": "no"}}"#.to_vec(),
                ),
            },
        };
        async move { body }
    };
    let home = workspace("Home", Role::Member, &["games"]);
    let channel = home.channels[0].id;
    let mut o = crate::shell_fixture::open_served(cx, vec![home], answer);
    o.shell(|s, _, cx| {
        s.connection = yapp_client_core::ConnectionState::Online;
        s.client.pretend_online();
        s.client.pretend_server_has_panels(true);
        s.select_channel(channel, cx);
    });
    o.bring_to_front();
    resize(&mut o, WIDE);
    (o, channel, serves)
}

fn lists(o: &mut Opened<'_>, channel: ChannelId, tab: &PanelDto) {
    o.shell(|s, _, cx| s.panels_listed(channel, vec![tab.clone()], cx));
    o.run_jobs();
}

/// The job ends while one reads further down, more than a minute after its page last changed, so
/// the server tells this app nothing of that page. Back at it, it's over.
#[gpui::test]
fn a_job_that_ended_while_scrolled_away_is_over(cx: &mut TestAppContext) {
    let (mut o, channel, serves) = served(cx, held(WORKING, plan()));
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    lists(&mut o, channel, &tab);
    assert!(says(&mut o, "Write it, going on"));
    let kim = person("Kim");
    let more = (3..203).map(|n| message(channel, n, &kim, "And what else?"));
    o.rt.block_on(o.cache.apply_messages(more.collect()))
        .expect("kept");
    o.shell(|s, _, cx| {
        let channel_id = channel;
        s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx);
        let list = s.list.as_ref().unwrap();
        list.state.scroll_to_end();
        cx.notify();
    });
    o.run_jobs();
    assert!(!says(&mut o, "Write it, going on"), "out of sight");
    o.cx.executor()
        .advance_clock(std::time::Duration::from_secs(180));
    o.run_jobs();
    let mut done = held(
        ("Done", RowTone::Good),
        vec![one("Read it", StepStands::Past)],
    );
    done.rev = 2;
    *serves.page.lock().unwrap() = done;
    lists(&mut o, channel, &tab_over(&tab));
    o.shell(|s, _, cx| {
        let list = s.list.as_ref().unwrap();
        list.state.scroll_to(gpui::ListOffset {
            item_ix: 0,
            offset_in_item: px(0.0),
        });
        cx.notify();
    });
    o.run_jobs();
    crate::motion::frames::a_second(o.cx);
    o.run_jobs();
    assert!(
        !says(&mut o, "Write it, going on"),
        "asked {}",
        serves.asked()
    );
    assert!(says(&mut o, "Done in 12 minutes, 1 step"));
}

fn tab_over(tab: &PanelDto) -> PanelDto {
    let mut tab = tab.clone();
    tab.job.as_mut().unwrap().over = true;
    tab
}

/// An agent that's gone while it waits for a yes: nothing moves, so nothing draws, and the page is
/// asked for all the same.
#[gpui::test]
fn one_that_vanished_while_it_waited_isnt_waited_for(cx: &mut TestAppContext) {
    let waits = held(("Waits for its owner", RowTone::Warning), plan());
    let (mut o, channel, serves) = served(cx, waits.clone());
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    lists(&mut o, channel, &tab);
    crate::motion::frames::a_second(o.cx);
    let before = serves.asked();
    *serves.page.lock().unwrap() = PanelPage {
        quiet_since: Some(OffsetDateTime::now_utc()),
        ..waits
    };
    for _ in 0..10 {
        o.cx.executor()
            .advance_clock(std::time::Duration::from_secs(30));
        o.cx.run_until_parked();
    }
    o.run_jobs();
    assert!(serves.asked() > before, "asked {before} times in all");
    assert!(says(&mut o, "Forge: Not heard from"));
}

/// What the work doesn't say of the message that changes with the job.
#[test]
fn what_only_the_message_says_stays() {
    let stays = |body| what_stays(body).unwrap_or_default();
    let body = "I'll add it.\n0 of 2 · 1 minute · 2 messages of yours wait · watch it on the tab \
                **Dark theme**\n0 of 2 steps done. See it grow in Docs: `Dark theme`.";
    assert_eq!(
        stays(body),
        "2 messages of yours wait · See it grow in Docs: Dark theme."
    );
    assert_eq!(stays(PROMISE), "");
    assert_eq!(stays("No messages of yours wait"), "");
}

/// It's seen under the work, and read out.
#[gpui::test]
fn the_way_to_its_page_in_docs_stays(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    let body = format!("{PROMISE}\nSee it grow in Docs: `The shop`.");
    arrives(&mut o, answer(&order, 2, &agent, &body));
    assert!(!is_seen(&mut o, "work-stays"));
    has_page(&mut o, &tab, held(WORKING, plan()));
    assert!(is_seen(&mut o, "work-stays") && !is_seen(&mut o, "text-1"));
    let read = said(&mut o);
    let read = read.iter().filter(|l| l.contains("grow in Docs: The shop"));
    assert_eq!(read.count(), 1);
}

/// The page says that nothing was heard of the agent, and after that a word of it came.
#[test]
fn a_newer_word_was_heard_after_all() {
    let ago = |minutes| OffsetDateTime::now_utc() - time::Duration::minutes(minutes);
    let silent = |since| PanelPage {
        quiet_since: Some(since),
        ..held(WORKING, plan())
    };
    let stands = |page, kind| of(Some(&page), kind, false).expect("a job").stands;
    let works = Some(AgentDoingKind::Editing);
    assert_eq!(stands(silent(ago(2)), None), Stands::Quiet);
    assert_eq!(stands(silent(ago(2)), works), Stands::Going);
    assert_eq!(stands(silent(ago(-2)), works), Stands::Quiet);
}

/// An agent that stops without a word doesn't go in one frame; and it's an agent as in any message.
#[gpui::test]
fn one_that_stops_without_an_answer_goes_softly(cx: &mut TestAppContext) {
    for less in [false, true] {
        let (mut o, channel) = games(cx, &[]);
        o.cx.update(|_, cx| cx.set_reduce_motion(less));
        resize(&mut o, WIDE);
        let agent = forge();
        let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
        arrives(&mut o, order.clone());
        let here = vec![agent.clone()];
        o.shell(|s, _, _| s.channel_people.insert(channel, here));
        does(&mut o, &order, &agent, Some(AgentDoingKind::Thinking));
        crate::motion::frames::a_second(o.cx);
        assert!(says(&mut o, "Forge's profile"));
        does(&mut o, &order, &agent, None);
        let mut there = 0;
        for _ in 0..60 {
            crate::motion::frames::frame(o.cx);
            there += usize::from(o.cx.debug_bounds("work-taken-up").is_some());
        }
        assert_eq!(there > 5, !less, "there for {there} frames");
        assert!(there < 40, "it's gone");
        does(&mut o, &order, &agent, Some(AgentDoingKind::Thinking));
        crate::motion::frames::a_second(o.cx);
        assert!(o.cx.debug_bounds("work-taken-up").is_some(), "it's back");
    }
}

/// The page of a job changes often. Only who has it on screen asks for it each time.
#[gpui::test]
fn a_job_out_of_sight_is_asked_for_once_its_back(cx: &mut TestAppContext) {
    let (mut o, channel, serves) = served(cx, held(WORKING, plan()));
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    let kim = person("Kim");
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    lists(&mut o, channel, &tab);
    let more = (3..203).map(|n| message(channel, n, &kim, "And what else?"));
    o.rt.block_on(o.cache.apply_messages(more.collect()))
        .expect("kept");
    let scrolls = |o: &mut Opened<'_>, to: usize| {
        o.shell(|s, _, cx| {
            s.list.as_ref().unwrap().state.scroll_to(gpui::ListOffset {
                item_ix: to,
                offset_in_item: px(0.0),
            });
            cx.notify();
        });
        o.run_jobs();
    };
    let changes = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| s.job_changed(&PanelKey::from(&tab), cx));
        o.run_jobs();
        o.cx.executor()
            .advance_clock(std::time::Duration::from_secs(5));
        o.run_jobs();
    };
    o.shell(|s, _, cx| {
        let channel_id = channel;
        s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx)
    });
    scrolls(&mut o, 190);
    let before = serves.asked();
    changes(&mut o);
    changes(&mut o);
    assert_eq!(serves.asked(), before, "nobody sees it");
    scrolls(&mut o, 0);
    o.cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    o.run_jobs();
    assert_eq!(serves.asked(), before + 1, "once for both");
    changes(&mut o);
    assert_eq!(serves.asked(), before + 2);
}

/// Once the page says how the job ended there's nothing to ask for, and nothing goes on by itself.
#[gpui::test]
fn a_job_that_is_over_is_asked_for_no_more(cx: &mut TestAppContext) {
    let (mut o, channel, serves) = served(cx, held(("Done", RowTone::Good), plan()));
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, true);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    lists(&mut o, channel, &tab);
    let before = serves.asked();
    assert!(before > 0);
    for _ in 0..5 {
        o.cx.executor()
            .advance_clock(std::time::Duration::from_secs(61));
        o.run_jobs();
    }
    assert_eq!(serves.asked(), before);
    assert!(o.shell(|s, _, _| s.panels.in_chat.clock.is_none()));
}

/// A channel in AI mode with your agent Atlas.
fn asks_atlas<'a>(cx: &'a mut TestAppContext) -> (Opened<'a>, ChannelId, UserDto) {
    let (mut o, channel) = games(cx, &[]);
    resize(&mut o, WIDE);
    let me = o.shell(|s, _, _| s.client.user_id());
    let atlas = crate::ai_field::made_up::agent("Atlas", me, true);
    let bot = atlas.bot.clone();
    let here = bot.clone();
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_agents(true);
        s.channel_people.insert(channel, vec![here]);
        s.pretend_agents(vec![atlas], cx);
        s.turn_to_ai(true, window, cx);
    });
    // What's there as one opens the channel doesn't come in.
    crate::motion::frames::a_second(o.cx);
    (o, channel, bot)
}

/// You write `body` in the field and send it, and the server has it as message `n`.
fn sends(o: &mut Opened<'_>, channel: ChannelId, n: i64, body: &str) -> MessageDto {
    o.cx.simulate_input(body);
    o.press("enter");
    o.run_jobs();
    crate::motion::frames::frame(o.cx);
    // Once no Undo holds it any more.
    let then = crate::message_list::now_ms() + 60_000;
    let waits = o.cache.next_outbox(then).expect("read");
    let sent = waits.last().expect("it was queued");
    let me = o.shell(|s, _, _| s.client.user());
    let message = MessageDto {
        client_message_id: sent.client_message_id,
        ..message(channel, n, &me, &sent.body)
    };
    arrives(o, message.clone());
    message
}

fn way(o: &mut Opened<'_>) -> Option<gpui::Bounds<gpui::Pixels>> {
    o.cx.debug_bounds("ball-on-its-way")
}

/// Whether a ball sets out within `frames` from now.
fn sets_out(o: &mut Opened<'_>, frames: usize) -> bool {
    (0..frames).any(|_| {
        crate::motion::frames::frame(o.cx);
        way(o).is_some()
    })
}

/// As you ask an agent in the field, its entry says so soon, its ball goes there, and the work goes
/// on in the same place.
#[gpui::test]
fn what_you_ask_was_sent_and_then_is_taken_up(cx: &mut TestAppContext) {
    let (mut o, channel, bot) = asks_atlas(cx);
    let order = sends(&mut o, channel, 1, "make a start page");
    let field = o.cx.debug_bounds("ask-agent").expect("whom the field asks");
    assert!(way(&mut o).is_none(), "your words go first");
    assert!(sets_out(&mut o, 30));
    let begins = way(&mut o).expect("on its way");
    assert!(begins.size.width < px(30.0) && begins.bottom() > field.top() - px(60.0));
    crate::motion::frames::a_second(o.cx);
    assert!(way(&mut o).is_none(), "it's there");
    assert!(says(&mut o, "Sent to Atlas"));
    assert!(!says(&mut o, "Atlas is at work"));
    let entry = |o: &mut Opened<'_>| o.cx.debug_bounds("work-taken-up").expect("its entry");
    let before = entry(&mut o);
    does(&mut o, &order, &bot, Some(AgentDoingKind::Thinking));
    assert!(!sets_out(&mut o, 30), "it's there already");
    crate::motion::frames::a_second(o.cx);
    assert!(says(&mut o, "Atlas is at work") && !says(&mut o, "Sent to Atlas"));
    assert_eq!(entry(&mut o).origin, before.origin);
    // It starts again, and takes the same up once more.
    does(&mut o, &order, &bot, None);
    crate::motion::frames::a_second(o.cx);
    assert!(!says(&mut o, "Sent to Atlas"), "it had it");
    does(&mut o, &order, &bot, Some(AgentDoingKind::Thinking));
    assert!(!sets_out(&mut o, 30));
}

/// Only what you ask in the field has a ball that sets out from there: not what you come to by
/// scrolling, wrote in another way or on another computer, or what somebody else asked.
#[gpui::test]
fn no_ball_sets_out_for_what_wasnt_asked_in_the_field(cx: &mut TestAppContext) {
    let (mut o, channel, bot) = asks_atlas(cx);
    let me = o.shell(|s, _, _| s.client.user());
    for (n, who) in [(1, me), (2, person("Mira"))] {
        let order = message(channel, n, &who, "@atlas-bot make a start page");
        arrives(&mut o, order.clone());
        does(&mut o, &order, &bot, Some(AgentDoingKind::Thinking));
        assert!(!sets_out(&mut o, 30), "message {n}");
    }
    o.shell(|s, window, cx| s.turn_to_ai(false, window, cx));
    crate::motion::frames::a_second(o.cx);
    let order = sends(&mut o, channel, 3, "and a chart");
    o.shell(|s, window, cx| s.turn_to_ai(true, window, cx));
    does(&mut o, &order, &bot, Some(AgentDoingKind::Thinking));
    assert!(!sets_out(&mut o, 60));
}

/// It's drawn over all of the window, so it isn't while something lies over the chat.
#[gpui::test]
fn no_ball_flies_over_a_dialog(cx: &mut TestAppContext) {
    let (mut o, channel, _) = asks_atlas(cx);
    let covers = |o: &mut Opened<'_>, on: bool| {
        o.shell(|s, window, cx| s.toggle_settings(window, cx));
        assert_eq!(o.shell(|s, _, _| s.window_covered()), on);
    };
    sends(&mut o, channel, 1, "make a start page");
    assert!(sets_out(&mut o, 30));
    covers(&mut o, true);
    assert!(!sets_out(&mut o, 30), "one under way ends");
    covers(&mut o, false);
    assert!(!sets_out(&mut o, 30));
    sends(&mut o, channel, 2, "and a chart");
    covers(&mut o, true);
    assert!(!sets_out(&mut o, 30));
    covers(&mut o, false);
    assert!(!sets_out(&mut o, 60), "nor later");
}

/// What you take back isn't said to have been sent any more.
#[gpui::test]
fn what_was_sent_goes_with_its_message(cx: &mut TestAppContext) {
    let (mut o, channel, _) = asks_atlas(cx);
    let order = sends(&mut o, channel, 1, "make a start page");
    crate::motion::frames::a_second(o.cx);
    assert!(says(&mut o, "Sent to Atlas"));
    let deleted = MessageDto {
        deleted: true,
        body: String::new(),
        rev: 1,
        ..order
    };
    arrives(&mut o, deleted);
    crate::motion::frames::a_second(o.cx);
    assert!(!says(&mut o, "Sent to Atlas"));
    assert!(o.cx.debug_bounds("work-taken-up").is_none());
}

/// What you write to an agent at work may be its yes, which it never takes up. If it was another
/// job, its entry and its ball come once it is.
#[gpui::test]
fn what_an_agent_at_work_is_told_isnt_said_to_be_sent(cx: &mut TestAppContext) {
    let (mut o, channel, bot) = asks_atlas(cx);
    let first = sends(&mut o, channel, 1, "make a start page");
    does(&mut o, &first, &bot, Some(AgentDoingKind::WaitingForYes));
    crate::motion::frames::a_second(o.cx);
    sends(&mut o, channel, 2, "yes");
    assert!(!sets_out(&mut o, 60));
    assert!(!says(&mut o, "Sent to Atlas"));
    let next = sends(&mut o, channel, 3, "and a chart");
    assert!(!sets_out(&mut o, 60));
    assert!(!says(&mut o, "Sent to Atlas"));
    does(&mut o, &first, &bot, None);
    crate::motion::frames::a_second(o.cx);
    assert!(!says(&mut o, "Sent to Atlas"), "nor once it's done");
    does(&mut o, &next, &bot, Some(AgentDoingKind::Thinking));
    assert!(sets_out(&mut o, 30));
    crate::motion::frames::a_second(o.cx);
    does(&mut o, &next, &bot, Some(AgentDoingKind::Running));
    assert!(!sets_out(&mut o, 30), "only once");
}

/// A job makes its picture again and again: only the one that its page names is kept. One that didn't
/// come is asked for again after a while, and not at each frame.
#[gpui::test]
fn only_the_picture_that_is_shown_is_kept(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let [one, two, late] = [(); 3].map(|()| DocPictureId::new());
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let counts = asked.clone();
    let png = a_png();
    let serves = move |request: crate::form::testing::Asked| {
        let is_late = request.path.ends_with(&late.to_string());
        let fails = is_late && counts.fetch_add(1, Ordering::SeqCst) == 0;
        let body = match request.path.contains("/pictures/") && !fails {
            true => (200, png.clone()),
            false => (
                403,
                br#"{"error": {"code": "forbidden", "message": "no"}}"#.to_vec(),
            ),
        };
        async move { body }
    };
    let home = workspace("Home", Role::Member, &["games"]);
    let channel = home.channels[0].id;
    let mut o = crate::shell_fixture::open_served(cx, vec![home], serves);
    o.shell(|s, _, cx| {
        s.connection = yapp_client_core::ConnectionState::Online;
        s.select_channel(channel, cx);
    });
    o.bring_to_front();
    resize(&mut o, WIDE);
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = tab_of(&agent, order.id, false);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    let doc = DocId::new();
    let shown = |o: &mut Opened<'_>, picture| {
        let mut page = held(WORKING, plan());
        page.job.as_mut().unwrap().made.pages = vec![MadePageDto {
            doc,
            title: "The shop".into(),
            picture: Some(picture),
            says: None,
        }];
        has_page(o, &tab, page);
    };
    let shows = |o: &mut Opened<'_>, picture| {
        shown(o, picture);
        o.run_jobs();
    };
    let kept = |o: &mut Opened<'_>| {
        o.shell(|s, _, _| {
            let here = s.panels.in_chat.pictures.iter();
            let here = here.filter(|(_, picture)| matches!(picture, Fetched::Here(_)));
            here.map(|((_, id), _)| *id).collect::<Vec<_>>()
        })
    };
    let passes = |o: &mut Opened<'_>, seconds| {
        let time = std::time::Duration::from_secs(seconds);
        o.cx.executor().advance_clock(time);
        o.shell(|_, _, cx| cx.notify());
        o.run_jobs();
    };
    shows(&mut o, one);
    assert_eq!(kept(&mut o), [one]);
    let drawn = |o: &mut Opened<'_>| {
        let job = (order.id, agent.id);
        let id = o.shell(|s, _, _| s.panels.in_chat.works[&job].as_ref()?.borrow().picture());
        id.map(|picture| DocPictureId::from_uuid(uuid::Uuid::from_u128(picture.id)))
    };
    o.shell(|_, _, cx| cx.notify());
    o.cx.run_until_parked();
    assert_eq!(drawn(&mut o), Some(one));
    // As it's asked for, before any answer: the one before it stands, and doesn't blink.
    shown(&mut o, two);
    o.cx.run_until_parked();
    assert_eq!(drawn(&mut o), Some(one));
    o.run_jobs();
    passes(&mut o, 2);
    passes(&mut o, 2);
    assert_eq!(drawn(&mut o), Some(two));
    assert_eq!(kept(&mut o), [two]);
    shows(&mut o, late);
    passes(&mut o, 2);
    passes(&mut o, 2);
    assert_eq!(asked.load(Ordering::SeqCst), 1, "not in a loop");
    assert_eq!(drawn(&mut o), Some(two), "nothing better is there");
    assert_eq!(kept(&mut o), [two]);
    passes(&mut o, 61);
    passes(&mut o, 2);
    passes(&mut o, 2);
    assert_eq!(drawn(&mut o), Some(late));
    assert_eq!(kept(&mut o), [late]);
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

/// While its work is in sight that says what an agent does, and the line under the field doesn't say it
/// too. It does once one scrolled away from it.
#[gpui::test]
fn the_line_under_the_field_doesnt_repeat_the_work(cx: &mut TestAppContext) {
    let (mut o, channel, atlas) = asks_atlas(cx);
    o.shell(|s, window, cx| s.turn_to_ai(false, window, cx));
    let me = o.shell(|s, _, _| s.client.user());
    let kim = person("Kim");
    let order = message(channel, 1, &me, "@atlas add a dark theme");
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &atlas, PROMISE));
    let tab = tab_of(&atlas, order.id, false);
    does(&mut o, &order, &atlas, Some(AgentDoingKind::Reading));
    has_page(&mut o, &tab, held(WORKING, plan()));
    crate::motion::frames::a_second(o.cx);
    let line = |o: &mut Opened<'_>| o.shell(|s, _, _| s.render_agents_at_work().len());
    assert!(is_seen(&mut o, "work-head"));
    assert_eq!(line(&mut o), 0);
    let more = (3..103).map(|n| message(channel, n, &kim, "And what else?"));
    o.rt.block_on(o.cache.apply_messages(more.collect()))
        .expect("kept");
    o.shell(|s, _, cx| {
        let channel_id = channel;
        s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx)
    });
    scrolls(&mut o, 90);
    assert_eq!(line(&mut o), 1, "nothing else says it");
    scrolls(&mut o, 0);
    assert_eq!(line(&mut o), 0);
    does(&mut o, &order, &atlas, None);
    scrolls(&mut o, 90);
    assert_eq!(line(&mut o), 0, "it does nothing");
}

/// Of a job whose program ended in the middle the page still has what was to come of it.
#[test]
fn a_job_that_was_cut_off_doesnt_say_what_was_to_come() {
    let sentence = |(says, tone): (&str, RowTone), over, words: &str| {
        let mut page = held((says, tone), plan());
        page.content.push(WidgetNode::text(words));
        of(Some(&page), None, over).expect("a job").sentence
    };
    let promise = "You can choose a dark look.";
    for ended in [
        ("Cut off", RowTone::Bad),
        ("Stopped", RowTone::Off),
        ("Not finished", RowTone::Warning),
    ] {
        assert_eq!(sentence(ended, true, promise), None, "{ended:?}");
    }
    let says = |ended, words: &str| sentence(ended, true, words).as_deref() == Some(words);
    assert!(says(("Done", RowTone::Good), promise));
    let open = ("Not finished", RowTone::Warning);
    assert!(says(open, "Needs you: which blue it is"));
    assert!(says(open, "Not all of it is done. Not done: the menus"));
}

fn scrolls(o: &mut Opened<'_>, item_ix: usize) {
    o.shell(|s, _, cx| {
        let list = &s.list.as_ref().unwrap().state;
        let offset_in_item = px(0.0);
        list.scroll_to(gpui::ListOffset {
            item_ix,
            offset_in_item,
        });
        cx.notify();
    });
    crate::motion::frames::a_second(o.cx);
}

/// An agent has two jobs far from each other. The line leaves it to the work in sight only if that's
/// of the job that the line speaks of, which is the older one under way.
#[gpui::test]
fn the_line_under_the_field_goes_by_the_job(cx: &mut TestAppContext) {
    let (mut o, channel, atlas) = asks_atlas(cx);
    o.shell(|s, window, cx| s.turn_to_ai(false, window, cx));
    let me = o.shell(|s, _, _| s.client.user());
    let kim = person("Kim");
    let first = message(channel, 1, &me, "@atlas add a dark theme");
    let second = message(channel, 103, &me, "@atlas and a light one");
    arrives(&mut o, first.clone());
    arrives(&mut o, answer(&first, 2, &atlas, PROMISE));
    let between = (3..103).map(|n| message(channel, n, &kim, "And what else?"));
    o.rt.block_on(o.cache.apply_messages(between.collect()))
        .expect("kept");
    arrives(&mut o, second.clone());
    arrives(&mut o, answer(&second, 104, &atlas, PROMISE));
    let has = |o: &mut Opened<'_>, first_says: (&str, RowTone), first_over| {
        let tabs = [(&first, first_says, first_over), (&second, WORKING, false)];
        o.shell(|s, _, cx| {
            let tabs = tabs.map(|(order, says, over)| {
                let tab = tab_of(&atlas, order.id, over);
                let page = PanelShows::Page(held(says, plan()));
                s.panels.held.insert(PanelKey::from(&tab), page);
                tab
            });
            s.panels_listed(channel, tabs.to_vec(), cx);
            cx.notify();
        });
        crate::motion::frames::a_second(o.cx);
    };
    let line = |o: &mut Opened<'_>| {
        assert!(is_seen(o, "work-head"));
        o.shell(|s, _, _| s.render_agents_at_work().len())
    };
    does(&mut o, &second, &atlas, Some(AgentDoingKind::Reading));
    for ended in [
        ("Done", RowTone::Good),
        ("Stopped", RowTone::Off),
        ("Cut off", RowTone::Bad),
    ] {
        has(&mut o, ended, true);
        scrolls(&mut o, 0);
        assert_eq!(line(&mut o), 1, "{ended:?} is all that one sees");
        scrolls(&mut o, 102);
        assert_eq!(line(&mut o), 0, "{ended:?}");
    }
    does(&mut o, &first, &atlas, Some(AgentDoingKind::Editing));
    has(&mut o, WORKING, false);
    assert!(first.id < second.id);
    scrolls(&mut o, 0);
    assert_eq!(line(&mut o), 0, "it's the first one's");
    scrolls(&mut o, 102);
    assert_eq!(line(&mut o), 1, "the line speaks of the first one");
}

fn a_png() -> Vec<u8> {
    let mut png = Vec::new();
    image::RgbaImage::new(2, 2)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("a picture");
    png
}

/// The page of a job that's done, and made `picture` of `doc`.
fn done_with(doc: DocId, picture: DocPictureId) -> PanelPage {
    let mut page = held(("Done", RowTone::Good), plan());
    page.job.as_mut().unwrap().made.pages = vec![MadePageDto {
        doc,
        title: "The shop".into(),
        picture: Some(picture),
        says: None,
    }];
    page
}

fn picture_of(o: &mut Opened<'_>, job: (MessageId, UserId)) -> Option<DocPictureId> {
    let shown = o.shell(|s, _, _| s.panels.in_chat.works[&job].as_ref()?.borrow().picture());
    shown.map(|picture| DocPictureId::from_uuid(uuid::Uuid::from_u128(picture.id)))
}

/// Nothing else draws the chat once a job is over, and its picture is asked for again all the same.
#[gpui::test]
fn a_picture_that_didnt_come_is_asked_for_again_by_itself(cx: &mut TestAppContext) {
    let picture = DocPictureId::new();
    let (mut o, channel, serves) = served(cx, done_with(DocId::new(), picture));
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    lists(&mut o, channel, &tab_of(&agent, order.id, true));
    let passes = |o: &mut Opened<'_>, seconds| {
        let time = std::time::Duration::from_secs(seconds);
        o.cx.executor().advance_clock(time);
        o.run_jobs();
    };
    // Until what looks after the job itself has stopped, which draws once more.
    for _ in 0..4 {
        passes(&mut o, 61);
    }
    assert_eq!(picture_of(&mut o, (order.id, agent.id)), None);
    assert!(o.shell(|s, _, _| {
        let mut all = s.panels.in_chat.pictures.values();
        all.any(|one| matches!(one, Fetched::Failed(_)))
    }));
    assert!(o.shell(|s, _, _| s.panels.in_chat.clock.is_none()));
    *serves.picture.lock().unwrap() = Some(a_png());
    passes(&mut o, 61);
    o.run_jobs();
    assert_eq!(picture_of(&mut o, (order.id, agent.id)), Some(picture));
}

/// The picture of one page never stands for another's that didn't come: only while that's on its way.
#[gpui::test]
fn a_picture_of_another_page_goes_if_the_next_doesnt_come(cx: &mut TestAppContext) {
    let [one, other, again] = [(); 3].map(|()| DocPictureId::new());
    let [page, next] = [(); 2].map(|()| DocId::new());
    let (mut o, channel, serves) = served(cx, done_with(page, one));
    *serves.picture.lock().unwrap() = Some(a_png());
    let agent = forge();
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let job = (order.id, agent.id);
    let tab = tab_of(&agent, order.id, true);
    arrives(&mut o, order.clone());
    arrives(&mut o, answer(&order, 2, &agent, PROMISE));
    lists(&mut o, channel, &tab);
    o.run_jobs();
    crate::motion::frames::a_second(o.cx);
    assert_eq!(picture_of(&mut o, job), Some(one));
    *serves.picture.lock().unwrap() = None;
    // Of the same page it stays, also if the next one doesn't come.
    has_page(&mut o, &tab, done_with(page, again));
    o.run_jobs();
    crate::motion::frames::a_second(o.cx);
    assert_eq!(picture_of(&mut o, job), Some(one));
    o.shell(|s, _, cx| {
        let shows = PanelShows::Page(done_with(next, other));
        s.panels.held.insert(PanelKey::from(&tab), shows);
        cx.notify();
    });
    o.cx.run_until_parked();
    assert_eq!(picture_of(&mut o, job), Some(one), "the next is on its way");
    o.run_jobs();
    crate::motion::frames::a_second(o.cx);
    assert_eq!(picture_of(&mut o, job), None);
}

/// Why it was cut off is said in the server's words, and in nobody else's.
#[test]
fn a_job_that_was_cut_off_says_why() {
    let why = |(says, tone): (&str, RowTone), note: &str| {
        let mut page = held((says, tone), plan());
        let WidgetNode::Rows { rows } = &mut page.content[0] else {
            panic!("its top");
        };
        rows[0].note = Some(format!("Ida asked for it. {note}"));
        of(Some(&page), None, true).expect("a job").sentence
    };
    let known = "Its program ended in the middle";
    let cut = ("Cut off", RowTone::Bad);
    assert_eq!(why(cut, known).as_deref(), Some(known));
    assert_eq!(why(cut, "Write to me on my page"), None);
    assert_eq!(
        why(cut, "Its program ended in the middle. Write to me"),
        None
    );
    assert_eq!(why(("Stopped", RowTone::Off), "Ida stopped it"), None);
    assert_eq!(why(("Done", RowTone::Good), known), None);
}
