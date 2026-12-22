//! Catching up in the shell: what's dealt, by key, and that nothing is read before you're
//! done with it.

use gpui::TestAppContext;
use yapp_domain::{ChannelId, Role as WorkspaceRole};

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
            .find(|l| l.starts_with("Catch up,") || l.starts_with("All caught up"))
    });
    said.into_iter().flatten().next()
}

fn open_now(o: &mut Opened<'_>) -> Option<ChannelId> {
    o.shell(|s, _, _| s.channel)
}

fn unread(o: &mut Opened<'_>, channel: ChannelId) -> u32 {
    o.shell(|s, _, _| s.client.unread(channel).expect("counted"))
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
    let draft = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!((draft.as_str(), open_now(&mut o)), ("mel", Some(dinner)));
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
