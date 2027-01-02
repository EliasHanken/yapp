//! A channel's panels over the whole app: the tabs, each thing a panel may have to show,
//! what the server tells of, the keys, and what a screen reader hears. The pages and frames
//! are made up here; nothing connects.

mod adding;
mod beside;
mod chart;
mod ended;
mod in_chat;
mod jobs;
mod lines;
mod live_lines;
mod looks;
mod moving;
mod rows;

use gpui::{Focusable as _, TestAppContext, px, size};
use time::OffsetDateTime;
use yapp_client_core::ClientEvent;
use yapp_client_core::interactions::WidgetButton;
use yapp_client_core::panels::PanelKey;
use yapp_domain::{ChannelId, InstallationId, Role, UserId};
use yapp_protocol::http::{UserDto, WorkspaceDto};
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::panels::{
    PanelAnswer, PanelDto, PanelGone, PanelRow, PanelState, PanelWent, RowButton, RowTone,
};
use yapp_protocol::widgets::WidgetNode;

use crate::a11y_tree;
use crate::app_widgets::BotPress;
use crate::composer::ComposeTarget;
use crate::search::Target;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, open, person, seq, workspace};
use crate::theme::Theme;

const NARROW: (f32, f32) = (560.0, 400.0);
const WIDE: (f32, f32) = (1280.0, 832.0);

fn panel(title: &str) -> PanelDto {
    PanelDto {
        installation_id: InstallationId::new(),
        panel_id: title.to_lowercase(),
        title: title.into(),
        bot: UserDto {
            bot: true,
            ..person("Game night")
        },
        state: PanelState::Shown,
        why: None,
        rev: 1,
        added_by: None,
        quiet_since: None,
        open_sheets: Vec::new(),
        job: None,
    }
}

/// A server's #games with panels called `titles`, connected as far as the window knows.
fn games<'a>(cx: &'a mut TestAppContext, titles: &[&str]) -> (Opened<'a>, ChannelId) {
    games_as(cx, Role::Member, titles)
}

fn games_as<'a>(
    cx: &'a mut TestAppContext,
    role: Role,
    titles: &[&str],
) -> (Opened<'a>, ChannelId) {
    games_in(cx, workspace("Home", role, &["games", "plans"]), titles)
}

/// The first channel of `home` with panels called `titles`.
fn games_in<'a>(
    cx: &'a mut TestAppContext,
    home: WorkspaceDto,
    titles: &[&str],
) -> (Opened<'a>, ChannelId) {
    let channel = home.channels[0].id;
    let mut o = open(cx, vec![home], vec![]);
    let panels: Vec<PanelDto> = titles.iter().map(|title| panel(title)).collect();
    o.shell(|s, _, cx| {
        s.connection = yapp_client_core::ConnectionState::Online;
        s.client.pretend_server_has_panels(true);
        s.select_channel(channel, cx);
        s.panels_listed(channel, panels, cx);
    });
    o.bring_to_front();
    (o, channel)
}

fn open_nth(o: &mut Opened<'_>, n: usize) -> PanelKey {
    o.shell(|s, window, cx| {
        let key = PanelKey::from(&s.panels_here()[n]);
        s.go_to_panel(key.clone(), window, cx);
        key
    })
}

/// The server answers for the open panel.
fn answers(o: &mut Opened<'_>, answer: Result<PanelAnswer, yapp_client_core::ClientError>) {
    o.shell(|s, _, cx| {
        s.panels.asked += 1;
        let ask = s.panels.asked;
        s.panels.open.as_mut().expect("a panel").asking = Some(ask);
        s.page_answered(ask, answer, cx);
    });
}

fn page(rev: u64, content: Vec<WidgetNode>) -> PanelAnswer {
    let now = OffsetDateTime::now_utc();
    PanelAnswer::Page {
        rev,
        content,
        changed_at: now,
        sent_at: now,
        quiet_since: None,
        now: Some(now),
        job: None,
    }
}

fn text(text: &str) -> WidgetNode {
    WidgetNode::text(text)
}

fn button(custom_id: &str) -> WidgetNode {
    WidgetNode::Button {
        custom_id: custom_id.into(),
        label: format!("Press {custom_id}"),
        style: ButtonStyle::Secondary,
    }
}

fn newer() -> WidgetNode {
    WidgetNode::Unknown(serde_json::json!({ "type": "hologram" }))
}

/// Everything a screen reader could read out, in order.
fn said(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    tree.nodes.into_iter().filter_map(|n| n.label).collect()
}

fn says(o: &mut Opened<'_>, what: &str) -> bool {
    said(o).iter().any(|label| label.contains(what))
}

fn tabs(o: &mut Opened<'_>) -> Vec<(String, bool)> {
    let tree = a11y_tree::tree(o.cx);
    (tree.with_role("Tab").into_iter())
        .map(|n| {
            (
                n.label.clone().unwrap_or_default(),
                n.selected == Some(true),
            )
        })
        .collect()
}

fn focused(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let on = tree.focus?;
    tree.nodes.into_iter().find(|n| n.key == on)?.label
}

fn writing(o: &mut Opened<'_>) -> bool {
    o.shell(|s, window, cx| s.composer.input.focus_handle(cx).is_focused(window))
}

fn resize(o: &mut Opened<'_>, (width, height): (f32, f32)) {
    o.cx.simulate_resize(size(px(width), px(height)));
    o.cx.run_until_parked();
}

#[gpui::test]
fn a_channel_without_panels_has_no_tabs(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &[]);
    assert!(o.cx.debug_bounds("panel-tabs").is_none());
    assert!(tabs(&mut o).is_empty());
}

#[gpui::test]
fn a_channel_opens_on_its_chat_with_a_tab_for_each_panel(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores", "Thursday"]);
    let chosen = |at: usize| {
        let names = ["Chat", "Scores", "Thursday"];
        let tab = |(i, name): (usize, &str)| (name.to_owned(), i == at);
        names.into_iter().enumerate().map(tab).collect::<Vec<_>>()
    };
    assert_eq!(tabs(&mut o), chosen(0));
    open_nth(&mut o, 1);
    assert_eq!(tabs(&mut o), chosen(2));
    let height = o.cx.debug_bounds("panel-tabs").expect("tabs").size.height;
    assert_eq!(height, px(36.0));
    // Choosing the channel, the one you're in too, goes to its chat.
    o.shell(|s, _, cx| s.select_channel(channel, cx));
    assert_eq!(tabs(&mut o), chosen(0));
    open_nth(&mut o, 0);
    o.shell(|s, _, cx| {
        let plans = s.workspaces[0].channels[1].id;
        s.select_channel(plans, cx);
        assert!(
            s.panels.held.is_empty() && s.panels.open.is_none(),
            "let go"
        );
        s.select_channel(channel, cx);
    });
    assert_eq!(tabs(&mut o), chosen(0));
}

#[gpui::test]
fn each_thing_there_is_to_say_when_there_is_no_page(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    assert!(!says(&mut o, "Loading"), "not in the first moment");
    o.cx.executor().advance_clock(super::SOON);
    o.cx.run_until_parked();
    assert!(says(&mut o, "Loading"));

    answers(
        &mut o,
        Err(yapp_client_core::ClientError::Network("no".into())),
    );
    assert!(says(&mut o, "Can't reach the server"));
    assert!(says(&mut o, "Try again"));

    answers(&mut o, Ok(PanelAnswer::Nothing { rev: 2 }));
    assert!(says(&mut o, "Game night hasn't put anything here yet."));
    assert!(!says(&mut o, "Is its program running?"));
    o.shell(|s, _, cx| {
        let mut mine = s.panels_here()[0].clone();
        mine.added_by = Some(s.client.user_id());
        s.panels_listed(channel, vec![mine], cx);
    });
    assert!(says(&mut o, "Is its program running?"), "who added it");

    answers(&mut o, Ok(page(3, vec![])));
    assert!(says(&mut o, "Nothing here right now."));
    answers(&mut o, Ok(PanelAnswer::Unknown));
    assert!(says(&mut o, "This part needs a newer YAPP"));
}

/// Someone who may take it out sees its tab, but not what it showed.
#[gpui::test]
fn a_stopped_panel_and_anothers_trial_say_why_there_is_no_page(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    let key = open_nth(&mut o, 0);
    for (state, why, says_so) in [
        (PanelState::Shown, Some(PanelGone::Stopped), "was stopped"),
        (
            PanelState::Shown,
            Some(PanelGone::BotLeft),
            "can't see this channel",
        ),
        (PanelState::Trying, None, "Someone who left was trying it"),
    ] {
        o.shell(|s, _, cx| {
            let mut other = s.panels.lists[&channel][0].clone();
            (other.state, other.why) = (state, why);
            s.panels_listed(channel, vec![other], cx);
            // One that stopped while it's open goes back to the chat; it can be opened again.
            s.show_panel(key.clone(), cx);
        });
        assert!(says(&mut o, says_so), "{says_so}");
    }
}

#[gpui::test]
fn a_page_shows_whose_it_is_and_every_part(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    let rows = WidgetNode::Rows {
        rows: vec![PanelRow {
            title: Some("The mill".into()),
            tone: Some(RowTone::Bad),
            value: Some("Down".into()),
            ..PanelRow::new("mill")
        }],
    };
    let content = vec![text("Hello"), newer(), newer(), rows, newer(), button("a")];
    answers(&mut o, Ok(page(2, content)));
    let all = said(&mut o);
    for part in [
        "Scores, from Game night, a bot",
        "Game night (bot), about this app",
        "Hello.",
        "The mill, Down, bad",
        "Press a",
    ] {
        assert!(all.iter().any(|l| l == part), "{part}: {all:?}");
    }
    let newer = all.iter().filter(|l| l.contains("needs a newer YAPP"));
    assert_eq!(newer.count(), 2, "once for each run of them");
    // Nothing of the chat is on screen, its message box neither.
    assert!(!all.iter().any(|l| l == "Messages"), "{all:?}");
    assert!(!writing(&mut o));
}

#[gpui::test]
fn an_old_page_stays_and_says_what_it_is(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    answers(
        &mut o,
        Ok(page(2, vec![text("Ada leads"), button("again")])),
    );

    answers(
        &mut o,
        Err(yapp_client_core::ClientError::Network("no".into())),
    );
    assert!(says(&mut o, "Couldn't load it again"));
    assert!(says(&mut o, "Ada leads"));

    let quiet = PanelAnswer::Unchanged {
        rev: 2,
        sent_at: OffsetDateTime::now_utc(),
        quiet_since: Some(OffsetDateTime::now_utc()),
        made: Default::default(),
    };
    answers(&mut o, Ok(quiet));
    assert!(says(&mut o, "This is what was true then."));
    assert!(says(&mut o, "Ada leads"));
    assert!(
        said(&mut o).iter().any(|l| l == "Press again"),
        "it may still work"
    );

    o.shell(|s, _, cx| {
        s.connection = yapp_client_core::ConnectionState::Offline {
            retry_in_ms: 60_000,
        };
        cx.notify();
    });
    assert!(says(&mut o, "You're offline"));
    assert!(says(&mut o, "Ada leads"));
    let tree = a11y_tree::tree(o.cx);
    let button = tree.labelled("Press again, not while you're offline");
    assert!(button.disabled);
}

/// The frames of `panels.v1`, made up.
#[gpui::test]
fn one_that_goes_while_you_look_opens_the_chat_and_says_why(cx: &mut TestAppContext) {
    for (why, line) in [
        (PanelGone::Removed, "Scores was removed"),
        (PanelGone::Stopped, "Game night was stopped"),
        (
            PanelGone::BotLeft,
            "Game night can't see this channel any more",
        ),
        (PanelGone::Unknown, "Scores isn't here any more"),
    ] {
        let (mut o, channel_id) = games(cx, &["Scores", "Thursday"]);
        let key = open_nth(&mut o, 0);
        let went = |panel_id: &str| PanelWent {
            installation_id: key.installation,
            panel_id: panel_id.into(),
            why,
        };
        let another = vec![went("thursday")];
        let changed = |went| Some(ClientEvent::PanelsChanged { channel_id, went });
        o.shell(|s, _, cx| s.on_event(changed(another), cx));
        assert!(o.shell(|s, _, _| s.open_panel().is_some()), "another went");
        o.shell(|s, _, cx| s.on_event(changed(vec![went("scores")]), cx));
        assert!(o.shell(|s, _, _| s.open_panel().is_none()));
        assert!(said(&mut o).iter().any(|l| l == line), "{line}");
        // The keys still go somewhere: ⌘K works.
        o.cx.simulate_keystrokes("cmd-k");
        assert!(o.shell(|s, _, _| s.window_covered()));
    }
}

#[gpui::test]
fn one_that_isnt_on_the_list_any_more_is_gone_too(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    o.shell(|s, _, cx| s.panels_listed(channel, vec![], cx));
    assert!(says(&mut o, "Scores isn't here any more"));
    assert!(tabs(&mut o).is_empty());
}

#[gpui::test]
fn a_told_page_is_asked_for_after_a_moment_and_only_in_sight(cx: &mut TestAppContext) {
    let (mut o, channel_id) = games(cx, &["Scores"]);
    let panel = open_nth(&mut o, 0);
    answers(&mut o, Ok(page(7, vec![text("Ada leads")])));
    // Asks are counted, and go nowhere.
    o.shell(|s, _, _| s.client.pretend_online());
    let told = |o: &mut Opened<'_>, rev| {
        let panel = panel.clone();
        let before = o.shell(|s, _, _| s.panels.asked);
        o.shell(|s, _, cx| {
            let changed = ClientEvent::PanelChanged {
                channel_id,
                panel,
                rev,
            };
            s.on_event(Some(changed), cx);
            assert_eq!(s.panels.asked, before, "not in the same instant");
            s.panels.open.as_mut().expect("open").asking = None;
        });
        o.cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        o.shell(|s, _, _| s.panels.asked - before)
    };
    assert_eq!(told(&mut o, 7), 0, "it's here already");
    assert_eq!(told(&mut o, 3), 1, "another, whichever is larger");
    o.shell(|s, _, cx| {
        s.window_active = false;
        cx.notify();
    });
    assert_eq!(told(&mut o, 9), 0, "nobody looks");
    let before = o.shell(|s, _, _| s.panels.asked);
    o.shell(|s, _, cx| {
        s.window_active = true;
        cx.notify();
    });
    assert_eq!(
        o.shell(|s, _, _| s.panels.asked),
        before + 1,
        "back in sight"
    );
}

#[gpui::test]
fn an_open_page_is_asked_for_every_minute(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(7, vec![text("Ada leads")])));
    o.shell(|s, _, _| s.client.pretend_online());
    o.cx.executor().advance_clock(super::SOON);
    let mut in_a_minute = |active: bool| {
        let before = o.shell(|s, _, cx| {
            s.window_active = active;
            cx.notify();
            s.panels.asked
        });
        o.shell(|s, _, _| s.panels.open.as_mut().expect("open").asking = None);
        o.cx.executor().advance_clock(super::ASK_EVERY);
        o.shell(|s, _, _| {
            s.panels.open.as_mut().expect("open").asking = None;
            s.panels.asked - before
        })
    };
    assert_eq!(in_a_minute(true), 1);
    assert_eq!(in_a_minute(false), 0, "not in the background");
}

/// Only you, or the panel itself going, puts it away: not what comes late or again.
#[gpui::test]
fn nothing_that_arrives_late_closes_it(cx: &mut TestAppContext) {
    use yapp_client_core::ConnectionState::{Connecting, Online};
    let (mut o, channel_id) = games(cx, &["Scores"]);
    let key = open_nth(&mut o, 0);
    answers(&mut o, Ok(page(7, vec![text("Ada leads")])));
    let first = message(channel_id, 1, &person("Ann"), "Who's in?");
    let kept = o.cache.apply_messages(vec![first]);
    o.rt.block_on(kept).expect("kept");
    let went = Vec::new();
    let late = [
        (
            "messages",
            Some(ClientEvent::MessagesChanged { channel_id }),
        ),
        ("the channels", Some(ClientEvent::ChannelsChanged)),
        (
            "a lost connection",
            Some(ClientEvent::Connection(Connecting)),
        ),
        ("its return", Some(ClientEvent::Connection(Online))),
        ("a new session", Some(ClientEvent::Renewed)),
        (
            "the list",
            Some(ClientEvent::PanelsChanged { channel_id, went }),
        ),
        ("missed events", None),
    ];
    for (what, event) in late {
        o.shell(|s, _, cx| s.on_event(event, cx));
        o.run_jobs();
        o.shell(|s, _, cx| s.panels_listed(channel_id, s.panels_here().to_vec(), cx));
        assert_eq!(
            o.shell(|s, _, _| s.open_panel().map(PanelKey::from))
                .as_ref(),
            Some(&key),
            "{what}"
        );
        let on_page = o.shell(|s, window, _| s.panels.page.is_focused(window));
        assert!(on_page, "{what} took the keys");
    }
}

#[gpui::test]
fn messages_stay_unread_under_a_panel(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    let unread = |o: &mut Opened<'_>| o.shell(|s, _, _| s.unread_of(channel));
    let arrives = |o: &mut Opened<'_>, n: i64| {
        let said = message(channel, n, &person("Ann"), "Who's in?");
        assert_eq!(said.seq, Some(seq(n)));
        let kept = o.cache.apply_messages(vec![said]);
        o.rt.block_on(kept).expect("kept");
        o.shell(|s, _, cx| {
            let came = ClientEvent::MessagesChanged {
                channel_id: channel,
            };
            s.on_event(Some(came), cx);
        });
        o.run_jobs();
    };
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(7, vec![text("Ada leads")])));
    arrives(&mut o, 1);
    arrives(&mut o, 2);
    assert_eq!(unread(&mut o), 2);
    assert_eq!(tabs(&mut o)[0].0, "Chat, 2 unread");
    // A notification says so too: the channel isn't what's on screen.
    assert_eq!(o.shell(|s, _, _| s.notice_situation().open), None);
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    o.run_jobs();
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::ChannelsChanged), cx));
    assert_eq!(unread(&mut o), 0, "read once they're on screen");
    assert_eq!(tabs(&mut o)[0].0, "Chat");
}

#[gpui::test]
fn all_of_it_by_keyboard(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores", "Thursday"]);
    let at = |o: &mut Opened<'_>| tabs(o).iter().position(|(_, chosen)| *chosen);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    // From the message box, round and back into it.
    o.cx.simulate_keystrokes("ctrl-pagedown");
    assert_eq!(at(&mut o), Some(1));
    assert_eq!(
        focused(&mut o).as_deref(),
        Some("Scores, from Game night, a bot")
    );
    o.cx.simulate_keystrokes("ctrl-pageup");
    assert_eq!(at(&mut o), Some(0));
    assert!(writing(&mut o));
    o.cx.simulate_keystrokes("ctrl-pageup");
    assert_eq!(at(&mut o), Some(2));
    o.cx.simulate_keystrokes("escape");
    assert_eq!(at(&mut o), Some(0));
    assert!(writing(&mut o));

    // On the tabs, which are one stop, the arrows choose and the keys stay.
    o.tab_to("Chat and panels");
    o.cx.simulate_keystrokes("right");
    assert_eq!(at(&mut o), Some(1));
    o.cx.simulate_keystrokes("end");
    assert_eq!(at(&mut o), Some(2));
    o.cx.simulate_keystrokes("home");
    assert_eq!(at(&mut o), Some(0));

    // On to the bot, ⋯, the page, and what's on it.
    o.cx.simulate_keystrokes("right");
    answers(&mut o, Ok(page(2, vec![text("Hello"), button("a")])));
    for stop in [
        "Game night (bot), about this app",
        "More",
        "Scores, from Game night, a bot",
        "Press a",
    ] {
        o.cx.simulate_keystrokes("tab");
        assert_eq!(focused(&mut o).as_deref(), Some(stop));
    }
    // ⋯ and back out of it.
    o.cx.simulate_keystrokes("shift-tab shift-tab");
    o.press("enter");
    assert!(says(&mut o, "Copy as text"));
    o.cx.simulate_keystrokes("escape");
    assert!(!says(&mut o, "Copy as text"));
    assert_eq!(focused(&mut o).as_deref(), Some("More"));
    assert_eq!(at(&mut o), Some(1), "still on the panel");
}

#[gpui::test]
fn a_new_page_leaves_the_keys_and_the_place(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    resize(&mut o, NARROW);
    open_nth(&mut o, 0);
    let long = |rev, first: &str| {
        let mut content = vec![text(first)];
        content.extend((0..40).map(|n| text(&format!("Line {n}"))));
        content.push(button("a"));
        page(rev, content)
    };
    answers(&mut o, Ok(long(2, "Ada leads")));
    let offset = |o: &mut Opened<'_>| {
        o.shell(|s, _, _| s.panels.open.as_ref().expect("open").scroll.offset().y)
    };
    o.cx.simulate_keystrokes("pagedown");
    let down = offset(&mut o);
    assert!(down < px(0.0));
    let mut longer = long(3, "Bo leads");
    if let PanelAnswer::Page { content, .. } = &mut longer {
        content.insert(0, text("New"));
        content.push(button("b"));
    }
    answers(&mut o, Ok(longer));
    assert_eq!(offset(&mut o), down, "it stays where you read");
    // A button comes into view with the keys, and keeps both.
    o.tab_to("Press a");
    assert!(offset(&mut o) < down);
    answers(&mut o, Ok(long(4, "Cy leads")));
    assert_eq!(focused(&mut o).as_deref(), Some("Press a"));
    let content = o.cx.debug_bounds("panel-content").expect("a page");
    assert!(content.bottom() <= px(NARROW.1) + px(1.0), "{content:?}");
    o.shell(|s, window, cx| window.focus(&s.panels.page, cx));
    o.cx.simulate_keystrokes("end");
    assert!(offset(&mut o) < down);
    o.cx.simulate_keystrokes("home");
    assert_eq!(offset(&mut o), px(0.0));
}

#[gpui::test]
fn it_fits_a_narrow_window_and_a_wide_one_light_and_dark(cx: &mut TestAppContext) {
    let names = [
        "Scores",
        "A very long name that goes on and on",
        "C",
        "D",
        "E",
    ];
    let (mut o, _) = games(cx, &names);
    let row = |n: u32| PanelRow {
        lead: Some(n.to_string()),
        title: Some("a name with no end ".repeat(4)),
        note: Some("and a note that goes on as long".repeat(3)),
        value: Some("3.6 of 4 GB and more".into()),
        bar: Some(90),
        button: Some(RowButton::new("in", "I'm in")),
        ..PanelRow::new(n.to_string())
    };
    for at in [NARROW, (900.0, 600.0), WIDE] {
        for dark in [false, true] {
            resize(&mut o, at);
            o.shell(|s, _, cx| {
                s.theme = Theme::load(dark);
                cx.notify();
            });
            open_nth(&mut o, 4);
            let rows = WidgetNode::Rows {
                rows: (0..5).map(row).collect(),
            };
            answers(&mut o, Ok(page(2, vec![text("Hello"), rows])));
            let window = o.cx.update(|window, _| window.viewport_size());
            let content = o.cx.debug_bounds("panel-content").expect("a page");
            assert!(content.right() <= window.width, "{at:?}");
            assert!(content.size.width <= px(720.0), "{at:?}");
            assert!(content.size.width > px(200.0), "{at:?}");
            // The last tab was scrolled into view.
            let tab = o.cx.debug_bounds("panel-tab-5").expect("a tab");
            assert!(tab.right() <= window.width, "{at:?}: {tab:?}");
            o.shell(|s, _, cx| s.leave_panel(cx));
        }
    }
}

#[gpui::test]
fn tabs_that_fit_dont_scroll_and_of_many_the_open_one_is_in_sight(cx: &mut TestAppContext) {
    let names: Vec<String> = (0..14).map(|n| format!("Scores of week {n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (mut o, _) = games(cx, &names[..2]);
    resize(&mut o, WIDE);
    let most = o.shell(|s, _, _| s.panels.tabs_scroll.max_offset().x);
    assert_eq!(most, px(0.0));
    let (mut o, _) = games(cx, &names);
    resize(&mut o, (900.0, 600.0));
    for n in [13, 3, 9] {
        open_nth(&mut o, n);
        o.cx.run_until_parked();
        let row = o.cx.debug_bounds("panel-tabs").expect("the row");
        let name: &'static str = format!("panel-tab-{}", n + 1).leak();
        let tab = o.cx.debug_bounds(name).expect("a tab");
        let whole = row.left() <= tab.left() && tab.right() <= row.right();
        assert!(whole, "{n}: {tab:?} in {row:?}");
    }
}

#[gpui::test]
fn the_search_finds_the_open_channels_panels(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    o.cx.simulate_keystrokes("cmd-k");
    o.cx.simulate_input("scor");
    assert!(says(&mut o, "Scores, #games"), "{:?}", said(&mut o));
    o.cx.simulate_keystrokes("enter");
    assert_eq!(tabs(&mut o)[1], ("Scores".to_owned(), true));
    assert_eq!(
        focused(&mut o).as_deref(),
        Some("Scores, from Game night, a bot")
    );
}

#[gpui::test]
fn a_page_is_copied_as_text(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    let key = open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![text("Ada leads"), text("by 3")])));
    o.shell(|s, _, cx| s.copy_panel(&key, cx));
    let copied =
        o.cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
    assert_eq!(copied.as_deref(), Some("Ada leads\nby 3"));
}

/// A press waits for its bot on its own row, not on every row's.
#[gpui::test]
fn a_rows_button_is_its_own_and_says_when_its_on_for_you(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Thursday"]);
    open_nth(&mut o, 0);
    let me = o.shell(|s, _, _| s.client.user_id());
    let row = |id: &str, on: Vec<UserId>| PanelRow {
        title: Some(format!("Lift {id}")),
        button: Some(RowButton {
            on,
            ..RowButton::new("in", "I'm in")
        }),
        ..PanelRow::new(id)
    };
    let rows = vec![row("a", vec![me]), row("b", vec![UserId::new()])];
    answers(&mut o, Ok(page(2, vec![WidgetNode::Rows { rows }])));
    let tree = a11y_tree::tree(o.cx);
    let buttons = tree.with_role("Button");
    let mine: Vec<_> = (buttons.iter())
        .filter(|b| b.label.as_deref().is_some_and(|l| l.starts_with("I'm in")))
        .map(|b| (b.label.as_deref(), b.toggled.as_deref()))
        .collect();
    let wanted = [
        (Some("I'm in, Lift a"), Some("True")),
        (Some("I'm in, Lift b"), None),
    ];
    assert_eq!(mine, wanted);
}

fn press(at: WidgetButton) -> BotPress {
    BotPress {
        at,
        bot: "Game night".into(),
        said: "Press a".into(),
    }
}

/// The button `a` of the open panel.
fn the_button(s: &Shell) -> WidgetButton {
    let key = s.panels.open.as_ref().expect("a panel").key.clone();
    WidgetButton {
        channel: s.channel.expect("a channel"),
        installation: key.installation,
        widget: key.panel,
        custom_id: "a".into(),
        row: None,
    }
}

/// "Press a" on the open panel is pressed, and maybe answered with words only for you.
fn pressed(o: &mut Opened<'_>, answer: Option<&str>) -> ChannelId {
    let answer = answer.map(str::to_owned);
    o.shell(|s, _, cx| {
        let button = the_button(s);
        let channel = button.channel;
        let answer = answer.map(|body| message(channel, 1, &person("Game night"), &body));
        s.client.pretend_pressed(button, "Game night", answer);
        cx.notify();
        channel
    })
}

#[gpui::test]
fn an_answer_only_for_you_is_on_the_panel_or_follows_you_to_the_chat(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores", "Thursday"]);
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    pressed(&mut o, None);
    assert!(says(&mut o, "Press a, waiting for Game night"));
    pressed(&mut o, Some("First to 11."));
    let tree = a11y_tree::tree(o.cx);
    let card = tree.nodes.iter().find(|n| {
        let label = n.label.as_deref().unwrap_or_default();
        label.contains("only you can see this") && label.contains("First to 11.")
    });
    assert_eq!(
        card.map(|n| n.role.as_str()),
        Some("Status"),
        "said by itself"
    );
    assert_eq!(
        focused(&mut o).as_deref(),
        Some("Scores, from Game night, a bot")
    );

    open_nth(&mut o, 1);
    assert!(!says(&mut o, "First to 11."), "not on another panel");
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    assert!(says(&mut o, "First to 11."), "above the message box");
    open_nth(&mut o, 0);
    o.tab_to("Dismiss");
    o.press("enter");
    assert!(!says(&mut o, "First to 11."));
}

#[gpui::test]
fn a_press_on_what_changed_says_so_and_fetches_it(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    o.shell(|s, _, cx| {
        s.client.pretend_online();
        let before = s.panels.asked;
        s.press_refused(&yapp_client_core::ClientError::NotFound, cx);
        assert_eq!(s.panels.asked, before + 1);
    });
    assert!(says(&mut o, "That just changed"));
    o.shell(|s, _, cx| {
        let e = yapp_client_core::ClientError::Network("no".into());
        s.press_refused(&e, cx)
    });
    assert!(says(&mut o, "Not sent to the app. Can't reach the server"));
}

#[gpui::test]
fn the_page_follows_your_own_press_at_once(cx: &mut TestAppContext) {
    let (mut o, channel_id) = games(cx, &["Scores"]);
    let panel = open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    o.shell(|s, _, _| s.client.pretend_online());
    o.shell(|s, _, cx| {
        let button = WidgetButton {
            channel: channel_id,
            installation: panel.installation,
            widget: panel.panel.clone(),
            custom_id: "a".into(),
            row: None,
        };
        s.press_bot_button(press(button), cx);
        let before = s.panels.asked;
        let changed = ClientEvent::PanelChanged {
            channel_id,
            panel,
            rev: 3,
        };
        s.on_event(Some(changed), cx);
        assert_eq!(s.panels.asked, before + 1, "without the wait of the others");
        s.panels.open.as_mut().expect("open").asking = None;
        let answered = || Some(ClientEvent::InteractionsChanged { channel_id });
        s.on_event(answered(), cx);
        assert_eq!(s.panels.asked, before + 2, "and once it's answered");
        s.panels.open.as_mut().expect("open").asking = None;
        s.on_event(answered(), cx);
        assert_eq!(s.panels.asked, before + 2, "once");
    });
}

#[gpui::test]
fn an_answer_in_the_chat_takes_you_there_unless_you_left(cx: &mut TestAppContext) {
    let (mut o, channel_id) = games(cx, &["Scores", "Thursday"]);
    let panel = open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    let said = message(channel_id, 1, &person("Game night"), "Who's in?");
    let there = ClientEvent::TakeThere {
        channel_id,
        panel: panel.clone(),
        message: said.id,
    };
    let taken = |o: &mut Opened<'_>| {
        let event = Some(there.clone());
        o.shell(|s, _, cx| s.on_event(event, cx));
        o.cx.run_until_parked();
    };
    // The message may come after the answer.
    taken(&mut o);
    assert_eq!(tabs(&mut o)[1], ("Scores".to_owned(), true), "not here yet");
    let kept = o.cache.apply_messages(vec![said]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, _, cx| s.on_event(Some(ClientEvent::MessagesChanged { channel_id }), cx));
    o.run_jobs();
    assert_eq!(tabs(&mut o)[0], ("Chat".to_owned(), true));
    assert!(writing(&mut o));
    assert!(o.shell(|s, _, _| s.found_row().is_some()), "it's marked");

    open_nth(&mut o, 1);
    taken(&mut o);
    assert_eq!(tabs(&mut o)[2], ("Thursday".to_owned(), true), "you left");
}

/// A message of #games that's here, and the answer to "Press a" that takes you to it.
fn kept_there(o: &mut Opened<'_>, channel_id: ChannelId, panel: &PanelKey) -> ClientEvent {
    let said = message(channel_id, 1, &person("Game night"), "Who's in?");
    let there = ClientEvent::TakeThere {
        channel_id,
        panel: panel.clone(),
        message: said.id,
    };
    let kept = o.cache.apply_messages(vec![said]);
    o.rt.block_on(kept).expect("kept");
    there
}

#[gpui::test]
fn an_answer_in_the_chat_leaves_you_where_you_write(cx: &mut TestAppContext) {
    let (mut o, channel_id) = games(cx, &["Scores"]);
    let panel = open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    let there = kept_there(&mut o, channel_id, &panel);
    let taken = |o: &mut Opened<'_>| {
        let event = Some(there.clone());
        o.shell(|s, _, cx| s.on_event(event, cx));
        o.cx.run_until_parked();
        tabs(o)[0].1
    };
    o.shell(|s, window, cx| s.write_status(window, cx));
    assert!(!taken(&mut o), "your status is being written");
    o.shell(|s, window, cx| s.close_profile_card(window, cx));

    o.tab_to("Chat and panels");
    assert!(!taken(&mut o), "the keys are elsewhere");

    o.tab_to("Press a");
    assert!(taken(&mut o), "still where you pressed");
    assert!(writing(&mut o));
}

#[gpui::test]
fn what_opens_over_a_panel_gives_its_page_the_keys_back(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    let page_has_them = |o: &mut Opened<'_>| {
        o.cx.run_until_parked();
        o.shell(|s, window, _| s.panels.page.is_focused(window))
    };
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![text("Ada leads")])));
    o.cx.simulate_keystrokes("cmd-k");
    assert!(!page_has_them(&mut o));
    o.cx.simulate_keystrokes("escape");
    assert!(page_has_them(&mut o));
    o.shell(|s, window, cx| {
        // Nothing had them that they could go back to.
        window.blur(cx);
        s.write_status(window, cx);
        s.close_profile_card(window, cx);
    });
    assert!(page_has_them(&mut o), "a card");
}

/// Your message is deleted under a panel, while you were editing it: what you had written is
/// in the message box when you're back in the chat, and no Enter sends it.
#[gpui::test]
fn no_enter_sends_what_came_under_a_panel(cx: &mut TestAppContext) {
    let (mut o, games) = games(cx, &["Scores"]);
    let you = UserDto {
        id: o.shell(|s, _, _| s.client.user_id()),
        ..person("You")
    };
    let said = message(games, 1, &you, "First");
    let keeps = |o: &mut Opened<'_>, message| {
        let kept = o.cache.apply_messages(vec![message]);
        o.rt.block_on(kept).expect("kept");
        let came = ClientEvent::MessagesChanged { channel_id: games };
        o.shell(|s, _, cx| {
            s.refresh_list();
            s.on_event(Some(came), cx);
        });
        o.cx.run_until_parked();
    };
    let box_has = |o: &mut Opened<'_>| {
        o.shell(|s, window, cx| {
            let input = s.composer.input.read(cx);
            let keys = input.focus_handle(cx).is_focused(window);
            (input.text().to_owned(), keys)
        })
    };
    keeps(&mut o, said.clone());
    o.shell(|s, window, cx| {
        let row = s.client.message(said.id).expect("read").expect("kept");
        s.start_edit(ComposeTarget::Channel, &row, window, cx);
        let input = s.editing.as_ref().expect("editing").input.clone();
        input.update(cx, |input, cx| input.set_text("Firstly", cx));
    });
    open_nth(&mut o, 0);
    o.cx.run_until_parked();
    keeps(
        &mut o,
        yapp_protocol::http::MessageDto {
            deleted: true,
            body: String::new(),
            rev: 1,
            ..said
        },
    );
    assert!(o.shell(|s, _, _| s.open_panel().is_some() && s.editing.is_none()));
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    o.cx.simulate_keystrokes("enter");
    assert_eq!(box_has(&mut o), ("Firstly".to_owned(), false));
    // You go there yourself.
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    o.cx.run_until_parked();
    assert_eq!(box_has(&mut o), ("Firstly".to_owned(), true));
}

/// ⇧⌘J's list is drawn over the message box, which isn't there under a panel.
#[gpui::test]
fn the_actions_neither_open_nor_stay_open_under_a_panel(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    let actions = |o: &mut Opened<'_>| o.shell(|s, _, _| s.actions.is_some());
    let page_has_them =
        |o: &mut Opened<'_>| o.shell(|s, window, _| s.panels.page.is_focused(window));
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![text("Ada leads")])));
    o.cx.simulate_keystrokes("cmd-shift-j");
    assert!(!actions(&mut o));
    assert!(page_has_them(&mut o));
    assert_eq!(tabs(&mut o)[1], ("Scores".to_owned(), true));
    // It's open over the chat when you go to the panel.
    o.cx.simulate_keystrokes("ctrl-pageup cmd-shift-j");
    assert!(actions(&mut o));
    o.cx.simulate_keystrokes("ctrl-pagedown");
    o.cx.run_until_parked();
    assert_eq!(tabs(&mut o)[1], ("Scores".to_owned(), true));
    assert!(!actions(&mut o) && page_has_them(&mut o));
}

/// A pin, a file or a link in Details, a search's find: all go to their message this way.
#[gpui::test]
fn going_to_a_message_puts_the_panel_away(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    let panel = open_nth(&mut o, 0);
    kept_there(&mut o, channel, &panel);
    o.shell(|s, window, cx| {
        s.refresh_list();
        s.show_target(channel, Target::Local(1), window, cx);
    });
    assert_eq!(tabs(&mut o)[0], ("Chat".to_owned(), true));
    assert!(o.shell(|s, _, _| s.found_row().is_some()), "it's marked");
}

/// The message box is under the panel, with an answer to Ann: no key puts a file into it or
/// has the answer go elsewhere.
#[gpui::test]
fn the_keys_of_the_message_box_do_nothing_under_a_panel(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    let kept = o
        .cache
        .apply_messages(vec![message(channel, 1, &person("Ann"), "Again?")]);
    o.rt.block_on(kept).expect("kept");
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        s.refresh_list();
        let said = s.list.as_mut().and_then(|l| l.row(0)).expect("said");
        s.start_reply(ComposeTarget::Channel, &said, window, cx);
    });
    let elsewhere = |o: &mut Opened<'_>| {
        o.shell(|s, _, _| {
            let answer = s.composer.replying_to().expect("answering");
            answer.thread_root().is_some()
        })
    };
    open_nth(&mut o, 0);
    let had = o.cx.update(|window, cx| window.focused(cx));
    for key in ["cmd-shift-t", "cmd-u", "cmd-shift-g", "cmd-shift-r"] {
        o.press(key);
        o.cx.run_until_parked();
        assert!(!o.cx.did_prompt_for_paths(), "{key}: files");
        assert!(!elsewhere(&mut o), "{key}: the answer");
        let nothing = |s: &mut Shell| s.thread.is_none() && !s.has_modal() && !s.is_recording();
        assert!(o.shell(|s, _, _| nothing(s)), "{key}");
        assert_eq!(tabs(&mut o)[1], ("Scores".to_owned(), true), "{key}");
        let has = o.cx.update(|window, cx| window.focused(cx));
        assert_eq!(had, has, "{key}: the keys stay");
    }
    o.shell(|s, window, cx| s.go_to_chat(window, cx));
    o.press("cmd-shift-t");
    assert!(elsewhere(&mut o), "in sight it does");
    o.press("cmd-u");
    assert!(o.cx.did_prompt_for_paths(), "in sight it does");
}

/// Its message box is out of sight, so what would show above it shows on the panel.
#[gpui::test]
fn an_answer_to_a_command_or_a_widget_shows_on_the_open_panel(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    let says_so = |body: &str| message(channel, 1, &person("Game night"), body);
    let to_a_command = says_so("Rolled a 6.");
    o.shell(|s, _, cx| {
        s.client.pretend_answered(to_a_command);
        cx.notify();
    });
    assert!(says(&mut o, "Rolled a 6."));
    let to_a_widget = says_so("You're in.");
    o.shell(|s, _, cx| {
        let button = WidgetButton {
            channel,
            installation: InstallationId::new(),
            widget: "beside".into(),
            custom_id: "in".into(),
            row: None,
        };
        s.client
            .pretend_pressed(button, "Game night", Some(to_a_widget));
        cx.notify();
    });
    assert!(says(&mut o, "You're in."));
    assert!(!says(&mut o, "Rolled a 6."), "one at a time, the newest");
    o.tab_to("Dismiss");
    o.press("enter");
    assert!(says(&mut o, "Rolled a 6."), "then the one before");
}

#[gpui::test]
fn a_bot_that_needs_longer_says_so_on_the_panel_until_it_answers(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    pressed(&mut o, None);
    assert!(!says(&mut o, "is working on it"));
    let line = "Game night is working on it…";
    o.shell(|s, _, cx| {
        let button = the_button(s);
        s.client.pretend_at_work(button, "Game night");
        cx.notify();
    });
    let tree = a11y_tree::tree(o.cx);
    let said = tree
        .nodes
        .iter()
        .filter(|n| n.label.as_deref() == Some(line));
    let roles: Vec<_> = said.map(|n| n.role.as_str()).collect();
    assert_eq!(roles, ["Status"], "said once, by itself");
    pressed(&mut o, Some("First to 11."));
    assert!(!says(&mut o, line));
    assert!(says(&mut o, "First to 11."));
}

/// It isn't said when the time is over, only once the server has said so.
#[gpui::test]
fn that_a_bot_didnt_answer_shows_once_its_known(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    let channel_id = pressed(&mut o, None);
    assert!(says(&mut o, "waiting for Game night"));
    o.shell(|s, _, cx| {
        let button = the_button(s);
        s.client.pretend_not_answered(button, "Game night");
        s.interactions_redraw = None;
        s.on_event(Some(ClientEvent::InteractionsChanged { channel_id }), cx);
        assert!(s.interactions_redraw.is_some(), "it goes by itself");
    });
    assert!(says(&mut o, "Game night didn't answer"));
}

/// While you try a panel out, an answer meant for everyone comes only to you.
#[gpui::test]
fn a_trials_answer_for_everyone_stays_on_the_panel(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    o.shell(|s, _, cx| {
        let mut mine = s.panels_here()[0].clone();
        (mine.state, mine.added_by) = (PanelState::Trying, Some(s.client.user_id()));
        s.panels_listed(channel, vec![mine], cx);
    });
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    pressed(&mut o, Some("Ada won the evening!"));
    assert!(says(&mut o, "Ada won the evening!"));
    assert_eq!(
        tabs(&mut o)[1],
        ("Scores. Only you see it".to_owned(), true)
    );
}

/// What we say of a page is ours: it's over the page, not in it, where a bot could write the
/// same.
#[gpui::test]
fn our_note_is_outside_the_page(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    resize(&mut o, NARROW);
    open_nth(&mut o, 0);
    let long = (0..40).map(|n| text(&format!("Line {n}"))).collect();
    answers(&mut o, Ok(page(2, long)));
    answers(
        &mut o,
        Err(yapp_client_core::ClientError::Network("no".into())),
    );
    let note = o.cx.debug_bounds("panel-note").expect("a note");
    let page = o.cx.debug_bounds("panel-page").expect("a page");
    assert!(note.bottom() <= page.top(), "{note:?} {page:?}");
    o.cx.simulate_keystrokes("end");
    assert_eq!(o.cx.debug_bounds("panel-note"), Some(note));
}

#[gpui::test]
fn long_answers_leave_room_for_the_page(cx: &mut TestAppContext) {
    let (mut o, _) = games(cx, &["Scores"]);
    resize(&mut o, NARROW);
    open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![button("a")])));
    for _ in 0..3 {
        pressed(&mut o, Some(&"You owe 200 kr for the pizza. ".repeat(30)));
    }
    let page = o.cx.debug_bounds("panel-page").expect("a page");
    // The lowest window the app has, and the longest answer a card shows.
    assert!(page.size.height > px(70.0), "{page:?}");
}

#[gpui::test]
fn an_older_list_doesnt_win(cx: &mut TestAppContext) {
    let (mut o, channel) = games(cx, &["Scores"]);
    o.shell(|s, _, cx| {
        s.list_answered(channel, 2, vec![panel("Thursday")], cx);
        s.list_answered(channel, 1, vec![panel("Scores")], cx);
        assert_eq!(s.panels_here()[0].title, "Thursday");
        s.list_answered(channel, 3, vec![], cx);
        assert!(s.panels_here().is_empty());
    });
}

/// Everyone in the channel hears of it in the same instant.
#[gpui::test]
fn a_told_list_is_asked_for_after_a_moment_unless_you_did_it(cx: &mut TestAppContext) {
    let (mut o, channel_id) = games(cx, &["Scores"]);
    let panel = open_nth(&mut o, 0);
    // Within one update: the moment may be none at all, and is over by the next.
    let told = |o: &mut Opened<'_>, times: usize| {
        o.shell(|s, _, cx| {
            let before = s.panels.lists_asked;
            for _ in 0..times {
                let went = Vec::new();
                s.on_event(Some(ClientEvent::PanelsChanged { channel_id, went }), cx);
            }
            s.panels.lists_asked - before
        })
    };
    let before = o.shell(|s, _, _| s.panels.lists_asked);
    assert_eq!(told(&mut o, 2), 0);
    o.cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    o.cx.run_until_parked();
    assert_eq!(o.shell(|s, _, _| s.panels.lists_asked - before), 1, "once");

    o.shell(|s, _, cx| {
        let button = WidgetButton {
            channel: channel_id,
            installation: panel.installation,
            widget: panel.panel,
            custom_id: "a".into(),
            row: None,
        };
        s.press_bot_button(press(button), cx);
    });
    assert_eq!(told(&mut o, 1), 1, "at once after your own press");
}

/// Run alone with `YAPP_MEASURE_PANELS=1` and `--nocapture`.
#[gpui::test]
fn drawing_the_fullest_pages_is_measured(cx: &mut TestAppContext) {
    if std::env::var_os("YAPP_MEASURE_PANELS").is_none() {
        return;
    }
    let (mut o, _) = games(cx, &["Scores"]);
    resize(&mut o, WIDE);
    let words = "Ada leads the evening by three. ";
    // A page holds 24 KB in 150 blocks, and a row counts as one.
    let blocks = (0..150).map(|n| match n % 10 {
        0 => button(&n.to_string()),
        _ => text(&words.repeat(5)),
    });
    let rows = |lists: usize| {
        let row = |n: usize| PanelRow {
            lead: Some(n.to_string()),
            title: Some("Ada".into()),
            note: Some("in three games".into()),
            value: Some("14".into()),
            bar: Some(50),
            button: Some(RowButton::new("cheer", "Cheer")),
            ..PanelRow::new(n.to_string())
        };
        let list = |list: usize| WidgetNode::Rows {
            rows: (0..50).map(|n| row(list * 50 + n)).collect(),
        };
        (0..lists).map(list).collect::<Vec<_>>()
    };
    let pages = [
        ("nothing", vec![text("Hello")]),
        ("150 blocks", blocks.collect()),
        ("50 rows", rows(1)),
        ("150 rows", rows(3)),
        ("150 rows changing places", rows(3)),
    ];
    open_nth(&mut o, 0);
    for (rev, (name, content)) in (2u64..).zip(pages) {
        let bytes = serde_json::to_vec(&content).expect("json").len();
        answers(&mut o, Ok(page(rev, content)));
        let mut spent = Vec::new();
        let page = o.shell(|s, _, _| {
            let open = s.panels.open.as_ref()?;
            Some(s.panels.held.get(&open.key)?.page()?.clone())
        });
        for n in 0..120 {
            // A new order every tenth frame, which glides for the next nine.
            if name.ends_with("places") && n % 10 == 0 {
                let mut page = page.clone().expect("a page");
                page.rev += 1 + n;
                for node in &mut page.content {
                    if let WidgetNode::Rows { rows } = node {
                        rows.rotate_left(1 + n as usize % 7);
                    }
                }
                answers(&mut o, Ok(super::tests::page(page.rev, page.content)));
            }
            o.cx.executor()
                .advance_clock(std::time::Duration::from_millis(16));
            let start = std::time::Instant::now();
            o.shell(|_, _, cx| cx.notify());
            // The first rounds warm up: text laid out.
            if n >= 20 {
                spent.push(start.elapsed().as_secs_f64() * 1000.0);
            }
        }
        let s = crate::bench::summarize(&spent).expect("samples");
        println!(
            "{name}, {bytes} bytes: median {:.2} ms, p95 {:.2}",
            s.p50, s.p95
        );
    }
}
