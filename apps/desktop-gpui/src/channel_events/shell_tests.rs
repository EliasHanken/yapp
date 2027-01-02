//! Events inside the shell: the card on a message, its menu, the dialog, the page and the
//! ways to them, for an offline client that holds an event.

use gpui::{
    Context, Focusable as _, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, point, px, size,
};
use time::{Duration, OffsetDateTime};
use yapp_client_core::ClientEvent;
use yapp_domain::{ChannelId, ChannelMedium, ChannelUse, Role, WorkspaceId};
use yapp_protocol::channel_events::{EventDto, EventReminderDto, MyEventDto};
use yapp_protocol::http::{MessageDto, ReplyRef, UserDto};

use super::card::Act;
use super::form::{EventForm, EventFormEvent};
use super::joining::Door;
use super::testing::an_event;
use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::notifications::rules::Click;
use crate::room_row;
use crate::shell::{ModalKind, Shell};
use crate::shell_fixture::{Opened, message, not_for_you, open, person, seq, workspace};

struct Fx<'a> {
    o: Opened<'a>,
    ws: WorkspaceId,
    general: ChannelId,
    /// A voice channel there.
    lounge: ChannelId,
}

/// A member of Acme with #general open, on a server that has events, where you may make
/// them if `may`.
fn acme(cx: &mut TestAppContext, may: bool) -> Fx<'_> {
    let mut acme = workspace("Acme", Role::Member, &["general", "lounge"]);
    acme.channels[1].medium = ChannelMedium::Voice;
    let (ws, general, lounge) = (acme.id, acme.channels[0].id, acme.channels[1].id);
    let mut o = open(cx, vec![acme], vec![]);
    o.shell(|s, _, cx| {
        let makes = if may { vec![ws] } else { vec![] };
        s.client.pretend_events(Some(Vec::new()), &makes);
        s.events_changed(cx);
    });
    Fx {
        o,
        ws,
        general,
        lounge,
    }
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
        event.made_by = made_by;
        self.arrives(event)
    }

    /// One by Ada in the lounge that starts in `minutes`, which you're reminded of.
    fn gathers(&mut self, minutes: i64) -> EventDto {
        self.gathers_in(Duration::minutes(minutes))
    }

    fn gathers_in(&mut self, left: Duration) -> EventDto {
        let now = OffsetDateTime::now_utc();
        let mut event = an_event("Games", now + left);
        event.in_voice = true;
        event.message_seq = seq(left.whole_minutes());
        event.mine = Some(MyEventDto {
            interested: true,
            voice_channel: Some(self.lounge),
            reminder: Some(EventReminderDto {
                starts_at: event.dates[0].starts_at,
                since: now,
            }),
            ..MyEventDto::default()
        });
        self.arrives(event)
    }

    /// Long enough for a button that just came to have been seen.
    fn seen(&mut self) {
        let long = std::time::Duration::from_millis(500);
        self.o.cx.executor().advance_clock(long);
        self.o.cx.run_until_parked();
    }

    /// Where you were asked to be put in voice.
    fn joined(&mut self) -> Vec<ChannelId> {
        self.o.cx.run_until_parked();
        let asked = room_row::tests::asked(&mut self.o);
        asked.into_iter().map(|(room, _)| room).collect()
    }

    /// `event`'s message came to #general, and it's among what's coming.
    fn arrives(&mut self, mut event: EventDto) -> EventDto {
        event.channel_id = self.general;
        let made_by = event.made_by.clone();
        let said = MessageDto {
            id: event.message_id,
            event: Some(Box::new(event.clone())),
            ..message(
                self.general,
                event.message_seq.get(),
                &made_by,
                "Event: in one line",
            )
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

/// The button that said `said` on the notification of `event`.
fn join_said(said: &'static str, event: &EventDto) -> Click {
    Click::JoinEvent {
        channel: event.channel_id,
        message: event.message_id,
        said,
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
    let said = cards.iter().find(|n| card(n)).and_then(|n| n.label.clone());
    let said = said.expect("its name");
    assert!(said.contains("Nobody has said they’re going yet"), "{said}");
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
fn what_its_about_where_it_is_and_its_new_time_are_read(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let mut event = an_event("Games", OffsetDateTime::now_utc() + Duration::hours(48));
    event.text = "Bring snacks.".into();
    event.in_voice = true;
    event.mine = Some(MyEventDto {
        asked_again: vec![yapp_protocol::channel_events::EventDay(event.dates[0].day)],
        ..MyEventDto::default()
    });
    f.arrives(event);
    a11y_tree::tree(f.o.cx).explains(&[
        "Bring snacks.",
        "In a voice room you can’t see",
        "It has a new time. Still coming?",
    ]);

    // On its page nothing else says when it is, or who goes.
    f.click("open-events".into());
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    let tree = a11y_tree::tree(f.o.cx);
    assert!(tree.has("Heading", "Games"));
    tree.explains(&["Bring snacks.", "Nobody has said they’re going yet"]);
    assert_eq!(tree.notes_said_twice(), Vec::<&str>::new());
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
fn in_a_low_window_an_open_event_follows_tab(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let mut event = an_event("Games", OffsetDateTime::now_utc() + Duration::hours(48));
    event.text = "Bring a game.\n\n".repeat(12);
    let event = f.arrives(event);
    f.click("open-events".into());
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    f.o.cx
        .simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(400.0)));
    f.o.cx.run_until_parked();
    let going = format!("event-going-{}", event.message_id);
    let rows = [
        ("Going, Games".to_owned(), going),
        ("Show in the channel".to_owned(), "event-show".to_owned()),
    ];
    crate::reach_tests::tab_shows_each(&mut f.o, "event-inside", &rows);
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
fn from_one_opened_in_activity_the_keys_lead_back_there(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.comes("Board games", 48, false);
    let client = f.o.shell(|s, _, _| s.client.clone());
    (f.o.rt.block_on(client.pretend_inbox(Some(Vec::new())))).expect("kept");
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    f.o.cx.simulate_keystrokes("escape");
    assert!(f.o.shell(|s, _, _| s.events_open()), "nothing is before it");
    for back in ["cmd-[", "escape"] {
        f.o.shell(|s, window, cx| {
            s.open_activity(window, cx);
            s.keeping_activity(cx, |s, cx| s.open_event(event.message_id, window, cx));
        });
        assert!(f.has("Heading", "Board games"), "{back}");
        f.o.cx.simulate_keystrokes(back);
        assert!(f.has("Heading", "Events"), "{back}: to the list first");
        f.o.cx.simulate_keystrokes(back);
        assert!(f.o.shell(|s, _, _| s.activity_open()), "{back}");
    }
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
    let may = |s: &mut Shell| s.may_make_event_in(ComposeTarget::Channel);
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

/// #general open in Acme, where #news takes no posts of yours, and a second workspace
/// without voice.
#[gpui::test]
fn from_the_page_you_pick_its_channel_the_last_open_one_first(cx: &mut TestAppContext) {
    let mut acme = workspace(
        "Acme",
        Role::Member,
        &["ideas", "general", "news", "lounge"],
    );
    acme.channels[3].medium = ChannelMedium::Voice;
    let club = workspace("Club", Role::Member, &["games"]);
    let quiet = workspace("Quiet", Role::Member, &["office"]);
    let (general, news) = (acme.channels[1].id, acme.channels[2].id);
    let may = [acme.id, club.id];
    let mut o = open(cx, vec![acme, club, quiet], vec![]);
    o.shell(|s, window, cx| {
        s.client.pretend_events(Some(Vec::new()), &may);
        let access = not_for_you(ChannelUse::Post);
        s.client.pretend_access(may[0], news, access);
        s.select_channel(general, cx);
        s.new_event(ComposeTarget::Channel, window, cx);
    });
    o.cx.run_until_parked();
    let picked = |o: &mut Opened<'_>, what: &str| {
        let tree = a11y_tree::tree(o.cx);
        let mut boxes = tree.with_role("ComboBox").into_iter();
        let found = boxes.find(|n| n.label.as_deref() == Some(what));
        found.map(|n| n.value.clone().unwrap_or_default())
    };
    assert_eq!(picked(&mut o, "Channel"), None, "it's for the open one");
    o.shell(|s, window, cx| {
        s.close_modal(window, cx);
        s.open_events(window, cx);
    });
    o.cx.run_until_parked();
    let new = o.cx.debug_bounds("events-new").unwrap();
    o.cx.simulate_click(new.center(), Modifiers::none());
    o.cx.run_until_parked();
    assert_eq!(picked(&mut o, "Channel").unwrap(), "#general, Acme");
    assert!(picked(&mut o, "Voice channel").is_some());
    o.tab_to("Channel");
    o.cx.simulate_keystrokes("enter");
    let tree = a11y_tree::tree(o.cx);
    let offered = tree.with_role("ListBoxOption").into_iter();
    let offered: Vec<_> = offered.filter_map(|n| n.label.clone()).collect();
    let all = [
        "#ideas, Acme",
        "#general, Acme",
        "lounge, Acme",
        "#games, Club",
    ];
    assert_eq!(offered, all);
    o.cx.simulate_keystrokes("g a enter");
    o.cx.run_until_parked();
    assert_eq!(picked(&mut o, "Channel").unwrap(), "#games, Club");
    assert_eq!(picked(&mut o, "Voice channel"), None, "Club has none");
}

/// In Acme, which comes second and where you may make none; you may in Club, the first.
#[gpui::test]
fn a_new_event_never_begins_in_another_community(cx: &mut TestAppContext) {
    let club = workspace("Club", Role::Member, &["games"]);
    let acme = workspace("Acme", Role::Member, &["general", "ideas"]);
    let (club_id, acme_id, general) = (club.id, acme.id, acme.channels[0].id);
    let mut o = open(cx, vec![club, acme], vec![]);
    o.shell(|s, window, cx| {
        s.client.pretend_events(Some(Vec::new()), &[club_id]);
        s.switch_workspace(1, cx);
        s.open_events(window, cx);
    });
    o.cx.run_until_parked();
    let presses_new = |o: &mut Opened<'_>| {
        let new = o.cx.debug_bounds("events-new").unwrap();
        o.cx.simulate_click(new.center(), Modifiers::none());
        o.cx.run_until_parked();
    };
    presses_new(&mut o);
    let tree = a11y_tree::tree(o.cx);
    assert!(!tree.has("Dialog", "New event"));
    assert!(tree.has("Status", "You can’t make events in Acme."));

    // Where you may, it begins here, though not in the channel you had open.
    o.shell(|s, _, cx| {
        let both = [club_id, acme_id];
        s.client.pretend_events(Some(Vec::new()), &both);
        let access = not_for_you(ChannelUse::Post);
        s.client.pretend_access(acme_id, general, access);
        s.events_changed(cx);
    });
    o.cx.run_until_parked();
    presses_new(&mut o);
    let tree = a11y_tree::tree(o.cx);
    let mut boxes = tree.with_role("ComboBox").into_iter();
    let channel = boxes.find(|n| n.label.as_deref() == Some("Channel"));
    assert_eq!(channel.unwrap().value.as_deref(), Some("#ideas, Acme"));
}

#[gpui::test]
fn new_event_is_on_the_page_though_not_for_the_open_channel(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let (ws, general) = (f.ws, f.general);
    f.o.shell(|s, window, cx| {
        let access = not_for_you(ChannelUse::Post);
        s.client.pretend_access(ws, general, access);
        s.open_events(window, cx);
    });
    f.click("events-new".into());
    // Only the lounge's chat is left: nothing to pick.
    assert!(f.has("Dialog", "New event") && !f.has("ComboBox", "Channel"));
}

/// The one you made may be in the list by then, or come later.
#[gpui::test]
fn the_keys_are_on_the_event_you_just_made(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let old = f.comes("Board games", 48, false);
    let mut new = an_event("Picnic", OffsetDateTime::now_utc() + Duration::hours(72));
    new.channel_id = f.general;
    let ws = f.ws;
    for listed_first in [true, false] {
        f.o.shell(|s, window, cx| {
            s.client.pretend_events(Some(vec![old.clone()]), &[ws]);
            s.close_events();
            s.open_events(window, cx);
        });
        f.click("events-new".into());
        let both = vec![old.clone(), new.clone()];
        let comes = |s: &mut Shell, cx: &mut Context<Shell>| {
            s.client.pretend_events(Some(both), &[ws]);
            s.events_changed(cx);
        };
        let message = new.message_id;
        let made = |s: &mut Shell, cx: &mut Context<Shell>| {
            let form = s.modal_view::<EventForm>(ModalKind::EventForm).unwrap();
            form.update(cx, |_, cx| cx.emit(EventFormEvent::Made(message)));
        };
        match listed_first {
            true => {
                f.o.shell(|s, _, cx| comes(s, cx));
                f.o.shell(|s, _, cx| made(s, cx));
            }
            false => {
                f.o.shell(|s, _, cx| made(s, cx));
                f.o.shell(|s, _, cx| comes(s, cx));
            }
        }
        f.o.cx.run_until_parked();
        assert!(!f.has("Dialog", "New event"));
        f.o.cx.simulate_keystrokes("enter");
        f.o.cx.run_until_parked();
        assert!(f.has("Heading", "Picnic"), "listed first: {listed_first}");
    }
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
    let notes = tree.with_role("Note").into_iter();
    let mut notes = notes.filter_map(|n| n.label.as_deref());
    assert!(notes.any(|n| n.starts_with("A day and a time, in ")));
    let left =
        f.o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(left, "", "nothing is left to send");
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
        let place = |s: &mut Shell| {
            let now = OffsetDateTime::now_utc();
            s.event_room_of(&event).unwrap().at(&event, now, &s.client)
        };
        let before = place(s);
        let access = not_for_you(ChannelUse::Join);
        s.client.pretend_access(ws, studio.id, access);
        [before, place(s)]
    });
    let place = place.map(|place| place.name);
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

#[gpui::test]
fn its_voice_channel_is_a_press_away_once_people_gather(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.gathers(60);
    assert!(!f.has("Button", "Join lounge, Games"), "an hour before");
    let event = f.gathers(5);
    assert!(f.has("Button", "Join lounge, Games"));
    let join = format!("event-join-{}", event.message_id);
    f.click(join.clone());
    assert!(f.joined().is_empty(), "it only just turned up there");
    f.seen();
    f.click(join);
    assert_eq!(f.joined(), [f.lounge]);
    let lounge = f.lounge;
    room_row::tests::joined(&mut f.o, lounge);
    assert!(!f.has("Button", "Join lounge, Games"), "you're there");
}

#[gpui::test]
fn one_whose_voice_channel_you_may_not_join_offers_no_way_in(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.gathers(5);
    assert!(f.has("Button", "Join lounge, Games"));
    let (ws, lounge) = (f.ws, f.lounge);
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    f.o.shell(|s, _, cx| {
        (s.client).pretend_access(ws, lounge, not_for_you(ChannelUse::Join));
        s.on_event(Some(ClientEvent::ChannelsChanged), cx);
    });
    f.o.hold("j", 1);
    assert!(
        f.joined().is_empty(),
        "nor by its key, on a page open since"
    );
    f.o.shell(|s, _, cx| {
        s.notification_clicked(join_said("Join", &event), cx);
    });
    assert!(!f.has("Button", "Join lounge, Games"));
    assert!(f.joined().is_empty(), "nor from its notification");
    let said = f.o.shell(|s, _, _| {
        let now = OffsetDateTime::now_utc();
        s.event_room_of(&event).unwrap().at(&event, now, &s.client)
    });
    assert_eq!((said.name.as_str(), said.door), ("lounge", Door::OnlySome));
    f.o.shell(|s, _, cx| {
        s.close_events();
        cx.notify();
    });
    f.o.cx.run_until_parked();
    let says = f.o.cx.debug_bounds("event-only-some");
    assert!(says.is_some(), "its card says why");
}

#[gpui::test]
fn one_in_a_voice_channel_you_cant_see_offers_no_way_in(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.lounge = ChannelId::new();
    let event = f.gathers(5);
    assert!(f.has("Button", "Going, Games"), "its card is there");
    let tree = a11y_tree::tree(f.o.cx);
    let mut buttons = tree.with_role("Button").into_iter();
    let joins = |label: &str| label.starts_with("Join ") && label.ends_with(", Games");
    assert!(!buttons.any(|b| b.label.as_deref().is_some_and(joins)));
    let click = join_said("Join", &event);
    f.o.shell(|s, _, cx| s.notification_clicked(click, cx));
    assert!(f.joined().is_empty(), "nor from its notification");
}

/// Its page is open from before people gather until they do.
#[gpui::test]
fn join_comes_to_an_open_page_when_its_time(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let left = Duration::minutes(11) + Duration::milliseconds(1500);
    let event = f.gathers_in(left);
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    let shown = f.has("Button", "Join lounge, Games");
    let time = event.dates[0].starts_at - Duration::minutes(11);
    let wait = time - OffsetDateTime::now_utc();
    assert!(!shown || wait.is_negative(), "too early");
    // The timer's clock is the test's, the event's is the computer's.
    let wait: std::time::Duration = wait.try_into().unwrap_or_default();
    std::thread::sleep(wait + std::time::Duration::from_millis(100));
    (f.o.cx.executor()).advance_clock(std::time::Duration::from_secs(3));
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Join lounge, Games"));
    f.o.cx.simulate_keystrokes("j");
    assert_eq!(f.joined(), [f.lounge]);
    f.o.cx.simulate_keystrokes("escape");
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Join lounge, Games"), "on its row too");
}

/// For you is open while an event starts.
#[gpui::test]
fn a_row_in_activity_says_so_once_its_event_is_on(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.gathers_in(Duration::milliseconds(1500));
    let client = f.o.shell(|s, _, _| s.client.clone());
    f.o.rt
        .block_on(client.pretend_inbox(Some(Vec::new())))
        .unwrap();
    f.o.shell(|s, window, cx| {
        s.on_event(Some(ClientEvent::InboxChanged), cx);
        s.open_activity(window, cx);
    });
    f.o.cx.run_until_parked();
    let soon = f.has("Button", "Join: Coming up: Games");
    let left = event.dates[0].starts_at - OffsetDateTime::now_utc();
    assert!(soon || left.is_negative());
    let wait: std::time::Duration = left.try_into().unwrap_or_default();
    std::thread::sleep(wait + std::time::Duration::from_millis(50));
    (f.o.cx.executor()).advance_clock(std::time::Duration::from_secs(3));
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Join: On now: Games"));
}

/// Listed before its event starts, a row may be drawn only after, as when it's scrolled to.
#[gpui::test]
fn a_row_first_drawn_once_its_event_is_on_says_so(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.gathers_in(Duration::milliseconds(1500));
    let client = f.o.shell(|s, _, _| s.client.clone());
    f.o.rt
        .block_on(client.pretend_inbox(Some(Vec::new())))
        .unwrap();
    // Heard of already, so nothing lists it anew.
    f.o.cx.run_until_parked();
    f.o.shell(|s, window, cx| {
        s.open_activity(window, cx);
        let left = event.dates[0].starts_at - OffsetDateTime::now_utc();
        std::thread::sleep(left.try_into().unwrap_or_default());
    });
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Join: On now: Games"));
}

/// You're in a call elsewhere: joining takes you out of it, so it's said first.
#[gpui::test]
fn a_press_that_said_join_takes_nobody_out_of_a_call(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.gathers(5);
    let elsewhere = f.general;
    room_row::tests::joined(&mut f.o, elsewhere);
    let press = |f: &mut Fx<'_>, said| {
        let click = join_said(said, &event);
        f.o.shell(|s, _, cx| s.notification_clicked(click, cx));
        f.joined()
    };
    assert!(press(&mut f, "Join").is_empty(), "from before the call");
    assert_eq!(press(&mut f, "Switch"), [f.lounge]);
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Switch lounge, Games"), "what J does");
    f.seen();
    f.click("event-row-join-0".into());
    assert_eq!(f.joined(), [f.lounge]);
    assert!(!f.has("Heading", "Games"), "it's no press on the row");
}

/// The button was drawn before the door closed.
#[gpui::test]
fn the_way_in_is_asked_for_again_at_the_press(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.gathers(5);
    let (ws, lounge, other) = (f.ws, f.lounge, f.general);
    let press = |f: &mut Fx<'_>, room| {
        let event = std::sync::Arc::new(event.clone());
        f.o.shell(|s, window, cx| s.event_asks(event, Act::Join(room), window, cx));
        f.joined()
    };
    assert_eq!(press(&mut f, lounge), [lounge]);
    assert!(press(&mut f, other).is_empty(), "it isn't in there");
    f.o.shell(|s, _, _| {
        let access = not_for_you(ChannelUse::Join);
        s.client.pretend_access(ws, lounge, access)
    });
    assert!(press(&mut f, lounge).is_empty());
}

#[gpui::test]
fn new_event_leaves_an_open_page_with_a_timeout(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    assert!(f.has("Button", "New event"));
    let (ws, channels) = (f.ws, [f.general, f.lounge]);
    f.o.shell(|s, _, cx| {
        for channel in channels {
            s.client.pretend_timed_out(ws, channel);
        }
        s.on_event(Some(ClientEvent::PeaceChanged { workspace_id: ws }), cx);
    });
    f.o.cx.run_until_parked();
    assert!(!f.has("Button", "New event"));
}

#[gpui::test]
fn j_joins_from_the_page_and_from_activity_once_a_press(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.gathers(5);
    let hold = |f: &mut Fx<'_>| {
        f.o.hold("j", 2);
        f.joined()
    };
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    f.o.cx.run_until_parked();
    assert_eq!(hold(&mut f), [f.lounge], "from the list");
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Join lounge, Games"));
    assert_eq!(hold(&mut f), [f.lounge], "from the event");
    let client = f.o.shell(|s, _, _| s.client.clone());
    f.o.rt
        .block_on(client.pretend_inbox(Some(Vec::new())))
        .unwrap();
    f.o.shell(|s, window, cx| {
        s.on_event(Some(ClientEvent::InboxChanged), cx);
        s.open_activity(window, cx);
    });
    f.o.cx.run_until_parked();
    assert!(f.has("Button", "Join: Coming up: Games"));
    f.o.cx.simulate_keystrokes("home");
    assert_eq!(hold(&mut f), [f.lounge], "from Activity");
    f.seen();
    f.click("activity-join-1".into());
    assert_eq!(f.joined(), [f.lounge], "and with the mouse");
}

#[gpui::test]
fn join_on_a_notification_goes_to_voice_or_to_whats_become_of_it(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let press = |f: &mut Fx<'_>, event: &EventDto| {
        let click = join_said("Join", event);
        f.o.shell(|s, _, cx| s.notification_clicked(click, cx));
        f.joined()
    };
    let event = f.gathers(5);
    assert_eq!(press(&mut f, &event), [f.lounge]);
    let mut off = event.clone();
    off.cancelled = true;
    off.version += 1;
    f.arrives(off);
    assert!(press(&mut f, &event).is_empty(), "nobody's there any more");
}

#[gpui::test]
fn the_options_of_an_open_event_close_with_their_button(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.comes("Games", 3, true);
    f.o.shell(|s, window, cx| s.open_events(window, cx));
    f.click("event-row-0".into());
    crate::menu_button_tests::toggles(f.o.cx, "event-inside-more");
}

#[gpui::test]
fn your_answer_cant_be_changed_while_its_on_its_way(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    let event = f.comes("Board games", 48, false);
    for busy in [false, true] {
        f.o.shell(|s, _, cx| {
            if busy {
                s.events.asking.insert(event.message_id);
            }
            cx.notify();
        });
        let tree = a11y_tree::tree(f.o.cx);
        for answer in ["Going, Board games", "Interested, Board games"] {
            assert_eq!(tree.labelled(answer).disabled, busy, "{answer}");
        }
    }
}

/// Everything that can be pressed is reached by key.
#[gpui::test]
fn the_events_and_an_open_one_can_be_walked(cx: &mut TestAppContext) {
    let mut f = acme(cx, true);
    f.comes("Board games", 48, true);
    f.o.bring_to_front();
    f.click("open-events".into());
    let wrong = crate::reach_tests::pages::wrongs(f.o.cx);
    assert!(wrong.is_empty(), "the list: {wrong:#?}");
    f.click("open-events".into());
    f.o.cx.simulate_keystrokes("enter");
    f.o.cx.run_until_parked();
    let wrong = crate::reach_tests::pages::wrongs(f.o.cx);
    assert!(wrong.is_empty(), "one: {wrong:#?}");
}
