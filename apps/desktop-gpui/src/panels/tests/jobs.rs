//! The tabs of agents' jobs: the way there from the chat, who may keep one or take it out, and who
//! says that an agent may.

use gpui::Modifiers;
use yapp_domain::MessageId;
use yapp_protocol::agent_tabs::{PanelJobDto, TabAgentDto};
use yapp_protocol::http::{MessageDto, ReplyRef};

use yapp_client_core::panels::PanelPage;
use yapp_protocol::panels::RowTone;

use super::super::doing::doing;
use super::*;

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

/// The tab and our own line say what the job is called. Its page doesn't say it once more.
#[gpui::test]
fn a_jobs_page_begins_with_who_asked_for_it(cx: &mut TestAppContext) {
    let (mut o, _) = with_a_job(cx, Role::Member, false);
    for (called, begins_with) in [
        ("Dark theme", "Mira asked for it"),
        ("Another name", "Another name"),
    ] {
        open_nth(&mut o, 0);
        let top = PanelRow {
            title: Some(called.into()),
            note: Some("Mira asked for it".into()),
            value: Some("Working".into()),
            ..PanelRow::new("job")
        };
        let rows = WidgetNode::Rows { rows: vec![top] };
        answers(&mut o, Ok(page(1, vec![rows])));
        let said = said(&mut o);
        let begins = |label: &&String| label.contains("Working");
        let line = said.iter().find(begins).expect("its first line");
        assert!(line.starts_with(begins_with), "{line}");
        o.cx.simulate_keystrokes("escape");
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

/// A check says that a job is done just now. One that was done before its page came isn't.
#[gpui::test]
fn a_job_done_long_ago_isnt_celebrated_again(cx: &mut TestAppContext) {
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
    assert_eq!(shows(&mut o), State::Idle, "it was done before");

    is_connected(&mut o, false);
    assert_eq!(shows(&mut o), State::Idle);
    is_connected(&mut o, true);
    assert_eq!(shows(&mut o), State::Idle);
    answers(&mut o, stands(1, RowTone::Good));
    assert_eq!(shows(&mut o), State::Idle, "nor is it news now");

    // Its page may come before the list says it's over, and both long after it was.
    let over = |o: &mut Opened<'_>, over| {
        o.shell(|s, _, cx| {
            let mut tab = s.panels_here()[0].clone();
            tab.job.as_mut().unwrap().over = over;
            s.panels_listed(s.channel.unwrap(), vec![tab], cx);
        });
    };
    over(&mut o, false);
    let long_ago = stands(2, RowTone::Good).map(|mut page| {
        if let yapp_protocol::panels::PanelAnswer::Page { changed_at, .. } = &mut page {
            *changed_at -= time::Duration::HOUR;
        }
        page
    });
    answers(&mut o, long_ago);
    assert_eq!(shows(&mut o), State::Idle);
    over(&mut o, true);
    assert_eq!(shows(&mut o), State::Idle, "it was done an hour ago");

    // One at work isn't said to be while nobody knows.
    over(&mut o, false);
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
