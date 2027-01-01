//! For you inside the shell, for an offline client whose cache has a channel with
//! messages: the sidebar's row, finishing and Undo, opening a row and coming Back, and
//! what each place shows with and without For you on the server.

mod answering;
mod beside;

use std::rc::Rc;

use gpui::{
    Context, Entity, Focusable as _, Modifiers, MouseButton, NavigationDirection, TestAppContext,
    VisualTestContext, px,
};
use yapp_client_core::{ClientEvent, InboxKey};
use yapp_domain::{
    ChannelId, ChannelMedium, DocCommentId, DocId, DocMentionId, MessageId, Role, WorkspaceId,
};
use yapp_protocol::docs_comments::DocMentionDto;
use yapp_protocol::http::{MessageDto, WorkspaceDto};
use yapp_protocol::inbox::{InboxItemDto, InboxKind};

use super::tests::{item, message};
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::{offline_client_with, run_jobs, run_jobs_until};
use crate::friends::tests::{incoming, lists, person};
use crate::shell::Shell;
use crate::shell_fixture::{message as in_channel, seq, workspace};
use crate::ui::sheet::AROUND;

struct Opened<'a> {
    shell: Entity<Shell>,
    cx: &'a mut VisualTestContext,
    rt: tokio::runtime::Runtime,
    /// "general", the one open at first, and "design", where the mentions are.
    general: ChannelId,
    design: ChannelId,
    /// Two mentions in design, then one in a thread there; the newest is listed first.
    messages: Vec<MessageDto>,
    /// The workspace both are in.
    acme: WorkspaceDto,
    _dir: tempfile::TempDir,
}

/// The red count on `channel`'s row.
fn red(s: &Shell, channel: ChannelId) -> u32 {
    let mut channels = s.workspaces.iter().flat_map(|w| &w.channels);
    channels.find(|c| c.id == channel).unwrap().mentions
}

/// How many mentions the page lists.
fn rows(cx: &mut VisualTestContext) -> usize {
    let tree = a11y_tree::tree(cx);
    let names = (tree.with_role("ListItem").into_iter()).filter_map(|n| n.label.as_deref());
    names.filter(|name| name.contains("mentioned you")).count()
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

/// The shell in general. `has`: the server has For you, and lists the three mentions.
fn open(cx: &mut TestAppContext, has: bool) -> Opened<'_> {
    let mut acme = workspace("Acme", Role::Member, &["general", "design"]);
    let messages = mentions(acme.channels[1].id);
    acme.channels[1].latest_seq = seq(2);
    let listed = has.then(|| listing(&messages));
    open_with(cx, acme, messages.clone(), messages, listed)
}

/// Enough in design that they don't fit in the window, `held` of them here. Three name
/// you, too far apart to be on the screen together; you've read up to `read`.
fn open_long(
    cx: &mut TestAppContext,
    read: i64,
    held: std::ops::RangeInclusive<i64>,
) -> Opened<'_> {
    let mut acme = workspace("Acme", Role::Member, &["general", "design"]);
    let mira = person("Mira");
    let design = &mut acme.channels[1];
    design.last_read_seq = seq(read);
    design.latest_seq = seq(90);
    let all: Vec<MessageDto> = (1..=90)
        .map(|n| {
            let to = if [21, 60, 90].contains(&n) {
                "@offline"
            } else {
                "all"
            };
            in_channel(
                design.id,
                n,
                &mira,
                &format!("{to} message {n}\nin\nfour\nlines"),
            )
        })
        .collect();
    let kept = (all.iter())
        .filter(|m| m.seq.is_some_and(|s| held.contains(&s.get())))
        .cloned();
    let kept = kept.collect();
    let named: Vec<MessageDto> = [21, 60, 90].map(|n| all[n - 1].clone()).into();
    let listed = listing(&named);
    let mut o = open_with(cx, acme, kept, named, Some(listed));
    o.shell(|s, _, cx| {
        s.window_active = true;
        cx.notify();
    });
    o
}

/// The shell in general, with `held` in its cache and what the server `listed`.
fn open_with(
    cx: &mut TestAppContext,
    acme: WorkspaceDto,
    held: Vec<MessageDto>,
    messages: Vec<MessageDto>,
    listed: Option<Vec<InboxItemDto>>,
) -> Opened<'_> {
    cx.update(crate::keys::bind_keys);
    let (general, design) = (acme.channels[0].id, acme.channels[1].id);
    let theirs = acme.clone();
    let (rt, client, dir) = offline_client_with(move |cache| async move {
        (cache.upsert_directory(vec![theirs], vec![]).await).expect("kept");
        let mut friends = lists(&[]);
        friends.incoming.push(incoming(&person("Ola")));
        // Under the mentions, the newest first.
        friends.incoming[0].sent_at -= time::Duration::days(2);
        cache.store_friends(Some(&friends)).await.expect("kept");
        cache.apply_messages(held).await.expect("kept");
    });
    let handle = crate::job::Jobs::on(rt.handle());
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
        acme,
        _dir: dir,
    };
    o.server_lists(listed);
    o
}

fn listing(messages: &[MessageDto]) -> Vec<InboxItemDto> {
    let start = time::OffsetDateTime::now_utc() - time::Duration::hours(1);
    (messages.iter().zip(0..))
        .map(|(m, minutes)| InboxItemDto {
            since: start + time::Duration::minutes(minutes),
            event_at: None,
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

    /// Do `f` to the shell, then let what it asked for come back.
    fn shell(&mut self, f: impl FnOnce(&mut Shell, &mut gpui::Window, &mut Context<Shell>)) {
        let shell = self.shell.clone();
        (self.cx).update(|window, cx| shell.update(cx, |s, cx| f(s, window, cx)));
        self.settle();
    }

    /// You're in `workspaces` now, and no others.
    fn server_has(&mut self, workspaces: Vec<WorkspaceDto>) {
        let cache = self.read(|s| s.client.cache_for_tests());
        (self.rt.block_on(cache.upsert_directory(workspaces, vec![]))).unwrap();
        self.shell(|s, _, cx| s.on_event(Some(ClientEvent::ChannelsChanged), cx));
    }

    /// How many of design's messages you haven't read, as client-core has it.
    fn unread(&mut self) -> u32 {
        let design = self.design;
        self.read(|s| s.client.unread(design).unwrap())
    }

    /// As its keys do.
    fn open_for_you(&mut self) {
        self.shell(|s, window, cx| s.open_activity(window, cx));
        self.settle();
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

    /// Wait until a toast shows: what you finished is stored first, however long it takes.
    fn wait_for_toast(&mut self) {
        let shell = self.shell.clone();
        let shows =
            |cx: &mut VisualTestContext| shell.read_with(cx, |s, _| s.toasts.showing().is_some());
        assert!(run_jobs_until(&self.rt, self.cx, shows), "no toast");
    }

    /// Undo, and wait until the page lists `count`: what's put back is stored first.
    fn undo(&mut self, count: usize) {
        self.cx.simulate_keystrokes("cmd-z");
        let is = |cx: &mut VisualTestContext| rows(cx) == count;
        assert!(run_jobs_until(&self.rt, self.cx, is), "not {count} rows");
    }

    /// Wait until design's red count is `count`: what you read is written first.
    fn wait_until_red(&mut self, count: u32) {
        let (shell, design) = (self.shell.clone(), self.design);
        let is = |cx: &mut VisualTestContext| {
            shell.update(cx, |s, cx| {
                // Client-core says so in the app; a client without a server doesn't.
                s.activity_changed(cx);
                red(s, design) == count
            })
        };
        assert!(run_jobs_until(&self.rt, self.cx, is), "not {count}");
    }

    /// Let about a second pass, for what isn't to happen.
    fn wait(&mut self) {
        run_jobs(&self.rt, self.cx);
    }

    fn tree(&mut self) -> A11yTree {
        a11y_tree::tree(self.cx)
    }

    /// How much Home says waits for you.
    fn waiting(&mut self) -> u32 {
        let tree = self.tree();
        let mut names = tree.nodes.iter().filter_map(|n| n.label.as_deref());
        let number = names.find_map(|name| {
            let said = name.strip_prefix("Home, ")?.split(", ");
            said.filter_map(|said| said.strip_suffix(" waiting for you"))
                .next()
        });
        number.map_or(0, |n| n.parse().expect("a number"))
    }

    fn has(&mut self, label: &str) -> bool {
        let tree = self.tree();
        tree.nodes.iter().any(|n| n.label.as_deref() == Some(label))
    }

    fn rows(&mut self) -> usize {
        rows(self.cx)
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
        self.read(|s| red(s, design))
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
    assert_eq!(o.waiting(), 4);
    o.open_for_you();
    assert_eq!(o.tree().labelled("For you, open, 4 new").role, "Button");
    assert!(!o.has("Your mentions"));
    o.server_lists(Some(Vec::new()));
    assert!(o.has("For you, open, 1 new"), "Ola's request");
    assert_eq!(o.waiting(), 1);
}

#[gpui::test]
fn without_activity_on_the_server_all_is_as_it_was(cx: &mut TestAppContext) {
    let mut o = open(cx, false);
    o.shell(|s, window, cx| s.open_your_place(window, cx));
    assert!(o.has("Your mentions"));
    assert!(!o.has("For you"));
    o.press("cmd-1");
    let shell = o.shell.clone();
    (o.cx).update(|window, cx| shell.update(cx, |s, cx| s.open_activity(window, cx)));
    assert!(!o.read(|s| s.page_open()), "nothing to open");
    assert_eq!(o.red(), 2);
    assert!(o.has("Workspace Acme, open, 2 for you"));
}

#[gpui::test]
fn a_mention_counts_on_home_and_on_its_community(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    assert_eq!(o.waiting(), 4);
    assert!(o.has("Workspace Acme, open, 2 for you"));
    assert_eq!(o.red(), 2);
}

/// It said so over the words of the first row.
#[gpui::test]
fn done_is_said_in_the_corner_and_over_no_row(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.open_for_you();
    o.press("down e");
    o.wait_for_toast();
    o.cx.run_until_parked();
    let toast = o.cx.debug_bounds("toast").expect("Done");
    assert_eq!(o.rows(), 2);
    // Its headings are counted too.
    let rows = [
        "activity-row-0",
        "activity-row-1",
        "activity-row-2",
        "activity-row-3",
    ];
    let rows: Vec<_> = (rows.into_iter())
        .filter_map(|row| o.cx.debug_bounds(row))
        .collect();
    assert!(rows.len() >= 2);
    for row in rows {
        assert!(!toast.intersects(&row), "{toast:?} {row:?}");
    }
    let window = o.cx.update(|window, _| window.viewport_size());
    let from_edge = px(AROUND + 16.0);
    assert_eq!(toast.right(), window.width - from_edge);
    assert_eq!(toast.bottom(), window.height - from_edge);
}

#[gpui::test]
fn done_takes_the_red_count_along_and_undo_puts_both_back(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.open_for_you();
    assert!(o.read(|s| s.page_open()));
    assert_eq!(o.rows(), 3);
    assert!(
        o.on().contains("in the thread"),
        "newest first, and the keys are on it"
    );
    o.press("down e");
    o.wait_for_toast();
    assert_eq!(o.rows(), 2);
    assert!(o.on().ends_with("@offline one"), "the next one");
    assert_eq!(o.red(), 1);
    assert_eq!(o.toast().as_deref(), Some("Done"));
    assert!(o.has("For you, open, 3 new"));

    o.undo(3);
    assert!(o.on().ends_with("@offline two"), "back, and the keys on it");
    assert_eq!(o.red(), 2);
}

#[gpui::test]
fn a_row_opens_at_its_message_and_back_returns_to_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let (general, design) = (o.general, o.design);
    assert_eq!(o.channel(), Some(general));
    o.open_for_you();
    o.press("down enter");
    assert_eq!(o.channel(), Some(design));
    assert!(!o.read(|s| s.page_open()), "the channel is on screen");
    let two = o.messages[1].id;
    let at = o.read(|s| {
        (
            s.found_row(),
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
    o.open_for_you();
    o.press("enter");
    assert_eq!(o.channel(), Some(design));
    let thread: Option<MessageId> = o.read(|s| s.thread.as_ref().map(|t| t.root));
    assert_eq!(thread, Some(root));
    o.click("beside-close");
    assert!(o.on().contains("in the thread"));
}

#[gpui::test]
fn a_request_opens_its_page_with_the_way_back_over_it(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.open_for_you();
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

    // By the mouse's back button, and by the key shown there.
    o.press("enter");
    let at = o.cx.debug_bounds("back-to-activity").expect("drawn");
    let button = MouseButton::Navigate(NavigationDirection::Back);
    (o.cx).simulate_mouse_down(at.center(), button, Modifiers::none());
    o.settle();
    assert!(o.read(|s| s.activity_open()));
    o.press("enter");
    let key = o.cx.update(|_, cx| crate::keys::BACK.here(cx));
    o.press(&key);
    assert!(o.read(|s| s.activity_open() && !s.requests_open()));
}

#[gpui::test]
fn choosing_a_channel_yourself_puts_activity_away(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let general = o.general;
    o.open_for_you();
    o.press("enter");
    assert!(o.has("design, in Acme"));
    let shell = o.shell.clone();
    o.cx.update(|_, cx| shell.update(cx, |s, cx| s.select_channel(general, cx)));
    o.settle();
    assert!(!o.has("Back to For you") && !o.has("What needs you"));
    o.press("cmd-[");
    assert!(!o.read(|s| s.page_open()));
}

#[gpui::test]
fn what_the_server_refused_is_back_and_said(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.open_for_you();
    o.press("e");
    assert_eq!(o.rows(), 2);
    o.wait_for_toast();
    // As client-core does when the server says no.
    let (shell, client) = (o.shell.clone(), o.read(|s| s.client.clone()));
    let id = o.messages[2].id;
    o.rt.block_on(client.set_inbox_done(&[id], false)).unwrap();
    o.cx.update(|_, cx| {
        shell.update(cx, |s, cx| {
            s.activity_refused(&[InboxKey::Message(id)], true, cx)
        })
    });
    o.settle();
    assert_eq!(o.rows(), 3);
    assert!(
        o.on().ends_with("@offline two"),
        "the keys stay where you have them"
    );
    let toast = o.toast().unwrap();
    assert!(toast.contains("back in For you"), "{toast}");
}

/// Mira's two mentions of you in docs of `workspace`: in a page an hour and a half ago, older
/// than those in design, and in a comment just now.
fn in_docs(workspace: WorkspaceId) -> [DocMentionDto; 2] {
    let mention = |line: &str, thread, minutes| DocMentionDto {
        id: DocMentionId::new(),
        doc_id: DocId::new(),
        workspace_id: workspace,
        title: "Raid plan".into(),
        thread,
        by: Some(person("Mira")),
        line: line.into(),
        at: time::OffsetDateTime::now_utc() - time::Duration::minutes(minutes),
        done: false,
    };
    [
        mention("@offline which one?", Some(DocCommentId::new()), 0),
        mention("@offline brings potions", None, 90),
    ]
}

#[gpui::test]
fn mentions_in_docs_are_counted_and_listed_among_the_others(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    assert_eq!(o.waiting(), 4);
    let client = o.read(|s| s.client.clone());
    client.pretend_doc_mentions(in_docs(o.acme.id).into());
    o.settle();
    assert_eq!(o.waiting(), 6);
    o.open_for_you();
    assert_eq!(o.rows(), 5);
    assert!(
        o.on()
            .starts_with("New: Mira mentioned you in a comment in Raid plan, Acme")
    );
    o.press("down down down down");
    assert!(o.on().ends_with("@offline brings potions"), "the oldest");
    // The page is another one now, or you lost it.
    client.pretend_doc_mentions(Vec::new());
    o.settle();
    assert!(o.has("For you, open, 4 new"));
}

#[gpui::test]
fn a_mention_in_a_doc_is_done_undone_and_refused_as_one_in_a_message(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let client = o.read(|s| s.client.clone());
    let mentions = in_docs(o.acme.id);
    let key = InboxKey::DocMention(mentions[0].id);
    client.pretend_doc_mentions(mentions.into());
    o.open_for_you();
    o.press("e");
    o.wait_for_toast();
    assert_eq!((o.rows(), o.toast().as_deref()), (4, Some("Done")));
    assert!(o.has("For you, open, 5 new"));
    o.undo(5);
    assert!(
        o.on().ends_with("@offline which one?"),
        "back, and the keys on it"
    );
    assert!(o.has("For you, open, 6 new"));

    o.press("e");
    assert_eq!(o.rows(), 4);
    // As client-core does when the server says no.
    o.rt.block_on(client.set_inbox_rows_done(&[key], false))
        .unwrap();
    o.shell(|s, _, cx| s.activity_refused(&[key], true, cx));
    assert_eq!(o.rows(), 5);
    assert!(o.toast().unwrap().contains("back in For you"));
}

#[gpui::test]
fn done_with_all_seen_finishes_mentions_in_docs_too_and_so_does_undo(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let client = o.read(|s| s.client.clone());
    let mentions = in_docs(o.acme.id);
    client.pretend_doc_mentions(mentions.clone().into());
    client.saw_doc_mentions(mentions[0].doc_id, mentions[0].thread);
    let design = o.design;
    o.rt.block_on(client.mark_read(design)).unwrap();
    o.settle();
    o.open_for_you();
    assert_eq!(o.rows(), 5);
    let new = client.inbox().new.len();
    let seen = client.inbox().seen.len();
    assert!(seen >= 3, "two in design and one in a comment: {seen}");
    o.click("activity-finish-seen");
    o.wait_for_toast();
    assert_eq!(o.toast(), Some(format!("Done with {seen}")));
    let now = client.inbox();
    assert_eq!((now.new.len(), now.seen.len()), (new, 0));
    o.undo(5);
    assert_eq!(client.inbox().seen.len(), seen);
}

#[gpui::test]
fn the_page_goes_with_the_feature(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.open_for_you();
    o.server_lists(None);
    assert!(!o.read(|s| s.page_open()));
    o.shell(|s, window, cx| s.open_your_place(window, cx));
    assert!(!o.has("For you") && o.has("Your mentions"));
}

#[gpui::test]
fn one_page_at_a_time(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let shell = o.shell.clone();
    o.open_for_you();
    (o.cx).update(|window, cx| shell.update(cx, |s, cx| s.open_requests(window, cx)));
    o.settle();
    assert!(o.read(|s| s.requests_open() && !s.activity_open()));
    o.click("for-you");
    assert!(o.read(|s| !s.requests_open() && s.activity_open()));
}

#[gpui::test]
fn the_channel_under_the_page_isnt_read(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let design = o.design;
    o.open_for_you();
    o.read(|s| assert_eq!(s.notice_situation().open, None));
    assert!(o.read(|s| s.unread_of(design)) > 0);
}

#[gpui::test]
fn opening_one_mention_leaves_the_others_unread(cx: &mut TestAppContext) {
    let mut o = open_long(cx, 20, 1..=90);
    assert_eq!(o.red(), 3);
    o.open_for_you();
    o.press("down down");
    assert!(o.on().contains("message 21"), "the oldest");
    o.press("enter");
    o.wait_until_red(2);
    o.wait();
    assert_eq!(o.channel(), Some(o.design));
    assert_eq!(o.red(), 2, "only the one you opened");
    assert!((31..70).contains(&o.unread()), "as far as the screen shows");
    // It opened there, not at its newest first: that would count as seen.
    let seen = o.read(|s| s.catching_up.has_seen(seq(90)));
    assert!(!seen);
    let new = o.read(|s| s.client.inbox().new.len());
    assert_eq!(new, 3, "the other two, and Ola's request");
}

#[gpui::test]
fn opening_the_newest_leaves_older_ones_unread_in_a_channel_you_never_read(
    cx: &mut TestAppContext,
) {
    let mut o = open_long(cx, 0, 1..=90);
    o.open_for_you();
    assert!(o.on().contains("message 90"));
    o.press("enter");
    o.wait();
    assert_eq!(o.channel(), Some(o.design));
    assert_eq!(o.red(), 3, "a mark can't go past what you haven't seen");
    assert_eq!(o.unread(), 90);
}

#[gpui::test]
fn opening_one_thats_not_here_yet_reads_nothing_meanwhile(cx: &mut TestAppContext) {
    let mut o = open_long(cx, 0, 50..=90);
    o.open_for_you();
    o.press("down down enter");
    o.wait();
    assert_eq!(o.channel(), Some(o.design));
    assert_eq!(o.red(), 3, "also the one that only the list has");
}

#[gpui::test]
fn the_page_and_its_keys_stay_when_the_channel_under_it_goes(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    o.shell(|s, _, _| s.window_active = true);
    let general = o.general;
    assert_eq!(o.channel(), Some(general));
    o.open_for_you();
    o.press("down");
    let unread = o.unread();

    let mut acme = o.acme.clone();
    acme.channels.retain(|c| c.id != general);
    o.server_has(vec![acme]);
    assert!(o.read(|s| s.activity_open()));
    assert!(o.on().ends_with("@offline two"), "the keys where they were");
    assert_eq!((o.unread(), o.red()), (unread, 2), "nothing was read");
    o.press("e");
    assert_eq!(o.rows(), 2, "and they work");
}

#[gpui::test]
fn the_page_stays_when_the_first_channels_come(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    let acme = o.acme.clone();
    o.server_has(vec![]);
    o.shell(|s, _, _| {
        // As when you start without a workspace.
        (s.gone, s.window_active) = (None, true);
    });
    assert_eq!(o.channel(), None);
    o.open_for_you();
    o.press("end");
    assert!(o.on().contains("Ola wants to be friends"));
    o.server_has(vec![acme]);
    assert!(o.read(|s| s.activity_open()));
    assert!(o.on().contains("Ola wants to be friends"));
    assert_eq!(o.channel(), Some(o.general), "it's there under the page");
}

#[gpui::test]
fn a_channel_that_goes_after_you_opened_it_leaves_the_way_back(cx: &mut TestAppContext) {
    let mut o = open(cx, true);
    // Where there's room for both, the list is there still (`your_place/tests/went.rs`).
    (o.cx).simulate_resize(gpui::size(gpui::px(900.0), gpui::px(800.0)));
    o.open_for_you();
    o.press("down enter");
    let design = o.design;
    assert_eq!(o.channel(), Some(design));
    let mut acme = o.acme.clone();
    acme.channels.retain(|c| c.id != design);
    o.server_has(vec![acme]);
    assert!(o.read(|s| s.gone.is_some()));
    o.click("back-to-activity");
    assert!(o.read(|s| s.activity_open()));
}

/// A forum with one of its threads open from the list has its posts behind that: they aren't
/// read until you see them.
#[gpui::test]
fn a_forum_isnt_read_by_opening_one_of_its_threads(cx: &mut TestAppContext) {
    let mut o = with_a_forum(cx);
    o.press("home enter");
    assert!(o.read(|s| s.thread.is_some()));
    o.wait();
    assert_eq!(o.unread(), 2);
    // Its thread closed, the posts are there.
    o.shell(|s, window, cx| s.close_thread(window, cx));
    o.wait();
    assert_eq!(o.unread(), 0);
}

#[gpui::test]
fn a_forum_is_read_by_opening_one_of_its_posts(cx: &mut TestAppContext) {
    let mut o = with_a_forum(cx);
    o.press("down enter");
    assert!(o.read(|s| s.thread.is_none() && s.channel == Some(s.workspaces[0].channels[1].id)));
    o.wait();
    assert_eq!(o.unread(), 0);
}

#[gpui::test]
fn a_forum_is_read_with_its_posts_beside_the_thread(cx: &mut TestAppContext) {
    let mut o = with_a_forum(cx);
    o.press("home enter");
    o.wait();
    assert_eq!(o.unread(), 2);
    o.click("beside-whole");
    assert!(o.read(|s| s.thread.is_some() && !s.thread_covers_the_chat()));
    o.wait();
    assert_eq!(o.unread(), 0);
}

/// For you, wide, with two mentions in the forum #design: one in a thread, one in a post.
fn with_a_forum(cx: &mut TestAppContext) -> Opened<'_> {
    let mut acme = workspace("Acme", Role::Member, &["general", "design"]);
    let messages = mentions(acme.channels[1].id);
    acme.channels[1].latest_seq = seq(2);
    acme.channels[1].medium = ChannelMedium::Forum;
    let listed = listing(&messages);
    let mut o = open_with(cx, acme, messages.clone(), messages, Some(listed));
    (o.cx).simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    o.shell(|s, _, cx| {
        s.window_active = true;
        cx.notify();
    });
    o.open_for_you();
    o
}
