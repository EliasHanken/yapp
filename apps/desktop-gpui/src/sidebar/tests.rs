//! The sidebar beside the page, away and over it, and your call in the rail meanwhile.

use gpui::{Bounds, Focusable as _, Modifiers, Pixels, TestAppContext, point, px, size};
use yapp_client_core::VoiceInput;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelId, ChannelMedium, Role};
use yapp_protocol::http::{DirectDto, VoiceStateDto};
use yapp_protocol::voice_host::HeldBackBy;

use super::{BESIDE_FROM, Sits};
use crate::a11y_tree::{self, A11yNode, A11yTree};
use crate::call_controls::shell_tests::{in_call, seated};
use crate::escape::Layer;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const HIDE: &str = "cmd-shift-b";

fn home(cx: &mut TestAppContext) -> Opened<'_> {
    let both = [
        workspace("Home", Role::Owner, &["general", "plans"]),
        workspace("Work", Role::Member, &["desk"]),
    ];
    let mut o = open(cx, both.into(), Vec::new());
    wide(&mut o, 1200.0);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o
}

fn wide(o: &mut Opened<'_>, width: f32) {
    o.cx.simulate_resize(size(px(width), px(700.0)));
    o.cx.run_until_parked();
}

fn sits(o: &mut Opened<'_>) -> Sits {
    let sits = o.shell(|s, _, _| s.sidebar_is());
    let one = |what| o.cx.debug_bounds(what).is_some();
    let drawn = ["channels", "your-place"].map(one).contains(&true);
    assert_eq!(drawn, sits != Sits::Away, "{sits:?}");
    sits
}

fn at(o: &mut Opened<'_>, what: &'static str) -> Bounds<Pixels> {
    o.cx.debug_bounds(what)
        .unwrap_or_else(|| panic!("{what} isn't drawn"))
}

fn click(o: &mut Opened<'_>, what: &'static str) {
    let there = at(o, what).center();
    o.cx.simulate_click(there, Modifiers::none());
    o.cx.run_until_parked();
}

fn on(tree: &A11yTree) -> Option<&A11yNode> {
    let mut nodes = tree.nodes.iter();
    nodes.find(|n| Some(&n.key) == tree.focus.as_ref())
}

fn keys_on(o: &mut Opened<'_>) -> Option<String> {
    on(&a11y_tree::tree(o.cx)).and_then(|n| n.label.clone())
}

fn writing(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window))
}

#[gpui::test]
fn the_keys_hide_it_and_the_page_gets_its_room(cx: &mut TestAppContext) {
    let mut o = home(cx);
    assert_eq!(sits(&mut o), Sits::Beside);
    let title = at(&mut o, "channel-title").left();
    let room = o.shell(|s, _, _| s.room_of_the_channel());
    o.press(HIDE);
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(at(&mut o, "channel-title").left() < title - px(150.0));
    assert_eq!(
        o.shell(|s, _, _| s.room_of_the_channel()),
        room + crate::theme::LAYOUT.sidebar_width
    );
    assert!(at(&mut o, "ws-1").size.width > px(0.0), "the rail stays");
    assert!(writing(&mut o), "you write on");
    o.press(HIDE);
    assert_eq!(sits(&mut o), Sits::Beside);
    assert_eq!(at(&mut o, "channel-title").left(), title);
}

#[gpui::test]
fn hidden_it_is_still_so_after_a_restart(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    o.restart();
    wide(&mut o, 1200.0);
    assert_eq!(sits(&mut o), Sits::Away);
}

#[gpui::test]
fn in_a_small_window_its_away_by_itself_and_comes_back(cx: &mut TestAppContext) {
    let mut o = home(cx);
    wide(&mut o, BESIDE_FROM - 1.0);
    assert_eq!(sits(&mut o), Sits::Away);
    // The keys lay it over the page there, and put it away again.
    o.press(HIDE);
    assert_eq!(sits(&mut o), Sits::Over);
    o.press(HIDE);
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(
        !o.shell(|s, _, _| s.left_at.sidebar_hidden),
        "not your choice"
    );
    wide(&mut o, BESIDE_FROM);
    assert_eq!(sits(&mut o), Sits::Beside);

    // One you hid doesn't come back with the room.
    o.press(HIDE);
    wide(&mut o, 600.0);
    wide(&mut o, 1200.0);
    assert_eq!(sits(&mut o), Sits::Away);
}

#[gpui::test]
fn over_the_page_nothing_moves_and_it_goes_as_you_choose(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    let title = at(&mut o, "channel-title");
    let leave = |o: &mut Opened<'_>, how: &str| {
        click(o, "sidebar-button");
        assert_eq!(sits(o), Sits::Over, "{how}");
        assert_eq!(at(o, "channel-title"), title, "{how}: the page stays");
    };

    leave(&mut o, "escape");
    o.press("escape");
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(writing(&mut o), "after Escape");

    leave(&mut o, "a press outside");
    o.cx.simulate_click(point(px(900.0), px(400.0)), Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(writing(&mut o), "after a press outside");

    leave(&mut o, "the open channel");
    click(&mut o, "row-general");
    assert_eq!(sits(&mut o), Sits::Away, "though it was open already");

    leave(&mut o, "a dialog");
    o.shell(|s, window, cx| s.new_channel(window, cx));
    assert_eq!(sits(&mut o), Sits::Away);
    o.press("escape");

    leave(&mut o, "another channel");
    click(&mut o, "row-plans");
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(writing(&mut o), "where you went");
    let plans = o.shell(|s, _, _| s.workspaces[0].channels[1].id);
    assert_eq!(o.shell(|s, _, _| s.channel), Some(plans));
}

#[gpui::test]
fn from_over_the_page_its_button_has_it_stay(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    click(&mut o, "sidebar-button");
    click(&mut o, "sidebar-button");
    assert_eq!(sits(&mut o), Sits::Beside);
    assert!(!o.shell(|s, _, _| s.left_at.sidebar_hidden));
    // Without the room it goes instead.
    wide(&mut o, 600.0);
    click(&mut o, "sidebar-button");
    assert_eq!(sits(&mut o), Sits::Over);
    click(&mut o, "sidebar-button");
    assert_eq!(sits(&mut o), Sits::Away);
}

#[gpui::test]
fn another_workspace_shows_its_channels_there(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    click(&mut o, "sidebar-button");
    click(&mut o, "ws-1");
    assert_eq!(o.shell(|s, _, _| s.ws_ix), 1);
    assert_eq!(sits(&mut o), Sits::Over);
    click(&mut o, "row-desk");
    assert_eq!(sits(&mut o), Sits::Away);
}

#[gpui::test]
fn the_button_says_how_it_is_and_keeps_the_keys(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.tab_to("Sidebar, shown");
    o.press("enter");
    assert_eq!(sits(&mut o), Sits::Away);
    assert_eq!(keys_on(&mut o).as_deref(), Some("Sidebar, hidden"));
    o.press("enter");
    assert_eq!(sits(&mut o), Sits::Over);
    assert_eq!(keys_on(&mut o).as_deref(), Some("Sidebar, shown"));
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button").into_iter();
    let ours = buttons.filter(|b| {
        b.label
            .as_deref()
            .is_some_and(|l| l.starts_with("Sidebar,"))
    });
    assert_eq!(ours.count(), 1, "never two");
    o.press("escape");
    assert_eq!(keys_on(&mut o).as_deref(), Some("Sidebar, hidden"));

    // Enter on a channel: the keys aren't in its message box, where another Enter would send.
    o.press("enter");
    o.tab_to("Channel plans");
    o.press("enter");
    assert_eq!(sits(&mut o), Sits::Away);
    assert_eq!(keys_on(&mut o).as_deref(), Some("Sidebar, hidden"));
}

#[gpui::test]
fn hidden_while_it_has_the_keys_you_write_again(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.tab_to("Channel plans");
    o.press(HIDE);
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(writing(&mut o));
    o.press(HIDE);
    o.tab_to("Channel plans");
    wide(&mut o, 600.0);
    assert!(
        writing(&mut o),
        "as a window too small for it takes it away"
    );
}

#[gpui::test]
fn tab_never_goes_to_the_page_under_it(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    click(&mut o, "sidebar-button");
    let mut walked = Vec::new();
    for key in ["tab"; 30].into_iter().chain(["shift-tab"; 30]) {
        o.cx.simulate_keystrokes(key);
        walked.extend(keys_on(&mut o));
    }
    let went = |to: &str| walked.iter().any(|on| on == to);
    assert!(
        went("Workspace Work") && went("Channel plans"),
        "{walked:?}"
    );
    assert!(
        !went("Details panel") && !went("Edit the channel topic"),
        "{walked:?}"
    );
    assert!(!writing(&mut o));
}

#[gpui::test]
fn what_hung_in_it_closes_with_it(cx: &mut TestAppContext) {
    let mut o = home(cx);
    click(&mut o, "workspace-name");
    assert!(o.shell(|s, _, _| s.workspace_menu.target().is_some()));
    o.press(HIDE);
    assert!(o.shell(|s, _, _| s.workspace_menu.target().is_none()));
    assert!(writing(&mut o));

    o.press(HIDE);
    click(&mut o, "your-status");
    assert!(o.shell(|s, _, _| s.status_menu.target().is_some()));
    o.press(HIDE);
    assert!(o.shell(|s, _, _| s.status_menu.target().is_none()));

    o.press(HIDE);
    click(&mut o, "your-profile");
    assert!(o.shell(|s, _, cx| s.is_open(Layer::ProfileCard, cx)));
    o.press(HIDE);
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(!o.shell(|s, _, cx| s.is_open(Layer::ProfileCard, cx)));
}

#[gpui::test]
fn every_page_has_the_button_at_the_same_place(cx: &mut TestAppContext) {
    let mut o = home(cx);
    let client = o.shell(|s, _, _| s.client.clone());
    client.pretend_server_has(true, true);
    o.rt.block_on(client.pretend_inbox(Some(Vec::new())))
        .expect("an empty list kept");
    client.pretend_events(Some(Vec::new()), &[]);
    o.shell(|s, _, cx| s.show_friends(true, crate::friends::no_lists(), cx));
    o.press(HIDE);
    let in_a_channel = at(&mut o, "sidebar-button");
    type Page =
        fn(&mut crate::shell::Shell, &mut gpui::Window, &mut gpui::Context<crate::shell::Shell>);
    let pages: [(&str, Page); 4] = [
        ("For you", |s, window, cx| s.open_activity(window, cx)),
        ("Requests", |s, window, cx| s.open_requests(window, cx)),
        ("Friends", |s, window, cx| s.open_friends(window, cx)),
        ("Events", |s, window, cx| s.open_events(window, cx)),
    ];
    for (page, open_it) in pages {
        o.shell(open_it);
        assert!(o.shell(|s, _, _| s.page_open()), "{page}");
        assert_eq!(at(&mut o, "sidebar-button"), in_a_channel, "{page}");
        // Opened again from there, it's still what you chose.
        click(&mut o, "sidebar-button");
        assert_eq!(sits(&mut o), Sits::Over, "{page}");
        o.shell(open_it);
        assert_eq!(sits(&mut o), Sits::Away, "{page}");
        // For you has your place's sidebar.
        o.press("cmd-1");
    }
}

#[gpui::test]
fn whats_unread_stays_in_the_rail_and_the_button_tells_of_the_rest(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let both = ["Home", "Work"].map(|name| workspace(name, Role::Member, &["general"]));
    let there = both[1].channels[0].id;
    let mut o = open(cx, both.to_vec(), vec![message(there, 1, &mira, "hello")]);
    wide(&mut o, 1200.0);
    let icons = |o: &mut Opened<'_>| a11y_tree::tree(o.cx).buttons_in("Workspaces");
    let before = icons(&mut o);
    assert!(
        before.contains(&"Workspace Work, unread".to_owned()),
        "{before:?}"
    );
    o.press(HIDE);
    assert_eq!(icons(&mut o), before);
    assert!(o.cx.debug_bounds("new-in-the-sidebar").is_none());

    let (cache, direct) = (o.cache.clone(), ChannelId::new());
    let me = o.shell(|s, _, _| s.client.user());
    let conversation: DirectDto = serde_json::from_value(serde_json::json!({
        "id": direct, "members": [me, mira], "latest_seq": 0,
    }))
    .expect("a conversation");
    let said = message(direct, 1, &mira, "are you there?");
    o.rt.block_on(async {
        cache
            .upsert_directory(both.to_vec(), vec![conversation])
            .await?;
        cache.apply_messages(vec![said]).await
    })
    .expect("kept");
    o.shell(|s, _, cx| {
        s.reload_workspaces();
        cx.notify();
    });
    // Home says so, wherever you are, so the button needn't.
    assert!(o.cx.debug_bounds("new-in-the-sidebar").is_none());
    assert!(o.cx.debug_bounds("home-number").is_some());
    o.shell(|s, window, cx| s.open_your_place(window, cx));
    assert!(o.cx.debug_bounds("home-number").is_some());
    assert!(o.cx.debug_bounds("new-in-the-sidebar").is_none());
    let tree = a11y_tree::tree(o.cx);
    let says = tree.labelled("Sidebar, hidden").description.clone();
    assert!(!says.is_some_and(|says| says.contains("Something new")));
}

/// Mira wrote to you, and there's room for more: her conversation is in the sidebar alone.
#[gpui::test]
fn the_rail_has_your_workspaces_and_nothing_under_them(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut o = home(cx);
    let (cache, direct) = (o.cache.clone(), ChannelId::new());
    let me = o.shell(|s, _, _| s.client.user());
    let conversation: DirectDto = serde_json::from_value(serde_json::json!({
        "id": direct, "members": [me, mira], "latest_seq": 0,
    }))
    .expect("a conversation");
    let both = ["Home", "Work"].map(|name| workspace(name, Role::Member, &["general"]));
    o.rt.block_on(async {
        cache
            .upsert_directory(both.to_vec(), vec![conversation])
            .await?;
        let said = message(direct, 1, &mira, "are you there?");
        cache.apply_messages(vec![said]).await
    })
    .expect("kept");
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.reload_workspaces();
        cx.notify();
    });
    assert_eq!(at(&mut o, "rail").bottom(), px(700.0), "no line, no gap");
    // From the last of them on: in the sidebar, and with that away in the page's header.
    for next in ["Home, workspace menu", "Sidebar, hidden"] {
        o.tab_to("New workspace");
        o.press("tab");
        assert_eq!(keys_on(&mut o).as_deref(), Some(next));
        o.press(HIDE);
    }
}

/// With the sidebar away your call is right under them.
#[gpui::test]
fn your_call_in_the_rail_is_right_under_the_workspaces(cx: &mut TestAppContext) {
    let mut o = looking_elsewhere(cx, YourCamera::Off);
    o.press(HIDE);
    let high = o.shell(|_, window, _| window.viewport_size().height);
    let (icons, call) = (at(&mut o, "rail"), at(&mut o, "rail-call"));
    let room = crate::theme::Theme::space(2);
    assert_eq!(icons.bottom() + room, call.top());
    assert_eq!(call.bottom() + room, high);
}

/// What a button says of itself: how it's pressed, and why.
fn says(tree: &A11yTree, name: &str) -> (Option<String>, Option<String>) {
    let mut found = tree.with_role("Button").into_iter();
    let button = found.find(|b| b.label.as_deref() == Some(name));
    let button = button.unwrap_or_else(|| panic!("no {name}"));
    (button.toggled.clone(), button.description.clone())
}

/// You're in the lounge's call, and look at Friends: only the box or the rail has its buttons.
fn looking_elsewhere(cx: &mut TestAppContext, camera: YourCamera) -> Opened<'_> {
    let mut o = in_call(cx, camera);
    o.shell(|s, window, cx| {
        s.show_friends(true, crate::friends::no_lists(), cx);
        s.open_friends(window, cx);
    });
    o
}

#[gpui::test]
fn the_call_in_the_rail_says_what_its_box_does(cx: &mut TestAppContext) {
    let mut o = looking_elsewhere(cx, YourCamera::Off);
    let compare = |o: &mut Opened<'_>, how: &str| {
        let tree = a11y_tree::tree(o.cx);
        let region = |tree: &A11yTree| {
            let regions = tree.with_role("Region").into_iter();
            let mut said = regions.filter_map(|r| r.label.clone());
            said.find(|label| label.starts_with("In voice"))
        };
        let (box_says, mute) = (region(&tree), says(&tree, "Mute"));
        assert!(o.cx.debug_bounds("rail-call").is_none(), "{how}: once");
        o.press(HIDE);
        let tree = a11y_tree::tree(o.cx);
        assert!(o.cx.debug_bounds("rail-call").is_some(), "{how}");
        assert_eq!(region(&tree), box_says, "{how}");
        assert_eq!(says(&tree, "Mute"), mute, "{how}");
        let (_, room) = says(&tree, "Back to the call in lounge");
        assert_eq!(room, box_says, "{how}: also when you point at it");
        says(&tree, "Leave voice");
        o.press(HIDE);
        (mute, box_says.expect("in a call"))
    };
    let (open, _) = compare(&mut o, "heard");
    assert_eq!(open.0.as_deref(), Some("False"));
    seated(&mut o, true, false);
    let (muted, _) = compare(&mut o, "muted");
    assert_eq!(muted.0.as_deref(), Some("True"));
    seated(&mut o, false, true);
    compare(&mut o, "deafened");
    seated(&mut o, false, false);

    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.set_push_to_talk_key(Some("v")))
        .expect("kept");
    o.rt.block_on(client.set_voice_input(VoiceInput::PushToTalk))
        .expect("kept");
    let (_, talk) = compare(&mut o, "push to talk");
    assert!(talk.contains("Hold V to talk"), "{talk}");

    o.shell(|s, _, cx| {
        let by = HeldBackBy::Mute;
        let held = yapp_client_core::HeldBack { by, until: None };
        s.client.pretend_held_back(held);
        cx.notify();
    });
    let (held, _) = compare(&mut o, "muted by a moderator");
    assert_eq!(held.0.as_deref(), Some("True"));
}

#[gpui::test]
fn the_rail_leads_back_to_the_call_and_the_rest_is_over_the_page(cx: &mut TestAppContext) {
    let mut o = looking_elsewhere(cx, YourCamera::Off);
    o.press(HIDE);
    click(&mut o, "sidebar-button");
    assert!(
        o.cx.debug_bounds("voice-bar-buttons").is_some(),
        "all of it"
    );
    assert!(o.cx.debug_bounds("rail-call").is_none(), "not twice");
    o.press("escape");
    click(&mut o, "rail-call-room");
    assert!(!o.shell(|s, _, _| s.page_open()), "at the call");
}

#[gpui::test]
fn your_camera_is_in_the_rail_while_its_on(cx: &mut TestAppContext) {
    let mut o = looking_elsewhere(cx, YourCamera::On);
    let _call = o.shell(|s, _, _| {
        let engine = crate::camera_view::shell_tests::OneCamera::that_shares();
        s.client.pretend_engine(std::sync::Arc::new(engine))
    });
    o.press(HIDE);
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(says(&tree, "Camera").0.as_deref(), Some("True"));
}

#[gpui::test]
fn in_a_low_window_the_call_stays_and_the_icons_scroll(cx: &mut TestAppContext) {
    let mut many: Vec<_> = (1..=14)
        .map(|n| workspace(&format!("Place {n}"), Role::Member, &["general"]))
        .collect();
    many[0].channels[0].medium = ChannelMedium::Voice;
    let room = many[0].channels[0].id;
    let mut o = open(cx, many, Vec::new());
    o.shell(|s, _, cx| {
        let seat = VoiceStateDto {
            user_id: s.client.user_id(),
            channel_id: room,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            muted_by_staff: false,
            terminal: None,
            aside: None,
            second_share: None,
            asking: None,
        };
        s.client.pretend_online();
        s.client.pretend_in_voice(room, vec![seat]);
        cx.notify();
    });
    o.cx.simulate_resize(size(px(600.0), px(400.0)));
    o.shell(|s, _, cx| {
        s.switch_workspace(13, cx);
        cx.notify();
    });
    let call = at(&mut o, "rail-call");
    assert!(call.bottom() <= px(400.0), "{call:?}");
    let open = at(&mut o, "ws-13");
    assert!(
        open.top() >= px(0.0) && open.bottom() <= call.top(),
        "{open:?} over {call:?}"
    );
}

#[gpui::test]
fn a_long_name_leaves_the_button_its_place(cx: &mut TestAppContext) {
    let long = "The Society for the Preservation of Very Long Names in Small Places";
    let mut o = open(cx, vec![workspace(long, Role::Owner, &[long])], Vec::new());
    wide(&mut o, 1200.0);
    let (button, list) = (at(&mut o, "sidebar-button"), at(&mut o, "channels"));
    assert_eq!(button.size.width, px(crate::theme::LAYOUT.icon_button));
    assert!(button.right() <= list.right(), "{button:?}");
    assert!(at(&mut o, "workspace-name").right() <= button.left());
    wide(&mut o, 560.0);
    assert_eq!(
        at(&mut o, "sidebar-button").size.width,
        px(crate::theme::LAYOUT.icon_button)
    );
}

#[gpui::test]
fn your_card_opens_in_sight_while_the_sidebar_is_away(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    o.shell(|s, window, cx| s.write_status(window, cx));
    let card = at(&mut o, "profile-card");
    assert!(
        card.left() >= px(crate::theme::LAYOUT.rail_width) && card.bottom() <= px(700.0),
        "{card:?}"
    );
    assert!(card.top() < px(100.0), "at the top left: {card:?}");
}

/// Its message box is covered: what you type next isn't for it.
#[gpui::test]
fn another_workspace_by_its_keys_leaves_the_covered_box_alone(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.shell(|s, window, cx| {
        s.show_friends(true, crate::friends::no_lists(), cx);
        s.open_friends(window, cx);
    });
    o.press(HIDE);
    for keys in [true, false] {
        click(&mut o, "sidebar-button");
        match keys {
            true => o.press("cmd-2"),
            false => click(&mut o, "ws-0"),
        }
        assert_eq!(sits(&mut o), Sits::Over);
        assert!(!writing(&mut o), "keys {keys}");
        o.press("escape");
        assert!(writing(&mut o), "keys {keys}: there now");
        o.shell(|s, window, cx| s.open_friends(window, cx));
    }
}

#[gpui::test]
fn home_tells_of_a_wave_a_reminder_and_replies(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    let mira = person("Mira");
    let general = o.shell(|s, _, _| s.workspaces[0].channels[0].id);
    let dot = |o: &mut Opened<'_>| o.cx.debug_bounds("home-dot").is_some();
    assert!(!dot(&mut o));

    let lists = serde_json::from_value(serde_json::json!({
        "friends": [{"user": mira, "since": "2026-01-01T00:00:00Z", "status": "online"}],
        "incoming": [], "outgoing": [], "blocked": [],
    }))
    .expect("a friend");
    o.shell(|s, _, cx| {
        s.show_friends(true, lists, cx);
        s.client.pretend_wave(mira.id);
        cx.notify();
    });
    assert!(dot(&mut o), "a wave");
    o.shell(|s, _, cx| {
        s.show_friends(true, crate::friends::no_lists(), cx);
        cx.notify();
    });
    assert!(!dot(&mut o));

    let due = time::OffsetDateTime::UNIX_EPOCH;
    let reminder = yapp_protocol::reminders::ReminderDto {
        message: message(general, 1, &mira, "hello"),
        remind_at: due,
        only_if_no_reply: false,
        due_since: Some(due),
    };
    let remind = |o: &mut Opened<'_>, list| {
        o.shell(|s, _, cx| {
            s.client.pretend_reminders(list);
            cx.notify();
        })
    };
    remind(&mut o, vec![reminder]);
    assert!(dot(&mut o), "a reminder");
    remind(&mut o, Vec::new());
    assert!(!dot(&mut o));

    o.shell(|s, _, cx| {
        s.client.pretend_thread_follows();
        s.followed.set(&[yapp_client_core::cache::FollowedThread {
            channel_id: general,
            root_id: yapp_domain::MessageId::new(),
            unread: 2,
            leaving: false,
        }]);
        cx.notify();
    });
    assert!(dot(&mut o), "replies in a thread");
}

/// Others may see you unmuted: the rail says so, and leads to where it can be tried again.
#[gpui::test]
fn what_the_server_wasnt_told_is_in_the_rail(cx: &mut TestAppContext) {
    let mut o = looking_elsewhere(cx, YourCamera::Off);
    o.press(HIDE);
    o.shell(|s, _, cx| {
        s.client.pretend_mute_not_told();
        cx.notify();
    });
    let tree = a11y_tree::tree(o.cx);
    let (_, room) = says(&tree, "Show the call in the sidebar");
    let room = room.expect("why");
    assert!(room.contains("they may see you unmuted"), "{room}");
    click(&mut o, "rail-call-room");
    assert!(a11y_tree::tree(o.cx).has("Button", "Try again"));
}

#[gpui::test]
fn the_palette_brings_it_over_in_a_small_window(cx: &mut TestAppContext) {
    let mut o = home(cx);
    wide(&mut o, 600.0);
    o.press("cmd-k");
    o.cx.simulate_input("hide the sidebar");
    o.run_jobs();
    o.press("enter");
    assert_eq!(sits(&mut o), Sits::Over);
    assert!(!writing(&mut o), "the message box is covered");
}

/// Escape closes one thing at a time.
#[gpui::test]
fn a_rows_menu_closes_before_it_does(cx: &mut TestAppContext) {
    let mut o = home(cx);
    wide(&mut o, 600.0);
    o.press(HIDE);
    let row = at(&mut o, "row-plans").center();
    let (right, none) = (gpui::MouseButton::Right, Modifiers::none());
    o.cx.simulate_mouse_down(row, right, none);
    o.cx.simulate_mouse_up(row, right, none);
    o.cx.run_until_parked();
    let menus = |o: &mut Opened<'_>| a11y_tree::tree(o.cx).with_role("Menu").len();
    assert_eq!((menus(&mut o), sits(&mut o)), (1, Sits::Over));
    o.press("escape");
    assert_eq!((menus(&mut o), sits(&mut o)), (0, Sits::Over));
    o.press("escape");
    assert_eq!(sits(&mut o), Sits::Away);
    assert!(writing(&mut o));
}

#[gpui::test]
fn your_card_closed_you_write_again(cx: &mut TestAppContext) {
    let mut o = home(cx);
    o.press(HIDE);
    o.shell(|s, window, cx| s.write_status(window, cx));
    o.press("escape");
    o.press("escape");
    assert!(!o.shell(|s, _, cx| s.is_open(Layer::ProfileCard, cx)));
    assert!(writing(&mut o));
}
