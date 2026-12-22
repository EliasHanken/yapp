//! Activity inside the shell, for an offline client whose cache has a channel with
//! messages: the sidebar's row, finishing and Undo, opening a row and coming Back, and
//! what each place shows with and without Activity on the server.

use std::rc::Rc;

use gpui::{Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use yapp_domain::{ChannelId, MessageId, Role};
use yapp_protocol::http::MessageDto;
use yapp_protocol::inbox::{InboxItemDto, InboxKind};

use super::tests::{item, message};
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::{offline_client_with, run_jobs_until};
use crate::friends::tests::{incoming, lists, person};
use crate::shell::Shell;
use crate::shell_fixture::{seq, workspace};

struct Opened<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    /// "general", the one open at first, and "design", where the mentions are.
    general: ChannelId,
    design: ChannelId,
    /// Two mentions in design, then one in a thread there; the newest is listed first.
    messages: Vec<MessageDto>,
    _dir: tempfile::TempDir,
}

/// Messages from Mira in `channel`: two naming you, and one naming you in the thread
/// under the first.
fn mentions(channel: ChannelId) -> Vec<MessageDto> {
    let mira = person("Mira");
    let said = |body: &str, at: Option<i64>| MessageDto {
        channel_id: channel,
        seq: at.map(seq),
        rev: at.unwrap_or(3) as u64,
        ..message(&mira, body)
    };
    let one = said("@offline one", Some(1));
    let two = said("@offline two", Some(2));
    let in_thread = MessageDto {
        thread_root: Some(one.id),
        thread_seq: Some(seq(1)),
        ..said("@offline in the thread", None)
    };
    vec![one, two, in_thread]
}

/// The shell in general. `has`: the server has Activity, and lists the three mentions.
fn open(cx: &mut TestAppContext, has: bool) -> Opened<'_> {
    cx.update(|cx| {
        crate::bind_keys(cx);
        crate::form::bind_keys(cx);
        crate::text_input::bind_keys(cx);
        crate::message_row::bind_keys(cx);
        super::bind_keys(cx);
    });
    let mut acme = workspace("Acme", Role::Member, &["general", "design"]);
    acme.channels[1].latest_seq = seq(2);
    let (general, design) = (acme.channels[0].id, acme.channels[1].id);
    let messages = mentions(design);
    let held = messages.clone();
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        (cache.upsert_directory(vec![acme], vec![]).await).expect("kept");
        let mut friends = lists(&[]);
        friends.incoming.push(incoming(&person("Ola")));
        // Under the mentions, the newest first.
        friends.incoming[0].sent_at -= time::Duration::days(2);
        cache.store_friends(Some(&friends)).await.expect("kept");
        cache.apply_messages(held).await.expect("kept");
    });
    let handle = rt.handle().clone();
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(handle, client, false, None, Rc::default(), window, cx)
    });
    cx.run_until_parked();
    let mut o = Opened {
        shell,
        cx,
        rt,
        general,
        design,
        messages,
        _dir: dir,
    };
    let listed = has.then(|| listing(&o.messages));
    o.server_lists(listed);
    o
}

fn listing(messages: &[MessageDto]) -> Vec<InboxItemDto> {
    let start = time::OffsetDateTime::now_utc() - time::Duration::hours(1);
    (messages.iter().zip(0..))
        .map(|(m, minutes)| InboxItemDto {
            since: start + time::Duration::minutes(minutes),
            ..item(m.clone(), InboxKind::Mention)
        })
        .collect()
}

impl Opened<'_> {
    fn server_lists(&mut self, items: Option<Vec<InboxItemDto>>) {
        let client = self.read(|s| s.client.clone());
        self.rt.block_on(client.pretend_inbox(items)).unwrap();
        self.cx.run_until_parked();
    }

    fn read<R>(&mut self, read: impl FnOnce(&Shell) -> R) -> R {
        let shell = self.shell.clone();
        self.cx.update(|_, cx| read(shell.read(cx)))
    }

    fn press(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.settle();
    }

    fn click(&mut self, selector: &'static str) {
        let at = (self.cx.debug_bounds(selector))
            .unwrap_or_else(|| panic!("{selector} isn't drawn"))
            .center();
        self.cx.simulate_click(at, Modifiers::none());
        self.settle();
    }

    /// Let what was asked of client-core come back.
    fn settle(&mut self) {
        let mut rounds = 0;
        run_jobs_until(&self.rt, self.cx, |_| {
            rounds += 1;
            rounds > 10
        });
    }

    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }

    fn has(&mut self, label: &str) -> bool {
        let tree = self.tree();
        tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
    }

    fn rows(&mut self) -> usize {
        let tree = self.tree();
        let rows = tree.with_role("ListItem").into_iter();
        rows.filter(|n| {
            n.label
                .as_deref()
                .is_some_and(|l| l.contains("mentioned you"))
        })
        .count()
    }

    /// The name of the row the keys are on.
    fn on(&mut self) -> String {
        let tree = self.tree();
        let key = tree.active.clone().expect("the keys are on a row");
        let node = tree.nodes.iter().find(|n| n.key == key);
        node.and_then(|n| n.label.clone()).unwrap_or_default()
    }

    /// The red count on design's row.
    fn red(&mut self) -> u32 {
        let design = self.design;
        self.read(|s| {
            let mut channels = s.workspaces.iter().flat_map(|w| &w.channels);
            channels.find(|c| c.id == design).unwrap().mentions
        })
    }

    fn channel(&mut self) -> Option<ChannelId> {
        self.read(|s| s.channel)
    }

    fn toast(&mut self) -> Option<String> {
        self.read(|s| s.toasts.showing().map(|(text, _)| text.to_string()))
    }
}

#[gpui::test]
fn the_sidebar_says_how_much_is_new_in_place_of_your_mentions(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    assert_eq!(o.tree().labelled("Activity, 4 new").role, "Button");
    assert!(!o.has("Your mentions"));
    o.server_lists(Some(Vec::new()));
    assert!(o.has("Activity, 1 new"), "Ola's request");
}

#[gpui::test]
fn without_activity_on_the_server_all_is_as_it_was(cx: &mut TestAppContext) {
    let mut o = open(cx, false);
    assert!(o.has("Your mentions"));
    assert!(!o.has("Activity"));
    let shell = o.shell.clone();
    (o.cx).update(|window, cx| shell.update(cx, |s, cx| s.open_activity(window, cx)));
    assert!(!o.read(|s| s.page_open()), "nothing to open");
    assert_eq!(o.red(), 2);
    assert!(o.has("Workspace Acme, 2 mentioning you"));
}

#[gpui::test]
fn a_tile_has_its_plain_dot_where_activity_has_the_number(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    assert!(o.has("Workspace Acme, unread"));
    assert_eq!(o.red(), 2, "the channel has its red number");
}

#[gpui::test]
fn done_takes_the_red_count_along_and_undo_puts_both_back(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.click("open-activity");
    assert!(o.read(|s| s.page_open()));
    assert_eq!(o.rows(), 3);
    assert!(
        o.on().contains("in the thread"),
        "newest first, and the keys are on it"
    );
    o.press("down e");
    assert_eq!(o.rows(), 2);
    assert!(o.on().ends_with("@offline one"), "the next one");
    assert_eq!(o.red(), 1);
    assert_eq!(o.toast().as_deref(), Some("Done"));
    assert!(o.has("Activity, 3 new"));

    o.press("cmd-z");
    assert_eq!(o.rows(), 3);
    assert!(o.on().ends_with("@offline two"), "back, and the keys on it");
    assert_eq!(o.red(), 2);
}

#[gpui::test]
fn a_row_opens_at_its_message_and_back_returns_to_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let (general, design) = (o.general, o.design);
    assert_eq!(o.channel(), Some(general));
    o.click("open-activity");
    o.press("down enter");
    assert_eq!(o.channel(), Some(design));
    assert!(!o.read(|s| s.page_open()), "the channel is on screen");
    let two = o.messages[1].id;
    let at = o.read(|s| {
        (
            s.highlighted,
            s.client.message(two).unwrap().map(|m| m.local_id),
        )
    });
    assert!(at.0.is_some() && at.0 == at.1, "at the message: {at:?}");
    let shell = o.shell.clone();
    let writing = (o.cx).update(|window, cx| {
        let input = shell.read(cx).composer.input.clone();
        input.focus_handle(cx).is_focused(window)
    });
    assert!(writing, "and the keys are where you'd answer it");

    o.press("cmd-[");
    assert!(o.read(|s| s.page_open()));
    assert!(o.on().ends_with("@offline two"), "where you left it");
    assert_eq!(o.rows(), 3, "read now, and still in its place");
    // The keys work at once.
    o.press("down");
    assert!(o.on().ends_with("@offline one"));
}

#[gpui::test]
fn a_reply_in_a_thread_opens_the_thread(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let (design, root) = (o.design, o.messages[0].id);
    o.click("open-activity");
    o.press("enter");
    assert_eq!(o.channel(), Some(design));
    let thread: Option<MessageId> = o.read(|s| s.thread.as_ref().map(|t| t.root));
    assert_eq!(thread, Some(root));
    o.click("back-to-activity");
    assert!(o.on().contains("in the thread"));
}

#[gpui::test]
fn a_request_opens_its_page_with_the_way_back_over_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.click("open-activity");
    o.press("end");
    assert!(o.on().contains("Ola wants to be friends"));
    o.press("e");
    assert_eq!(
        o.toast().as_deref(),
        Some("Accept or decline it on the Requests page.")
    );
    o.press("enter");
    assert!(o.read(|s| s.requests_open()));
    o.click("back-to-activity");
    assert!(o.read(|s| s.activity_open() && !s.requests_open()));
    assert!(o.on().contains("Ola wants to be friends"));
}

#[gpui::test]
fn choosing_a_channel_yourself_puts_activity_away(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let general = o.general;
    o.click("open-activity");
    o.press("enter");
    assert!(o.has("Back to Activity"));
    let shell = o.shell.clone();
    o.cx.update(|_, cx| shell.update(cx, |s, cx| s.select_channel(general, cx)));
    o.settle();
    assert!(!o.has("Back to Activity"));
    o.press("cmd-[");
    assert!(!o.read(|s| s.page_open()));
}

#[gpui::test]
fn what_the_server_refused_is_back_and_said(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.click("open-activity");
    o.press("e");
    assert_eq!(o.rows(), 2);
    // As client-core does when the server says no.
    let (shell, client) = (o.shell.clone(), o.read(|s| s.client.clone()));
    let id = o.messages[2].id;
    o.rt.block_on(client.set_inbox_done(&[id], false)).unwrap();
    o.cx.update(|_, cx| shell.update(cx, |s, cx| s.activity_refused(&[id], true, cx)));
    o.settle();
    assert_eq!(o.rows(), 3);
    assert!(o.on().contains("in the thread"));
    let toast = o.toast().unwrap();
    assert!(toast.contains("back in Activity"), "{toast}");
}

#[gpui::test]
fn the_page_goes_with_the_feature(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.click("open-activity");
    o.server_lists(None);
    assert!(!o.read(|s| s.page_open()));
    assert!(o.has("Your mentions"));
}

#[gpui::test]
fn one_page_at_a_time(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let shell = o.shell.clone();
    o.click("open-activity");
    (o.cx).update(|window, cx| shell.update(cx, |s, cx| s.open_requests(window, cx)));
    o.settle();
    assert!(o.read(|s| s.requests_open() && !s.activity_open()));
    o.click("open-activity");
    assert!(o.read(|s| !s.requests_open() && s.activity_open()));
}

#[gpui::test]
fn the_channel_under_the_page_isnt_read(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let design = o.design;
    o.click("open-activity");
    o.read(|s| assert_eq!(s.notice_situation().open, None));
    assert!(o.read(|s| s.unread_of(design)) > 0);
}
