//! The tabs of agents' jobs: the way there from the chat, who may keep one or take it out, and who
//! says that an agent may.

use gpui::Modifiers;
use yapp_domain::MessageId;
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
use yapp_protocol::agent_tabs::{PanelJobDto, TabAgentDto};
use yapp_protocol::http::{MessageDto, ReplyRef};

use yapp_client_core::panels::PanelPage;
use yapp_protocol::panels::RowTone;

use super::super::doing::doing;
use super::*;
use crate::motion::frames::a_second;

/// A tab of Forge, an agent of `owner`, for the job that `order` began.
pub(super) fn job(order: MessageId, owner: UserId) -> PanelDto {
    PanelDto {
        bot: UserDto {
            bot: true,
            ..person("Forge")
        },
        job: Some(PanelJobDto {
            order,
            owner,
            over: true,
            kept: false,
            goes_at: Some(OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap()),
        }),
        ..panel("Dark theme")
    }
}

/// #games as a `role`, with the tab of a job of somebody else's agent, or of yours.
fn with_a_job<'a>(cx: &'a mut TestAppContext, role: Role, yours: bool) -> (Opened<'a>, ChannelId) {
    let (mut o, channel) = games_as(cx, role, &[]);
    o.shell(|s, _, cx| {
        let owner = if yours {
            s.client.user_id()
        } else {
            UserId::new()
        };
        s.panels_listed(channel, vec![job(MessageId::new(), owner)], cx);
        s.left_at.details_open = true;
        cx.notify();
    });
    resize(&mut o, WIDE);
    (o, channel)
}

pub(super) fn arrives(o: &mut Opened<'_>, message: MessageDto) {
    let channel_id = message.channel_id;
    let kept = o.cache.apply_messages(vec![message]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx));
    o.run_jobs();
}

/// What the menu of the first tab's page offers, by the keyboard.
fn menu(o: &mut Opened<'_>) -> Vec<String> {
    open_nth(o, 0);
    o.tab_to("More");
    o.press("enter");
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let items = tree.with_role("MenuItem").into_iter();
    items.filter_map(|item| item.label.clone()).collect()
}

#[gpui::test]
fn the_message_about_a_job_leads_to_its_tab(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &[]);
    let order = message(channel, 1, &person("Mira"), "@forge add a dark theme");
    let tab = job(order.id, order.author.id);
    let answer = |n, author: &UserDto, body: &str| MessageDto {
        reply_to: Some(ReplyRef {
            id: order.id,
            seq: order.seq,
            thread_seq: None,
        }),
        ..message(channel, n, author, body)
    };
    let says = "I'll add it. 1 of 3 · watch it on the tab **Dark theme**";
    let of_the_job = answer(2, &tab.bot, says);
    // Another of the same agent, and somebody who says the same.
    let another = answer(3, &tab.bot, "Light and Dark are there.");
    let theirs = answer(4, &person("Tom"), says);
    for said in [order.clone(), of_the_job, another, theirs] {
        arrives(&mut o, said);
    }
    let open = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let buttons = tree.with_role("Button").into_iter();
        let named =
            buttons.filter(|b| b.label.as_deref() == Some("Open Dark theme beside the chat"));
        named.count()
    };
    assert_eq!(open(&mut o), 0, "there's no tab");
    o.shell(|s, _, cx| s.panels_listed(channel, vec![tab.clone()], cx));
    o.cx.run_until_parked();
    assert_eq!(open(&mut o), 1);
    let button = o.cx.debug_bounds("open-job-tab").expect("the button");
    o.cx.simulate_click(button.center(), Modifiers::default());
    assert!(o.shell(|s, _, _| s.panel_beside_the_chat().is_some()));
    assert!(tabs(&mut o)[0].1, "the chat is still there");
}

/// What a page of a job says besides how it stands.
fn page_of(says: &str, tone: RowTone, note: &str, steps: &[Option<RowTone>]) -> Vec<WidgetNode> {
    let done = steps.iter().filter(|step| **step == Some(RowTone::Good));
    let top = PanelRow {
        title: Some("Dark theme".into()),
        note: Some(note.into()),
        value: Some(says.into()),
        value_note: Some(format!("{} of {} done", done.count(), steps.len())),
        tone: Some(tone),
        ..PanelRow::new("job")
    };
    let step = |(n, tone): (usize, &Option<RowTone>)| PanelRow {
        title: Some(format!("Do {}", n + 1)),
        tone: *tone,
        ..PanelRow::new(format!("step-{n}"))
    };
    let files = (0..2).map(|n| PanelRow {
        title: Some(format!("src/{n}.css")),
        note: Some("The dark colours.".into()),
        ..PanelRow::new(format!("file-{n}"))
    });
    let mut content = vec![WidgetNode::Rows { rows: vec![top] }];
    if !steps.is_empty() {
        let rows = steps.iter().enumerate().map(step).collect();
        content.push(WidgetNode::Rows { rows });
    }
    content.push(WidgetNode::Rows {
        rows: files.collect(),
    });
    content
}

/// The open job goes on, or it's over.
fn is_over(o: &mut Opened<'_>, over: bool) {
    o.shell(|s, _, cx| {
        let mut tab = s.panels_here()[0].clone();
        tab.job.as_mut().unwrap().over = over;
        s.panels_listed(s.channel.unwrap(), vec![tab], cx);
    });
}

/// The server says what the agent of the open job does, or that it does nothing.
fn does(o: &mut Opened<'_>, kind: Option<AgentDoingKind>) {
    o.shell(|s, _, cx| {
        let tab = s.panels_here()[0].clone();
        let channel_id = s.channel.unwrap();
        s.client.pretend_agent_doing(AgentDoing {
            channel_id,
            agent_id: tab.bot.id,
            order: tab.job.unwrap().order,
            doing: kind.map(|kind| AgentDoingDto {
                kind,
                helpers: None,
                since: OffsetDateTime::now_utc(),
            }),
        });
        s.on_event(Some(ClientEvent::AgentDoingChanged { channel_id }), cx);
    });
}

const PAST: Option<RowTone> = Some(RowTone::Good);
const NOW: Option<RowTone> = Some(RowTone::Busy);

#[gpui::test]
fn a_job_says_what_its_agent_does_right_now(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    open_nth(&mut o, 0);
    is_over(&mut o, false);
    let working = page_of(
        "Working",
        RowTone::Busy,
        "Ida asked for it",
        &[PAST, NOW, None],
    );
    answers(&mut o, Ok(page(1, working)));
    let head = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let heads = tree.with_role("Heading").into_iter();
        let heads: Vec<String> = heads.filter_map(|head| head.label.clone()).collect();
        heads.last().cloned().unwrap_or_default()
    };
    assert_eq!(head(&mut o), "Do 2");
    assert!(says(&mut o, "Do 1, done") && says(&mut o, "Do 2, going on"));
    assert!(says(&mut o, "1 step to come"));
    does(&mut o, Some(AgentDoingKind::Thinking));
    assert_eq!(head(&mut o), "Thinking");
    // Who hears the page is told only when it stands another way.
    assert!(says(&mut o, "Forge is at work"));
    does(&mut o, Some(AgentDoingKind::WaitingForYes));
    assert!(says(&mut o, "Forge: Needs your yes"));
    assert!(says(&mut o, "Waiting for your yes"));
    does(&mut o, None);
    assert_eq!(head(&mut o), "Do 2", "as the page says");
}

#[gpui::test]
fn it_says_for_whom_it_waits_before_what_is_to_come(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, false);
    open_nth(&mut o, 0);
    is_over(&mut o, false);
    let note = "Mira asked for it. The question is at Mira's computer";
    let waits = page_of("Waits for its owner", RowTone::Warning, note, &[NOW, None]);
    answers(&mut o, Ok(page(1, waits)));
    let items: Vec<String> = (a11y_tree::tree(o.cx).with_role("ListItem").into_iter())
        .filter_map(|item| item.label.clone())
        .filter(|item| item.contains("Do ") || item.contains("question"))
        .collect();
    let question = "Waiting for a yes from its owner, The question is at Mira's computer";
    assert_eq!(items, ["Do 1, waits", question]);
    assert!(says(&mut o, "1 step to come"));
}

#[gpui::test]
fn what_is_done_folds_and_opens_by_the_keyboard(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    open_nth(&mut o, 0);
    is_over(&mut o, false);
    let steps = [PAST, PAST, PAST, NOW, None];
    let working = page_of("Working", RowTone::Busy, "Ida asked for it", &steps);
    answers(&mut o, Ok(page(1, working)));
    a_second(o.cx);
    assert!(!says(&mut o, "Do 1") && says(&mut o, "Do 3"));
    o.tab_to("1 step done");
    o.press("enter");
    a_second(o.cx);
    assert!(says(&mut o, "Do 1, done"));
    assert_eq!(focused(&mut o).as_deref(), Some("Only the last ones"));
    o.press("space");
    a_second(o.cx);
    assert!(!says(&mut o, "Do 1"));
    assert!(!says(&mut o, "src/0.css"), "files are closed");
    o.tab_to("2 files changed");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(says(&mut o, "src/0.css"));
}

#[gpui::test]
fn a_long_plan_says_how_many_are_to_come(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    open_nth(&mut o, 0);
    is_over(&mut o, false);
    let mut steps = vec![NOW];
    steps.extend([None; 29]);
    let working = page_of("Working", RowTone::Busy, "Ida asked for it", &steps);
    answers(&mut o, Ok(page(1, working)));
    assert!(!says(&mut o, "Do 5"));
    o.tab_to("29 steps to come");
    o.press("enter");
    o.cx.run_until_parked();
    assert!(says(&mut o, "Do 5") && says(&mut o, "Do 30"));
    assert_eq!(focused(&mut o).as_deref(), Some("29 steps to come"));
}

/// The result comes first, and there's nothing of the plan that isn't on the page.
#[gpui::test]
fn a_job_that_is_done_is_one_card(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    open_nth(&mut o, 0);
    is_over(&mut o, false);
    let steps = [PAST, PAST, NOW];
    let working = page_of("Working", RowTone::Busy, "Ida asked for it", &steps);
    answers(&mut o, Ok(page(1, working)));
    is_over(&mut o, true);
    let note = "Ida asked for it. It took 12 minutes";
    let mut done = page_of("Done", RowTone::Good, note, &[]);
    if let WidgetNode::Rows { rows } = &mut done[0] {
        rows[0].value_note = Some("3 of 3 done".into());
    }
    answers(&mut o, Ok(page(2, done)));
    a_second(o.cx);
    assert!(says(&mut o, "Done in 12 minutes, 3 steps"));
    assert!(!says(&mut o, "Do 3"));
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("Button", "2 files changed"));
}

/// Steps that came, folded and gathered are still at once after that, and with less motion asked
/// for they never move.
#[gpui::test]
fn nothing_is_drawn_once_all_is_in_its_place(cx: &mut TestAppContext) {
    // How often the page is drawn in the next second. The app around it always asks for frames in
    // a test, so those don't tell.
    let drawn = |o: &mut Opened<'_>| {
        let page = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.sections.messages.read(cx).drawn);
        let before = page(o);
        for _ in 0..60 {
            crate::motion::frames::frame(o.cx);
        }
        page(o) - before
    };
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    // After a change the app asks for the tabs again, at a moment of its own, and each answer draws
    // once, on any panel. So does the clock that keeps "just now" true, as a minute starts: in a
    // minute's last second it does so every second here, where time passes faster than by the
    // clock it goes by. Something that moves draws 60 times a second.
    let rests = |o: &mut Opened<'_>| {
        drawn(o);
        (0..6).all(|_| drawn(o) <= 5)
    };
    for less_motion in [false, true] {
        o.cx.update(|_, cx| cx.set_reduce_motion(less_motion));
        open_nth(&mut o, 0);
        is_over(&mut o, true);
        let note = "Ida asked for it";
        let stopped = |rev, steps: &[Option<RowTone>]| {
            Ok(page(rev, page_of("Stopped", RowTone::Off, note, steps)))
        };
        answers(&mut o, stopped(1, &[PAST, NOW, None]));
        assert!(rests(&mut o), "it's there");
        answers(&mut o, stopped(2, &[PAST, PAST, PAST, NOW, None, None]));
        let moved = drawn(&mut o);
        assert_eq!(moved > 5, !less_motion, "drawn {moved} times");
        assert!(rests(&mut o), "all is in its place");
        o.cx.simulate_keystrokes("escape");
    }
}

/// In a narrow window too, all of it is inside the page.
#[gpui::test]
fn a_job_fits_a_narrow_window(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    resize(&mut o, NARROW);
    open_nth(&mut o, 0);
    let stopped = page_of("Stopped", RowTone::Off, "Ida asked for it", &[PAST, NOW]);
    answers(&mut o, Ok(page(1, stopped)));
    let page = o.cx.debug_bounds("panel-page").expect("the page");
    for part in ["job-work", "work-head", "work-step-0-Do 2", "job-files"] {
        let part = o.cx.debug_bounds(part).expect(part);
        assert!(part.left() >= page.left() && part.right() <= page.right());
    }
}

/// Its ball shows only what the page says, and for whom it waits.
#[test]
fn the_ball_of_a_job_does_what_its_page_says() {
    use crate::ball::State;
    let does = |over, tone, quiet: bool, yours| {
        let mut tab = job(MessageId::new(), UserId::new());
        tab.job.as_mut().unwrap().over = over;
        let now = OffsetDateTime::now_utc();
        let top = PanelRow {
            tone: Some(tone),
            ..PanelRow::new("job")
        };
        let page = PanelPage {
            rev: 1,
            content: vec![WidgetNode::Rows { rows: vec![top] }],
            changed_at: now,
            sent_at: now,
            quiet_since: quiet.then_some(now),
            ahead: time::Duration::ZERO,
            job: None,
        };
        assert_eq!(doing(&tab, None, yours, now), None, "nothing is known");
        let later = doing(&tab, Some(&page), yours, now + time::Duration::MINUTE);
        assert_ne!(later, Some(State::Done), "no longer news");
        doing(&tab, Some(&page), yours, now).expect("the page says it")
    };
    use RowTone::{Bad, Busy, Good, Off, Warning};
    assert_eq!(does(false, Busy, false, true), State::Working);
    assert_eq!(does(false, Busy, true, true), State::Idle, "not heard from");
    assert_eq!(does(false, Warning, false, true), State::YourYes);
    assert_eq!(does(false, Warning, false, false), State::Waiting);
    assert_eq!(does(true, Good, false, true), State::Done);
    assert_eq!(does(true, Bad, false, true), State::Stuck);
    for stands in [Warning, Off] {
        assert_eq!(does(true, stands, false, true), State::Idle, "it's over");
    }
}

/// Whoever comes later sees it too, and it stays with the connection gone. What an agent does is
/// known only from a page that's new.
#[gpui::test]
fn a_job_that_is_done_has_its_check(cx: &mut TestAppContext) {
    use crate::ball::{State, tests::SHOWS};
    use yapp_client_core::ConnectionState::{Offline, Online};
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    open_nth(&mut o, 0);
    let stands = |rev, tone| {
        let top = PanelRow {
            tone: Some(tone),
            ..PanelRow::new("job")
        };
        Ok(page(rev, vec![WidgetNode::Rows { rows: vec![top] }]))
    };
    // What it shows a while later: each thing is shown for a moment at least.
    let shows = |o: &mut Opened<'_>| {
        for _ in 0..50 {
            o.cx.executor()
                .advance_clock(std::time::Duration::from_millis(16));
            o.cx.run_until_parked();
        }
        SHOWS.get().expect("a ball")
    };
    let is_connected = |o: &mut Opened<'_>, online: bool| {
        o.shell(|s, _, cx| {
            s.connection = match online {
                true => Online,
                false => Offline { retry_in_ms: 1000 },
            };
            if online {
                s.panels_after_reconnect(cx);
            }
            cx.notify();
        });
    };
    assert_eq!(shows(&mut o), State::Idle, "its page isn't here");
    answers(&mut o, stands(1, RowTone::Good));
    assert_eq!(shows(&mut o), State::Finished);
    is_connected(&mut o, false);
    assert_eq!(shows(&mut o), State::Finished);
    is_connected(&mut o, true);
    assert_eq!(shows(&mut o), State::Finished);
    answers(&mut o, stands(2, RowTone::Bad));
    assert_ne!(shows(&mut o), State::Finished, "it was cut off");

    // One at work isn't said to be while nobody knows.
    is_over(&mut o, false);
    answers(&mut o, stands(3, RowTone::Busy));
    assert_eq!(shows(&mut o), State::Working);
    is_connected(&mut o, false);
    assert_eq!(shows(&mut o), State::Idle, "offline");
    is_connected(&mut o, true);
    assert_eq!(shows(&mut o), State::Idle, "its page is from before");
    answers(&mut o, Err(yapp_client_core::ClientError::Closed));
    assert_eq!(shows(&mut o), State::Idle, "and there's no newer one");
    answers(&mut o, stands(4, RowTone::Busy));
    assert_eq!(shows(&mut o), State::Working);
}

/// Under the settings nobody sees it: the window isn't drawn for it.
#[gpui::test]
fn the_ball_stands_still_under_a_dialog(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    open_nth(&mut o, 0);
    o.shell(|s, _, cx| {
        let mut tab = s.panels_here()[0].clone();
        tab.job.as_mut().unwrap().over = false;
        s.panels_listed(s.channel.unwrap(), vec![tab], cx);
    });
    let top = PanelRow {
        tone: Some(RowTone::Busy),
        ..PanelRow::new("job")
    };
    answers(
        &mut o,
        Ok(page(1, vec![WidgetNode::Rows { rows: vec![top] }])),
    );
    let drawn = |o: &mut Opened<'_>| {
        let messages = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.sections.messages.read(cx).drawn);
        // Whatever comes in with the dialog is there by then.
        o.cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        o.cx.run_until_parked();
        let before = messages(o);
        for _ in 0..60 {
            o.cx.executor()
                .advance_clock(std::time::Duration::from_millis(16));
            o.cx.run_until_parked();
        }
        messages(o) - before
    };
    assert!(drawn(&mut o) > 10, "it's at work");
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    assert!(drawn(&mut o) < 3, "nobody sees it");
    o.shell(|s, window, cx| s.close_modal(window, cx));
    assert!(drawn(&mut o) > 10, "it goes on");
}

#[gpui::test]
fn its_owner_and_who_manages_the_channel_may_keep_it(cx: &mut TestAppContext) {
    for (role, yours, may) in [
        (Role::Owner, false, true),
        (Role::Member, true, true),
        (Role::Member, false, false),
    ] {
        let (mut o, _) = with_a_job(cx, role, yours);
        let offered = menu(&mut o);
        let has = |what: &str| offered.iter().any(|item| item.starts_with(what));
        assert_eq!((has("Keep"), has("Remove")), (may, may), "{offered:?}");
    }
    let (mut o, channel) = with_a_job(cx, Role::Owner, false);
    assert!(says(&mut o, "A job of Forge. Goes on 15 Jan"));
    o.shell(|s, _, cx| {
        let mut kept = s.panels_here()[0].clone();
        kept.job.as_mut().unwrap().kept = true;
        s.panels_listed(channel, vec![kept], cx);
    });
    o.cx.run_until_parked();
    assert!(says(&mut o, "A job of Forge. Kept"));
    assert!(menu(&mut o).iter().any(|item| item == "Don't keep"));
}

/// Taking the yes back takes the tabs along, so that's asked first.
#[gpui::test]
fn who_manages_the_channel_says_which_agents_may(cx: &mut TestAppContext) {
    let (mut o, channel) = with_a_job(cx, Role::Owner, false);
    assert!(!says(&mut o, "Tabs from agents"), "an older server");
    let agent = |o: &mut Opened<'_>, allowed| {
        o.shell(|s, _, cx| {
            let tab = s.panels_here()[0].clone();
            let agent = TabAgentDto {
                installation_id: tab.installation_id,
                bot: tab.bot,
                owner: person("Mira"),
                allowed,
            };
            s.client.pretend_agents_make_tabs(true);
            s.hold_tab_agents(channel, vec![agent]);
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    agent(&mut o, true);
    assert!(says(&mut o, "Tabs from agents"));
    a11y_tree::tree(o.cx).explains(&[
        "Each job gets a tab that everyone here can read: its plan, and the names of the files it \
         changes, with the agent's own words on why.",
    ]);
    let switch = |o: &mut Opened<'_>| {
        let its = o.cx.debug_bounds("tab-agent-Forge").expect("its switch");
        o.cx.simulate_click(its.center(), Modifiers::default());
        o.cx.run_until_parked();
    };
    switch(&mut o);
    assert!(says(&mut o, "No more tabs from Forge in #games?"));
    let ask = a11y_tree::tree(o.cx)
        .nodes
        .into_iter()
        .filter_map(|n| n.description);
    let ask: Vec<String> = ask.collect();
    let goes = "Its tab there goes for everyone";
    assert!(ask.iter().any(|said| said.starts_with(goes)), "{ask:?}");
    o.cx.simulate_keystrokes("escape");
    // A yes costs nothing.
    agent(&mut o, false);
    switch(&mut o);
    assert!(o.shell(|s, _, _| s.confirming.is_none()));

    let (mut o, channel) = with_a_job(cx, Role::Member, true);
    o.shell(|s, _, cx| {
        s.client.pretend_agents_make_tabs(true);
        s.hold_tab_agents(channel, Vec::new());
        cx.notify();
    });
    assert!(!says(&mut o, "Tabs from agents"));
}

/// Whoever's job it is, is an agent, and that's what its tab calls it.
#[gpui::test]
fn the_tab_of_a_job_says_that_its_from_an_agent(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, true);
    open_nth(&mut o, 0);
    let tree = a11y_tree::tree(o.cx);
    let has = |role: &str, label: &str| {
        let all = tree.with_role(role);
        all.iter().any(|one| one.label.as_deref() == Some(label))
    };
    assert!(has("Button", "Forge (agent), about this app"));
    assert!(has("Region", "Dark theme, from Forge, an agent"));
}
