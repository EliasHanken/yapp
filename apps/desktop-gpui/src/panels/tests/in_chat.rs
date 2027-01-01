//! An agent's work in its message in the channel: what's said of it, which message it's in, and what
//! of it can be pressed.

use gpui::Modifiers;
use yapp_client_core::agent_doing::AgentDoing;
use yapp_client_core::panels::{PanelPage, PanelShows};
use yapp_domain::MessageId;
use yapp_protocol::agent_doing::{self, AgentDoingDto, AgentDoingKind};
use yapp_protocol::agent_tabs::PanelJobDto;
use yapp_protocol::http::{MessageDto, ReplyRef};

use super::super::in_chat::{Known, Place, said as said_of};
use super::*;
use crate::agent_word::Whose;
use crate::at_work::{Is, Says, Stands};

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

const PAST: Option<RowTone> = Some(RowTone::Good);
const NOW: Option<RowTone> = Some(RowTone::Busy);

type Plan = Vec<(String, Option<RowTone>)>;

/// A page of a job with this plan that says that it's `says`.
fn held((says, tone): (&str, RowTone), plan: Plan) -> PanelPage {
    let past = plan.iter().filter(|(_, tone)| *tone == PAST).count();
    let top = PanelRow {
        note: Some("Ida asked for it. It took 12 minutes".into()),
        value: Some(says.into()),
        value_note: Some(format!("{past} of {} done", plan.len())),
        tone: Some(tone),
        ..PanelRow::new("job")
    };
    let step = |(n, (title, tone)): (usize, (String, Option<RowTone>))| PanelRow {
        title: Some(title),
        tone,
        ..PanelRow::new(format!("step-{n}"))
    };
    let steps = plan.into_iter().enumerate().map(step).collect();
    let now = OffsetDateTime::now_utc();
    PanelPage {
        rev: 1,
        content: vec![
            WidgetNode::Rows { rows: vec![top] },
            WidgetNode::Rows { rows: steps },
        ],
        changed_at: now,
        sent_at: now,
        quiet_since: None,
        ahead: time::Duration::ZERO,
    }
}

const WORKING: (&str, RowTone) = ("Working", RowTone::Busy);

fn plan() -> Plan {
    vec![
        ("Read it".into(), PAST),
        ("Write it".into(), NOW),
        ("Test it".into(), None),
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
    let between = held(WORKING, vec![("Read it".into(), PAST)]);
    let says = of(Some(&between), Some(AgentDoingKind::Running), false).unwrap();
    assert_eq!(says.head.1, "Running a command");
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
fn it_says_how_it_ended() {
    let done = held(("Done", RowTone::Good), vec![("Read it".into(), PAST)]);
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
    let past = (0..5).map(|n| (format!("{n} {long}"), PAST));
    has_page(
        &mut o,
        &tab,
        held(WORKING, past.chain([(long.to_owned(), NOW)]).collect()),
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
