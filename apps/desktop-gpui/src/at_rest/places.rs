//! The chat, a call and what an agent does, at rest. Others are checked beside their own tests:
//! the pages and dialogs, the settings, running a community, Docs and the menus.

use gpui::{TestAppContext, px, size};
use yapp_client_core::ClientEvent;
use yapp_client_core::call::Speaker;
use yapp_domain::{ChannelId, Role};
use yapp_protocol::agent_offer::AgentWay;
use yapp_protocol::http::MessageDto;

use super::{May, TIME_IN_CALL, is_still, watch};
use crate::ai_field::made_up::{agent, offering};
use crate::attachments::LocalFile;
use crate::gallery::testing::image;
use crate::moving_picture::testing::gif_file;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};
use crate::ui::waiting::SLOW;

/// #general of Home with a few messages, in a window with room for everything.
fn chat(cx: &mut TestAppContext) -> (Opened<'_>, ChannelId) {
    let home = workspace("Home", Role::Owner, &["general", "plans"]);
    let general = home.channels[0].id;
    let said = |n| message(general, n, &person("Ann"), "Who can look at the page?");
    let mut o = open(cx, vec![home], (1..8).map(said).collect());
    o.cx.simulate_resize(size(px(1400.0), px(900.0)));
    o.shell(|s, window, cx| {
        s.select_channel(general, cx);
        s.focus_composer(window, cx);
    });
    watch(&o.shell, o.cx);
    (o, general)
}

/// `said` comes in.
fn says(o: &mut Opened<'_>, said: MessageDto) {
    let before = o.shell(|s, _, _| s.list.as_ref().map(|list| list.len()));
    (o.rt.block_on(o.cache.apply_messages(vec![said]))).expect("kept");
    o.shell(|s, _, cx| {
        s.refresh_list();
        cx.notify();
    });
    assert!(o.until(|s| s.list.as_ref().map(|list| list.len()) > before));
}

#[gpui::test]
fn the_chat(cx: &mut TestAppContext) {
    let (mut o, general) = chat(cx);
    is_still(o.cx, "the chat", &[]);
    says(&mut o, message(general, 8, &person("Ann"), "I can."));
    is_still(o.cx, "the chat after a new message", &[]);
    o.cx.simulate_keystrokes("h e l l o");
    is_still(o.cx, "the chat with something written", &[]);
}

/// However long they take, the bars in their place stand still.
#[gpui::test]
fn a_chat_whose_messages_are_coming(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Owner, &["general"]);
    home.channels[0].latest_seq = seq(40);
    let o = open(cx, vec![home], Vec::new());
    watch(&o.shell, o.cx);
    o.cx.executor().advance_clock(SLOW);
    o.cx.run_until_parked();
    assert!(o.cx.debug_bounds("coming-0").is_some());
    is_still(o.cx, "a chat whose messages are coming", &[]);
}

#[gpui::test]
fn a_picture_that_moves(cx: &mut TestAppContext) {
    let (mut o, general) = chat(cx);
    let mut cat = image("cat.gif");
    cat.content_type = "image/gif".into();
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("cat.gif");
    std::fs::write(&path, gif_file(&[100, 100, 100])).expect("written");
    let mut said = message(general, 8, &person("Ann"), "");
    said.attachments = vec![cat.clone()];
    says(&mut o, said);
    o.shell(|s, _, cx| {
        s.local_files.insert(cat.id, LocalFile::Ready(path));
        cx.notify();
    });
    let plays = May {
        who: "src/moving_picture.rs",
        a_second: 10.0,
        why: "the picture has 10 frames a second",
    };
    is_still(o.cx, "the chat with a GIF", &[plays]);
    // Nobody sees it play.
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    is_still(o.cx, "the settings over a GIF", &[]);
}

/// The AI field is lit and rests, and so does the agent's ball. At work the ball turns, and the
/// light goes round with it.
#[gpui::test]
fn the_ai_field_and_the_ball(cx: &mut TestAppContext) {
    let (mut o, _) = chat(cx);
    o.shell(|s, _, cx| {
        let me = s.client.user_id();
        s.pretend_agents(vec![agent("Atlas", me, true)], cx);
    });
    is_still(o.cx, "the field beside an agent", &[]);
    o.shell(|s, window, cx| s.turn_to_ai(true, window, cx));
    assert!(o.shell(|s, _, _| s.asks_agent().is_some()));
    is_still(o.cx, "the AI field", &[]);
    let works = |o: &mut Opened<'_>, does: bool| {
        o.shell(|s, _, cx| {
            // Not by a word from the server: that one counts for some real seconds only.
            s.ai_field.works_on = does;
            cx.notify();
        });
    };
    works(&mut o, true);
    let at_work = [
        ("src/ball.rs", "the ball of an agent at work turns"),
        (
            "src/ai_field/light.rs",
            "the light goes round while it works",
        ),
    ];
    let at_work = at_work.map(|(who, why)| May {
        who,
        a_second: 30.0,
        why,
    });
    is_still(o.cx, "an agent at work", &at_work);
    works(&mut o, false);
    is_still(o.cx, "an agent that's done", &[]);
}

/// With what there is to choose in it: the pill of Ask, Plan and Build rests where it came to.
#[gpui::test]
fn the_ai_field_with_its_ways(cx: &mut TestAppContext) {
    let (mut o, general) = chat(cx);
    o.shell(|s, window, cx| {
        s.client.pretend_server_agents_ways(true);
        let atlas = agent("Atlas", s.client.user_id(), true);
        s.pretend_agents(vec![offering(atlas, general)], cx);
        s.turn_to_ai(true, window, cx);
    });
    is_still(o.cx, "Ask, Plan and Build", &[]);
    assert!(o.cx.debug_bounds("way-plan").is_some());
    o.shell(|s, _, cx| s.choose_way(AgentWay::Plan, cx));
    is_still(o.cx, "the AI field at Plan", &[]);
    o.cx.simulate_keystrokes("h e l l o");
    is_still(o.cx, "a plan that's being asked for", &[]);
}

#[gpui::test]
fn a_call(cx: &mut TestAppContext) {
    let (mut o, people, _) = crate::stage::shell_tests::in_a_call_of(cx, 4);
    o.cx.simulate_resize(size(px(1400.0), px(900.0)));
    watch(&o.shell, o.cx);
    is_still(o.cx, "a call of four", &[TIME_IN_CALL]);
    // Somebody speaks: that's drawn as it's heard, and not in between.
    o.shell(|s, _, cx| {
        let speaking = Speaker {
            user: people[0],
            level: 0.8,
        };
        s.client.pretend_speakers(vec![speaking]);
        s.on_event(Some(ClientEvent::SpeakingChanged), cx);
    });
    is_still(o.cx, "a call in which somebody speaks", &[TIME_IN_CALL]);
}
