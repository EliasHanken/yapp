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

const TOOLS: [&str; 5] = [
    "composer-actions-button",
    "composer-add",
    "composer-voice",
    "send",
    "send-options",
];

#[gpui::test]
fn the_tools_fit_beside_something_large(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, BESIDE, true);
        assert_inside(o.cx, "composer-box", &TOOLS, "empty");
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
        assert_inside(o.cx, "composer-box", &TOOLS, "empty");
        o.cx.simulate_input("On it");
        assert_inside(o.cx, "composer-box", &TOOLS, "with text");
    });
}

#[gpui::test]
fn the_tools_fit_in_a_thread(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let o = in_a_thread(cx, BESIDE, true);
        let tools = &TOOLS[..4];
        assert_inside(o.cx, "thread-composer-box", tools, "empty");
        o.cx.simulate_input("On it");
        assert_inside(o.cx, "thread-composer-box", tools, "with text");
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
        assert_inside(o.cx, "composer-box", &["send", "send-options"], "a command");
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

/// What doesn't fit goes in an order: the key hint, the words on ⇧⌘J, the word on Send;
/// and it all comes back with the room.
#[gpui::test]
fn what_goes_first_is_what_you_need_least(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, 1600.0, false);
        o.cx.simulate_input("On it");
        let wide = |o: &mut Opened<'_>, window: f32, part: &'static str| {
            o.cx.simulate_resize(size(px(window), px(800.0)));
            o.cx.debug_bounds(part).map(|b| f32::from(b.size.width))
        };
        let key = wide(&mut o, 1600.0, "composer-actions-button");
        let send = wide(&mut o, 1600.0, "send");
        assert!(wide(&mut o, 1600.0, "composer-key-hint").is_some());
        let (mut hint_went, mut key_went, mut send_went) = (None, None, None);
        for window in (SMALL as u32..=1600).rev().step_by(4) {
            let at = window as f32;
            if wide(&mut o, at, "composer-key-hint").is_none() {
                hint_went.get_or_insert(window);
            }
            if wide(&mut o, at, "composer-actions-button") < key {
                key_went.get_or_insert(window);
            }
            if wide(&mut o, at, "send") < send {
                send_went.get_or_insert(window);
            }
            assert_inside(o.cx, "composer-box", &TOOLS, &format!("at {window}"));
        }
        assert!(hint_went > key_went && key_went > send_went, "one by one");
        assert!(send_went.is_some());
        let tree = a11y_tree::tree(o.cx);
        assert!(tree.has("Button", "Send"), "it's still called that");
        assert_eq!(wide(&mut o, 1600.0, "send"), send);
    });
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

/// In Play the row has GIFs and stickers too. They're in the + menu anyway, so they go
/// before anything that isn't.
#[gpui::test]
fn plays_own_buttons_make_room_for_send(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, BESIDE, true);
        o.shell(|s, _, cx| {
            let home = s.workspaces[0].id;
            s.client.pretend_tone(home, Tone::Play);
            cx.notify();
        });
        let has = |o: &mut Opened<'_>, tool: &str| a11y_tree::tree(o.cx).has("Button", tool);
        assert!(!has(&mut o, "GIF") && has(&mut o, "Emoji"));
        assert_inside(o.cx, "composer-box", &TOOLS, "in Play");
        o.shell(|s, _, cx| s.close_large(cx));
        for window in (SMALL as u32..=1600).step_by(20) {
            o.cx.simulate_resize(size(px(window as f32), px(800.0)));
            assert_inside(o.cx, "composer-box", &TOOLS, &format!("at {window}"));
        }
        for tool in ["GIF", "Sticker"] {
            assert!(has(&mut o, tool), "{tool}, with room");
        }
    });
}

/// With least room, @, emoji and Aa are in the + menu, and do there what they did.
#[gpui::test]
fn the_tools_that_dont_fit_are_in_the_add_menu(cx: &mut TestAppContext) {
    with_both_names(cx, |cx| {
        let mut o = at(cx, BESIDE, true);
        let named =
            |o: &mut Opened<'_>, role: &str, label: &str| a11y_tree::tree(o.cx).has(role, label);
        assert!(named(&mut o, "Button", "Emoji"));
        o.shell(|s, _, cx| {
            s.client.pretend_scheduled(scheduled(12));
            cx.notify();
        });
        for tool in ["Mention someone", "Emoji", "Formatting"] {
            assert!(!named(&mut o, "Button", tool), "{tool} takes no room");
        }
        o.tab_to("Add, mention or format");
        o.press("enter");
        for tool in ["Mention someone", "Emoji", "Formatting"] {
            assert!(named(&mut o, "MenuItem", tool), "{tool}");
        }
        choose(&mut o, "Formatting");
        assert!(named(&mut o, "MenuItem", "Bold"), "the Aa menu, from +");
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
            assert_inside(o.cx, "thread-composer-box", &TOOLS[..4], &when);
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
