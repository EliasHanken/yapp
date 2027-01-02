//! The ends of the field: pressed twice, with two agents, in little room, and what's heard.

use gpui::{MouseButton, TestAppContext, point};
use time::OffsetDateTime;
use yapp_domain::{ClientMessageId, MessageId, ScheduledMessageId, Tone};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
use yapp_protocol::scheduled::ScheduledMessageDto;

use super::*;

fn works_as(o: &mut Opened<'_>, channel: ChannelId, agent: UserId, kind: AgentDoingKind) {
    let now = AgentDoing {
        channel_id: channel,
        agent_id: agent,
        order: MessageId::new(),
        doing: Some(AgentDoingDto {
            kind,
            helpers: None,
            since: OffsetDateTime::UNIX_EPOCH,
        }),
    };
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.client.pretend_agent_doing(now);
        cx.notify();
    });
    o.cx.run_until_parked();
}

fn asked_id(o: &mut Opened<'_>) -> UserId {
    o.shell(|s, _, _| s.asks_agent().expect("asked").id)
}

fn bodies(o: &mut Opened<'_>) -> Vec<String> {
    o.run_jobs();
    o.shell(|s, _, _| {
        let list = s.list_of(ComposeTarget::Channel).expect("open");
        let rows = (0..list.len()).filter_map(|nth| list.row(nth));
        rows.filter(|row| row.id.is_none())
            .map(|row| row.body)
            .collect()
    })
}

/// A double click on the arrow asks, and doesn't stop what's under way.
#[gpui::test]
fn a_double_click_on_ask_doesnt_stop_the_agent(cx: &mut TestAppContext) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let atlas = asked_id(&mut o);
    works_as(&mut o, channel, atlas, AgentDoingKind::Working);
    o.cx.simulate_input("and the footer");
    settles(&mut o);
    click(&mut o, "send");
    click(&mut o, "send");
    assert_eq!(bodies(&mut o), ["@atlas-bot and the footer"]);
}

/// The arrow was held for its menu and let go beside it: the next press on the button counts.
#[gpui::test]
fn after_holding_the_arrow_the_next_stop_counts(cx: &mut TestAppContext) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas"]);
    settles(&mut o);
    let at = o.cx.debug_bounds("send").expect("drawn").center();
    let none = Modifiers::default();
    o.cx.simulate_mouse_down(at, MouseButton::Left, none);
    o.cx.executor().advance_clock(Duration::from_millis(600));
    o.cx.run_until_parked();
    let beside = at - point(px(100.0), px(120.0));
    o.cx.simulate_mouse_move(beside, MouseButton::Left, none);
    o.cx.simulate_mouse_up(beside, MouseButton::Left, none);
    o.cx.run_until_parked();
    o.press("escape");
    assert!(!o.shell(|s, _, _| s.send_menu.is_open()));
    if asks(&mut o).is_none() {
        o.press(AI);
    }
    let atlas = asked_id(&mut o);
    works_as(&mut o, channel, atlas, AgentDoingKind::Working);
    settles(&mut o);
    click(&mut o, "send");
    assert_eq!(bodies(&mut o), ["@atlas-bot stop"]);
}

/// What the one agent does is read once.
#[gpui::test]
fn what_it_does_is_read_once(cx: &mut TestAppContext) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let atlas = asked_id(&mut o);
    works_as(&mut o, channel, atlas, AgentDoingKind::Reading);
    settles(&mut o);
    assert_eq!(a11y_tree::tree(o.cx).times_said("Reading"), 1);
}

/// That it can't be asked is heard, also while it still works.
#[gpui::test]
fn that_it_cant_be_asked_is_heard_while_it_works(cx: &mut TestAppContext) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let atlas = asked_id(&mut o);
    works_as(&mut o, channel, atlas, AgentDoingKind::Working);
    o.shell(|s, _, cx| {
        let mut atlas = s.agents_to_ask()[0].clone();
        atlas.off = true;
        s.pretend_agents(vec![atlas], cx);
    });
    o.cx.run_until_parked();
    let seen = o.shell(|s, _, cx| s.how_it_goes(cx).map(|(says, _)| says.to_string()));
    assert!(seen.expect("a line").contains("switched off"));
    assert!(a11y_tree::tree(o.cx).times_said("switched off") > 0);
}

/// Each of two agents is told once.
#[gpui::test]
fn two_agents_are_each_told_to_stop_once(cx: &mut TestAppContext) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas", "Forge"]);
    o.press(AI);
    let all: Vec<_> = o.shell(|s, _, _| s.agents_to_ask().iter().map(|a| a.bot.clone()).collect());
    for one in &all {
        works_as(&mut o, channel, one.id, AgentDoingKind::Working);
    }
    for nth in [0, 1, 0] {
        let one = all[nth].clone();
        o.shell(|s, window, cx| s.chose_agent(one, window, cx));
        settles(&mut o);
        click(&mut o, "send");
    }
    assert_eq!(bodies(&mut o).len(), 2);
}

/// The chat's field holds what it has, however narrow.
#[gpui::test]
fn the_chats_field_fits_however_narrow(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.cx.simulate_input("On it");
    let mut wrong = Vec::new();
    for waiting in [0, 12] {
        let one = |_| ScheduledMessageDto {
            id: ScheduledMessageId::new(),
            channel_id: ChannelId::new(),
            client_message_id: ClientMessageId::new(),
            body: "Standup".into(),
            reply_to: None,
            thread_root: None,
            silent: false,
            send_at: OffsetDateTime::UNIX_EPOCH,
            failed: None,
        };
        let all = (0..waiting).map(one).collect();
        o.shell(|s, _, cx| {
            s.client.pretend_scheduled(all);
            cx.notify();
        });
        for window in (348..=1200).step_by(20) {
            o.cx.simulate_resize(size(px(window as f32), px(800.0)));
            settles(&mut o);
            let Some(field) = o.cx.debug_bounds("composer-box") else {
                continue;
            };
            let mut left = field.left();
            for part in [
                "composer-add",
                "composer-scheduled",
                "field-chat",
                "field-ai",
                "send",
            ] {
                let Some(at) = o.cx.debug_bounds(part) else {
                    continue;
                };
                if at.left() < left || at.right() > field.right() {
                    wrong.push(format!(
                        "{part} at {window}, {waiting}: {at:?} in {field:?}"
                    ));
                }
                left = at.right();
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// What's under the field stays in it where the channel has a long name, and says how it goes.
#[gpui::test]
fn the_line_under_it_fits_a_long_name(cx: &mut TestAppContext) {
    let name = "announcements-for-the-whole-house";
    let home = workspace("Home", Role::Member, &[name]);
    let channel = home.channels[0].id;
    let said = message(channel, 1, &person("Ann"), "Who can look?");
    let mut o = open(cx, vec![home], vec![said]);
    o.shell(|s, _, cx| {
        s.select_channel(channel, cx);
        let me = s.client.user_id();
        s.pretend_agents(vec![agent("Atlas", me, false)], cx);
    });
    o.bring_to_front();
    settles(&mut o);
    o.press(AI);
    let mut wrong = Vec::new();
    for window in (560..=1200).step_by(80) {
        o.cx.simulate_resize(size(px(window as f32), px(800.0)));
        settles(&mut o);
        let field = o.cx.debug_bounds("composer-box").expect("drawn");
        let sees = o.cx.debug_bounds("who-sees").expect("drawn");
        let goes =
            o.cx.debug_bounds("how-it-goes")
                .map(|at| f32::from(at.size.width));
        if sees.right() > field.right() || goes.is_none_or(|wide| wide < 60.0) {
            wrong.push(window);
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Where there's no room for both, only how it goes is seen, as a whole. Two halves tell nobody
/// anything.
#[gpui::test]
fn with_little_room_who_sees_it_makes_way(cx: &mut TestAppContext) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas", "Forge"]);
    o.press(AI);
    let atlas = asked_id(&mut o);
    works_as(&mut o, channel, atlas, AgentDoingKind::Reading);
    let (mut whole, mut both, mut alone) = (None, 0, 0);
    for window in (600..=1600).rev().step_by(40) {
        o.cx.simulate_resize(size(px(window as f32), px(800.0)));
        settles(&mut o);
        let goes = o.cx.debug_bounds("how-it-goes").expect("drawn");
        let sees = o.cx.debug_bounds("who-sees").expect("drawn");
        let whole = *whole.get_or_insert(goes.size.width);
        match sees.top() < goes.bottom() {
            true => {
                both += 1;
                assert!(goes.size.width >= whole - px(1.0), "{window}: {goes:?}");
            }
            false => alone += 1,
        }
    }
    assert!(both > 0 && alone > 0, "{both} {alone}");
}

/// A text of some lines goes over to AI without a jump, as an empty field does.
#[gpui::test]
fn with_some_lines_it_is_one_shape_too(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.shell(|s, _, cx| {
        let input = s.composer.input.clone();
        let text = "some words to write here ".repeat(8);
        input.update(cx, |input, cx| input.set_text(text, cx));
    });
    settles(&mut o);
    o.press(AI);
    let mut all = Vec::new();
    for _ in 0..30 {
        all.push(box_height(&mut o).round());
        frame(o.cx);
    }
    let jumps = all.windows(2).any(|two| (two[1] - two[0]).abs() >= 14.0);
    assert!(!jumps, "{all:?}");
}

/// A Stop that's meant at once stops, or it's said that it didn't.
#[gpui::test]
fn a_stop_right_after_turning_to_ai_isnt_lost(cx: &mut TestAppContext) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let atlas = o.shell(|s, _, _| s.asks_agent().expect("asked").id);
    o.press(AI);
    settles(&mut o);
    works_as(&mut o, channel, atlas, AgentDoingKind::Working);
    settles(&mut o);
    // It worked long before; the field turns to it, and 0.4 s later one presses Stop.
    o.press(AI);
    for _ in 0..25 {
        frame(o.cx);
    }
    assert!(a11y_tree::tree(o.cx).has("Button", "Stop Atlas"));
    click(&mut o, "send");
    settles(&mut o);
    let said = a11y_tree::tree(o.cx).times_said("Not stopped") > 0;
    let sent = sent(&mut o);
    assert!(
        said || sent.as_deref() == Some("@atlas-bot stop"),
        "{sent:?}"
    );
}

/// Everything in it fits, empty, with the microphone, in Play, as it asks and in a thread.
#[gpui::test]
fn all_of_it_fits_however_narrow(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_voice_messages(true);
        let home = s.workspaces[0].id;
        s.client.pretend_tone(home, Tone::Play);
        s.focus_composer(window, cx);
        cx.notify();
    });
    let mut wrong = Vec::new();
    for how in ["chat", "AI"] {
        if how == "AI" {
            o.press(AI);
        }
        for window in (348..=1300).step_by(28) {
            o.cx.simulate_resize(size(px(window as f32), px(800.0)));
            settles(&mut o);
            let Some(field) = o.cx.debug_bounds("composer-box") else {
                continue;
            };
            let mut left = field.left();
            for part in [
                "composer-add",
                "composer-voice",
                "composer-emoji",
                "field-chat",
                "field-ai",
                "send",
            ] {
                let Some(at) = o.cx.debug_bounds(part) else {
                    continue;
                };
                if at.left() < left || at.right() > field.right() {
                    wrong.push(format!("{how}: {part} at {window}: {at:?} in {field:?}"));
                }
                left = at.right();
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The ways to send are open, and the arrow is pressed again: it sends, once, and they close.
#[gpui::test]
fn the_arrow_sends_while_its_menu_is_open(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.cx.simulate_input("hello");
    settles(&mut o);
    let at = o.cx.debug_bounds("send").expect("drawn").center();
    let none = Modifiers::default();
    o.cx.simulate_mouse_down(at, MouseButton::Left, none);
    o.cx.executor().advance_clock(Duration::from_millis(600));
    o.cx.run_until_parked();
    o.cx.simulate_mouse_up(at, MouseButton::Left, none);
    assert!(o.shell(|s, _, _| s.send_menu.is_open()));
    assert!(bodies(&mut o).is_empty(), "it was held");
    o.cx.simulate_click(at, none);
    settles(&mut o);
    assert_eq!(bodies(&mut o), ["hello"]);
    assert!(!o.shell(|s, _, _| s.send_menu.is_open()));
}
