//! No dead ends: whatever covers the app can be walked and left with the keys only. A new
//! dialog doesn't compile until it says here how it opens ([`openings`]).

pub(crate) mod pages;

use gpui::{
    Entity, Focusable, KeyUpEvent, Keystroke, Render, TestAppContext, VisualTestContext, Window,
};
use yapp_client_core::Appearance;
use yapp_client_core::cache::DeliveryState;
use yapp_client_core::call::YourCamera;
use yapp_domain::{ChannelMedium, MessageId, Presence, RecoveryBatchId, Role};
use yapp_protocol::profile::StatusTextDto;
use yapp_protocol::welcome::{SuggestedChannelDto, WelcomeDto};

use crate::a11y_tree::{self, A11yNode, A11yTree};
use crate::appearance;
use crate::at_rest;
use crate::codes_step::{CodesStep, CodesStepDone};
use crate::form::testing::offline_client;
use crate::gallery::testing::image;
use crate::invite_offer::{Here, InviteOffer, Offer, OfferEvent};
use crate::message_panel::{MENTIONS, PINNED, PanelKind, PanelRow, SAVED};
use crate::recovery_sheet::{CodesDone, RecoverySheet};
use crate::reminders::REMINDERS;
use crate::report_sheet::ReportSubject;
use crate::running::RunPage;
use crate::search::Target;
use crate::shell::{ModalKind, Shell};
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::theme::{Theme, Token};
use crate::thread_follows::THREADS;

/// The most Tabs any of them needs to come round.
const ROUND: usize = 200;

/// A view alone in a window, with the keys, and what it says as `E`.
fn alone<V: Focusable + Render + gpui::EventEmitter<E>, E: 'static>(
    cx: &mut TestAppContext,
    make: impl FnOnce(&mut Window, &mut gpui::Context<V>) -> V,
    heard: impl Fn(&E) -> String + 'static,
) -> (
    Entity<V>,
    std::rc::Rc<std::cell::RefCell<Vec<String>>>,
    &mut VisualTestContext,
) {
    cx.update(crate::keys::bind_keys);
    let (view, cx) = cx.add_window_view(make);
    let said = std::rc::Rc::<std::cell::RefCell<Vec<String>>>::default();
    let hears = said.clone();
    cx.update(|window, cx| {
        window.focus(&view.focus_handle(cx), cx);
        cx.subscribe(&view, move |_, e: &E, _| hears.borrow_mut().push(heard(e)))
            .detach();
    });
    cx.run_until_parked();
    (view, said, cx)
}

fn focused(tree: &A11yTree) -> Option<&A11yNode> {
    tree.nodes
        .iter()
        .find(|n| Some(&n.key) == tree.focus.as_ref())
}

/// Whether `node` is in a dialog of `tree`, or there's none to leave.
fn is_kept_in(tree: &A11yTree, node: &A11yNode) -> bool {
    fn holds(tree: &A11yTree, from: &A11yNode, id: &str) -> bool {
        from.id == id || (tree.children_of(from).into_iter()).any(|n| holds(tree, n, id))
    }
    let dialogs = tree.with_role("Dialog");
    dialogs.is_empty() || dialogs.into_iter().any(|d| holds(tree, d, &node.id))
}

/// What Tab stops at on its way round, from where the keys are now, and what's wrong with
/// it: the keys leave the dialog, or don't come round.
fn round_of(cx: &mut VisualTestContext) -> (Vec<A11yNode>, Vec<String>) {
    let (mut stops, mut wrong) = (Vec::<A11yNode>::new(), Vec::new());
    for _ in 0..ROUND {
        cx.simulate_keystrokes("tab");
        let tree = a11y_tree::tree(cx);
        let Some(on) = focused(&tree) else {
            wrong.push("Tab goes to something a screen reader isn't told of".to_owned());
            return (stops, wrong);
        };
        if !is_kept_in(&tree, on) {
            wrong.push(format!("Tab leaves it for {} {:?}", on.role, on.label));
            return (stops, wrong);
        }
        let contexts = cx.update(|window, _| window.context_stack());
        wrong.extend(crate::keys::tests::wrong_contexts(&contexts, &on.role));
        if stops.first().is_some_and(|first| first.id == on.id) {
            return (stops, wrong);
        }
        stops.push(on.clone());
    }
    wrong.push(format!("Tab doesn't come round in {ROUND}"));
    (stops, wrong)
}

/// The names of what Tab stops at on its way round.
pub(crate) fn round(cx: &mut VisualTestContext) -> Vec<String> {
    let (stops, wrong) = round_of(cx);
    assert!(wrong.is_empty(), "{wrong:#?}");
    let name = |n: A11yNode| n.label.or(n.placeholder).unwrap_or_default();
    stops.into_iter().map(name).collect()
}

/// Press `key` and let it go: a button acts as Enter comes up.
pub(crate) fn press(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    let keystroke = Keystroke::parse(key).expect("a key");
    cx.simulate_event(KeyUpEvent { keystroke });
    cx.run_until_parked();
}

#[gpui::test]
fn the_codes_after_sign_up_can_be_copied_saved_and_put_off(cx: &mut TestAppContext) {
    let (rt, client, _dir) = offline_client();
    let codes = yapp_client_core::RecoveryCodes::new(
        RecoveryBatchId::new(),
        vec!["yapp_r_AAAA-BBBB-CCCC-0000".into()],
    );
    let handle = crate::job::Jobs::on(rt.handle());
    let (_, said, cx) = alone(
        cx,
        |_, cx| RecoverySheet::new(codes, client, handle, Theme::load(true), cx).with_later(),
        |done: &CodesDone| format!("{done:?}"),
    );
    assert_eq!(
        round(cx),
        ["Copy", "Save as file…", "I saved them", "Later"]
    );
    press(cx, "escape");
    assert!(said.borrow().is_empty(), "a slip doesn't lose the codes");
    // On Copy again: back one is Later.
    cx.simulate_keystrokes("shift-tab");
    press(cx, "enter");
    assert_eq!(*said.borrow(), ["Later"]);
}

#[gpui::test]
fn the_step_that_asks_for_codes_can_be_put_off(cx: &mut TestAppContext) {
    let (rt, client, _dir) = offline_client();
    let handle = crate::job::Jobs::on(rt.handle());
    let (_, said, cx) = alone(
        cx,
        |window, cx| CodesStep::new(handle, client, window, cx),
        |_: &CodesStepDone| "done".into(),
    );
    assert_eq!(round(cx), ["Password", "Make codes", "Later"]);
    press(cx, "escape");
    assert_eq!(*said.borrow(), ["done"], "from the password box");
    cx.simulate_keystrokes("tab");
    press(cx, "escape");
    assert_eq!(said.borrow().len(), 2, "and from a button");
}

#[gpui::test]
fn an_invite_can_be_answered_or_left(cx: &mut TestAppContext) {
    let (rt, _client, dir) = offline_client();
    let link = "yapp://invite/chat.example.org/yapp_i_abc";
    let invite = yapp_protocol::invite::parse_app_link(link).expect("a link");
    // For a server this app doesn't use: nothing is asked of it before Continue.
    let here = Here::Out {
        current: Some("home.example.net".into()),
        known: false,
    };
    let servers = crate::servers::Servers::new(None, dir.path().into());
    let handle = crate::job::Jobs::on(rt.handle());
    let (_, said, cx) = alone(
        cx,
        |_, cx| {
            let offer = Offer::new(invite, here);
            InviteOffer::new(offer, handle, servers, cx)
        },
        |e: &OfferEvent| match e {
            OfferEvent::Dismiss => "dismiss".into(),
            _ => "something else".into(),
        },
    );
    assert_eq!(round(cx), ["Continue to chat.example.org", "Cancel"]);
    press(cx, "escape");
    assert_eq!(*said.borrow(), ["dismiss"]);
}

/// Home, with #general (one message, by Mira) and #plans, the keys in its message box.
fn at_home(cx: &mut TestAppContext) -> Opened<'_> {
    let home = workspace("Home", Role::Owner, &["general", "plans"]);
    let said = message(home.channels[0].id, 1, &person("Mira"), "hello");
    let mut o = open(cx, vec![home], vec![said]);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o
}

/// The panel of `kind` as the `modal`, with `count` messages of Mira's in #plans.
fn listing(
    modal: ModalKind,
    kind: PanelKind,
    count: usize,
    s: &mut Shell,
    window: &mut Window,
    cx: &mut gpui::Context<Shell>,
) {
    let channel = s.workspaces[0].channels[1].id;
    let row = |_| PanelRow {
        channel,
        target: Target::Local(1),
        message: Some(MessageId::new()),
        title: "Mira in # plans".into(),
        text: "bring cake".into(),
        when: "today".into(),
    };
    let rows = (0..count).map(row).collect();
    let rows = async move { Ok(rows) };
    s.open_message_panel(modal, kind, rows, |_, _, _, _| {}, window, cx)
}

/// The Saved panel with one message of Mira's in #plans.
fn saved(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| listing(ModalKind::Saved, SAVED, 1, s, window, cx));
}

#[gpui::test]
fn enter_opens_a_saved_message(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    saved(&mut o);
    o.tab_to("Mira in # plans, today: bring cake");
    o.press("enter");
    let plans = o.shell(|s, _, _| s.channel == Some(s.workspaces[0].channels[1].id));
    assert!(plans, "its channel is open");
    assert!(!o.shell(|s, _, _| s.has_modal()));
}

/// Tab goes through `rows` of what scrolls in `list`, each by how its name begins and where it's drawn, and
/// back again. Each is seen as it has the keys.
pub(crate) fn tab_shows_each(o: &mut Opened<'_>, list: &'static str, rows: &[(String, String)]) {
    let bounds = |o: &mut Opened<'_>, of: &str| {
        let found = o.cx.debug_bounds(of.to_owned().leak());
        found.unwrap_or_else(|| panic!("{of} isn't drawn"))
    };
    let seen = |o: &mut Opened<'_>, row: &str| {
        let (list, row) = (bounds(o, list), bounds(o, row));
        row.top() >= list.top() && row.bottom() <= list.bottom()
    };
    let last = rows.last().expect("rows");
    assert!(!seen(o, &last.1), "the test needs too many");
    let back: Vec<_> = rows.iter().rev().skip(1).collect();
    for (key, rows) in [("tab", rows.iter().collect()), ("shift-tab", back)] {
        for (name, row) in rows {
            let mut presses = 0..ROUND;
            loop {
                assert!(presses.next().is_some(), "{key} never reached {name}");
                o.cx.simulate_keystrokes(key);
                o.cx.run_until_parked();
                let tree = a11y_tree::tree(o.cx);
                let on = focused(&tree).and_then(|on| on.label.as_deref());
                if on.is_some_and(|on| on.starts_with(name.as_str())) {
                    break;
                }
            }
            assert!(seen(o, row), "{key} to {name}, which can't be seen");
        }
    }
}

#[gpui::test]
fn the_list_of_channels_follows_tab(cx: &mut TestAppContext) {
    let names: Vec<_> = (0..40).map(|i| format!("room-{i:02}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let mut o = open(cx, vec![workspace("Home", Role::Member, &names)], vec![]);
    o.cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(500.0)));
    o.cx.run_until_parked();
    let rows = o.shell(|s, _, _| {
        let all = s.workspaces[0].channels.iter();
        all.map(|ch| {
            (
                format!("Channel {}", ch.name),
                format!("channel-row-{}", ch.id),
            )
        })
        .collect::<Vec<_>>()
    });
    tab_shows_each(&mut o, "channels", &rows);
}

#[gpui::test]
fn the_list_of_who_is_kept_out_follows_tab(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    let people: Vec<_> = (0..20).map(|i| person(&format!("P{i:02}"))).collect();
    o.shell(|s, window, cx| {
        let channel = s.channel.expect("open");
        s.open_kept_out(channel, window, cx);
    });
    o.run_jobs();
    o.shell(|s, _, cx| s.pretend_kept_out(people, cx));
    o.cx.run_until_parked();
    let row = |i| (format!("Let P{i:02} back in"), format!("let-back-in-{i}"));
    let rows: Vec<_> = (0..20).map(row).collect();
    tab_shows_each(&mut o, "kept-out-list", &rows);
}

#[gpui::test]
fn the_pages_of_settings_follow_tab(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    o.cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(400.0)));
    o.shell(|s, window, cx| s.toggle_settings(window, cx));
    o.cx.run_until_parked();
    let drawn = a11y_tree::tree(o.cx);
    let tabs = drawn.with_role("Tab").into_iter();
    let rows: Vec<_> = tabs
        .map(|tab| tab.label.clone().unwrap())
        .map(|name| (name.clone(), format!("settings-tab-{name}")))
        .collect();
    tab_shows_each(&mut o, "settings-tabs", &rows);
}

#[gpui::test]
fn whats_found_in_settings_follows_the_arrows(cx: &mut TestAppContext) {
    use crate::paged::Paged as _;
    let mut o = at_home(cx);
    o.cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(400.0)));
    o.shell(|s, window, cx| {
        s.toggle_settings(window, cx);
        let panel = s.settings_panel().expect("Settings");
        let field = panel.read(cx).frame().finder.input.clone();
        window.focus(&field.focus_handle(cx), cx);
    });
    o.cx.simulate_input("s");
    o.cx.run_until_parked();
    let count = a11y_tree::tree(o.cx).with_role("ListBoxOption").len();
    let seen = |o: &mut Opened<'_>, i: usize| {
        o.cx.run_until_parked();
        let list = o.cx.debug_bounds("settings-tabs").unwrap();
        let row = o.cx.debug_bounds(format!("settings-found-{i}").leak());
        let row = row.unwrap();
        row.top() >= list.top() && row.bottom() <= list.bottom()
    };
    assert!(seen(&mut o, 0) && !seen(&mut o, count - 1), "too few");
    for i in 1..count {
        o.cx.simulate_keystrokes("down");
        assert!(seen(&mut o, i), "{i} of {count}, going down");
    }
    // Round to the first, and back to the last.
    o.cx.simulate_keystrokes("down");
    assert!(seen(&mut o, 0));
    o.cx.simulate_keystrokes("up");
    assert!(seen(&mut o, count - 1));
    // What's typed next begins at the top again.
    o.cx.simulate_keystrokes("backspace");
    o.cx.simulate_input("e");
    assert!(seen(&mut o, 0));
}

#[gpui::test]
fn a_long_list_of_messages_follows_tab(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    o.shell(|s, window, cx| {
        let channel = s.workspaces[0].channels[1].id;
        let row = |i| PanelRow {
            channel,
            target: Target::Local(1),
            message: Some(MessageId::new()),
            title: format!("Mira {i}"),
            text: "bring cake".into(),
            when: "today".into(),
        };
        let rows = (0..30).map(row).collect();
        let rows = async move { Ok(rows) };
        s.open_message_panel(ModalKind::Saved, SAVED, rows, |_, _, _, _| {}, window, cx)
    });
    o.cx.run_until_parked();
    let row = |i| {
        (
            format!("Mira {i}, today: bring cake"),
            format!("panel-row-{i}"),
        )
    };
    tab_shows_each(&mut o, "panel-list", &(0..30).map(row).collect::<Vec<_>>());
}

#[gpui::test]
fn the_people_to_message_follow_tab(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    let people: Vec<_> = (0..20).map(|i| person(&format!("P{i:02}"))).collect();
    o.shell(|s, window, cx| s.new_direct(window, cx));
    o.run_jobs();
    o.shell(|s, _, cx| {
        let dialog = s.modal_view::<crate::new_direct::NewDirectDialog>(ModalKind::NewDirect);
        let dialog = dialog.expect("open");
        dialog.update(cx, |d, cx| d.pretend_people(people, cx));
    });
    o.cx.run_until_parked();
    let row = |i| (format!("P{i:02}"), format!("person-{i}"));
    let rows: Vec<_> = (0..20).map(row).collect();
    tab_shows_each(&mut o, "people", &rows);
}

#[gpui::test]
fn what_to_do_first_follows_tab(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    o.cx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(400.0)));
    let page = WelcomeDto {
        suggested: (0..8)
            .map(|i| SuggestedChannelDto {
                channel_id: yapp_domain::ChannelId::new(),
                name: format!("room-{i}"),
                topic: String::new(),
                to_do: format!("Look at {i}"),
                done: false,
            })
            .collect(),
        ..WelcomeDto::default()
    };
    o.shell(|s, window, cx| s.open_welcome(window, cx));
    o.run_jobs();
    o.shell(|s, _, cx| {
        let sheet = s.modal_view::<crate::welcome_page::WelcomeSheet>(ModalKind::Welcome);
        sheet
            .expect("open")
            .update(cx, |sheet, cx| sheet.pretend_page(page, cx));
    });
    o.cx.run_until_parked();
    let row = |i| (format!("Go to #room-{i}"), format!("welcome-go-{i}"));
    let rows: Vec<_> = (0..8).map(row).collect();
    tab_shows_each(&mut o, "welcome-body", &rows);
}

#[gpui::test]
fn why_saved_messages_cant_be_listed_is_said_at_once(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    o.shell(|s, window, cx| {
        let rows = async { Err("no connection".to_owned()) };
        s.open_message_panel(ModalKind::Saved, SAVED, rows, |_, _, _, _| {}, window, cx);
    });
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    let why = "Couldn't list them: no connection";
    assert!(
        tree.said().contains(&("Assertive", why)),
        "{:?}",
        tree.said()
    );
    assert_eq!(tree.times_said(why), 1);
}

#[gpui::test]
fn what_takes_a_message_off_says_which(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    saved(&mut o);
    o.tab_to("Unsave Mira in # plans");
    o.press("enter");
    assert!(
        o.shell(|s, _, _| s.modal_is(ModalKind::Saved)),
        "still open"
    );
    let gone = !a11y_tree::tree(o.cx).has("ListItem", "Mira in # plans, today: bring cake");
    assert!(gone, "and it's off the list");
}

/// #general with one message holding cat.png, which is `file` on this device.
fn with_a_picture(cx: &mut TestAppContext, file: crate::attachments::LocalFile) -> Opened<'_> {
    let home = workspace("Home", Role::Owner, &["general"]);
    let cat = image("cat.png");
    let id = cat.id;
    let mut said = message(home.channels[0].id, 1, &person("Mira"), "look");
    said.attachments = vec![cat];
    let mut o = open(cx, vec![home], vec![said]);
    // Drawing the message asked for it, in vain. Once that's over, nothing comes over `file`.
    let over = crate::form::testing::run_jobs_until(&o.rt, o.cx, |cx| {
        o.shell.read_with(cx, |s, _| {
            matches!(
                s.local_files.get(&id),
                Some(crate::attachments::LocalFile::Failed)
            )
        })
    });
    assert!(over, "the picture was never asked for");
    o.shell(|s, window, cx| {
        s.local_files.insert(id, file);
        s.focus_composer(window, cx);
    });
    o
}

#[gpui::test]
fn enter_opens_a_picture_and_escape_gives_the_keys_back(cx: &mut TestAppContext) {
    use crate::attachments::LocalFile;
    let mut o = with_a_picture(cx, LocalFile::Ready("/nowhere/cat.png".into()));
    o.tab_to("Open cat.png");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.image_viewer.is_some()));
    o.cx.simulate_keystrokes("escape");
    assert!(o.shell(|s, _, _| s.image_viewer.is_none()));
    let tree = a11y_tree::tree(o.cx);
    let on = focused(&tree).and_then(|n| n.label.clone());
    assert_eq!(on.as_deref(), Some("Open cat.png"));
}

#[gpui::test]
fn a_picture_that_didnt_load_can_be_asked_for_again(cx: &mut TestAppContext) {
    use crate::attachments::LocalFile;
    let mut o = with_a_picture(cx, LocalFile::Failed);
    o.tab_to("Couldn't load cat.png. Try again");
    o.press("enter");
    let failed = o.shell(|s, _, _| {
        s.local_files
            .values()
            .any(|f| matches!(f, LocalFile::Failed))
    });
    assert!(!failed, "it's being fetched");
}

#[gpui::test]
fn a_damaged_picture_says_so_and_can_only_be_saved(cx: &mut TestAppContext) {
    use crate::attachments::LocalFile;
    let mut o = with_a_picture(cx, LocalFile::Loading);
    let (client, cat) = o.shell(|s, _, _| {
        let row = s.list.as_mut().and_then(|l| l.row(0)).expect("the message");
        (s.client.clone(), row.attachments[0].clone())
    });
    let damaged = yapp_picture_notes::samples::cut_off(yapp_picture_notes::Kind::Gif);
    (o.rt.block_on(client.pretend_downloaded(&cat, damaged))).expect("kept");
    o.shell(|s, _, cx| {
        s.local_files.clear();
        s.local_file(&cat, cx);
    });
    let found = |s: &mut Shell| matches!(s.local_files.get(&cat.id), Some(LocalFile::Damaged));
    assert!(o.until(found));
    let tree = a11y_tree::tree(o.cx);
    let label = "cat.png. This picture is damaged.";
    assert_eq!(tree.buttons_in(label), ["Save cat.png…"]);
    let retries = |tree: &A11yTree| {
        let buttons = tree.with_role("Button").into_iter();
        let mut names = buttons.filter_map(|b| b.label.clone());
        names.any(|name| name.to_lowercase().contains("try again"))
    };
    assert!(!retries(&tree));
    // The message's keys open it large: the same there.
    on_the_newest(&mut o);
    o.cx.simulate_keystrokes("enter");
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("Status", "This picture is damaged."));
    assert!(tree.has("Button", "Save…"));
    assert!(!retries(&tree));
}

#[gpui::test]
fn a_picture_found_damaged_as_its_drawn_says_so_in_its_place(cx: &mut TestAppContext) {
    use crate::attachments::LocalFile;
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("cat.png");
    let whole = yapp_picture_notes::samples::plain(yapp_picture_notes::Kind::Png);
    std::fs::write(&file, &whole[..whole.len() / 2]).unwrap();
    let mut o = with_a_picture(cx, LocalFile::Loading);
    o.shell(|s, _, cx| {
        for kept in s.local_files.values_mut() {
            *kept = LocalFile::Ready(file.clone());
        }
        cx.notify();
    });
    let says_so = |o: &mut Opened| {
        o.run_jobs();
        let tree = a11y_tree::tree(o.cx);
        let said = tree.with_role("Status").into_iter();
        said.filter(|s| s.label.as_deref() == Some("This picture is damaged."))
            .count()
    };
    assert!((0..20).any(|_| says_so(&mut o) == 1));
    o.tab_to("Open cat.png");
    o.press("enter");
    assert!(o.shell(|s, _, _| s.image_viewer.is_some()));
    // There, once it has grown from its place in the message, and in the message under it.
    o.cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    assert!((0..20).any(|_| says_so(&mut o) == 2));
    assert!(a11y_tree::tree(o.cx).has("Button", "Save…"));
}

#[gpui::test]
fn every_button_while_editing_a_message_has_a_name(cx: &mut TestAppContext) {
    use crate::attachments::LocalFile;
    let mut o = with_a_picture(cx, LocalFile::Ready("/nowhere/cat.png".into()));
    o.shell(|s, window, cx| {
        let row = s.list.as_mut().and_then(|l| l.row(0)).expect("the message");
        s.start_edit(crate::composer::ComposeTarget::Channel, &row, window, cx);
        s.toggle_removed(row.attachments[0].id, cx);
    });
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button");
    let nameless = buttons.iter().filter(|b| b.label.is_none()).count();
    assert_eq!(nameless, 0, "{buttons:#?}");
    for name in ["cancel", "save", "Undo: keep the files"] {
        assert!(tree.has("Button", name), "{name}");
    }
    let goes = |n: &&a11y_tree::A11yNode| {
        (n.label.as_deref()).is_some_and(|l| l.contains("will be removed when you save"))
    };
    assert_eq!(tree.with_role("Note").iter().filter(|n| goes(n)).count(), 1);
}

/// Each file has its own button, in the draft and in a message you edit.
#[gpui::test]
fn what_takes_a_file_off_says_which(cx: &mut TestAppContext) {
    use crate::attachments::LocalFile;
    use crate::composer::ComposeTarget::Channel;
    let mut o = with_a_picture(cx, LocalFile::Ready("/nowhere/cat.png".into()));
    let dir = tempfile::tempdir().expect("a folder");
    let files = ["notes.txt", "plan.txt"].map(|name| dir.path().join(name));
    for file in &files {
        std::fs::write(file, "hi").expect("written");
    }
    o.shell(|s, window, cx| {
        s.add_files(Channel, files, cx);
        let row = s.list.as_mut().and_then(|l| l.row(0)).expect("the message");
        s.start_edit(Channel, &row, window, cx);
    });
    let tree = a11y_tree::tree(o.cx);
    for name in ["Remove notes.txt", "Remove plan.txt", "Remove cat.png"] {
        assert!(tree.has("Button", name), "{name}");
    }
}

/// The keys on the newest message.
fn on_the_newest(o: &mut Opened<'_>) {
    use crate::composer::ComposeTarget;
    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
}

#[gpui::test]
fn enter_on_a_message_opens_its_picture(cx: &mut TestAppContext) {
    use crate::attachments::LocalFile;
    let mut o = with_a_picture(cx, LocalFile::Ready("/nowhere/cat.png".into()));
    on_the_newest(&mut o);
    o.cx.simulate_keystrokes("enter");
    assert!(o.shell(|s, _, _| s.image_viewer.is_some()));
}

#[gpui::test]
fn enter_on_a_message_that_wasnt_sent_tries_again(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    let (client, channel) = o.shell(|s, _, _| (s.client.clone(), s.channel.expect("open")));
    o.rt.block_on(client.send_message(channel, "on my way"))
        .expect("queued");
    o.shell(|s, _, _| s.refresh_list());
    assert!(o.until(|s| s.list.as_ref().is_some_and(|l| l.len() == 2)));
    let state = |o: &mut Opened<'_>| {
        let newest = |s: &mut Shell| s.list.as_mut().and_then(|l| l.row(1));
        o.shell(|s, _, _| newest(s)).expect("the message")
    };
    let mine = state(&mut o).local_id;
    let cache = o.cache.clone();
    o.rt.block_on(async move { cache.mark_failed(mine, "no".into()).await })
        .expect("kept");
    o.shell(|s, _, _| s.refresh_list());
    let failed = |s: &mut Shell| {
        let row = s.list.as_mut().and_then(|l| l.row(1));
        row.is_some_and(|r| matches!(r.state, DeliveryState::Failed { .. }))
    };
    assert!(o.until(failed));
    on_the_newest(&mut o);
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| !failed(s)), "it's on its way again");
}

#[gpui::test]
fn a_dot_on_a_message_repeats_the_last_reaction(cx: &mut TestAppContext) {
    let mut o = at_home(cx);
    on_the_newest(&mut o);
    o.cx.simulate_keystrokes(".");
    assert!(
        o.shell(|s, _, _| s.quick_reactions.is_open()),
        "none yet: the quick ones"
    );
    let party = yapp_domain::ReactionEmoji::parse("🎉").expect("an emoji");
    o.cx.simulate_keystrokes("escape");
    o.shell(|s, _, cx| {
        s.last_reaction = Some(party.clone());
        cx.notify();
    });
    o.cx.simulate_keystrokes(".");
    assert!(o.shell(|s, _, _| !s.quick_reactions.is_open()));
    // Offline, so it waits.
    let waiting = |s: &mut Shell| -> Vec<(yapp_domain::ReactionEmoji, i64)> {
        let list = s.list.as_mut().expect("the chat");
        let rows = 0..list.len();
        rows.filter_map(|ix| list.row(ix))
            .flat_map(|row| row.reactions_wait)
            .collect()
    };
    assert!(o.until(|s| !waiting(s).is_empty()));
    let first = o.shell(|s, _, _| waiting(s));
    assert!(first.len() == 1 && first[0].0 == party, "{first:?}");
    // Held, it isn't asked for again.
    o.goes_on(".", 2);
    o.run_jobs();
    assert_eq!(o.shell(|s, _, _| waiting(s)), first);
}

/// How a dialog opens here: with nothing of this computer's, and nobody asked.
type Opens = fn(&mut Shell, &mut Window, &mut gpui::Context<Shell>);

/// [`opening`] and [`KINDS`] from one list, so a kind that isn't in it doesn't compile, and
/// one that is, is walked.
macro_rules! openings {
    ($($kind:ident => $how:expr,)+) => {
        fn opening(kind: ModalKind) -> Opens {
            match kind {
                $(ModalKind::$kind => $how,)+
            }
        }

        const KINDS: &[(&str, ModalKind)] = &[$((stringify!($kind), ModalKind::$kind)),+];
    };
}

openings! {
    Emoji => |s, window, cx| {
        let into = s.writing_target();
        s.open_emoji_picker(into, window, cx)
    },
    Search => |s, window, cx| s.toggle_search(window, cx),
    Settings => |s, window, cx| s.toggle_settings(window, cx),
    NewItem => |s, window, cx| s.new_channel(window, cx),
    NewDirect => |s, window, cx| s.new_direct(window, cx),
    AddFriend => |s, window, cx| s.add_friend(window, cx),
    Run => |s, window, cx| {
        s.open_run(0, RunPage::People, window, cx);
    },
    Mentions => |s, window, cx| listing(ModalKind::Mentions, MENTIONS, 2, s, window, cx),
    Saved => |s, window, cx| listing(ModalKind::Saved, SAVED, 2, s, window, cx),
    Threads => |s, window, cx| listing(ModalKind::Threads, THREADS, 2, s, window, cx),
    // As for who may pin.
    Pins => |s, window, cx| {
        let kind = PanelKind { removable: true, ..PINNED };
        listing(ModalKind::Pins, kind, 2, s, window, cx)
    },
    Reminders => |s, window, cx| listing(ModalKind::Reminders, REMINDERS, 2, s, window, cx),
    ChannelEditor => |s, window, cx| {
        let channel = s.channel.expect("open");
        s.open_channel_editor_for(channel, false, window, cx)
    },
    SharePicker => |s, window, cx| s.press_share(crate::share::ShareAction::OurPicker, window, cx),
    SoundPicker => |s, window, cx| s.open_sound_picker(window, cx),
    Forward => |s, window, cx| {
        let row = s.newest_answerable(crate::composer::ComposeTarget::Channel);
        s.open_forward(&row.expect("a message"), window, cx)
    },
    Report => |s, window, cx| {
        let mira = person("Mira");
        let subject = ReportSubject::Person {
            workspace: s.workspaces[0].id,
            user: mira.id,
            name: mira.display_name,
        };
        s.open_report(subject, window, cx)
    },
    KnowMe => |s, window, cx| s.pretend_who_you_are(window, cx),
    WhatsNew => |s, window, cx| s.open_whats_new(window, cx),
    // With a thing to do; its rules are read in the same sheet.
    Welcome => |s, window, cx| {
        let page = WelcomeDto {
            rules: "Be kind.".into(),
            suggested: vec![SuggestedChannelDto {
                channel_id: s.workspaces[0].channels[0].id,
                name: "general".into(),
                topic: String::new(),
                to_do: "Say hello".into(),
                done: false,
            }],
            ..WelcomeDto::default()
        };
        s.open_welcome(window, cx);
        let sheet = s.modal_view::<crate::welcome_page::WelcomeSheet>(ModalKind::Welcome);
        sheet.expect("open").update(cx, |sheet, cx| sheet.pretend_page(page, cx))
    },
    // With the month it can pick a day in.
    EventForm => |s, window, cx| {
        let home = s.workspaces[0].id;
        s.client.pretend_events(Some(Vec::new()), &[home]);
        s.new_event(crate::composer::ComposeTarget::Channel, window, cx);
        let form = s.modal_view::<crate::channel_events::EventForm>(ModalKind::EventForm);
        form.expect("open").update(cx, |f, cx| f.toggle_month(window, cx))
    },
    KeepOut => |s, window, cx| {
        let channel = s.channel.expect("open");
        s.ask_to_keep_out(person("Mira"), channel, "general".into(), window, cx)
    },
    KeptOut => |s, window, cx| {
        let channel = s.channel.expect("open");
        s.open_kept_out(channel, window, cx)
    },
    // With a panel to try, and one whose bot has to be let in.
    AddPanel => |s, window, cx| {
        s.client.pretend_server_has_panels(true);
        s.add_panel_here(window, cx);
        s.pretend_addable(cx)
    },
    SectionName => |s, window, cx| {
        let home = s.workspaces[0].id;
        s.name_a_new_section(home, window, cx)
    },
    DocName => |s, window, cx| crate::docs::pretend_naming(s, window, cx),
    MoveDoc => |s, window, cx| crate::docs::pretend_moving(s, window, cx),
    DocAccess => |s, window, cx| crate::docs::pretend_access(s, window, cx),
    StartTerminal => |s, window, cx| s.open_terminal_dialog("yapp-term".into(), window, cx),
    Games => |s, window, cx| {
        crate::games::pretend_window(cx);
        s.client
            .pretend_games(vec![crate::games::shell_tests::game("2048")]);
        s.open_games(window, cx)
    },
    AskToPlay => |s, window, cx| {
        crate::games::pretend_window(cx);
        let games = ["Chess", "2048"].map(crate::games::shell_tests::game);
        s.client.pretend_games(games.to_vec());
        s.client.pretend_game_seats(vec![]);
        s.client.pretend_play_cards(true);
        s.ask_to_play("", window, cx)
    },
    Play => crate::play::tests::pretend,
    // One that's made up: no camera of this computer is looked for or opened.
    Camera => |s, window, cx| {
        let camera = crate::camera_view::shell_tests::OneCamera::default();
        s.client.pretend_engine(std::sync::Arc::new(camera));
        s.open_camera_dialog(window, cx)
    },
    CrashReport => |s, window, cx| s.pretend_crash(window, cx),
}

/// Fill what only a server could: who's in a workspace, and who's kept out of a channel.
fn fill(s: &mut Shell, cx: &mut gpui::Context<Shell>) {
    let people = ["Mira", "Ola"].map(person);
    if let Some(panel) = s.run_panel() {
        let members = [Role::Owner, Role::Member].map(crate::running::tests::member);
        panel.update(cx, |p, cx| p.pretend_members(members.to_vec(), cx));
    }
    s.pretend_kept_out(people.to_vec(), cx);
}

/// What the arrows go to from Tab's first `stops` stops, where a list or a box over one has
/// the keys: a few steps, to see that they go from row to row. In a row of choices sideways:
/// down would leave it for what's below. The ids of what was lit.
fn by_arrows(cx: &mut VisualTestContext, stops: usize) -> Vec<String> {
    let mut walked = Vec::new();
    for _ in 0..stops {
        cx.simulate_keystrokes("tab");
        let stop = a11y_tree::tree(cx);
        let role = focused(&stop).map(|n| n.role.clone());
        let keys: &[&str] = match role.as_deref() {
            Some("RadioGroup" | "TabList") => &["right", "left"],
            Some(r) if r.ends_with("Input") || is_list(r) => &["down", "down", "right", "up"],
            _ => continue,
        };
        for key in keys {
            cx.simulate_keystrokes(key);
            let tree = a11y_tree::tree(cx);
            let on = [tree.active.as_ref(), tree.focus.as_ref()];
            let lit = |n: &&A11yNode| on.contains(&Some(&n.key)) || n.selected == Some(true);
            walked.extend(tree.nodes.iter().filter(lit).map(|n| n.id.clone()));
        }
        // From a box they went into its list: back, or what's between is passed over.
        for _ in 0..stops {
            let tree = a11y_tree::tree(cx);
            if focused(&tree).map(|n| &n.id) == focused(&stop).map(|n| &n.id) {
                break;
            }
            cx.simulate_keystrokes("tab");
        }
    }
    walked
}

/// Whether arrows go through what's in it: a list, or a row of choices.
fn is_list(role: &str) -> bool {
    ["Grid", "List", "ListBox", "RadioGroup", "TabList", "Tree"].contains(&role)
}

/// What's in `node` that can be pressed.
fn pressable<'a>(tree: &'a A11yTree, node: &'a A11yNode) -> Vec<&'a A11yNode> {
    let mut found = Vec::new();
    for child in tree.children_of(node) {
        if child.accepts("Click") {
            found.push(child);
        }
        found.extend(pressable(tree, child));
    }
    found
}

/// The ids of the rows in `tree`'s lists that the arrows go through, as `walked` says:
/// those of a list they went to two of, or to its only one.
fn rows_walked(tree: &A11yTree, walked: &[String]) -> Vec<String> {
    let lists = tree.nodes.iter().filter(|n| is_list(&n.role));
    let rows = lists.map(|list| {
        let rows = pressable(tree, list).into_iter();
        rows.map(|n| n.id.clone()).collect::<Vec<_>>()
    });
    rows.filter(|rows| {
        let went = rows.iter().filter(|row| walked.contains(row)).count();
        went >= rows.len().min(2)
    })
    .flatten()
    .collect()
}

/// What can be pressed in the dialog of `tree` and isn't among `reached`, by id, or has no
/// name.
fn dead_ends(tree: &A11yTree, reached: &[String]) -> Vec<String> {
    let dialogs = tree.with_role("Dialog").into_iter();
    let mut found: Vec<String> = dialogs
        .flat_map(|d| pressable(tree, d))
        .filter(|n| n.role != "Dialog")
        .filter_map(|n| match &n.label {
            None => Some(format!("a {} without a name", n.role)),
            Some(name) => (!reached.contains(&n.id)).then(|| format!("{} “{name}”", n.role)),
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// `key` for its name too. It can be pressed, unless it holds something.
fn plain_node(key: &str, role: &str, children: &[&str]) -> A11yNode {
    A11yNode {
        key: key.into(),
        id: key.into(),
        role: role.into(),
        label: Some(key.into()),
        description: None,
        value: None,
        placeholder: None,
        toggled: None,
        disabled: false,
        selected: None,
        nth: None,
        expanded: None,
        actions: (children.is_empty().then(|| "Click".into()))
            .into_iter()
            .collect(),
        children: children.iter().map(|c| (*c).into()).collect(),
        live: None,
    }
}

#[test]
fn a_list_the_arrows_dont_walk_is_a_dead_end() {
    let node = plain_node;
    let tree = A11yTree {
        nodes: vec![
            node("dialog", "Dialog", &["list"]),
            node("list", "List", &["one", "two", "three"]),
            node("one", "ListItem", &[]),
            node("two", "ListItem", &[]),
            node("three", "ListItem", &[]),
        ],
        focus: None,
        active: None,
    };
    let ends = |walked: &[&str]| {
        let walked: Vec<String> = walked.iter().map(|w| (*w).into()).collect();
        dead_ends(&tree, &rows_walked(&tree, &walked)).len()
    };
    assert_eq!(ends(&["one"]), 3, "the arrows stay on the first");
    assert_eq!(ends(&["one", "two"]), 0);
}

/// Two "Remove" buttons, and only one of them has a Tab stop.
#[test]
fn a_button_isnt_reached_because_another_has_its_name() {
    let node = |id: &str, role: &str, children: &[&str]| A11yNode {
        label: Some("Remove".into()),
        ..plain_node(id, role, children)
    };
    let tree = A11yTree {
        nodes: vec![
            node("dialog", "Dialog", &["one", "two"]),
            node("one", "Button", &[]),
            node("two", "Button", &[]),
        ],
        focus: None,
        active: None,
    };
    assert_eq!(dead_ends(&tree, &["one".into()]).len(), 1);
    assert!(dead_ends(&tree, &["one".into(), "two".into()]).is_empty());
}

/// What's wrong for the keys in what's open: Tab leaves it or doesn't come round, something
/// can't be reached or has no name, or a choice doesn't say whether it's chosen.
pub(crate) fn wrongs(cx: &mut VisualTestContext) -> Vec<String> {
    let (stops, mut wrong) = round_of(cx);
    let mut reached: Vec<String> = stops.iter().map(|n| n.id.clone()).collect();
    let mut tree = a11y_tree::tree(cx);
    if !dead_ends(&tree, &reached).is_empty() {
        let walked = by_arrows(cx, stops.len() + 1);
        tree = a11y_tree::tree(cx);
        reached.extend(rows_walked(&tree, &walked));
    }
    if tree.with_role("Dialog").is_empty() {
        wrong.push("it isn't called a dialog".into());
    }
    wrong.extend(dead_ends(&tree, &reached));
    // AccessKit reads a radio button's state from `toggled`, not `selected`.
    let unsaid = tree.with_role("RadioButton").into_iter();
    let unsaid = unsaid.filter(|n| n.toggled.is_none());
    wrong.extend(unsaid.map(|n| format!("whether {:?} is chosen isn't said", n.label)));
    wrong.sort();
    wrong.dedup();
    wrong
}

/// Every dialog: Tab goes round in it and reaches what can be pressed, and Escape closes it
/// with the keys in the message box again.
#[gpui::test]
fn every_dialog_can_be_walked_and_left(cx: &mut TestAppContext) {
    let mut wrong = Vec::new();
    for &(name, kind) in KINDS {
        let mut o = at_home(cx);
        at_rest::watch(&o.shell, o.cx);
        o.shell(opening(kind));
        o.run_jobs();
        o.shell(|s, _, cx| fill(s, cx));
        let mut found = |what: &str| wrong.push(format!("{name}: {what}"));
        if !o.shell(|s, _, _| s.modal_is(kind)) {
            found("it didn't open");
            continue;
        }
        // Left alone, it isn't drawn again and again.
        for what in at_rest::wrongs(o.cx, "left alone", &[]) {
            found(&what);
        }
        for what in wrongs(o.cx) {
            found(&what);
        }
        o.cx.simulate_keystrokes("escape");
        if o.shell(|s, _, _| s.has_modal()) {
            // Once out of a box or a list in it, once out of it.
            o.cx.simulate_keystrokes("escape");
        }
        if o.shell(|s, _, _| s.has_modal()) {
            found("Escape doesn't close it");
            continue;
        }
        let writing = o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window));
        if !writing {
            found("the keys aren't in the message box again");
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Every dialog that's open when it goes from dark to light is drawn in light at once: the
/// system does that by itself in the morning and the evening, with anything open.
#[gpui::test]
fn every_open_dialog_takes_the_new_theme(cx: &mut TestAppContext) {
    let (dark, light) = (Theme::load(true).colors, Theme::load(false).colors);
    // What's seen only in the dark one.
    let only_dark: Vec<_> = (Token::ALL.iter())
        .filter(|&&token| Token::ALL.iter().all(|&t| light.get(t) != dark.get(token)))
        .collect();
    let mut wrong = Vec::new();
    for &(name, kind) in KINDS {
        let mut o = at_home(cx);
        o.shell(|_, _, cx| appearance::choose(Appearance::Dark, cx));
        o.shell(opening(kind));
        o.run_jobs();
        o.shell(|s, _, cx| fill(s, cx));
        let left = |o: &mut Opened<'_>| {
            let quads = o.cx.update(|window, _| window.painted_quads());
            let painted = |color| {
                (quads.iter()).any(|quad| {
                    let bordered = quad.border_widths.any(|width| width.0 > 0.0);
                    quad.background.as_solid() == Some(color)
                        || (bordered && quad.border_color == color)
                })
            };
            let tokens = only_dark.iter().filter(|&&&token| painted(dark.get(token)));
            tokens.copied().collect::<Vec<_>>()
        };
        assert!(!left(&mut o).is_empty(), "{name} isn't dark to begin with");
        o.shell(|_, _, cx| appearance::choose(Appearance::Light, cx));
        assert!(o.shell(|s, _, _| s.modal_is(kind)), "{name} is still open");
        let left = left(&mut o);
        if !left.is_empty() {
            wrong.push(format!("{name}: {left:?}"));
        }
    }
    assert!(wrong.is_empty(), "still dark: {wrong:#?}");
}

/// Whether the keys are in #general's message box.
fn is_writing(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window))
}

/// [`at_home`], online on a server with statuses in words, yours being `text`.
fn with_a_status<'a>(cx: &'a mut TestAppContext, text: Option<&str>) -> Opened<'a> {
    let mut o = at_home(cx);
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        s.connection = yapp_client_core::ConnectionState::Online;
        s.client.pretend_server_has_profile_extras(true);
        let status = text.map(|text| StatusTextDto {
            text: text.into(),
            clear_at: None,
        });
        s.client.pretend_my_status(Presence::Online, status);
        cx.notify();
    });
    o
}

/// Your card, opened from your bar by keyboard; `bar` is what that says after your name.
fn open_your_card(o: &mut Opened<'_>, bar: &str) {
    let name = o.shell(|s, _, _| s.client.user().display_name.clone());
    o.tab_to(&format!("{name}, Online{bar}. Your profile"));
    o.press("enter");
    o.cx.run_until_parked();
    assert!(o.shell(|s, _, _| s.profile_card.is_open()));
}

/// Someone's card and yours, as you have no status, have one, write one and choose its icon:
/// Tab goes round in it and reaches what can be pressed, and Escape goes back a step at a
/// time, with the keys back where they were in the end.
#[gpui::test]
fn every_card_can_be_walked_and_left(cx: &mut TestAppContext) {
    type Case = (
        &'static str,
        Option<&'static str>,
        fn(&mut Opened<'_>),
        usize,
    );
    let cases: [Case; 5] = [
        (
            "someone's",
            None,
            |o| {
                o.shell(|s, window, cx| {
                    let (by, at) = (crate::profile_card::Opener::Author, Default::default());
                    s.open_profile_card(person("Mira"), by, at, window, cx)
                })
            },
            1,
        ),
        ("yours", None, |o| open_your_card(o, ""), 1),
        (
            "yours with a status",
            Some("Painting"),
            |o| open_your_card(o, ", Painting"),
            1,
        ),
        (
            "yours while you write",
            Some("Painting"),
            |o| {
                open_your_card(o, ", Painting");
                o.tab_to("Painting. Change your status");
                o.press("enter");
            },
            2,
        ),
        (
            "yours with the icons",
            Some("Painting"),
            |o| {
                open_your_card(o, ", Painting");
                o.tab_to("Painting. Change your status");
                o.press("enter");
                o.tab_to("Choose an icon");
                o.press("enter");
            },
            3,
        ),
    ];
    let mut wrong = Vec::new();
    for (name, status, opens, escapes) in cases {
        let mut o = with_a_status(cx, status);
        opens(&mut o);
        o.cx.run_until_parked();
        let found = wrongs(o.cx).into_iter();
        wrong.extend(found.map(|what| format!("{name}: {what}")));
        for left in (0..escapes).rev() {
            assert!(o.shell(|s, _, _| s.profile_card.is_open()), "{name}");
            o.cx.simulate_keystrokes("escape");
            let open = o.shell(|s, _, _| s.profile_card.is_open());
            assert_eq!(open, left > 0, "{name}, {left} more to go");
        }
        let tree = a11y_tree::tree(o.cx);
        let back = match name {
            "someone's" => is_writing(&mut o),
            // On your bar, where you pressed.
            _ => (focused(&tree).and_then(|n| n.label.as_ref()))
                .is_some_and(|label| label.ends_with(". Your profile")),
        };
        if !back {
            wrong.push(format!("{name}: the keys aren't back where they were"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The icons are one Tab stop. Arrows go along and up and down them, up from the first row
/// goes back to the words, and Enter takes the one they're on.
#[gpui::test]
fn the_icons_are_one_stop_and_walked_by_arrows(cx: &mut TestAppContext) {
    let mut o = with_a_status(cx, None);
    open_your_card(&mut o, "");
    o.tab_to("What are you up to?");
    o.press("enter");
    o.tab_to("Choose an icon");
    o.press("enter");
    let on = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let role = focused(&tree).map(|n| n.role.clone()).unwrap_or_default();
        let lit = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.active.as_ref());
        (role, lit.and_then(|n| n.label.clone()).unwrap_or_default())
    };
    o.cx.simulate_keystrokes("home");
    let first = on(&mut o);
    assert_eq!(first.0, "Grid");
    o.cx.simulate_keystrokes("down");
    let below = on(&mut o);
    assert!(below.0 == "Grid" && below != first, "{below:?}");
    o.cx.simulate_keystrokes("up");
    assert_eq!(on(&mut o), first);
    o.cx.simulate_keystrokes("tab");
    assert_ne!(on(&mut o).0, "Grid", "on past all of them");
    o.cx.simulate_keystrokes("shift-tab up");
    let tree = a11y_tree::tree(o.cx);
    let words = focused(&tree).and_then(|n| n.label.clone());
    assert_eq!(words.as_deref(), Some("What you're up to"));
}

/// The bar under the channels, in a call: Tab reaches all that can be pressed on it, each by
/// its name, and goes on.
#[gpui::test]
fn home_and_your_call_are_reached_and_left(cx: &mut TestAppContext) {
    let mut home = workspace("Home", Role::Owner, &["general", "lounge"]);
    home.channels[1].medium = ChannelMedium::Voice;
    let lounge = home.channels[1].id;
    let mut o = open(cx, vec![home], Vec::new());
    o.shell(|s, window, cx| {
        s.client.pretend_online();
        s.connection = yapp_client_core::ConnectionState::Online;
        let me = s.client.user();
        let seat = serde_json::json!({ "user_id": me.id, "channel_id": lounge });
        let seat = serde_json::from_value(seat).expect("a seat");
        (s.client).pretend_in_call(lounge, vec![seat], YourCamera::Off);
        s.focus_composer(window, cx);
        cx.notify();
    });
    let passed = round(o.cx);
    for wanted in ["Mute", "Deafen", "Leave voice", "Home"] {
        assert!(
            passed.iter().any(|name| name == wanted),
            "{wanted}: {passed:#?}"
        );
    }
    let tree = a11y_tree::tree(o.cx);
    let call = tree.labelled("In voice: lounge");
    for button in pressable(&tree, call) {
        let label = button.label.clone().expect("a name");
        assert!(passed.contains(&label), "{label}: {passed:#?}");
    }
}
