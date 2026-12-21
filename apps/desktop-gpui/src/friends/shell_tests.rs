//! Friends inside the shell: what the Friends page covers, where the keys go after a
//! dialog over it, the gate, an Add friend answer that comes after its dialog closed,
//! and (slice 4) friendship from a person's menu and card, and friend requests on the
//! Requests row.

use std::rc::Rc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_domain::ChannelId;

use super::tests::{incoming, lists, person};
use super::{FriendAction, OFFLINE};
use crate::a11y_tree;
use crate::form::testing::{offline_client_with, run_jobs_until};
use crate::shell::{ModalKind, Shell};
use yapp_client_core::friends::FriendState;
use yapp_protocol::friends::FriendsResponse;
use yapp_protocol::http::UserDto;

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
    cx.update(|cx| {
        crate::form::bind_keys(cx);
        crate::text_input::bind_keys(cx);
        crate::confirm::bind_keys(cx);
        crate::ui::menu::bind_keys(cx);
    });
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        cache.store_friends(Some(&kept)).await.expect("kept");
    });
    let handle = rt.handle().clone();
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
    o.cx.update(|_, cx| o.shell.update(cx, |s, _| s.close_pages()));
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
    assert_eq!(focused_label(o.cx).as_deref(), Some("Message Mira"));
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
    // A server without friends: none of it.
    o.cx.update(|_, cx| {
        o.shell
            .update(cx, |s, cx| s.show_friends(false, super::no_lists(), cx))
    });
    assert_eq!(state(&mut o, &stranger), None);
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
    assert_eq!(tree.labelled("You and Mira are friends").role, "Group");
    // More: what the card has no button for, Remove friend among it.
    o.cx.update(|window, cx| shell.update(cx, |s, cx| s.open_card_more(mira, at, window, cx)));
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let items: Vec<_> = tree
        .with_role("MenuItem")
        .iter()
        .filter_map(|n| n.label.clone())
        .collect();
    assert!(items.contains(&"Remove friend".to_owned()), "{items:?}");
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
    let _ = run_jobs_until(&o.rt, o.cx, |_| false);
    assert_eq!(toast(&mut o), None, "nothing sent");
    // No: still nothing.
    o.cx.simulate_keystrokes("escape");
    let _ = run_jobs_until(&o.rt, o.cx, |_| false);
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
