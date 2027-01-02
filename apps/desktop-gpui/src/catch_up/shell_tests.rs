//! Catching up in the shell: what's dealt, by key, and that nothing is read before you're
//! done with it.

use gpui::{KeyDownEvent, Keystroke, TestAppContext};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, Role as WorkspaceRole};
use yapp_protocol::http::UserDto;

use crate::a11y_tree;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

/// #general is open and read; #music has seven new messages, #plans one that's muted, and
/// #dinner two that name you.
fn behind(cx: &mut TestAppContext) -> (Opened<'_>, [ChannelId; 4]) {
    let mira = person("Mira");
    let mut home = workspace(
        "Home",
        WorkspaceRole::Member,
        &["general", "music", "plans", "dinner"],
    );
    home.channels[2].muted = true;
    let ids = [0, 1, 2, 3].map(|ix| home.channels[ix].id);
    let mut messages = Vec::new();
    for (ix, (new, text)) in [
        (0, "hi"),
        (7, "a song"),
        (1, "a plan"),
        (2, "@offline dinner?"),
    ]
    .into_iter()
    .enumerate()
    {
        let read = 3;
        home.channels[ix].last_read_seq = seq(read);
        home.channels[ix].latest_seq = seq(read + new);
        messages.extend((1..=read + new).map(|n| message(ids[ix], n, &mira, text)));
    }
    let mut o = open(cx, vec![home], messages);
    o.shell(|s, _, cx| {
        s.window_active = true;
        s.select_channel(ids[0], cx);
        for id in ids {
            s.refresh_unread(id);
        }
    });
    (o, ids)
}

const STARTS: [&str; 3] = ["Catch up,", "All caught up", "Something new"];

/// What the strip says, or the end.
fn says(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let said = ["Group", "Status"].map(|role| {
        let labels = tree
            .with_role(role)
            .into_iter()
            .filter_map(|n| n.label.clone());
        labels
            .into_iter()
            .find(|l| STARTS.iter().any(|start| l.starts_with(start)))
    });
    said.into_iter().flatten().next()
}

fn open_now(o: &mut Opened<'_>) -> Option<ChannelId> {
    o.shell(|s, _, _| s.channel)
}

fn unread(o: &mut Opened<'_>, channel: ChannelId) -> u32 {
    o.shell(|s, _, _| s.client.unread(channel).expect("counted"))
}

fn draft(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
}

/// `who` says something in `channel`, as its message number `n`.
fn says_there(o: &mut Opened<'_>, channel: ChannelId, n: i64, who: &UserDto) {
    let cache = o.cache.clone();
    let said = message(channel, n, who, "and another thing");
    o.rt.block_on(async { cache.apply_messages(vec![said]).await })
        .expect("kept");
    let changed = ClientEvent::MessagesChanged {
        channel_id: channel,
    };
    o.shell(|s, _, cx| s.on_event(Some(changed), cx));
}

fn you(o: &mut Opened<'_>) -> UserDto {
    UserDto {
        id: o.shell(|s, _, _| s.client.user_id()),
        ..person("You")
    }
}

fn begin(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| s.catch_up(window, cx));
    o.cx.run_until_parked();
}

#[gpui::test]
fn it_deals_one_at_a_time_and_says_when_its_done(cx: &mut TestAppContext) {
    let (mut o, [general, music, _, dinner]) = behind(cx);
    begin(&mut o);
    assert_eq!(
        open_now(&mut o),
        Some(dinner),
        "someone asked you something"
    );
    let strip = says(&mut o).expect("a strip");
    assert!(
        strip.starts_with("Catch up, 1 of 2: #dinner, 2 new since"),
        "{strip}"
    );
    o.run_jobs();
    assert_eq!(unread(&mut o, dinner), 2, "looking isn't being done");

    o.press("e");
    assert_eq!(open_now(&mut o), Some(music));
    assert!(says(&mut o).is_some_and(|s| s.starts_with("Catch up, 2 of 2: #music, 7 new")));
    assert!(o.until(|s| s.client.unread(dinner).is_ok_and(|n| n == 0)));

    o.press("l");
    let end = says(&mut o).expect("the end");
    assert!(end.starts_with("All caught up."), "{end}");
    assert!(
        end.ends_with("One waits for later, as unread as it was."),
        "{end}"
    );
    o.run_jobs();
    assert_eq!(unread(&mut o, music), 7);

    o.press("escape");
    assert_eq!((says(&mut o), open_now(&mut o)), (None, Some(general)));
}

/// What you share is said over the page at the end too.
#[gpui::test]
fn the_end_has_the_line_that_says_you_share(cx: &mut TestAppContext) {
    use yapp_client_core::call::{YourCamera, YourTerminal};
    let (mut o, [_, music, ..]) = behind(cx);
    o.shell(|s, _, _| {
        s.client.pretend_in_call(music, Vec::new(), YourCamera::Off);
        let on = YourTerminal::On { watchers: vec![] };
        s.client.pretend_your_terminal(on);
    });
    begin(&mut o);
    o.press("e");
    o.press("l");
    assert!(o.shell(|s, _, _| s.caught_up()));
    assert!(o.cx.debug_bounds("sharing-stop").is_some());
}

#[gpui::test]
fn whats_left_for_later_can_be_looked_at_again(cx: &mut TestAppContext) {
    let (mut o, [_, music, ..]) = behind(cx);
    begin(&mut o);
    o.press("e");
    o.press("l");
    o.tab_to("Look at those now");
    o.press("enter");
    assert_eq!(open_now(&mut o), Some(music));
    assert!(says(&mut o).is_some_and(|s| s.starts_with("Catch up, 1 of 1")));
}

#[gpui::test]
fn the_keys_are_letters_again_in_the_message_box(cx: &mut TestAppContext) {
    let (mut o, [_, _, _, dinner]) = behind(cx);
    begin(&mut o);
    o.press("r");
    o.cx.simulate_input("mel");
    assert_eq!(draft(&mut o), "mel");
    assert_eq!(open_now(&mut o), Some(dinner));
    // Escape goes back to the strip, and from there out of it.
    o.press("escape");
    assert!(says(&mut o).is_some());
    o.press("escape");
    assert_eq!((says(&mut o), open_now(&mut o)), (None, Some(dinner)));
}

#[gpui::test]
fn muting_one_goes_on_and_choosing_a_channel_ends_it(cx: &mut TestAppContext) {
    let (mut o, [_, music, plans, _]) = behind(cx);
    begin(&mut o);
    o.press("m");
    assert_eq!(open_now(&mut o), Some(music));
    o.shell(|s, _, cx| s.select_channel(plans, cx));
    assert_eq!(says(&mut o), None);
    o.press("e");
    assert_eq!(open_now(&mut o), Some(plans));
}

#[gpui::test]
fn space_is_the_strips_until_a_button_has_the_keys(cx: &mut TestAppContext) {
    let (mut o, [_, music, _, dinner]) = behind(cx);
    begin(&mut o);
    o.press("space");
    assert_eq!(open_now(&mut o), Some(dinner));
    o.tab_to("Later");
    o.press("space");
    assert_eq!(open_now(&mut o), Some(music));
}

/// What you write next is words too, not commands.
#[gpui::test]
fn sending_a_reply_keeps_the_caret_in_the_box(cx: &mut TestAppContext) {
    let (mut o, [_, _, _, dinner]) = behind(cx);
    begin(&mut o);
    o.press("r");
    o.cx.simulate_input("count me in");
    o.press("enter");
    assert_eq!(draft(&mut o), "", "sent");
    o.cx.simulate_input("me too");
    assert_eq!(draft(&mut o), "me too");
    assert_eq!(open_now(&mut o), Some(dinner));
    o.press("escape");
    o.press("l");
    assert_ne!(open_now(&mut o), Some(dinner), "the strip's again");
}

#[gpui::test]
fn a_key_held_down_does_it_once(cx: &mut TestAppContext) {
    for key in ["e", "l", "m"] {
        let (mut o, [_, music, ..]) = behind(cx);
        begin(&mut o);
        o.cx.simulate_keystrokes(key);
        for _ in 0..3 {
            let keystroke = Keystroke::parse(key).expect("a key");
            o.cx.simulate_event(KeyDownEvent {
                keystroke,
                is_held: true,
                prefer_character_input: false,
            });
        }
        o.run_jobs();
        assert_eq!(open_now(&mut o), Some(music), "{key}");
        assert_eq!(unread(&mut o, music), 7, "{key}");
        assert!(
            says(&mut o).is_some_and(|s| s.starts_with("Catch up, 2 of 2")),
            "{key}"
        );
    }
}

/// Your own message reads what came before it, so there's nothing left to come back to.
#[gpui::test]
fn one_you_answered_isnt_said_to_wait(cx: &mut TestAppContext) {
    let (mut o, [_, _, _, dinner]) = behind(cx);
    begin(&mut o);
    let you = you(&mut o);
    says_there(&mut o, dinner, 6, &you);
    assert_eq!(unread(&mut o, dinner), 0);
    o.press("l");
    o.press("e");
    let end = says(&mut o).expect("the end");
    assert!(end.starts_with("All caught up."), "{end}");
    assert!(!end.contains("later"), "{end}");
}

#[gpui::test]
fn one_left_and_then_read_elsewhere_doesnt_wait_either(cx: &mut TestAppContext) {
    let (mut o, [_, _, _, dinner]) = behind(cx);
    begin(&mut o);
    o.press("l");
    o.press("e");
    assert!(says(&mut o).is_some_and(|s| s.contains("One waits for later")));
    o.shell(|s, _, cx| s.mark_channel_read(dinner, cx));
    assert!(o.until(|s| s.unread_of(dinner) == 0));
    o.cx.run_until_parked();
    let end = says(&mut o).expect("the end");
    assert!(!end.contains("later"), "{end}");
}

#[gpui::test]
fn what_came_meanwhile_is_dealt_before_its_said_to_be_all(cx: &mut TestAppContext) {
    let (mut o, [general, music, plans, dinner]) = behind(cx);
    let mira = person("Mira");
    begin(&mut o);
    o.press("e");
    assert!(o.until(|s| s.unread_of(dinner) == 0));
    // Again where you were done, somewhere new, and in the muted one.
    says_there(&mut o, dinner, 6, &mira);
    says_there(&mut o, general, 4, &mira);
    says_there(&mut o, plans, 5, &mira);
    o.press("e");
    assert_eq!(open_now(&mut o), Some(general));
    assert!(says(&mut o).is_some_and(|s| s.starts_with("Catch up, 3 of 4: #general, 1 new")));
    o.press("e");
    assert_eq!(open_now(&mut o), Some(dinner));
    o.press("e");
    let end = says(&mut o).expect("the end");
    assert!(end.starts_with("All caught up."), "{end}");
    // Nothing of what you were just done with comes back.
    assert!(o.until(|s| {
        [general, music, dinner]
            .iter()
            .all(|&c| s.unread_of(c) == 0)
    }));
    o.cx.run_until_parked();
    assert_eq!(says(&mut o), Some(end));
}

/// The end stays on screen for as long as you like, so it can't go on saying it's all.
#[gpui::test]
fn the_end_says_so_when_something_new_comes(cx: &mut TestAppContext) {
    let (mut o, [_, music, ..]) = behind(cx);
    begin(&mut o);
    o.press("e");
    o.press("e");
    assert!(o.until(|s| s.unread_of(music) == 0));
    says_there(&mut o, music, 11, &person("Mira"));
    let end = says(&mut o);
    assert_eq!(end.as_deref(), Some("Something new came in."));
    o.tab_to("Go on");
    o.press("enter");
    assert_eq!(open_now(&mut o), Some(music));
    assert!(says(&mut o).is_some_and(|s| s.starts_with("Catch up, 3 of 3: #music, 1 new")));
}

/// Everything that can be pressed is reached by key, as you catch up and at the end.
#[gpui::test]
fn catching_up_can_be_walked(cx: &mut TestAppContext) {
    let (mut o, _) = behind(cx);
    o.bring_to_front();
    begin(&mut o);
    assert!(says(&mut o).is_some_and(|says| says.starts_with("Catch up, 1 of 2")));
    let wrong = crate::reach_tests::pages::wrongs(o.cx);
    assert!(wrong.is_empty(), "one that's dealt: {wrong:#?}");
    o.shell(|s, window, cx| window.focus(&s.catch_up.focus, cx));
    o.press("e");
    o.press("l");
    assert!(says(&mut o).is_some_and(|says| says.starts_with("All caught up.")));
    let wrong = crate::reach_tests::pages::wrongs(o.cx);
    assert!(wrong.is_empty(), "the end: {wrong:#?}");
}
