//! The field as it asks: its round button, which is Stop while the agent works, what's under it,
//! and how it grows.

use gpui::{MouseButton, TestAppContext};
use time::OffsetDateTime;
use yapp_domain::{MessageId, UserId};
use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind};
use yapp_protocol::http::UserDto;

use super::*;

struct Asked {
    channel: ChannelId,
    atlas: UserDto,
    order: MessageId,
}

/// Atlas and Forge in #general, where the field asks Atlas.
fn asked(cx: &mut TestAppContext) -> (Opened<'_>, Asked) {
    let (mut o, [channel, _]) = with_agents(cx, &["Atlas", "Forge"]);
    o.press(AI);
    let atlas = o.shell(|s, _, _| s.asks_agent().expect("asked").clone());
    settles(&mut o);
    let order = MessageId::new();
    (
        o,
        Asked {
            channel,
            atlas,
            order,
        },
    )
}

fn doing(o: &mut Opened<'_>, asked: &Asked, kind: Option<AgentDoingKind>) {
    let now = AgentDoing {
        channel_id: asked.channel,
        agent_id: asked.atlas.id,
        order: asked.order,
        doing: kind.map(|kind| AgentDoingDto {
            kind,
            helpers: None,
            since: OffsetDateTime::UNIX_EPOCH,
        }),
    };
    o.shell(|s, _, cx| {
        s.client.pretend_agent_doing(now);
        cx.notify();
    });
    o.cx.run_until_parked();
}

fn said(o: &mut Opened<'_>, what: &str) -> usize {
    a11y_tree::tree(o.cx).times_said(what)
}

fn button(o: &mut Opened<'_>) -> String {
    let tree = a11y_tree::tree(o.cx);
    let names = ["Ask", "Stop", "Stopping"].into_iter();
    let mut names = names.flat_map(|does| ["Atlas", "Forge"].map(|who| format!("{does} {who}")));
    let found = names.find(|name| tree.has("Button", name));
    found.expect("one of them")
}

fn online(o: &mut Opened<'_>) {
    o.shell(|s, _, _| s.client.pretend_online());
}

#[gpui::test]
fn ask_is_stop_while_it_works_and_the_field_is_empty(cx: &mut TestAppContext) {
    let (mut o, asked) = asked(cx);
    online(&mut o);
    assert_eq!(button(&mut o), "Ask Atlas");
    doing(&mut o, &asked, Some(AgentDoingKind::Working));
    assert_eq!(button(&mut o), "Stop Atlas");
    o.cx.simulate_input("and the footer");
    assert_eq!(button(&mut o), "Ask Atlas", "there's something to ask");
    o.press("cmd-a");
    o.press("backspace");
    o.press("enter");
    assert_eq!(sent(&mut o), None, "Enter in an empty field is nothing");
    settles(&mut o);
    o.tab_to("Stop Atlas");
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot stop"));
    assert_eq!(button(&mut o), "Stopping Atlas");
    let rows = |o: &mut Opened<'_>| o.shell(|s, _, _| s.list.as_ref().expect("open").len());
    let before = rows(&mut o);
    settles(&mut o);
    click(&mut o, "send");
    o.run_jobs();
    assert_eq!(rows(&mut o), before, "once");
    doing(&mut o, &asked, None);
    assert_eq!(button(&mut o), "Ask Atlas");
    doing(&mut o, &asked, Some(AgentDoingKind::Working));
    assert_eq!(button(&mut o), "Stop Atlas", "the next job");
}

/// Another agent's work isn't what the button stops.
#[gpui::test]
fn stop_is_for_the_one_the_field_asks(cx: &mut TestAppContext) {
    let (mut o, asked) = asked(cx);
    online(&mut o);
    doing(&mut o, &asked, Some(AgentDoingKind::Working));
    o.shell(|s, window, cx| {
        let here = s.agents_to_ask();
        let forge = here.iter().find(|one| one.bot.display_name == "Forge");
        let forge = forge.expect("here").bot.clone();
        s.chose_agent(forge, window, cx);
    });
    assert_eq!(button(&mut o), "Ask Forge");
}

#[gpui::test]
fn offline_it_says_that_it_cant_stop(cx: &mut TestAppContext) {
    let (mut o, asked) = asked(cx);
    doing(&mut o, &asked, Some(AgentDoingKind::Working));
    settles(&mut o);
    click(&mut o, "send");
    assert_eq!(sent(&mut o), None);
    assert!(said(&mut o, "Not stopped: You're offline") > 0);
    assert_eq!(button(&mut o), "Stop Atlas");
}

/// Where it runs is said only if it's known, and only to its owner: what somebody else called
/// their computer isn't said, even if this app were told.
#[gpui::test]
fn it_says_where_it_runs_if_thats_known(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    assert_eq!(said(&mut o, "Runs on"), 0);
    o.shell(|s, _, cx| {
        let mut atlas = s.agents_to_ask()[0].clone();
        atlas.computer_label = Some("the studio Mac".into());
        let mut theirs = agent("Forge", UserId::new(), true);
        theirs.computer_label = Some("the one in the attic".into());
        s.pretend_agents(vec![theirs, atlas], cx);
    });
    o.cx.run_until_parked();
    assert_eq!(said(&mut o, "Runs on the studio Mac"), 1);
    assert_eq!(said(&mut o, "attic"), 0);
    o.press(AI);
    assert_eq!(said(&mut o, "Runs on"), 0);
}

/// With each line the field gets higher softly, and the text in it stays where it is.
#[gpui::test]
fn it_grows_softly_with_each_line(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    o.cx.simulate_input("one\ntwo\nthree");
    settles(&mut o);
    let text_top = |o: &mut Opened<'_>| {
        let at = o.shell(|s, _, cx| s.composer.input.read(cx).drawn_at());
        let field = o.cx.debug_bounds("composer-box").expect("drawn");
        f32::from(at.expect("drawn").top() - field.top())
    };
    let (stands, mut before) = (text_top(&mut o), box_height(&mut o));
    let began = before;
    o.cx.simulate_input("\nfour");
    for nth in 0..40 {
        let now = box_height(&mut o);
        assert!(
            (now - before).abs() < 8.0,
            "frame {nth}: from {before} to {now}"
        );
        assert!((text_top(&mut o) - stands).abs() < 0.6, "frame {nth}");
        before = now;
        frame(o.cx);
    }
    assert!(before > began + 10.0);
}

/// What's under the field: nothing at rest but who sees it, and how it goes while it works.
#[gpui::test]
fn the_line_under_it_says_how_it_goes(cx: &mut TestAppContext) {
    let (mut o, asked) = asked(cx);
    let line = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| s.how_it_goes(cx).map(|(says, _)| says.to_string()))
    };
    assert_eq!(line(&mut o), None);
    doing(&mut o, &asked, Some(AgentDoingKind::Reading));
    let works = "Atlas is at work. Stop works at any moment.";
    assert_eq!(line(&mut o).as_deref(), Some(works));
    doing(&mut o, &asked, Some(AgentDoingKind::WaitingForYes));
    assert_eq!(line(&mut o).as_deref(), Some("Atlas needs your yes"));
    doing(&mut o, &asked, Some(AgentDoingKind::Thinking));
    let thinks = "Atlas thinks. Stop works at any moment.";
    assert_eq!(line(&mut o).as_deref(), Some(thinks));
    // The button asks then, and the line doesn't promise what isn't there.
    o.cx.simulate_input("and the footer");
    assert_eq!(line(&mut o).as_deref(), Some("Atlas thinks."));
    assert!(said(&mut o, "Everyone in #general sees it") > 0);
}

/// Chat, AI, the round button and + are where they were as the field goes from one to the other.
#[gpui::test]
fn what_both_have_keeps_its_place(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    settles(&mut o);
    let places = |o: &mut Opened<'_>| {
        let field = o.cx.debug_bounds("composer-box").expect("drawn");
        ["field-chat", "field-ai", "send", "composer-add"].map(|what| {
            let at =
                o.cx.debug_bounds(what)
                    .unwrap_or_else(|| panic!("no {what}"));
            let down = field.bottom() - at.bottom();
            (at.left() - field.left(), down)
        })
    };
    let chat = places(&mut o);
    o.press(AI);
    for _ in 0..40 {
        frame(o.cx);
        assert_eq!(places(&mut o), chat);
    }
}

/// The items of the menu called `menu`.
fn items(o: &mut Opened<'_>, menu: &str) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let items = tree.children_of(tree.labelled(menu)).into_iter();
    let items = items.filter(|n| n.role == "MenuItem");
    items.filter_map(|item| item.label.clone()).collect()
}

/// What had a button of its own beside the text is in the + menu.
#[gpui::test]
fn nothing_is_lost_from_the_tools(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.shell(|s, _, _| s.client.pretend_server_has_voice_messages(true));
    o.cx.simulate_input("half a thought");
    settles(&mut o);
    click(&mut o, "composer-add");
    let has = items(&mut o, "Add");
    let tools = [
        "Upload a file",
        "Mention someone",
        "Emoji",
        "Formatting",
        "Actions",
    ];
    let to_people = ["Voice message", "Send silently", "Send later…"];
    for item in tools.iter().chain(&to_people) {
        assert!(has.iter().any(|one| one == item), "no {item} in {has:?}");
    }
    o.press("escape");
    o.press(AI);
    settles(&mut o);
    click(&mut o, "composer-add");
    let has = items(&mut o, "Add");
    for item in tools {
        assert!(has.iter().any(|one| one == item), "no {item} in {has:?}");
    }
    for item in to_people {
        assert!(
            !has.iter().any(|one| one == item),
            "{item}: an order is sent as it is"
        );
    }
}

/// The ways to send: a right click on the arrow, or holding it, which then doesn't send.
#[gpui::test]
fn held_or_right_clicked_the_arrow_has_the_ways_to_send(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.cx.simulate_input("half a thought");
    settles(&mut o);
    let at = o.cx.debug_bounds("send").expect("drawn").center();
    let ways = ["Send silently", "Send later…"];
    let none = Modifiers::default();

    o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    o.cx.run_until_parked();
    assert_eq!(items(&mut o, "Send options"), ways);
    o.press("escape");

    o.cx.simulate_mouse_down(at, MouseButton::Left, none);
    o.cx.executor().advance_clock(Duration::from_millis(600));
    o.cx.run_until_parked();
    assert_eq!(items(&mut o, "Send options"), ways);
    o.cx.simulate_mouse_up(at, MouseButton::Left, none);
    o.cx.run_until_parked();
    assert_eq!(sent(&mut o), None, "it was held");
    o.press("escape");

    click(&mut o, "send");
    assert_eq!(sent(&mut o).as_deref(), Some("half a thought"));
}

/// What you write stays in sight under the + menu.
#[gpui::test]
fn the_menus_open_over_the_field(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.cx.simulate_resize(size(px(1200.0), px(1400.0)));
    o.cx.simulate_input("one\ntwo\nthree");
    settles(&mut o);
    click(&mut o, "composer-add");
    settles(&mut o);
    let top = o.cx.debug_bounds("composer-box").expect("drawn").top();
    let last = o.cx.debug_bounds("menu: Send later…").expect("open");
    assert!(last.bottom() < top && last.bottom() > top - px(20.0));
}
