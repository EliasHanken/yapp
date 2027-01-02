//! Everything in a message box stays inside it, Send above all, however narrow the box
//! gets: beside something large, in a thread, in a small window. With the keys named as on
//! macOS and as elsewhere, where the names are longer.

use gpui::{TestAppContext, VisualTestContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::commands::{POLL, PickedCommand};
use yapp_domain::{
    ChannelId, ChannelMedium, ClientMessageId, InstallationId, MessageId, Role, ScheduledMessageId,
    Tone, UserId,
};
use yapp_protocol::http::VoiceStateDto;
use yapp_protocol::interactions::CommandDto;
use yapp_protocol::scheduled::ScheduledMessageDto;
use yapp_protocol::share::{ShareDto, ShareKind};

use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::motion::frames::{a_second, frame};
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};
use crate::ui::shortcut::testing::with_both_names;

/// The narrowest window with the chat beside something large.
const BESIDE: f32 = 1044.0;
/// As little room as it was made for.
const SMALL: f32 = crate::shell_fixture::TIGHT;

/// `parts` are drawn, left to right, whole and apart, inside the message box `around`.
#[track_caller]
pub(crate) fn assert_inside(
    cx: &mut VisualTestContext,
    around: &'static str,
    parts: &[&'static str],
    when: &str,
) {
    let outer = cx.debug_bounds(around).expect("the message box");
    let mut left = outer.left();
    for part in parts {
        let part_is = (cx.debug_bounds(part)).unwrap_or_else(|| panic!("{when}: no {part}"));
        assert!(
            part_is.left() >= left && part_is.right() <= outer.right(),
            "{when}: {part} is from {:?} to {:?}, in a box from {:?} to {:?}, after {left:?}",
            part_is.left(),
            part_is.right(),
            outer.left(),
            outer.right(),
        );
        left = part_is.right();
    }
}

/// You in lounge's call, on a server with voice messages, in a window this wide; Ada's
/// screen large, if `large`.
fn at(cx: &mut TestAppContext, width: f32, large: bool) -> Opened<'_> {
    begin(cx, width, large).0
}

/// The same, with a thread open under the one message there.
fn in_a_thread(cx: &mut TestAppContext, width: f32, large: bool) -> Opened<'_> {
    let (mut o, root) = begin(cx, width, large);
    o.shell(|s, window, cx| {
        let root = s.client.message(root).expect("read").expect("kept");
        s.open_thread(&root, window, cx);
    });
    assert!(o.cx.debug_bounds("thread-composer-box").is_some());
    o
}

fn begin(cx: &mut TestAppContext, width: f32, large: bool) -> (Opened<'_>, MessageId) {
    let mut home = workspace("Home", Role::Member, &["lounge"]);
    home.channels[0].medium = ChannelMedium::Voice;
    home.channels[0].latest_seq = seq(1);
    let lounge = home.channels[0].id;
    let said = message(lounge, 1, &person("Ann"), "Try the other branch");
    let root = said.id;
    let mut o = open(cx, vec![home], vec![said]);
    o.cx.simulate_resize(size(px(width), px(800.0)));
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_voice_messages(true);
        if large {
            let ada = UserId::new();
            s.client
                .pretend_in_voice(lounge, vec![sharing(lounge, ada)]);
            s.client.watch_share(ada);
            s.enlarged_share = Some(ada.into());
        }
        s.select_channel(lounge, cx);
        s.focus_composer(window, cx);
        cx.notify();
    });
    o.cx.run_until_parked();
    assert_eq!(o.shell(|s, _, _| s.watching_large()), large);
    (o, root)
}

fn sharing(room: ChannelId, user: UserId) -> VoiceStateDto {
    VoiceStateDto {
        user_id: user,
        channel_id: room,
        self_mute: false,
        self_deaf: false,
        sharing: Some(ShareDto {
            kind: Some(ShareKind::Screen),
            since: OffsetDateTime::UNIX_EPOCH,
            sound: false,
        }),
        camera: false,
        muted_by_staff: false,
        terminal: None,
        aside: None,
        second_share: None,
        asking: None,
    }
}

fn scheduled(n: usize) -> Vec<ScheduledMessageDto> {
    let one = |_| ScheduledMessageDto {
        id: ScheduledMessageId::new(),
        channel_id: ChannelId::new(),
        client_message_id: ClientMessageId::new(),
        body: "Standup in five".into(),
        reply_to: None,
        thread_root: None,
        silent: false,
        send_at: OffsetDateTime::UNIX_EPOCH,
        failed: None,
    };
    (0..n).map(one).collect()
}

const TOOLS: [&str; 2] = ["composer-add", "send"];
/// The microphone is there until something is written.
const EMPTY: [&str; 3] = ["composer-add", "composer-voice", "send"];

/// How wide it is, is known in the next frame.
fn resize(o: &mut Opened<'_>, window: f32) {
    o.cx.simulate_resize(size(px(window), px(800.0)));
    a_second(o.cx);
}

#[gpui::test]
fn the_tools_fit_beside_something_large(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, BESIDE, true);
        assert_inside(o.cx, "composer-box", &EMPTY, "empty");
        o.cx.simulate_input("On it");
        assert_inside(o.cx, "composer-box", &TOOLS, "with text");
        o.shell(|s, _, cx| {
            s.client.pretend_scheduled(scheduled(12));
            cx.notify();
        });
        assert_inside(o.cx, "composer-box", &TOOLS, "with messages scheduled");
    });
}

#[gpui::test]
fn the_tools_fit_in_a_small_window(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let o = at(cx, SMALL, false);
        assert_inside(o.cx, "composer-box", &EMPTY, "empty");
        o.cx.simulate_input("On it");
        assert_inside(o.cx, "composer-box", &TOOLS, "with text");
    });
}

#[gpui::test]
fn the_tools_fit_in_a_thread(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let o = in_a_thread(cx, BESIDE, true);
        assert_inside(o.cx, "thread-composer-box", &EMPTY, "empty");
        o.cx.simulate_input("On it");
        assert_inside(o.cx, "thread-composer-box", &TOOLS, "with text");
    });
}

#[gpui::test]
fn a_command_and_its_form_fit(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, BESIDE, true);
        let app = InstallationId::new();
        o.shell(|s, _, cx| {
            let channel = s.channel.expect("open");
            let tides = CommandDto {
                installation_id: app,
                name: "tides".into(),
                description: "When it's high tide".into(),
                usage: None,
                options: Vec::new(),
                bot: person("Weather and Tides for Everyone"),
            };
            s.channel_commands.insert(channel, vec![tides]);
            let picked = PickedCommand {
                installation_id: Some(app),
                name: "tides".into(),
            };
            s.composer.use_command(picked, "", cx);
            cx.notify();
        });
        assert_inside(o.cx, "composer-box", &TOOLS, "a command");
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("Button", "Run"));
        o.shell(|s, _, cx| {
            s.open_command_form(ComposeTarget::Channel, POLL, "Where shall we eat?", cx)
        });
        assert_inside(o.cx, "composer-box", &["form-keys"], "a form");
    });
}

#[gpui::test]
fn a_form_fits_in_a_thread(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = in_a_thread(cx, BESIDE, true);
        o.shell(|s, _, cx| {
            s.open_command_form(ComposeTarget::Thread, POLL, "Where shall we eat?", cx)
        });
        assert_inside(o.cx, "thread-composer-box", &["form-keys"], "a form");
    });
}

/// With little room emoji is only in the + menu, and comes back with the room. What you need to
/// write is always there.
#[gpui::test]
fn what_goes_is_in_the_add_menu_too(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, 1600.0, false);
        o.cx.simulate_input("On it");
        let mut had = Vec::new();
        for window in (SMALL as u32..=1600).rev().step_by(100) {
            resize(&mut o, window as f32);
            let wide = o.cx.debug_bounds("composer-box").expect("drawn").size.width;
            had.push((wide, o.cx.debug_bounds("composer-emoji").is_some()));
            assert_inside(o.cx, "composer-box", &TOOLS, &format!("at {window}"));
        }
        for (wide, emoji) in had {
            assert_eq!(emoji, wide >= px(300.0), "{wide}");
        }
        resize(&mut o, 1600.0);
        assert!(o.cx.debug_bounds("composer-emoji").is_some());
    });
}

/// As you begin to write the microphone goes, and emoji stays where it is.
#[gpui::test]
fn the_microphone_goes_without_moving_emoji(cx: &mut TestAppContext) {
    let mut o = at(cx, 1600.0, false);
    a_second(o.cx);
    let left = |o: &mut Opened<'_>, what| o.cx.debug_bounds(what).map(|at| at.left());
    let emoji = left(&mut o, "composer-emoji");
    assert!(emoji.is_some() && left(&mut o, "composer-voice") < emoji);
    o.cx.simulate_input("O");
    assert!(left(&mut o, "composer-voice").is_some(), "not at once");
    for _ in 0..30 {
        assert_eq!(left(&mut o, "composer-emoji"), emoji);
        frame(o.cx);
    }
    assert_eq!(left(&mut o, "composer-voice"), None);
}

/// A thread's field is the channel's: one line that grows, with the same at its ends.
#[gpui::test]
fn a_thread_has_the_same_field(cx: &mut TestAppContext) {
    let mut o = in_a_thread(cx, 1600.0, false);
    a_second(o.cx);
    let high = |o: &mut Opened<'_>, what| o.cx.debug_bounds(what).expect("drawn").size.height;
    let channels = high(&mut o, "composer-box");
    assert_eq!(high(&mut o, "thread-composer-box"), channels);
    o.cx.simulate_input("one\ntwo");
    a_second(o.cx);
    assert!(high(&mut o, "thread-composer-box") > channels + px(15.0));
    o.press("enter");
    o.run_jobs();
    let text = o.shell(|s, _, cx| {
        let thread = s.composer(ComposeTarget::Thread).expect("open");
        thread.input.read(cx).text().to_owned()
    });
    assert_eq!(text, "", "it was sent");
}

/// A reply says how it's cancelled, to who can't see its button.
#[gpui::test]
fn a_reply_says_how_its_cancelled(cx: &mut TestAppContext) {
    let (mut o, root) = begin(cx, 1600.0, false);
    o.shell(|s, window, cx| {
        let row = s.client.message(root).expect("read").expect("kept");
        s.start_reply(ComposeTarget::Channel, &row, window, cx);
    });
    o.cx.run_until_parked();
    assert_eq!(a11y_tree::tree(o.cx).times_said("Escape cancels"), 1);
    o.press("escape");
    assert_eq!(a11y_tree::tree(o.cx).times_said("Escape cancels"), 0);
}

/// Choose `item` in the open menu, with the keys.
fn choose(o: &mut Opened<'_>, item: &str) {
    for _ in 0..12 {
        let tree = a11y_tree::tree(o.cx);
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.active.as_ref());
        if on.is_some_and(|n| n.label.as_deref() == Some(item)) {
            return o.cx.simulate_keystrokes("enter");
        }
        o.cx.simulate_keystrokes("down");
    }
    panic!("no {item}");
}

/// In Play GIFs and stickers are beside emoji, where there's room.
#[gpui::test]
fn plays_own_buttons_make_room_for_send(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, 1600.0, false);
        let has = |o: &mut Opened<'_>, tool: &str| a11y_tree::tree(o.cx).has("Button", tool);
        assert!(!has(&mut o, "GIF"));
        o.shell(|s, _, cx| {
            let home = s.workspaces[0].id;
            s.client.pretend_tone(home, Tone::Play);
            cx.notify();
        });
        for window in (SMALL as u32..=1600).step_by(100) {
            resize(&mut o, window as f32);
            assert_inside(o.cx, "composer-box", &EMPTY, &format!("at {window}"));
        }
        for tool in ["GIF", "Sticker"] {
            assert!(has(&mut o, tool), "{tool}, with room");
        }
        resize(&mut o, SMALL);
        assert!(!has(&mut o, "GIF"));
    });
}

/// What has no button of its own is in the + menu, and does there what it did.
#[gpui::test]
fn the_tools_are_in_the_add_menu(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, BESIDE, true);
        let item = |o: &mut Opened<'_>, label: &str| a11y_tree::tree(o.cx).has("MenuItem", label);
        o.tab_to("Add, mention or format");
        o.press("enter");
        for tool in ["Mention someone", "Emoji", "Formatting", "Actions"] {
            assert!(item(&mut o, tool), "{tool}");
        }
        choose(&mut o, "Formatting");
        assert!(item(&mut o, "Bold"), "the Aa menu, from +");
        choose(&mut o, "Bold");
        let typed =
            |o: &mut Opened<'_>| o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
        assert_eq!(typed(&mut o), "****");
        o.shell(|s, _, cx| {
            s.composer
                .input
                .update(cx, |input, cx| input.set_text("", cx))
        });

        o.tab_to("Add, mention or format");
        o.press("enter");
        choose(&mut o, "Mention someone");
        assert_eq!(typed(&mut o), "@", "ready for a name");
    });
}

/// A thread takes the chat's place when they'd both be too narrow to write in, and
/// gives it back.
#[gpui::test]
fn a_thread_and_the_chat_both_have_room_or_one_of_them_all(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = in_a_thread(cx, 1200.0, false);
        let mut alone = Vec::new();
        for window in (crate::NARROWEST_WINDOW as u32..=1200).step_by(20) {
            o.cx.simulate_resize(size(px(window as f32), px(800.0)));
            let when = format!("at {window}");
            assert_inside(o.cx, "thread-composer-box", &TOOLS, &when);
            match o.cx.debug_bounds("composer-box") {
                Some(chat) => assert!(chat.size.width >= px(260.0), "{when}"),
                None => alone.push(window),
            }
        }
        assert_eq!(alone.last(), Some(&900), "from there on beside each other");
        o.cx.simulate_resize(size(px(SMALL), px(800.0)));
        o.shell(|s, window, cx| s.close_thread(window, cx));
        assert!(o.cx.debug_bounds("composer-box").is_some(), "and back");
    });
}
