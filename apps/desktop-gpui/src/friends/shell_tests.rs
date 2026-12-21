//! The Friends page inside the shell: what it covers, where the keys go after a dialog
//! over it, the gate, and an Add friend answer that comes after its dialog closed.

use std::rc::Rc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use yapp_domain::ChannelId;

use super::tests::{lists, person};
use crate::a11y_tree;
use crate::form::testing::{offline_client_with, run_jobs_until};
use crate::shell::{ModalKind, Shell};

struct Opened<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

/// The shell for an offline client whose cache kept two friends from last time.
fn open(cx: &mut TestAppContext) -> Opened<'_> {
    cx.update(|cx| {
        crate::form::bind_keys(cx);
        crate::text_input::bind_keys(cx);
    });
    let (mira, tom) = (person("Mira"), person("Tom"));
    let kept = lists(&[&mira, &tom]);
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
