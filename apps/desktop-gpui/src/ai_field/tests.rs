use std::time::Duration;

use gpui::{Modifiers, TestAppContext, px, size};
use yapp_domain::{ChannelId, Role, UserId};

use super::made_up::agent;
use super::mood::Mood;
use super::{order, written};
use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::motion::frames::frame;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const AI: &str = "cmd-j";

/// #general with your agents called `names`, connected, and #plans, where none is.
fn with_agents<'a>(cx: &'a mut TestAppContext, names: &[&str]) -> (Opened<'a>, [ChannelId; 2]) {
    let home = workspace("Home", Role::Member, &["general", "plans"]);
    let channels = [home.channels[0].id, home.channels[1].id];
    let said = message(channels[0], 1, &person("Ann"), "Who can look at the page?");
    let mut o = open(cx, vec![home], vec![said]);
    shows_agents(&mut o, channels[0], names);
    (o, channels)
}

/// `channel` is open, and reads your agents called `names`.
fn shows_agents(o: &mut Opened<'_>, channel: ChannelId, names: &[&str]) {
    o.cx.simulate_resize(size(px(1200.0), px(800.0)));
    o.shell(|s, _, cx| {
        s.select_channel(channel, cx);
        let me = s.client.user_id();
        let agents = names.iter().map(|name| agent(name, me, true)).collect();
        s.pretend_agents(agents, cx);
    });
    o.bring_to_front();
    settles(o);
}

/// What moves comes to rest. The window itself always waits for one more frame in a test
/// (`shell::when_painted`).
fn settles(o: &mut Opened<'_>) {
    for _ in 0..80 {
        frame(o.cx);
    }
}

fn asks(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| s.asks_agent().map(|agent| agent.display_name.clone()))
}

fn text(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
}

fn has_keys(o: &mut Opened<'_>) -> bool {
    use gpui::Focusable as _;
    o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window))
}

fn click(o: &mut Opened<'_>, what: &'static str) {
    let at =
        o.cx.debug_bounds(what)
            .unwrap_or_else(|| panic!("no {what}"));
    o.cx.simulate_click(at.center(), Modifiers::default());
    o.cx.run_until_parked();
}

/// What was sent last in the open channel.
fn sent(o: &mut Opened<'_>) -> Option<String> {
    o.run_jobs();
    o.shell(|s, _, _| {
        let list = s.list_of(ComposeTarget::Channel)?;
        let last = list.row(list.len().checked_sub(1)?)?;
        last.id.is_none().then_some(last.body)
    })
}

#[test]
fn an_order_names_the_agent_once() {
    for (text, sent) in [
        ("fix the page", "@atlas-bot fix the page"),
        ("hey @atlas, look", "hey @atlas, look"),
        ("@atlas-bot stop", "@atlas-bot stop"),
        ("@forge look", "@atlas-bot @forge look"),
        ("> so it says\nwhy?", "@atlas-bot\n> so it says\nwhy?"),
        ("```\n@atlas\n```", "@atlas-bot\n```\n@atlas\n```"),
    ] {
        assert_eq!(order("atlas-bot", text), sent);
        if sent.starts_with("@atlas-bot") && !text.starts_with("@atlas-bot") {
            assert_eq!(written("atlas-bot", sent), text, "taken back");
        }
    }
    assert_eq!(written("atlas-bot", "@atlas-bot2 look"), "@atlas-bot2 look");
}

#[gpui::test]
fn by_keyboard_by_mouse_and_back_the_text_stays(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    assert_eq!(asks(&mut o).as_deref(), Some("Atlas"));
    assert!(has_keys(&mut o), "from the first moment");
    o.cx.simulate_input("fix the page");
    for (turn, ai) in [
        ("escape", false),
        (AI, true),
        (AI, false),
        ("field-ai", true),
        ("field-chat", false),
    ] {
        match turn.starts_with("field") {
            true => click(&mut o, turn),
            false => o.press(turn),
        }
        assert_eq!(asks(&mut o).is_some(), ai, "{turn}");
        assert_eq!(text(&mut o), "fix the page", "{turn}");
        assert!(has_keys(&mut o), "{turn}");
    }
    // Tab finds it, and Enter turns it.
    o.tab_to("AI");
    o.press("enter");
    assert!(asks(&mut o).is_some());
}

#[gpui::test]
fn what_is_sent_is_your_message_with_its_name(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    o.press("enter");
    assert_eq!(sent(&mut o), None, "nothing was written");
    o.cx.simulate_input("fix the page");
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot fix the page"));
    assert_eq!(text(&mut o), "");
    assert!(asks(&mut o).is_some(), "ready for the next");
    o.run_jobs();
    let can_undo = |o: &mut Opened<'_>| o.shell(|s, _, _| s.toasts.id().is_some());
    assert!(!can_undo(&mut o), "the agent hears it at once");

    o.press(AI);
    o.cx.simulate_input("thanks all");
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("thanks all"));
    assert!(
        o.until(|s| s.toasts.id().is_some()),
        "what people read can be taken back"
    );
}

/// However it's sent, and whoever reads it: to people, to an agent, in a thread and in an edit.
#[gpui::test]
fn a_short_one_is_sent_as_its_emoji_everywhere(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.simulate_input(":) you <3");
    assert_eq!(text(&mut o), "🙂 you <3", "not before the word is done");
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("🙂 you ❤️"));
    o.cx.simulate_input(":D");
    o.shell(|s, window, cx| s.submit_as(true, window, cx));
    assert_eq!(sent(&mut o).as_deref(), Some("😄"), "silently");
    o.press(AI);
    o.cx.simulate_input("thanks :)");
    o.press("enter");
    assert_eq!(sent(&mut o).as_deref(), Some("@atlas-bot thanks 🙂"));

    let first = o.shell(|s, _, _| {
        let list = s.list_of(ComposeTarget::Channel).expect("open");
        list.row(0).expect("Ann's")
    });
    o.shell(|s, window, cx| s.start_edit(ComposeTarget::Channel, &first, window, cx));
    o.cx.simulate_input(" ;) :P");
    o.press("enter");
    let edited = o.shell(|s, _, cx| {
        let edit = s.editing.as_ref().expect("open until the server has it");
        edit.input.read(cx).text().to_owned()
    });
    assert_eq!(edited, format!("{} 😉 😛", first.body));

    o.shell(|s, window, cx| {
        s.cancel_edit(window, cx);
        s.open_thread(&first, window, cx);
        s.focus_composer_of(ComposeTarget::Thread, window, cx);
    });
    o.cx.simulate_input("xD :(");
    o.press("enter");
    o.run_jobs();
    let reply = o.shell(|s, _, _| {
        let list = s.list_of(ComposeTarget::Thread).expect("open");
        list.row(list.len() - 1).expect("the reply").body
    });
    assert_eq!(reply, "😆 🙁");
}

/// One that can't be sent stays, as it was written.
#[gpui::test]
fn what_cant_be_sent_stays_as_it_was_written(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let long = "a".repeat(yapp_domain::MAX_BODY_CHARS);
    o.shell(|s, _, cx| {
        let input = s.composer.input.clone();
        input.update(cx, |input, cx| input.set_text(long.clone(), cx));
    });
    o.press("enter");
    assert_eq!(sent(&mut o), None);
    assert_eq!(text(&mut o), long);
}

#[gpui::test]
fn each_channel_keeps_its_own_field_and_text(cx: &mut TestAppContext) {
    let (mut o, [general, plans]) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    o.cx.simulate_input("fix the page");
    let go = |o: &mut Opened<'_>, channel| o.shell(|s, _, cx| s.select_channel(channel, cx));
    go(&mut o, plans);
    o.run_jobs();
    assert_eq!((asks(&mut o), text(&mut o)), (None, String::new()));
    o.press(AI);
    assert_eq!(asks(&mut o), None, "no agent of yours is here");
    assert!(o.cx.debug_bounds("field-ai").is_none(), "nor is it offered");

    go(&mut o, general);
    o.run_jobs();
    assert!(asks(&mut o).is_some());
    assert_eq!(text(&mut o), "fix the page");
}

/// Only what works: an agent of somebody else takes no orders from you.
#[gpui::test]
fn without_an_agent_of_yours_the_field_is_as_it_was(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &[]);
    o.shell(|s, _, cx| {
        let me = s.client.user_id();
        let mut off = agent("Anvil", me, true);
        off.off = true;
        s.pretend_agents(vec![agent("Forge", UserId::new(), true), off], cx);
    });
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("field-ai").is_none());
    assert!(o.cx.debug_bounds("composer-add").is_some());
    o.press(AI);
    assert_eq!(asks(&mut o), None);
}

/// It says what's to know before you send, and a command isn't an order.
#[gpui::test]
fn it_says_who_sees_it_and_whether_the_agent_is_there(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    let says = |o: &mut Opened<'_>, what: &str| a11y_tree::tree(o.cx).times_said(what) > 0;
    // The letters of a test are wide.
    o.cx.simulate_resize(size(px(1600.0), px(800.0)));
    o.press(AI);
    settles(&mut o);
    assert!(o.cx.debug_bounds("who-sees").is_some(), "there's room");
    assert!(says(&mut o, "Everyone in #general sees it"));
    o.shell(|s, _, cx| {
        let mut atlas = s.agents_to_ask()[0].clone();
        atlas.connected = false;
        s.pretend_agents(vec![atlas], cx);
    });
    o.cx.run_until_parked();
    assert!(says(&mut o, "Atlas isn't connected"));
}

#[gpui::test]
fn the_others_are_in_a_menu(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas", "Forge"]);
    o.press(AI);
    assert_eq!(asks(&mut o).as_deref(), Some("Atlas"));
    o.tab_to("Ask Atlas. Your agents");
    o.press("enter");
    let tree = a11y_tree::tree(o.cx);
    let items = tree.with_role("MenuItem").len() + tree.with_role("MenuItemRadio").len();
    assert!(items >= 2, "{items}");
    // The first is Atlas.
    o.press("down");
    o.press("down");
    o.press("enter");
    o.run_jobs();
    assert_eq!(asks(&mut o).as_deref(), Some("Forge"));
    assert!(has_keys(&mut o));
}

fn box_height(o: &mut Opened<'_>) -> f32 {
    o.cx.debug_bounds("composer-box")
        .expect("the field")
        .size
        .height
        .into()
}

/// From one line it grows into the AI field without a jump, and can be turned round on its way.
#[gpui::test]
fn it_is_one_shape_all_the_way(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas"]);
    o.shell(|s, window, cx| {
        window.focus(&s.list_focus, cx);
        s.let_boxes_rest();
        cx.notify();
    });
    settles(&mut o);
    let rests = box_height(&mut o);
    let mut before = rests;
    let mut grows = |o: &mut Opened<'_>, frames| {
        for _ in 0..frames {
            frame(o.cx);
            let now = box_height(o);
            assert!((now - before).abs() < 14.0, "from {before} to {now}");
            before = now;
        }
        before
    };
    click(&mut o, "field-ai");
    let half = grows(&mut o, 8);
    assert!(half > rests + 5.0);
    o.press(AI);
    let open = grows(&mut o, 60);
    assert!(has_keys(&mut o));
    o.press(AI);
    let ai = grows(&mut o, 60);
    assert!(ai > open && open == rests, "{rests}, {open}, {ai}");
}

/// At rest the messages are drawn only as often as the light breathes, and not at all once you've
/// done nothing for 30 seconds. While the agent is at work it's as often as its ball, and no more.
#[gpui::test]
fn the_light_has_little_drawn(cx: &mut TestAppContext) {
    let (mut o, [general, _]) = with_agents(cx, &["Atlas"]);
    let drawn = |o: &mut Opened<'_>, seconds: u64| {
        let wakes = |o: &mut Opened<'_>| o.shell(|s, _, cx| s.sections.messages.read(cx).drawn);
        let before = wakes(o);
        for _ in 0..seconds * 250 {
            o.cx.executor().advance_clock(Duration::from_millis(4));
            o.cx.update(|window, cx| window.simulate_next_frame(cx));
            o.cx.run_until_parked();
        }
        wakes(o) - before
    };
    o.press(AI);
    drawn(&mut o, 3);
    let rests = drawn(&mut o, 5);
    assert!(rests <= 5 * 15, "{rests} in 5 seconds at rest");
    drawn(&mut o, 23);
    assert_eq!(drawn(&mut o, 5), 0, "nobody there");
    let works = |o: &mut Opened<'_>, does: bool| {
        o.shell(|s, _, cx| {
            let atlas = s.asks_agent().expect("asked").id;
            s.client.pretend_typing(general, atlas, does);
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    works(&mut o, true);
    drawn(&mut o, 2);
    let working = drawn(&mut o, 1);
    assert!((20..=32).contains(&working), "{working} a second");
    works(&mut o, false);
    drawn(&mut o, 31);
    assert_eq!(drawn(&mut o, 5), 0);

    works(&mut o, true);
    o.cx.update(|_, cx| cx.set_reduce_motion(true));
    works(&mut o, true);
    // Its colour still changes softly, and then it stands.
    drawn(&mut o, 4);
    assert_eq!(drawn(&mut o, 3), 0, "less motion");
}

/// Only people type: an agent of yours at work is its ball, and says so in words too, as with
/// less motion the ball stands still.
#[gpui::test]
fn an_agent_at_work_isnt_typing(cx: &mut TestAppContext) {
    let (mut o, [general, _]) = with_agents(cx, &["Atlas"]);
    let says = |o: &mut Opened<'_>, what: &str| a11y_tree::tree(o.cx).times_said(what) > 0;
    let bot = o.shell(|s, _, _| s.agents_to_ask()[0].bot.id);
    let types = |o: &mut Opened<'_>, who, does| {
        o.shell(|s, _, cx| {
            s.client.pretend_typing(general, who, does);
            cx.notify();
        });
        o.cx.run_until_parked();
    };
    let types_says = |o: &mut Opened<'_>| o.shell(|s, _, _| s.typing_line());
    for ai in [false, true] {
        o.shell(|s, window, cx| s.turn_to_ai(ai, window, cx));
        assert!(!says(&mut o, "Atlas: Working"));
        types(&mut o, bot, true);
        assert!(says(&mut o, "Atlas: Working") && types_says(&mut o).is_none());
        let person = UserId::new();
        types(&mut o, person, true);
        assert!(says(&mut o, "Atlas: Working") && types_says(&mut o).is_some());
        types(&mut o, person, false);
        types(&mut o, bot, false);
    }
}

/// However narrow the window is, it can be asked, and it's said who sees it.
#[gpui::test]
fn it_fits_a_narrow_window(cx: &mut TestAppContext) {
    let (mut o, _) = with_agents(cx, &["Atlas", "Forge"]);
    o.press(AI);
    settles(&mut o);
    for window in (600..=1600).step_by(40) {
        o.cx.simulate_resize(size(px(window as f32), px(800.0)));
        let field = o.cx.debug_bounds("composer-box").expect("the field");
        for row in [
            &["ask-agent"][..],
            &["composer-add", "field-chat", "field-ai", "send"],
            &["who-sees"],
        ] {
            let mut left = field.left();
            for part in row {
                let at = o.cx.debug_bounds(part);
                let at = at.unwrap_or_else(|| panic!("no {part} at {window}"));
                let fits = at.left() >= left && at.right() <= field.right();
                assert!(
                    fits,
                    "{part} at {window}: {at:?} in {field:?}, after {left:?}"
                );
                left = at.right();
            }
        }
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.times_said("Everyone in #general sees it") > 0);
    }
}

/// An agent that says what it does is shown doing that. While it waits for you, the light does
/// too.
#[gpui::test]
fn it_says_what_an_agent_does(cx: &mut TestAppContext) {
    use yapp_protocol::agent_doing::{AgentDoing, AgentDoingDto, AgentDoingKind as Kind};
    let (mut o, [general, _]) = with_agents(cx, &["Atlas"]);
    o.press(AI);
    let order = yapp_domain::MessageId::new();
    let mut says = |kind: Option<(Kind, Option<u32>)>| {
        o.shell(|s, _, cx| {
            s.client.pretend_agent_doing(AgentDoing {
                channel_id: general,
                agent_id: s.agents_to_ask()[0].bot.id,
                order,
                doing: kind.map(|(kind, helpers)| AgentDoingDto {
                    kind,
                    helpers,
                    since: time::OffsetDateTime::now_utc(),
                }),
            });
            cx.notify();
        });
        o.cx.run_until_parked();
        let tree = a11y_tree::tree(o.cx);
        let said = tree.with_role("Label").into_iter();
        let said = said.filter_map(|text| text.label.clone().or(text.value.clone()));
        let mut said = said.filter_map(|value| value.strip_prefix("Atlas: ").map(str::to_owned));
        (
            said.next(),
            o.shell(|s, _, _| matches!(s.asked_mood(), Mood::Thinks | Mood::Builds { .. })),
        )
    };
    for (kind, helpers, words, at_work) in [
        (Kind::Reading, None, "Reading", true),
        (Kind::Running, None, "Running a command", true),
        (Kind::Helpers, Some(1), "1 helper at work", true),
        (Kind::Helpers, Some(3), "3 helpers at work", true),
        (Kind::Helpers, Some(9), "9 or more helpers at work", true),
        (Kind::WaitingForYes, None, "Needs your yes", false),
        (Kind::Working, None, "Working", true),
    ] {
        assert_eq!(
            says(Some((kind, helpers))),
            (Some(words.to_owned()), at_work)
        );
    }
    assert_eq!(says(None), (None, false));
}

mod alive;
mod ends;
mod lives;
mod menu;
mod ways;
mod whom;
