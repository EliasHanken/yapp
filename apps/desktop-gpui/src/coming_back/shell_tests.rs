//! Coming back to where you were, in the shell.

use gpui::{ListOffset, TestAppContext, px};
use yapp_domain::{ChannelId, Role};
use yapp_protocol::http::WorkspaceDto;

use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};

fn two_workspaces() -> Vec<WorkspaceDto> {
    vec![
        workspace("Home", Role::Member, &["general", "photos"]),
        workspace("Work", Role::Member, &["standup", "design"]),
    ]
}

fn go(o: &mut Opened<'_>, channel: ChannelId) {
    o.shell(|s, _, cx| s.select_channel(channel, cx));
}

fn opened(o: &mut Opened<'_>) -> Option<ChannelId> {
    o.shell(|s, _, _| s.channel)
}

#[gpui::test]
fn each_workspace_opens_the_channel_you_left_it_in(cx: &mut TestAppContext) {
    let all = two_workspaces();
    let (photos, design) = (all[0].channels[1].id, all[1].channels[1].id);
    let mut o = open(cx, all, vec![]);
    go(&mut o, design);
    go(&mut o, photos);
    let index = |s: &Shell, name: &str| s.workspaces.iter().position(|w| w.name == name).unwrap();
    o.shell(|s, _, cx| s.switch_workspace(index(s, "Work"), cx));
    assert_eq!(opened(&mut o), Some(design));
    o.shell(|s, _, cx| s.switch_workspace(index(s, "Home"), cx));
    assert_eq!(opened(&mut o), Some(photos));
}

#[gpui::test]
fn the_next_start_is_where_you_left_with_the_panel_as_it_was(cx: &mut TestAppContext) {
    let all = two_workspaces();
    let design = all[1].channels[1].id;
    let mut o = open(cx, all, vec![]);
    go(&mut o, design);
    o.shell(|s, _, cx| s.toggle_details(cx));
    // What a next start reads, once it's written: the panel was the last to change.
    assert!(o.until(|s| !s.client.left_at().details_open));
    let kept = o.shell(|s, _, _| s.client.left_at());
    o.shell(|s, _, _| {
        s.left_at = kept;
        let (ws, channel) = s.initial_channel().unwrap();
        assert_eq!(s.workspaces[ws].name, "Work");
        assert_eq!(channel, design);
        // It was deleted meanwhile, or you were taken out of it.
        s.workspaces[ws].channels.retain(|c| c.id != design);
        let (still, first) = s.initial_channel().unwrap();
        assert_eq!((still, first), (ws, s.workspaces[ws].channels[0].id));
    });
}

#[gpui::test]
fn a_conversation_is_never_what_you_come_back_to(cx: &mut TestAppContext) {
    let all = two_workspaces();
    let photos = all[0].channels[1].id;
    let mut o = open(cx, all, vec![]);
    go(&mut o, photos);
    // Not in any workspace, as a direct message isn't.
    go(&mut o, ChannelId::new());
    let next = o.shell(|s, _, _| s.initial_channel().map(|(_, ch)| ch));
    assert_eq!(next, Some(photos));
}

#[gpui::test]
fn a_channel_opens_at_the_place_you_were_reading(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Member, &["general", "photos"]);
    for channel in &mut home.channels {
        channel.last_read_seq = seq(90);
    }
    let (general, photos) = (home.channels[0].id, home.channels[1].id);
    let mira = person("Mira");
    let messages = (1..=90).map(|n| message(general, n, &mira, "hello"));
    let mut o = open(cx, vec![home], messages.collect());
    go(&mut o, general);
    o.shell(|s, _, cx| {
        s.list.as_ref().unwrap().state.scroll_to(ListOffset {
            item_ix: 30,
            offset_in_item: px(4.0),
        });
        cx.notify();
    });
    let top = |o: &mut Opened<'_>| {
        o.shell(|s, _, _| {
            let state = &s.list.as_ref().unwrap().state;
            (!state.is_following_tail()).then(|| state.logical_scroll_top().item_ix)
        })
    };
    go(&mut o, photos);
    assert_eq!(
        top(&mut o),
        None,
        "a channel you didn't scroll is at its newest"
    );
    go(&mut o, general);
    assert_eq!(top(&mut o), Some(30));

    go(&mut o, general);
    assert_eq!(top(&mut o), None, "opened again while open: the newest");
    o.shell(|s, _, _| {
        s.list.as_ref().unwrap().state.scroll_to(ListOffset {
            item_ix: 30,
            offset_in_item: px(0.0),
        })
    });
    go(&mut o, photos);
    o.shell(|s, _, cx| {
        s.forget_place(general);
        s.select_channel(general, cx);
    });
    assert_eq!(top(&mut o), None, "from its notification: the newest");
}

#[gpui::test]
fn control_tab_goes_between_the_last_two_places(cx: &mut TestAppContext) {
    let all = two_workspaces();
    let (general, design) = (all[0].channels[0].id, all[1].channels[1].id);
    let mut o = open(cx, all, vec![]);
    go(&mut o, general);
    go(&mut o, design);
    for there in [general, design, general] {
        o.cx.simulate_keystrokes("ctrl-tab");
        assert_eq!(opened(&mut o), Some(there));
    }
}

#[gpui::test]
fn control_tab_passes_over_a_place_that_is_gone(cx: &mut TestAppContext) {
    let all = two_workspaces();
    let (general, photos) = (all[0].channels[0].id, all[0].channels[1].id);
    let mut o = open(cx, all, vec![]);
    go(&mut o, general);
    // A conversation that isn't in the list.
    go(&mut o, ChannelId::new());
    go(&mut o, photos);
    o.cx.simulate_keystrokes("ctrl-tab");
    assert_eq!(opened(&mut o), Some(general));
}

#[gpui::test]
fn control_tab_leaves_a_page_for_the_channel_under_it_and_a_dialog_alone(cx: &mut TestAppContext) {
    let all = two_workspaces();
    let (general, photos) = (all[0].channels[0].id, all[0].channels[1].id);
    let mut o = open(cx, all, vec![]);
    go(&mut o, general);
    go(&mut o, photos);
    o.shell(|s, window, cx| {
        s.friends_shown = true;
        s.open_friends(window, cx);
        assert!(s.page_open());
    });
    o.cx.simulate_keystrokes("ctrl-tab");
    assert_eq!(opened(&mut o), Some(photos));
    assert!(!o.shell(|s, _, _| s.page_open()));
    o.shell(|s, window, cx| s.toggle_search(window, cx));
    o.cx.simulate_keystrokes("ctrl-tab");
    assert_eq!(opened(&mut o), Some(photos));
    assert!(o.shell(|s, _, _| s.has_modal()));
}

#[gpui::test]
fn control_tab_held_goes_once_and_not_from_under_the_actions(cx: &mut TestAppContext) {
    let all = two_workspaces();
    let (general, photos) = (all[0].channels[0].id, all[0].channels[1].id);
    let mut o = open(cx, all, vec![]);
    go(&mut o, general);
    go(&mut o, photos);
    o.hold("ctrl-tab", 1);
    assert_eq!(opened(&mut o), Some(general));
    o.shell(|s, window, cx| s.toggle_actions(window, cx));
    o.press("ctrl-tab");
    assert_eq!(opened(&mut o), Some(general));
    assert!(o.shell(|s, _, _| s.actions.is_some()));
}
