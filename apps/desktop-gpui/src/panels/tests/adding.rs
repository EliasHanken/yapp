//! Adding a panel, showing it to everyone and taking it out, and who gets to.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{Entity, VisualTestContext};
use yapp_client_core::ClientError;
use yapp_domain::Power;
use yapp_protocol::apps::WorkspaceAppDto;
use yapp_protocol::panels::{AvailablePanelDto, AvailablePanelsResponse};

use super::*;
use crate::form::testing::{Asked, client_served, run_jobs_until};
use crate::palette::Command;
use crate::panels::adding::{AddPanel, AddPanelEvent, Offered, Place, WayIn};
use crate::remote::Remote;
use crate::shell::{ModalKind, Shell};

/// #games, which you may manage as a `role`, with these panels.
fn as_role<'a>(cx: &'a mut TestAppContext, role: Role, titles: &[&str]) -> (Opened<'a>, ChannelId) {
    let (mut o, channel) = games_as(cx, role, titles);
    o.shell(|s, _, cx| {
        s.left_at.details_open = true;
        cx.notify();
    });
    resize(&mut o, WIDE);
    (o, channel)
}

/// `title`, one of yours that nobody else sees yet.
fn try_out(o: &mut Opened<'_>, title: &str) -> PanelKey {
    o.shell(|s, window, cx| {
        let mut mine = panel(title);
        (mine.state, mine.added_by) = (PanelState::Trying, Some(s.client.user_id()));
        let key = PanelKey::from(&mine);
        let channel = s.channel.expect("a channel");
        s.panel_added(channel, mine, window, cx);
        key
    })
}

fn choice(title: &str, bot: &UserDto, bot_reads: bool) -> AvailablePanelDto {
    AvailablePanelDto {
        installation_id: InstallationId::new(),
        panel_id: title.to_lowercase(),
        title: title.to_owned(),
        bot: bot.clone(),
        bot_reads,
    }
}

fn a_bot(name: &str) -> UserDto {
    UserDto {
        bot: true,
        ..person(name)
    }
}

fn offered(panels: Vec<AvailablePanelDto>, left: u32) -> Offered {
    Offered {
        available: AvailablePanelsResponse { panels, left },
        apps: Vec::<WorkspaceAppDto>::new(),
    }
}

/// The open sheet hears what there is.
fn told(o: &mut Opened<'_>, what: Offered) {
    let sheet = sheet(o);
    (o.cx).update(|_, cx| sheet.update(cx, |sheet, cx| sheet.came(Remote::Loaded(what), cx)));
    o.cx.run_until_parked();
}

fn sheet(o: &mut Opened<'_>) -> Entity<AddPanel> {
    o.shell(|s, _, _| s.modal_view(ModalKind::AddPanel).expect("the sheet"))
}

impl Shell {
    /// The open sheet hears of two apps with a panel, of which one can't see the channel.
    pub(crate) fn pretend_addable(&mut self, cx: &mut gpui::Context<Shell>) {
        let sheet = self.modal_view::<AddPanel>(ModalKind::AddPanel);
        let panels = vec![
            choice("Plan", &a_bot("Days"), true),
            choice("Scores", &a_bot("Game night"), false),
        ];
        let all = Remote::Loaded(offered(panels, 5));
        sheet
            .expect("open")
            .update(cx, |sheet, cx| sheet.came(all, cx))
    }
}

fn asks_first(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| s.confirming.is_some())
}

/// Every way to it: the +, Details, the channel's menu and the search.
fn ways_in(o: &mut Opened<'_>, channel: ChannelId) -> [bool; 4] {
    let plus = o.cx.debug_bounds("panel-add").is_some();
    let details = o.cx.debug_bounds("details-add-panel").is_some();
    let (menu, search) = o.shell(|s, _, cx| {
        let facts = s
            .channel_summary(channel)
            .and_then(|ch| s.channel_facts(ch));
        let menu = facts.is_some_and(|facts| facts.panels);
        (menu, s.here(&[], cx).panels)
    });
    [plus, details, menu, search]
}

#[gpui::test]
fn who_manages_channels_finds_it_and_nobody_else_sees_a_sign(cx: &mut TestAppContext) {
    for role in [Role::Owner, Role::Admin] {
        let (mut o, channel) = as_role(cx, role, &["Scores"]);
        assert!(o.shell(|s, _, _| {
            let me = s.standing_in_workspace_of(channel);
            me.is_some_and(|me| me.may(Power::ManageChannels))
        }));
        assert_eq!(ways_in(&mut o, channel), [true; 4], "{role:?}");
    }
    let (mut o, channel) = as_role(cx, Role::Member, &["Scores"]);
    assert_eq!(ways_in(&mut o, channel), [false; 4]);
    assert!(o.cx.debug_bounds("details-panels").is_none());
    o.shell(|s, window, cx| {
        s.run_command(Command::AddPanel, window, cx);
        assert!(!s.modal_is(ModalKind::AddPanel));
    });
    let key = open_nth(&mut o, 0);
    o.shell(|s, window, cx| {
        assert!(!s.may_remove_panel(&s.panels_here()[0].clone()));
        s.ask_to_remove_panel(key.clone(), window, cx);
    });
    assert!(!asks_first(&mut o));

    // An older server has none of it.
    let (mut o, channel) = as_role(cx, Role::Owner, &[]);
    o.shell(|s, _, cx| {
        s.client.pretend_server_has_panels(false);
        cx.notify();
    });
    assert_eq!(ways_in(&mut o, channel), [false; 4]);
}

#[gpui::test]
fn the_sheet_says_what_a_panel_is_and_whose_each_is(cx: &mut TestAppContext) {
    let (mut o, _) = as_role(cx, Role::Owner, &["Scores"]);
    resize(&mut o, NARROW);
    o.shell(|s, window, cx| s.run_command(Command::AddPanel, window, cx));
    assert!(says(&mut o, "Add a panel to #games"));
    assert!(says(&mut o, "Loading…"));
    let (sheets, days) = (a_bot("Team sheet"), a_bot("Days"));
    let of = |title: &str, like: &AvailablePanelDto| AvailablePanelDto {
        installation_id: like.installation_id,
        ..choice(title, &like.bot, like.bot_reads)
    };
    let plan = choice("Plan", &sheets, true);
    let (who, next) = (of("Who's in", &plan), choice("Next up", &days, true));
    told(&mut o, offered(vec![plan, who, next], 4));
    let all = said(&mut o);
    for part in [
        "Panels of Team sheet (bot)",
        "Try Plan from Team sheet",
        "Try Who's in from Team sheet",
        "Panels of Days (bot)",
        "Try Next up from Days",
    ] {
        assert!(all.iter().any(|l| l == part), "{part}: {all:?}");
    }
    let sheet = o.cx.debug_bounds("add-panel").expect("the sheet");
    assert!(sheet.size.width <= px(NARROW.0), "{sheet:?}");
    // The keys go through it, and Escape puts them back.
    o.tab_to("Try Next up from Days");
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.modal_is(ModalKind::AddPanel)));
    assert!(writing(&mut o));
}

#[gpui::test]
fn with_nothing_to_add_it_says_where_panels_come_from(cx: &mut TestAppContext) {
    let (mut o, _) = as_role(cx, Role::Owner, &[]);
    o.shell(|s, window, cx| s.add_panel_here(window, cx));
    told(&mut o, offered(vec![], 5));
    assert!(says(&mut o, "Panels come from apps"));
    o.tab_to("Go to Apps");
    o.press("enter");
    assert!(!o.shell(|s, _, _| s.modal_is(ModalKind::AddPanel)));
    // And back to the sheet.
    o.cx.simulate_keystrokes("escape");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::AddPanel)));

    told(
        &mut o,
        offered(vec![choice("Plan", &a_bot("Days"), true)], 0),
    );
    assert!(says(&mut o, "#games has as many panels as it can"));
    assert!(says(&mut o, "Plan, can't be added now"));
    assert!(!says(&mut o, "Try Plan from Days"));
}

/// The sheet over a server that says `answer`, and what came of it.
struct Served<'a> {
    rt: tokio::runtime::Runtime,
    cx: &'a mut VisualTestContext,
    sheet: Entity<AddPanel>,
    added: Rc<RefCell<Vec<String>>>,
    _dir: tempfile::TempDir,
}

fn served(
    cx: &mut TestAppContext,
    way_in: WayIn,
    answer: impl Fn(&Asked) -> (u16, String) + Clone + Send + 'static,
) -> Served<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = client_served(move |asked| {
        let answer = answer(&asked);
        async move { answer }
    });
    let place = Place {
        channel: ChannelId::new(),
        name: "#games".into(),
        workspace: yapp_domain::WorkspaceId::new(),
        way_in,
        manages_apps: false,
    };
    let handle = rt.handle().clone();
    let (sheet, cx) = cx.add_window_view(|window, cx| {
        AddPanel::new(handle, client, Theme::load(true), place, window, cx)
    });
    let added = Rc::new(RefCell::new(Vec::new()));
    let heard = added.clone();
    cx.update(|window, cx| {
        let hears = cx.subscribe(&sheet, move |_, event, _| {
            if let AddPanelEvent::Added(panel) = event {
                heard.borrow_mut().push(panel.title.clone());
            }
        });
        hears.detach();
        window.focus(&sheet.focus_handle(cx), cx);
        window.activate_window();
    });
    Served {
        rt,
        cx,
        sheet,
        added,
        _dir: dir,
    }
}

impl Served<'_> {
    fn comes_to_say(&mut self, what: &str) {
        let there = run_jobs_until(&self.rt, self.cx, |cx| {
            let tree = a11y_tree::tree(cx);
            let mut labels = tree.nodes.iter().filter_map(|n| n.label.as_deref());
            labels.any(|label| label.contains(what))
        });
        assert!(there, "{what}");
    }

    fn focused(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.cx);
        let mut on = (tree.nodes.iter()).filter(|n| Some(&n.key) == tree.focus.as_ref());
        on.next().and_then(|n| n.label.clone())
    }

    fn press_first(&mut self, label: &str) {
        for _ in 0..10 {
            if self.focused().as_deref() == Some(label) {
                self.cx.simulate_keystrokes("enter");
                let keystroke = gpui::Keystroke::parse("enter").expect("a key");
                self.cx.simulate_event(gpui::KeyUpEvent { keystroke });
                return;
            }
            self.cx.simulate_keystrokes("tab");
        }
        panic!("Tab never reached {label}");
    }
}

/// Letting its bot in makes the same button the one to try it with, and the keys stay on it.
/// What the server says when it won't is said as it is.
#[gpui::test]
fn a_bot_that_cant_see_the_channel_is_let_in_first(cx: &mut TestAppContext) {
    let sheets = a_bot("Team sheet");
    let there = Arc::new(Mutex::new((choice("Plan", &sheets, false), true)));
    let at = there.clone();
    let mut s = served(cx, WayIn::Add, move |asked| {
        let mut now = at.lock().unwrap();
        let (plan, full) = &mut *now;
        match (asked.method.as_str(), asked.path.as_str()) {
            ("GET", path) if path.ends_with("/available") => {
                let panels = vec![plan.clone()];
                let all = AvailablePanelsResponse { panels, left: 1 };
                (200, serde_json::to_string(&all).unwrap())
            }
            (_, path) if path.contains("/members") => {
                plan.bot_reads = true;
                (204, String::new())
            }
            ("POST", _) if *full => {
                *full = false;
                let said = r#"{"error":{"code":"conflict","message":"there are 5 panels in this channel, and that's the most: remove one first"}}"#;
                (409, said.to_owned())
            }
            ("POST", _) => {
                assert!(
                    asked.body.contains("trying"),
                    "only for you: {}",
                    asked.body
                );
                let mut mine = panel("Plan");
                mine.state = PanelState::Trying;
                (200, serde_json::to_string(&mine).unwrap())
            }
            _ => (
                404,
                r#"{"error":{"code":"not_found","message":"no"}}"#.to_owned(),
            ),
        }
    });
    s.comes_to_say("Team sheet can't see #games, which is private");
    s.press_first("Let Team sheet in");
    s.comes_to_say("Try Plan from Team sheet");
    assert_eq!(s.focused().as_deref(), Some("Try Plan from Team sheet"));
    s.press_first("Try Plan from Team sheet");
    s.comes_to_say("There are 5 panels in this channel, and that's the most: remove one first.");
    assert!(s.added.borrow().is_empty());
    s.comes_to_say("Try Plan from Team sheet");
    s.press_first("Try Plan from Team sheet");
    let added = s.added.clone();
    assert!(run_jobs_until(&s.rt, s.cx, |_| *added.borrow() == ["Plan"]));
    let _ = &s.sheet;
}

#[gpui::test]
fn one_kept_out_says_who_can_let_it_back_in(cx: &mut TestAppContext) {
    let plan = choice("Plan", &a_bot("Days"), false);
    let mut s = served(cx, WayIn::Ask, move |asked| {
        if !asked.path.ends_with("/available") {
            return (404, "{}".to_owned());
        }
        let panels = vec![plan.clone()];
        let all = AvailablePanelsResponse { panels, left: 1 };
        (200, serde_json::to_string(&all).unwrap())
    });
    s.comes_to_say("A moderator can let them back in");
    s.comes_to_say("Plan, can't be added now");
}

/// It's yours alone and says so wherever it is, until you show it to everyone.
#[gpui::test]
fn one_you_try_says_that_only_you_see_it_until_everyone_does(cx: &mut TestAppContext) {
    let (mut o, channel) = as_role(cx, Role::Owner, &["Scores"]);
    let key = try_out(&mut o, "Thursday");
    assert_eq!(
        tabs(&mut o)[2],
        ("Thursday. Only you see it".to_owned(), true)
    );
    answers(&mut o, Ok(page(2, vec![text("Who's in?")])));
    assert!(says(&mut o, "Only you see this while you try it."));
    assert!(
        says(&mut o, "Thursday. Only you see it. Open it"),
        "Details"
    );
    let strip = o.cx.debug_bounds("panel-trial").expect("the strip");
    let its_page = o.cx.debug_bounds("panel-page").expect("a page");
    assert!(strip.bottom() <= its_page.top(), "ours, not the bot's");

    o.tab_to("Show to everyone");
    o.shell(|s, window, cx| {
        let mut now = s.panel_here(&key).expect("there").clone();
        now.state = PanelState::Shown;
        s.panel_shown(channel, now, window, cx);
    });
    assert!(!says(&mut o, "Only you see"));
    assert_eq!(tabs(&mut o)[2], ("Thursday".to_owned(), true));
    let on_page = o.shell(|s, window, _| s.panels.page.is_focused(window));
    assert!(on_page, "the keys go on to the page: {:?}", focused(&mut o));
}

/// You may lose the right to manage channels while you try one.
#[gpui::test]
fn a_trial_without_the_right_can_only_go(cx: &mut TestAppContext) {
    let (mut o, _) = as_role(cx, Role::Member, &[]);
    let key = try_out(&mut o, "Thursday");
    assert!(says(&mut o, "you have to manage channels"));
    assert!(o.cx.debug_bounds("panel-show").is_none());
    o.shell(|s, window, cx| s.ask_to_remove_panel(key.clone(), window, cx));
    assert!(asks_first(&mut o));
}

#[gpui::test]
fn anothers_trial_has_their_name_and_a_way_out(cx: &mut TestAppContext) {
    let (mut o, channel) = as_role(cx, Role::Owner, &["Scores"]);
    let ways = [
        (Some(UserId::new()), "Someone is trying it"),
        (None, "Someone who left was trying it"),
    ];
    for (who, line) in ways {
        o.shell(|s, _, cx| {
            let mut theirs = s.panels.lists[&channel][0].clone();
            (theirs.state, theirs.added_by) = (PanelState::Trying, who);
            s.panels_listed(channel, vec![theirs], cx);
        });
        open_nth(&mut o, 0);
        assert!(says(&mut o, line), "{:?}", said(&mut o));
        assert!(o.cx.debug_bounds("panel-trial").is_none());
        assert!(o.shell(|s, _, _| s.may_remove_panel(&s.panels_here()[0].clone())));
    }
}

/// It asks once, says what goes, and leaves you at the chat with the keys in it.
#[gpui::test]
fn taking_one_out_asks_once_and_ends_at_the_chat(cx: &mut TestAppContext) {
    let (mut o, channel) = as_role(cx, Role::Owner, &["Scores", "Ladder"]);
    let key = open_nth(&mut o, 0);
    answers(&mut o, Ok(page(2, vec![text("14")])));
    o.tab_to("Remove Scores");
    o.press("enter");
    assert!(asks_first(&mut o));
    let all = said(&mut o).join("\n");
    assert!(all.contains("Remove Scores from #games?"), "{all}");
    o.cx.simulate_keystrokes("escape");
    assert_eq!(tabs(&mut o).len(), 3, "still there");
    assert_eq!(focused(&mut o).as_deref(), Some("Remove Scores"));

    o.shell(|s, window, cx| s.panel_removed(channel, &key, window, cx));
    let left: Vec<_> = tabs(&mut o);
    assert_eq!(
        left,
        [("Chat".to_owned(), true), ("Ladder".to_owned(), false)]
    );
    assert!(writing(&mut o));
}

/// The server tells everyone, you too: what you did yourself is fetched without the wait.
#[gpui::test]
fn your_own_change_is_fetched_at_once(cx: &mut TestAppContext) {
    let (mut o, channel_id) = as_role(cx, Role::Owner, &["Scores"]);
    let asked = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            let before = s.panels.lists_asked;
            let went = Vec::new();
            s.on_event(Some(ClientEvent::PanelsChanged { channel_id, went }), cx);
            s.panels.lists_asked - before
        })
    };
    assert_eq!(asked(&mut o), 0);
    let key = try_out(&mut o, "Thursday");
    o.shell(|s, window, cx| s.show_panel_to_everyone(key, window, cx));
    assert_eq!(asked(&mut o), 1);
}

/// A failure leaves it as it was, with the server's words.
#[gpui::test]
fn a_no_is_said_in_the_servers_words(cx: &mut TestAppContext) {
    let (mut o, _) = as_role(cx, Role::Owner, &[]);
    o.shell(|s, window, cx| s.add_panel_here(window, cx));
    told(
        &mut o,
        offered(vec![choice("Plan", &a_bot("Days"), true)], 5),
    );
    let sheet = sheet(&mut o);
    (o.cx).update(|_, cx| {
        sheet.update(cx, |sheet, cx| {
            let why = "this panel is in the channel already".to_owned();
            sheet.refused(&ClientError::Refused(why), cx);
        })
    });
    o.cx.run_until_parked();
    assert!(says(&mut o, "This panel is in the channel already."));
}
