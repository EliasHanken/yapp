//! Friends inside the shell: what the Friends page covers, where the keys go after a
//! dialog over it, the gate, an Add friend answer that comes after its dialog closed,
//! and (slice 4) friendship from a person's menu and card, and friend requests on the
//! Requests row.

use std::rc::Rc;

use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use yapp_domain::ChannelId;

use super::tests::{incoming, lists, person};
use super::{FriendAction, OFFLINE};
use crate::a11y_tree;
use crate::form::testing::{offline_client_with, run_jobs, run_jobs_until};
use crate::shell::{ModalKind, Shell};
use crate::status_sentence::Sentence;
use yapp_client_core::friends::FriendState;
use yapp_protocol::friends::FriendsResponse;
use yapp_protocol::http::UserDto;
use yapp_protocol::profile::StatusTextDto;

struct Opened<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

/// The shell for an offline client whose cache kept two friends from last time.
fn open(cx: &mut TestAppContext) -> Opened<'_> {
    let (mira, tom) = (person("Mira"), person("Tom"));
    open_kept(cx, lists(&[&mira, &tom]))
}

/// The shell for an offline client whose cache kept `kept`.
fn open_kept(cx: &mut TestAppContext, kept: FriendsResponse) -> Opened<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        cache.store_friends(Some(&kept)).await.expect("kept");
    });
    let handle = crate::job::Jobs::on(rt.handle());
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, client, false, None, Rc::default(), window, cx)
    });
    cx.run_until_parked();
    Opened {
        shell,
        cx,
        rt,
        _dir: dir,
    }
}

fn open_page(o: &mut Opened<'_>) {
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.open_friends(window, cx)));
    o.cx.run_until_parked();
}

#[gpui::test]
fn a_friends_status_says_when_it_ends_in_the_sidebar_and_on_the_page(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let now = time::OffsetDateTime::now_utc();
    let lunch = StatusTextDto {
        text: "Lunch".into(),
        clear_at: Some(now + time::Duration::hours(1)),
    };
    let line = Sentence::line_of(&lunch, now);
    assert!(line.starts_with("Lunch until "));
    let shell = o.shell.clone();
    o.cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            let friends = &s.friend_lists.friends;
            let mira = friends.iter().find(|f| f.user.username == "mira");
            let mira = mira.expect("a friend").user.id;
            s.client
                .pretend_shown(mira, yapp_domain::Status::Online, Some(lunch));
            cx.notify();
        })
    });
    o.cx.run_until_parked();
    a11y_tree::tree(o.cx).labelled(&format!("Mira, Online, {line}"));
    open_page(&mut o);
    a11y_tree::tree(o.cx).labelled(&format!("Mira (@mira), {line}"));
}

/// Who's `name` among the friends is seen as `status`.
fn seen_as(o: &mut Opened<'_>, name: &str, status: yapp_domain::Status) {
    let shell = o.shell.clone();
    o.cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            let friends = &s.friend_lists.friends;
            let friend = friends.iter().find(|f| f.user.username == name);
            s.client
                .pretend_shown(friend.expect("a friend").user.id, status, None);
            cx.notify();
        })
    });
    o.cx.run_until_parked();
}

/// The name of the open menu, and whether it can write to them.
fn open_menu(o: &mut Opened<'_>) -> Option<(String, bool)> {
    let tree = a11y_tree::tree(o.cx);
    let name = tree.with_role("Menu").first()?.label.clone()?;
    let items = tree.with_role("MenuItem");
    let writes = items.iter().any(|i| i.label.as_deref() == Some("Message"));
    Some((name, writes))
}

#[gpui::test]
fn a_friend_in_the_sidebar_has_their_menu(cx: &mut TestAppContext) {
    let mut o = open(cx);
    seen_as(&mut o, "mira", yapp_domain::Status::Online);
    let row = o.cx.debug_bounds("sidebar-friend-0").expect("Mira's row");
    let none = gpui::Modifiers::none();
    o.cx.simulate_mouse_down(row.center(), gpui::MouseButton::Right, none);
    o.cx.simulate_mouse_up(row.center(), gpui::MouseButton::Right, none);
    o.cx.run_until_parked();
    assert_eq!(open_menu(&mut o), Some(("Mira".to_owned(), true)));
    // It goes with the row it hangs from, for good.
    seen_as(&mut o, "mira", yapp_domain::Status::Offline);
    assert_eq!(open_menu(&mut o), None);
    seen_as(&mut o, "mira", yapp_domain::Status::Online);
    assert_eq!(open_menu(&mut o), None);
}

#[gpui::test]
fn a_friend_in_the_sidebar_has_their_menu_by_keyboard(cx: &mut TestAppContext) {
    let mut o = open(cx);
    seen_as(&mut o, "mira", yapp_domain::Status::Online);
    // The window has the keys, as after a click on nothing.
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| window.focus(&s.focus, cx)));
    for _ in 0..40 {
        if focused_label(o.cx).is_some_and(|l| l.starts_with("Mira, Online")) {
            break;
        }
        o.cx.simulate_keystrokes("tab");
    }
    assert_eq!(focused_label(o.cx).as_deref(), Some("Mira, Online"));
    o.cx.simulate_keystrokes("shift-f10");
    o.cx.run_until_parked();
    assert_eq!(open_menu(&mut o), Some(("Mira".to_owned(), true)));
    o.cx.simulate_keystrokes("escape");
    o.cx.run_until_parked();
    assert_eq!(open_menu(&mut o), None);
    assert_eq!(focused_label(o.cx).as_deref(), Some("Mira, Online"));
}

#[gpui::test]
fn shortcuts_still_work_when_what_had_the_keys_is_gone(cx: &mut TestAppContext) {
    let mut o = open(cx);
    open_page(&mut o);
    // Away without passing the keys on, as when a camera is enlarged over the composer.
    let shell = o.shell.clone();
    o.cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.friends = None;
            cx.notify();
        })
    });
    o.cx.run_until_parked();
    o.cx.dispatch_action(crate::shell::ToggleSearch);
    o.cx.run_until_parked();
    assert!(o.cx.update(|_, cx| shell.read(cx).modal_is(ModalKind::Search)));
}

fn focused_label(cx: &mut VisualTestContext) -> Option<String> {
    let tree = a11y_tree::tree(cx);
    let key = tree.focus.clone()?;
    tree.nodes
        .iter()
        .find(|n| n.key == key)
        .and_then(|n| n.label.clone())
}

#[gpui::test]
fn the_page_covers_the_channel_so_nothing_there_counts_as_seen(cx: &mut TestAppContext) {
    let mut o = open(cx);
    assert!(
        o.cx.update(|_, cx| o.shell.read(cx).friends_shown),
        "kept lists show before connecting"
    );
    let channel = ChannelId::new();
    o.cx.update(|_, cx| o.shell.update(cx, |s, _| s.channel = Some(channel)));
    open_page(&mut o);
    // Read marks (`mark_seen_if_watching`) and notifications ask the same question.
    let (covered, open) = o.cx.update(|_, cx| {
        let s = o.shell.read(cx);
        (s.page_open(), s.notice_situation().open)
    });
    assert!(covered);
    assert_eq!(open, None, "the channel under the page isn't on screen");
    o.cx.update(|_, cx| o.shell.update(cx, |s, cx| s.close_pages(cx)));
    let open =
        o.cx.update(|_, cx| o.shell.read(cx).notice_situation().open);
    assert_eq!(open, Some(channel), "back on screen once the page goes");
}

#[gpui::test]
fn after_add_friend_closes_the_keys_go_back_to_the_page(cx: &mut TestAppContext) {
    let mut o = open(cx);
    open_page(&mut o);
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.add_friend(window, cx)));
    o.cx.run_until_parked();
    assert!(o.cx.update(|_, cx| o.shell.read(cx).modal_is(ModalKind::AddFriend)));
    o.cx.simulate_keystrokes("escape");
    assert!(!o.cx.update(|_, cx| o.shell.read(cx).has_modal()), "closed");
    // Tab walks the page's buttons, not the hidden composer.
    o.cx.simulate_keystrokes("tab");
    assert_eq!(focused_label(o.cx).as_deref(), Some("Add friend"));
    o.cx.simulate_keystrokes("tab");
    let field = Some("Find a friend by name");
    assert_eq!(focused_label(o.cx).as_deref(), field);
}

#[gpui::test]
fn a_server_without_friends_closes_the_page_and_hides_them(cx: &mut TestAppContext) {
    let mut o = open(cx);
    open_page(&mut o);
    assert!(o.cx.update(|_, cx| o.shell.read(cx).friends_open()));
    o.cx.update(|_, cx| {
        o.shell
            .update(cx, |s, cx| s.show_friends(false, super::no_lists(), cx))
    });
    o.cx.run_until_parked();
    let (shown, open) = o.cx.update(|_, cx| {
        let s = o.shell.read(cx);
        (s.friends_shown, s.friends_open())
    });
    assert!(!shown && !open);
    let tree = a11y_tree::tree(o.cx);
    assert!(
        !tree
            .nodes
            .iter()
            .any(|n| n.label.as_deref() == Some("Add friend")),
        "no way in"
    );
}

#[gpui::test]
fn an_answer_after_add_friend_closed_shows_as_a_toast(cx: &mut TestAppContext) {
    let o = open(cx);
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.add_friend(window, cx)));
    o.cx.run_until_parked();
    // Send to bob, then close the dialog before the answer.
    o.cx.simulate_keystrokes("b o b enter");
    o.cx.simulate_keystrokes("escape");
    let kept =
        o.cx.update(|_, cx| o.shell.read(cx).add_friend_sending.is_some());
    assert!(kept, "the dialog waits for its answer");
    let shell = o.shell.clone();
    let came = run_jobs_until(&o.rt, o.cx, |cx| {
        cx.update(|_, cx| shell.read(cx).add_friend_sending.is_none())
    });
    assert!(came, "the answer came");
    let toast = o.cx.update(|_, cx| o.shell.read(cx).toasts.showing());
    assert_eq!(
        toast.map(|(text, _)| text.to_string()).as_deref(),
        Some(super::OFFLINE)
    );
}

/// Mira, the first friend kept.
fn mira(o: &mut Opened<'_>) -> UserDto {
    o.cx.update(|_, cx| o.shell.read(cx).friend_lists.friends[0].user.clone())
}

fn toast(o: &mut Opened<'_>) -> Option<String> {
    o.cx.update(|_, cx| o.shell.read(cx).toasts.showing())
        .map(|(text, _)| text.to_string())
}

#[gpui::test]
fn friends_are_offered_for_people_but_not_you_bots_or_without_the_feature(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let mira = mira(&mut o);
    let stranger = person("Zed");
    let mut bot = person("Helper");
    bot.bot = true;
    let me = o.cx.update(|_, cx| o.shell.read(cx).client.user());
    let state =
        |o: &mut Opened<'_>, u: &UserDto| o.cx.update(|_, cx| o.shell.read(cx).friend_state_for(u));
    assert_eq!(state(&mut o, &mira), Some(FriendState::Friends));
    assert_eq!(state(&mut o, &stranger), Some(FriendState::None));
    assert_eq!(state(&mut o, &bot), None, "an app's bot");
    assert_eq!(state(&mut o, &me), None, "yourself");
    // Someone you blocked: a block ended it, and there's nothing to offer.
    o.cx.update(|_, cx| o.shell.read(cx).client.pretend_blocked(stranger.id));
    assert_eq!(state(&mut o, &stranger), None, "someone you blocked");
    // A server without friends: none of it.
    o.cx.update(|_, cx| {
        o.shell
            .update(cx, |s, cx| s.show_friends(false, super::no_lists(), cx))
    });
    assert_eq!(state(&mut o, &mira), None);
}

#[gpui::test]
fn a_friends_card_says_so_and_its_more_menu_offers_remove(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let mira = mira(&mut o);
    let shell = o.shell.clone();
    let at = gpui::point(gpui::px(40.0), gpui::px(40.0));
    o.cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.open_profile_card(
                mira.clone(),
                crate::profile_card::Opener::Author,
                at,
                window,
                cx,
            )
        })
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(tree.labelled("You and Mira are friends").role, "Label");
    // More: what the card has no button for, Remove friend among it.
    o.cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.open_card_more(mira, Default::default(), None, window, cx)
        })
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let items: Vec<_> = tree
        .with_role("MenuItem")
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    assert!(items.contains(&"Remove friend".to_owned()), "{items:?}");
}

/// From the card's More menu by keyboard: the question takes the card's place, and the
/// keys go to the message box, not back to a card that's gone.
#[gpui::test]
fn asking_to_remove_a_friend_closes_their_card(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let mira = mira(&mut o);
    let shell = o.shell.clone();
    o.cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.channel = Some(ChannelId::new());
            let (author, at) = (crate::profile_card::Opener::Author, Default::default());
            s.open_profile_card(mira.clone(), author, at, window, cx);
            s.friend_action(FriendAction::Remove, mira, window, cx)
        })
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("Remove Mira as a friend?");
    assert!(!o.cx.update(|_, cx| shell.read(cx).profile_card.is_open()));
    o.cx.simulate_keystrokes("escape");
    let writing = o.cx.update(|window, cx| {
        let input = shell.read(cx).composer.input.clone();
        input.focus_handle(cx).is_focused(window)
    });
    assert!(writing);
}

#[gpui::test]
fn remove_friend_asks_first_and_sends_nothing_before_yes(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let mira = mira(&mut o);
    let shell = o.shell.clone();
    o.cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.friend_action(FriendAction::Remove, mira, window, cx)
        })
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    assert_eq!(
        tree.labelled("Remove Mira as a friend?").role,
        "AlertDialog"
    );
    run_jobs(&o.rt, o.cx);
    assert_eq!(toast(&mut o), None, "nothing sent");
    // No: still nothing.
    o.cx.simulate_keystrokes("escape");
    run_jobs(&o.rt, o.cx);
    assert_eq!(toast(&mut o), None);
}

#[gpui::test]
fn add_friend_from_a_menu_says_how_it_went_offline_too(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let zed = person("Zed");
    let shell = o.shell.clone();
    o.cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            s.friend_action(FriendAction::Add, zed, window, cx)
        })
    });
    let shell = o.shell.clone();
    let came = run_jobs_until(&o.rt, o.cx, |cx| {
        cx.update(|_, cx| shell.read(cx).toasts.showing().is_some())
    });
    assert!(came, "the answer came");
    assert_eq!(
        toast(&mut o),
        Some(format!("Couldn't send Zed a friend request: {OFFLINE}"))
    );
}

#[gpui::test]
fn friend_requests_count_on_the_requests_row_not_all_friends(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let mut kept = lists(&[&mira]);
    kept.incoming.push(incoming(&person("Ola")));
    let mut o = open_kept(cx, kept);
    assert_eq!(
        o.cx.update(|_, cx| o.shell.read(cx).friend_requests_waiting()),
        1
    );
    let tree = a11y_tree::tree(o.cx);
    let row = tree.labelled("Friend requests, 1 waiting");
    assert!(row.accepts("Click"));
    tree.labelled("All friends, 1");
    // It opens the Requests page, with Ola's request on it.
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.open_requests(window, cx)));
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    tree.labelled("Accept Ola's friend request");
    let _ = &mut o;
}

#[gpui::test]
fn a_second_click_while_the_first_is_on_its_way_sends_nothing(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let zed = person("Zed");
    let send = |o: &mut Opened<'_>, action: FriendAction, user: &UserDto| {
        let shell = o.shell.clone();
        let user = user.clone();
        o.cx.update(|_, cx| shell.update(cx, |s, cx| s.send_friend_action(action, user, cx)))
    };
    assert!(send(&mut o, FriendAction::Add, &zed), "the first goes");
    assert!(
        !send(&mut o, FriendAction::Add, &zed),
        "the repeat is ignored"
    );
    let mira = mira(&mut o);
    assert!(
        send(&mut o, FriendAction::Remove, &mira),
        "someone else, or another action, isn't held up"
    );
    let shell = o.shell.clone();
    let came = run_jobs_until(&o.rt, o.cx, |cx| {
        cx.update(|_, cx| shell.read(cx).friend_acting.is_empty())
    });
    assert!(came, "both answered");
    assert!(
        send(&mut o, FriendAction::Add, &zed),
        "once answered, it can go again"
    );
}

#[gpui::test]
fn on_the_requests_page_tab_walks_each_friend_request_s_answers(cx: &mut TestAppContext) {
    let mut kept = lists(&[]);
    kept.incoming.push(incoming(&person("Ola")));
    let o = open_kept(cx, kept);
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.open_requests(window, cx)));
    o.cx.run_until_parked();
    // Opening it gives the page the keys, as the Friends page takes them.
    let on_page = o.cx.update(|window, cx| {
        let page = &o.shell.read(cx).requests.as_ref().expect("open").page;
        gpui::Focusable::focus_handle(page.read(cx), cx).is_focused(window)
    });
    assert!(on_page, "the page has the keys");
    let mut seen = Vec::new();
    for _ in 0..5 {
        o.cx.simulate_keystrokes("tab");
        seen.push(focused_label(o.cx));
    }
    let seen: Vec<_> = seen.iter().map(|l| l.as_deref()).collect();
    assert_eq!(
        seen,
        [
            Some("Add friend"),
            Some("Friends"),
            Some("Accept Ola's friend request"),
            Some("Decline Ola's friend request"),
            Some("More for Ola's request"),
        ]
    );
}

/// The person menu's items for `user`, opened and then put away.
fn person_menu_items(o: &mut Opened<'_>, user: &UserDto) -> Vec<String> {
    let (shell, user) = (o.shell.clone(), user.clone());
    let at = gpui::point(gpui::px(40.0), gpui::px(40.0));
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.open_person_menu_at(user, at, window, cx)));
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let items = tree
        .with_role("MenuItem")
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    o.cx.update(|_, cx| shell.update(cx, |s, _| s.person_menu.dismiss()));
    o.cx.run_until_parked();
    items
}

#[gpui::test]
fn mention_isnt_offered_while_a_page_covers_the_composer(cx: &mut TestAppContext) {
    let mut o = open(cx);
    let mira = mira(&mut o);
    o.cx.update(|_, cx| {
        o.shell
            .update(cx, |s, _| s.channel = Some(ChannelId::new()))
    });
    let items = person_menu_items(&mut o, &mira);
    assert!(items.contains(&"Mention".to_owned()), "{items:?}");
    open_page(&mut o);
    let items = person_menu_items(&mut o, &mira);
    assert!(!items.contains(&"Mention".to_owned()), "{items:?}");
    assert!(items.contains(&"Remove friend".to_owned()), "{items:?}");
}

#[gpui::test]
fn a_friend_action_from_the_run_panel_closes_it_so_its_answer_shows(cx: &mut TestAppContext) {
    use yapp_client_core::cache::{ChannelSummary, WorkspaceView};
    use yapp_domain::{ChannelKind, ChannelMedium, Role, Seq, Standing, WorkspaceId};
    let mut o = open(cx);
    let (workspace, channel) = (WorkspaceId::new(), ChannelId::new());
    let general = ChannelSummary {
        id: channel,
        workspace_id: workspace,
        name: "general".into(),
        kind: ChannelKind::Public,
        medium: ChannelMedium::Text,
        latest_seq: Seq::ZERO,
        contiguous_seq: Seq::ZERO,
        unread: 0,
        mentions: 0,
        topic: String::new(),
        muted: false,
        muted_until: None,
    };
    o.cx.update(|_, cx| {
        o.shell.update(cx, |s, _| {
            s.workspaces = vec![WorkspaceView {
                id: workspace,
                name: "W".into(),
                standing: Standing::before_roles(Role::Member),
                channels: vec![general],
            }]
        })
    });
    let shell = o.shell.clone();
    o.cx.update(|window, cx| {
        shell.update(cx, |s, cx| s.open_members_for(channel, false, window, cx))
    });
    o.cx.run_until_parked();
    let panel =
        o.cx.update(|_, cx| o.shell.read(cx).run_panel())
            .expect("the page of who's here");
    let zed = person("Zed");
    o.cx.update(|_, cx| {
        panel.update(cx, |_, cx| {
            cx.emit(crate::running::RunEvent::Friend(FriendAction::Add, zed))
        })
    });
    o.cx.run_until_parked();
    assert!(
        !o.cx.update(|_, cx| o.shell.read(cx).has_modal()),
        "the panel gave way"
    );
    let came = run_jobs_until(&o.rt, o.cx, |cx| {
        cx.update(|_, cx| shell.read(cx).toasts.showing().is_some())
    });
    assert!(came, "the answer came");
    assert!(
        toast(&mut o).is_some_and(|t| t.starts_with("Couldn't send Zed a friend request")),
        "{:?}",
        toast(&mut o)
    );
}

#[gpui::test]
fn a_right_clicked_friends_menu_has_the_keys_until_it_closes(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton};
    let mut o = open(cx);
    open_page(&mut o);
    let before = o.cx.update(|window, cx| window.focused(cx));
    let row = o.cx.debug_bounds("page-friend-0").expect("Mira's row");
    (o.cx).simulate_mouse_down(row.center(), MouseButton::Right, Modifiers::none());
    o.cx.run_until_parked();
    let menus = |o: &mut Opened<'_>| a11y_tree::tree(o.cx).with_role("Menu").len();
    assert_eq!(menus(&mut o), 1);
    o.cx.simulate_keystrokes("escape");
    assert_eq!(menus(&mut o), 0);
    let back = o.cx.update(|window, cx| window.focused(cx));
    assert_eq!(back, before);
}

#[gpui::test]
fn more_for_a_friend_and_on_their_card_closes_what_it_opened(cx: &mut TestAppContext) {
    let mut o = open(cx);
    open_page(&mut o);
    // It shows with the pointer on the row.
    let row = o.cx.debug_bounds("page-friend-0").expect("Mira's row");
    let none = gpui::Modifiers::none();
    o.cx.simulate_mouse_move(row.center(), None, none);
    o.cx.run_until_parked();
    crate::menu_button_tests::toggles(o.cx, "friend-more-0");
    let (mira, shell) = (mira(&mut o), o.shell.clone());
    o.cx.update(|window, cx| {
        shell.update(cx, |s, cx| {
            let (by, at) = (crate::profile_card::Opener::Author, Default::default());
            s.open_profile_card(mira, by, at, window, cx)
        })
    });
    o.cx.run_until_parked();
    crate::menu_button_tests::toggles(o.cx, "More");
}

#[gpui::test]
fn more_for_a_friend_request_closes_what_it_opened(cx: &mut TestAppContext) {
    let mut kept = lists(&[]);
    kept.incoming.push(incoming(&person("Ola")));
    let o = open_kept(cx, kept);
    let shell = o.shell.clone();
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.open_requests(window, cx)));
    o.cx.run_until_parked();
    crate::menu_button_tests::toggles(o.cx, "friend-request-more-0");
}

/// The three tabs are two pages, which goes unseen: the keys stay on them.
#[gpui::test]
fn the_requests_are_a_tab_of_the_friends_page(cx: &mut TestAppContext) {
    let mut kept = lists(&[&person("Mira")]);
    kept.incoming.push(incoming(&person("Ola")));
    kept.outgoing.push(super::tests::outgoing("zed", None));
    let mut o = open_kept(cx, kept);
    open_page(&mut o);
    let is_open = |o: &mut Opened<'_>| {
        o.cx.update(|_, cx| {
            let s = o.shell.read(cx);
            (s.friends_open(), s.requests_open())
        })
    };
    let lists = |o: &mut Opened<'_>| -> Vec<String> {
        let tree = a11y_tree::tree(o.cx);
        let lists = tree.with_role("List");
        lists.iter().filter_map(|n| n.label.clone()).collect()
    };
    for _ in 0..3 {
        o.cx.simulate_keystrokes("tab");
    }
    assert_eq!(focused_label(o.cx).as_deref(), Some("Friends"));
    o.cx.simulate_keystrokes("end");
    o.cx.run_until_parked();
    assert_eq!(is_open(&mut o), (false, true));
    let shown = lists(&mut o);
    assert!(
        shown.contains(&"Friend requests · 1".to_owned()),
        "{shown:?}"
    );
    assert!(shown.contains(&"Sent · 1".to_owned()), "{shown:?}");
    assert_eq!(focused_label(o.cx).as_deref(), Some("Friends"));
    o.cx.simulate_keystrokes("left");
    o.cx.run_until_parked();
    assert_eq!(is_open(&mut o), (true, false));
    assert!(lists(&mut o).contains(&"All · 1".to_owned()));
    assert_eq!(focused_label(o.cx).as_deref(), Some("Friends"));
}
