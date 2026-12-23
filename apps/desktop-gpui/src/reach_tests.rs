//! No dead ends: whatever covers the app can be walked and left with the keys only. A new
//! dialog doesn't compile until it says here how it opens ([`openings`]).

use gpui::{
    Entity, Focusable, KeyUpEvent, Keystroke, Render, TestAppContext, VisualTestContext, Window,
};
use yapp_client_core::cache::DeliveryState;
use yapp_domain::{MessageId, RecoveryBatchId, Role};

use crate::a11y_tree::{self, A11yNode, A11yTree};
use crate::codes_step::{CodesStep, CodesStepDone};
use crate::form::testing::offline_client;
use crate::gallery::testing::image;
use crate::invite_offer::{Here, InviteOffer, Offer, OfferEvent};
use crate::message_panel::{PanelRow, SAVED};
use crate::recovery_sheet::{CodesDone, RecoverySheet};
use crate::report_sheet::ReportSubject;
use crate::search::Target;
use crate::shell::{ModalKind, Shell};
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::theme::Theme;

/// The most Tabs any of them needs to come round.
const ROUND: usize = 120;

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

/// What Tab stops at on its way round, by name, from where the keys are now.
fn round(cx: &mut VisualTestContext) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for _ in 0..ROUND {
        cx.simulate_keystrokes("tab");
        let tree = a11y_tree::tree(cx);
        let name = focused(&tree).and_then(|n| n.label.clone().or(n.placeholder.clone()));
        let name = name.unwrap_or_default();
        if names.first() == Some(&name) {
            break;
        }
        names.push(name);
    }
    names
}

fn press(cx: &mut VisualTestContext, key: &'static str) {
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
    let handle = rt.handle().clone();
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
    let handle = rt.handle().clone();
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
        current: "home.example.net".into(),
        known: false,
    };
    let nowhere = url::Url::parse("http://127.0.0.1:9").expect("an address");
    let config = yapp_client_core::ClientConfig::new(nowhere, dir.path().into());
    let handle = rt.handle().clone();
    let (_, said, cx) = alone(
        cx,
        |_, cx| {
            let offer = Offer::new(invite, here);
            InviteOffer::new(offer, handle, config, Theme::load(true), cx)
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

/// The Saved panel with one message of Mira's in #plans.
fn saved(o: &mut Opened<'_>) {
    o.shell(|s, window, cx| {
        let row = PanelRow {
            channel: s.workspaces[0].channels[1].id,
            target: Target::Local(1),
            message: Some(MessageId::new()),
            title: "Mira in # plans".into(),
            text: "bring cake".into(),
            when: "today".into(),
        };
        let rows = async move { Ok(vec![row]) };
        s.open_message_panel(ModalKind::Saved, SAVED, rows, |_, _, _, _| {}, window, cx)
    });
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
        o.shell(|s, _, _| s.reacting.is_some()),
        "none yet: the quick ones"
    );
    let party = yapp_domain::ReactionEmoji::parse("🎉").expect("an emoji");
    o.shell(|s, _, cx| {
        s.reacting = None;
        s.last_reaction = Some(party);
        cx.notify();
    });
    o.cx.simulate_keystrokes(".");
    assert!(o.shell(|s, _, _| s.reacting.is_none()));
    // Offline, so the reaction itself can't arrive: that it was asked for is said.
    assert!(o.until(|s| s.composer_notice.is_some()));
    // Held, it isn't asked for again.
    o.shell(|s, _, _| s.composer_notice = None);
    o.goes_on(".", 2);
    o.run_jobs();
    assert!(o.shell(|s, _, _| s.composer_notice.is_none()));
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

        const KINDS: &[ModalKind] = &[$(ModalKind::$kind),+];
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
    Members => |s, window, cx| s.open_members_with(0, None, None, window, cx),
    Mentions => |s, window, cx| s.open_mentions(window, cx),
    Saved => |s, window, cx| s.open_saved(window, cx),
    Threads => |s, window, cx| s.open_threads(window, cx),
    Pins => |s, window, cx| s.open_pins(window, cx),
    Reminders => |s, window, cx| s.open_reminders(window, cx),
    ChannelEditor => |s, window, cx| {
        let channel = s.channel.expect("open");
        s.open_channel_editor_for(channel, false, window, cx)
    },
    SharePicker => |s, window, cx| s.press_share(crate::share::ShareAction::OurPicker, window, cx),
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
    WhatsNew => |s, window, cx| s.open_whats_new(window, cx),
    Welcome => |s, window, cx| s.open_welcome(window, cx),
    KeepOut => |s, window, cx| {
        let channel = s.channel.expect("open");
        s.ask_to_keep_out(person("Mira"), channel, "general".into(), window, cx)
    },
    KeptOut => |s, window, cx| {
        let channel = s.channel.expect("open");
        s.open_kept_out(channel, window, cx)
    },
    StartTerminal => |s, window, cx| s.open_terminal_dialog("yapp-term".into(), window, cx),
    // One that's made up: no camera of this computer is looked for or opened.
    Camera => |s, window, cx| {
        let camera = crate::camera_view::shell_tests::OneCamera::default();
        s.client.pretend_engine(std::sync::Arc::new(camera));
        s.open_camera_dialog(window, cx)
    },
    CrashReport => |s, window, cx| s.pretend_crash(window, cx),
}

/// What the arrows go to from Tab's first `stops` stops, where a list or a box over one has
/// the keys: a few steps, to see that they go from row to row. In a row of choices sideways:
/// down would leave it for what's below.
fn by_arrows(cx: &mut VisualTestContext, stops: usize) -> Vec<String> {
    let mut names = Vec::new();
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
            names.extend(
                tree.nodes
                    .iter()
                    .filter(lit)
                    .filter_map(|n| n.label.clone()),
            );
        }
        // From a box they went into its list: back, or what's between is passed over.
        for _ in 0..stops {
            if a11y_tree::tree(cx).focus == stop.focus {
                break;
            }
            cx.simulate_keystrokes("tab");
        }
    }
    names
}

/// Whether arrows go through what's in it: a list, or a row of choices.
fn is_list(role: &str) -> bool {
    ["Grid", "List", "ListBox", "RadioGroup", "TabList"].contains(&role)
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

/// The names of the rows in `tree`'s lists that the arrows go through, as `walked` says:
/// those of a list they went to two of, or to its only one.
fn rows_walked(tree: &A11yTree, walked: &[String]) -> Vec<String> {
    let lists = tree.nodes.iter().filter(|n| is_list(&n.role));
    let rows = lists.map(|list| {
        let rows = pressable(tree, list).into_iter();
        rows.filter_map(|n| n.label.clone()).collect::<Vec<_>>()
    });
    rows.filter(|rows| {
        let went = rows.iter().filter(|row| walked.contains(row)).count();
        went >= rows.len().min(2)
    })
    .flatten()
    .collect()
}

/// What can be pressed in the dialog of `tree` and isn't among `reached`, or has no name.
fn dead_ends(tree: &A11yTree, reached: &[String]) -> Vec<String> {
    let dialogs = tree.with_role("Dialog").into_iter();
    let mut found: Vec<String> = dialogs
        .flat_map(|d| pressable(tree, d))
        .filter(|n| n.role != "Dialog")
        .filter_map(|n| match &n.label {
            None => Some(format!("a {} without a name", n.role)),
            Some(name) => (!reached.contains(name)).then(|| format!("{} “{name}”", n.role)),
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

#[gpui::test]
fn a_list_the_arrows_dont_walk_is_a_dead_end(_: &mut TestAppContext) {
    let node = |key: &str, role: &str, children: &[&str]| A11yNode {
        key: key.into(),
        role: role.into(),
        label: Some(key.into()),
        description: None,
        value: None,
        placeholder: None,
        toggled: None,
        selected: None,
        actions: (children.is_empty().then(|| "Click".into()))
            .into_iter()
            .collect(),
        children: children.iter().map(|c| (*c).into()).collect(),
    };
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

/// Every dialog: Tab goes round in it and reaches what can be pressed, and Escape closes it
/// with the keys in the message box again.
#[gpui::test]
fn every_dialog_can_be_walked_and_left(cx: &mut TestAppContext) {
    let mut wrong = Vec::new();
    for (i, &kind) in KINDS.iter().enumerate() {
        let mut o = at_home(cx);
        o.shell(opening(kind));
        o.run_jobs();
        let named = |what: &str| format!("dialog {i}: {what}");
        if !o.shell(|s, _, _| s.modal_is(kind)) {
            wrong.push(named("didn't open"));
            continue;
        }
        let mut reached = round(o.cx);
        let mut tree = a11y_tree::tree(o.cx);
        if !dead_ends(&tree, &reached).is_empty() {
            let walked = by_arrows(o.cx, reached.len() + 1);
            tree = a11y_tree::tree(o.cx);
            reached.extend(rows_walked(&tree, &walked));
        }
        if tree.with_role("Dialog").is_empty() {
            wrong.push(named("isn't called a dialog"));
        }
        wrong.extend(dead_ends(&tree, &reached).iter().map(|d| named(d)));
        o.cx.simulate_keystrokes("escape");
        if o.shell(|s, _, _| s.has_modal()) {
            // Once out of a box or a list in it, once out of it.
            o.cx.simulate_keystrokes("escape");
        }
        if o.shell(|s, _, _| s.has_modal()) {
            wrong.push(named("Escape doesn't close it"));
            continue;
        }
        let writing = o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window));
        if !writing {
            wrong.push(named("the keys aren't in the message box again"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
