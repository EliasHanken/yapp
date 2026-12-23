//! Events inside the shell: the card on a message, its menu, the dialog, the page and the
//! ways to them, for an offline client that holds an event.

use gpui::{Focusable as _, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, point, px, size};
use time::{Duration, OffsetDateTime};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, Role, WorkspaceId};
use yapp_protocol::channel_access::{ChannelAccessDto, LimitDto};
use yapp_protocol::channel_events::{EventDto, MyEventDto};
use yapp_protocol::http::{MessageDto, ReplyRef, UserDto};

use super::testing::an_event;
use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, open, person, workspace};

struct Fx<'a> {
    o: Opened<'a>,
    ws: WorkspaceId,
    general: ChannelId,
}

/// A member of Acme with #general open, on a server that has events, where you may make
/// them if `may`.
fn acme(cx: &mut TestAppContext, may: bool) -> Fx<'_> {
    let acme = workspace("Acme", Role::Member, &["general"]);
    let (ws, general) = (acme.id, acme.channels[0].id);
    let mut o = open(cx, vec![acme], vec![]);
    o.shell(|s, _, cx| {
        let makes = if may { vec![ws] } else { vec![] };
        s.client.pretend_events(Some(Vec::new()), &makes);
        s.events_changed(cx);
    });
    Fx { o, ws, general }
}

impl Fx<'_> {
    /// An event called `name` in #general in `hours`, made by you if `yours`: its message
    /// came, and it's among what's coming.
    fn comes(&mut self, name: &str, hours: i64, yours: bool) -> EventDto {
        let me = self.o.shell(|s, _, _| s.client.user_id());
        let made_by = match yours {
            true => UserDto {
                id: me,
                ..person("You")
            },
            false => person("Ada"),
        };
        let mut event = an_event(name, OffsetDateTime::now_utc() + Duration::hours(hours));
        event.channel_id = self.general;
        event.made_by = made_by.clone();
        let said = MessageDto {
            id: event.message_id,
            event: Some(Box::new(event.clone())),
            ..message(self.general, 1, &made_by, "Event: in one line")
        };
        let cache = self.o.cache.clone();
        self.o
            .rt
            .block_on(cache.apply_messages(vec![said]))
            .unwrap();
        let ws = self.ws;
        self.o.shell(|s, _, cx| {
            s.client.pretend_events(Some(vec![event.clone()]), &[ws]);
            s.refresh_list();
            s.events_changed(cx);
            cx.notify();
        });
        event
    }

    /// You block whoever made `event`, or (`false`) nobody any more.
    fn block(&mut self, event: &EventDto, blocked: bool) {
        self.o.shell(|s, _, cx| {
            match blocked {
                true => s.client.pretend_blocked(event.made_by.id),
                false => s.client.pretend_blocks_unread(),
            }
            s.on_event(Some(ClientEvent::BlocksChanged), cx);
        });
        self.o.cx.run_until_parked();
    }

    fn click(&mut self, selector: String) {
        let selector: &'static str = selector.leak();
        let at =
            (self.o.cx.debug_bounds(selector)).unwrap_or_else(|| panic!("{selector} isn't drawn"));
        self.o.cx.simulate_click(at.center(), Modifiers::none());
        self.o.cx.run_until_parked();
    }

    fn has(&mut self, role: &str, label: &str) -> bool {
        a11y_tree::tree(self.o.cx).has(role, label)
    }
}

#[gpui::test]
fn an_events_message_is_its_card(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.comes("Board games", 48, false);
    let tree = a11y_tree::tree(f.o.cx);
    let cards = tree.with_role("Group");
    let card = |n: &&&a11y_tree::A11yNode| {
        (n.label.as_deref()).is_some_and(|l| l.starts_with("Event: Board games, "))
    };
    assert_eq!(cards.iter().filter(card).count(), 1);
    assert!(tree.has("Button", "Going, Board games"));
    assert!(tree.has("Button", "Interested, Board games"));
    // Someone else's, and you're not coming: there's nothing to choose.
    assert!(!tree.has("Button", "Options for Board games"));
    // Offline, an answer isn't kept for later: it says so.
    f.click(format!("event-going-{}", event.message_id));
    let said =
        f.o.shell(|s, _, _| s.toasts.showing().map(|(text, _)| text.to_string()));
    assert!(said.is_some_and(|s| s.contains("offline")));
    assert!(
        f.has("Button", "Going, Board games"),
        "not shown as answered"
    );
}

#[gpui::test]
fn your_own_is_changed_and_cancelled_from_its_menu(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.comes("Board games", 48, true);
    let more = format!("event-more-{}", event.message_id);
    f.click(more.clone());
    f.o.cx.simulate_keystrokes("down down enter");
    f.o.cx.run_until_parked();
    let asked = f.o.shell(|s, _, _| s.confirming.is_some());
    assert!(asked, "cancelling asks first");
    assert!(f.has("Button", "Keep it") && !f.has("Button", "Cancel"));
    f.o.cx.simulate_keystrokes("escape");
    f.o.cx.run_until_parked();
    f.click(more);
    f.o.cx.simulate_keystrokes("down enter");
    f.o.cx.run_until_parked();
    assert!(f.has("Dialog", "Change event"));
    f.o.cx.simulate_keystrokes("escape");
    f.o.cx.run_until_parked();
    assert!(!f.o.shell(|s, _, _| s.modal_is(ModalKind::EventForm)));
}

#[gpui::test]
fn one_by_someone_you_blocked_is_folded_and_leaves_an_open_page_at_once(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.comes("Board games", 48, false);
    let going = "Going, Board games";
    f.block(&event, true);
    assert!(!f.has("Button", going), "folded in the channel");
    f.block(&event, false);
    assert!(f.has("Button", going));

    f.click("open-events".into());
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    assert!(f.has("Heading", "Board games"));
    f.block(&event, true);
    assert!(!f.has("Heading", "Board games"), "open, it closes");
    let listed = f.o.shell(|s, _, _| s.coming_event(event.message_id));
    assert!(listed.is_none());
    f.block(&event, false);
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    assert!(f.has("Heading", "Board games"), "and it's back in the list");
}

/// A reply to an event, whose maker you block and unblock.
#[gpui::test]
fn a_reply_doesnt_quote_an_event_thats_hidden(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.comes("Board games", 48, false);
    let reply = MessageDto {
        reply_to: Some(ReplyRef {
            id: event.message_id,
            seq: Some(event.message_seq),
            thread_seq: None,
        }),
        ..message(f.general, 2, &person("Bo"), "count me in")
    };
    let cache = f.o.cache.clone();
    f.o.rt.block_on(cache.apply_messages(vec![reply])).unwrap();
    f.o.shell(|s, _, cx| {
        s.refresh_list();
        cx.notify();
    });
    let quotes = |f: &mut Fx<'_>, what: &str| {
        f.has("Link", &format!("Go to the message this answers: {what}"))
    };
    assert!(quotes(&mut f, "Event: in one line"));
    f.block(&event, true);
    assert!(!quotes(&mut f, "Event: in one line"));
    assert!(quotes(&mut f, "Message from someone you blocked"));
    let mut plan = event.clone();
    plan.mine = Some(MyEventDto {
        interested: true,
        ..MyEventDto::default()
    });
    let ws = f.ws;
    f.o.shell(|s, _, cx| {
        s.client.pretend_events(Some(vec![plan]), &[ws]);
        cx.notify();
    });
    assert!(quotes(&mut f, "Event: in one line"), "one you answered");
}

#[gpui::test]
fn one_you_answered_stays_though_you_blocked_its_maker(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let mut event = f.comes("Board games", 48, false);
    event.mine = Some(MyEventDto {
        interested: true,
        ..MyEventDto::default()
    });
    let (ws, held) = (f.ws, event.clone());
    f.o.shell(|s, _, _| s.client.pretend_events(Some(vec![held]), &[ws]));
    f.block(&event, true);
    assert!(f.has("Button", "Going, Board games"), "its card");
    f.click("open-events".into());
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    assert!(f.has("Heading", "Board games"), "and in the list");
}

#[gpui::test]
fn the_page_is_reached_from_the_sidebar_and_leads_back_to_the_channel(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.comes("Board games", 48, false);
    f.click("open-events".into());
    assert!(f.has("Heading", "Events"));
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    assert!(f.has("Heading", "Board games") && f.has("Button", "Back to Events"));
    f.click("event-show".into());
    assert!(!f.o.shell(|s, _, _| s.events_open()));
    let writes = f.o.shell(|s, window, cx| {
        let input = s.composer.input.focus_handle(cx);
        input.is_focused(window)
    });
    assert!(writes, "the keys are where you'd write");
}

#[gpui::test]
fn the_page_gives_way_and_goes_with_its_server(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let general = f.general;
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    assert!(f.o.shell(|s, _, _| s.page_open()));
    f.o.shell(|s, _, cx| s.select_channel(general, cx));
    assert!(!f.o.shell(|s, _, _| s.events_open()));
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    f.o.shell(|s, _, cx| {
        s.client.pretend_events(None, &[]);
        s.events_changed(cx);
    });
    assert!(!f.o.shell(|s, _, _| s.events_open()));
    assert!(!f.has("Button", "Events"), "nor its place in the sidebar");
}

#[gpui::test]
fn one_is_offered_only_where_you_may_make_it(cx: &mut TestAppContext) {
    let mut f = acme(cx, false);
    let may = |s: &mut crate::shell::Shell| s.may_make_event_in(ComposeTarget::Channel);
    assert!(!f.o.shell(|s, _, _| may(s)));
    f.o.shell(|s, window, cx| s.new_event(ComposeTarget::Channel, window, cx));
    assert!(!f.o.shell(|s, _, _| s.has_modal()));
    let ws = f.ws;
    f.o.shell(|s, _, _| s.client.pretend_events(Some(Vec::new()), &[ws]));
    assert!(f.o.shell(|s, _, _| may(s)));
    assert!(!f.o.shell(|s, _, _| s.may_make_event_in(ComposeTarget::Thread)));
    f.o.shell(|s, window, cx| s.new_event(ComposeTarget::Channel, window, cx));
    assert!(f.has("Dialog", "New event"));
}

/// As low as the window gets, with the month open.
#[gpui::test]
fn in_a_low_window_all_of_the_dialog_is_reached(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.o.cx.simulate_resize(size(px(720.0), px(400.0)));
    f.o.shell(|s, window, cx| s.new_event(ComposeTarget::Channel, window, cx));
    f.o.cx.run_until_parked();
    let seen = |f: &mut Fx<'_>, what: &'static str| {
        let bounds = f.o.cx.debug_bounds(what).unwrap();
        bounds.top() >= px(0.0) && bounds.bottom() <= px(400.0)
    };
    f.o.cx.simulate_keystrokes("tab");
    f.click("event-month".into());
    assert!(seen(&mut f, "day-grid"), "it opens in sight");
    assert!(!seen(&mut f, "event-form-save"));
    let wheel = |f: &mut Fx<'_>, by: f32| {
        f.o.cx.simulate_event(ScrollEvent {
            position: point(px(360.0), px(200.0)),
            delta: ScrollDelta::Pixels(point(px(0.0), px(by))),
            ..ScrollEvent::default()
        });
        f.o.cx.run_until_parked();
    };
    wheel(&mut f, -2000.0);
    assert!(seen(&mut f, "event-form-save"), "by the wheel");
    wheel(&mut f, 2000.0);
    assert!(!seen(&mut f, "event-form-save"));
    let on = |f: &mut Fx<'_>| {
        let tree = a11y_tree::tree(f.o.cx);
        let key = tree.focus.clone();
        let node = tree.nodes.iter().find(|n| Some(&n.key) == key.as_ref());
        node.and_then(|n| n.label.clone()).unwrap_or_default()
    };
    let mut steps = 0;
    while on(&mut f) != "Create event" {
        f.o.cx.simulate_keystrokes("tab");
        f.o.cx.run_until_parked();
        steps += 1;
        assert!(steps < 12, "Tab never gets there");
    }
    assert!(seen(&mut f, "event-form-save"), "by Tab");
    f.o.cx.simulate_keystrokes("tab tab");
    f.o.cx.run_until_parked();
    assert_eq!(on(&mut f), "Name");
    assert!(!seen(&mut f, "event-form-save"), "and back up");
}

#[gpui::test]
fn slash_event_opens_the_dialog_with_its_name(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.o.shell(|s, window, cx| s.focus_composer(window, cx));
    f.o.cx.simulate_input("/event Board games");
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    let tree = a11y_tree::tree(f.o.cx);
    assert!(tree.has("Dialog", "New event"));
    let left =
        f.o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(left, "", "nothing is left to send");
}

/// `what` is for others in a channel.
fn not_for_you(what: ChannelUse) -> ChannelAccessDto {
    ChannelAccessDto {
        limits: vec![LimitDto {
            what,
            roles: Vec::new(),
            you_may: false,
        }],
        ..ChannelAccessDto::default()
    }
}

#[gpui::test]
fn where_only_others_post_you_answer_and_neither_make_nor_change_one(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.comes("Board games", 48, true);
    assert!(f.has("Button", "Options for Board games"));
    let (ws, general) = (f.ws, f.general);
    f.o.shell(|s, window, cx| {
        let access = not_for_you(ChannelUse::Post);
        s.client.pretend_access(ws, general, access);
        s.on_event(Some(ClientEvent::ChannelsChanged), cx);
        s.new_event(ComposeTarget::Channel, window, cx);
        assert!(!s.has_modal());
        assert!(!s.may_make_event_in(ComposeTarget::Channel));
        assert!(!s.may_change_event(&event));
    });
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Going, Board games"));
}

#[gpui::test]
fn an_event_says_so_when_you_cant_join_its_room(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let mut event = f.comes("Board games", 48, false);
    let ws = f.ws;
    let place = f.o.shell(|s, _, _| {
        let mut studio = s.workspaces[0].channels[0].clone();
        (studio.id, studio.name) = (ChannelId::new(), "Studio".into());
        studio.medium = ChannelMedium::Voice;
        if let Some(mine) = event.mine.as_mut() {
            mine.voice_channel = Some(studio.id);
        }
        s.workspaces[0].channels.push(studio.clone());
        let before = s.voice_channel_of(&event);
        let access = not_for_you(ChannelUse::Join);
        s.client.pretend_access(ws, studio.id, access);
        [before, s.voice_channel_of(&event)]
    });
    let place = place.map(Option::unwrap);
    assert_eq!(place, ["Studio", "Studio, which only some roles may join"]);
}

#[gpui::test]
fn a_key_held_down_on_the_page_acts_once(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.comes("Board games", 48, false);
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    // Offline, so an answer says it can't be given: once.
    f.o.cx.simulate_keystrokes("down g");
    assert!(f.o.shell(|s, _, _| s.toasts.showing().is_some()));
    f.o.shell(|s, _, _| s.toasts = Default::default());
    f.o.goes_on("g", 3);
    assert!(f.o.shell(|s, _, _| s.toasts.showing().is_none()));
    f.o.hold("enter", 3);
    assert!(f.has("Heading", "Board games"), "opened, and still open");
}
