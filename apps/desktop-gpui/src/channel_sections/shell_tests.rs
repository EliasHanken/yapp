//! The channel list inside the shell: folding, Quiet, menus, the keyboard and dragging.
//! Nothing connects, so what's asked of the server is looked at, not answered.

use gpui::{Modifiers, MouseButton, Pixels, Point, TestAppContext, point, px, size};
use yapp_domain::{
    ChannelId, ChannelKind, ChannelMedium, Level, PasskeyId, Role, SectionId, Standing, Switch,
    Switches, UserId,
};
use yapp_protocol::http::{ListWorkspacesResponse, VoiceStateDto, WorkspaceDto};
use yapp_protocol::passkeys::PasskeyDto;
use yapp_protocol::roles::StandingDto;
use yapp_protocol::sections::SectionDto;

use super::Asked;
use crate::a11y_tree;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, message, open, person, workspace};
use crate::trying_out::Trial;

/// "Home" with `general` and `random` in no section, and in Work `design` and `build`,
/// then Empty.
struct Home {
    dto: WorkspaceDto,
    work: SectionId,
    empty: SectionId,
}

fn home(role: Role) -> Home {
    let mut dto = workspace("Home", role, &["general", "random", "design", "build"]);
    let (work, empty) = (SectionId::new(), SectionId::new());
    dto.sections = vec![
        SectionDto {
            id: work,
            name: "Work".into(),
            channels: dto.channels[2..].iter().map(|c| c.id).collect(),
        },
        SectionDto {
            id: empty,
            name: "Empty".into(),
            channels: Vec::new(),
        },
    ];
    Home { dto, work, empty }
}

impl Home {
    fn channel(&self, name: &str) -> ChannelId {
        let mut channels = self.dto.channels.iter();
        channels.find(|c| c.name == name).expect("a channel").id
    }

    fn open<'a>(&self, cx: &'a mut TestAppContext) -> Opened<'a> {
        let design = self.channel("design");
        let hello = message(design, 1, &person("Mira"), "hello");
        let mut o = open(cx, vec![self.dto.clone()], vec![hello]);
        o.shell(|s, _, cx| {
            s.client.pretend_server_has_sections_for_tests();
            cx.notify();
        });
        o
    }
}

/// The names of the channels and the parts of the list, as a screen reader hears them.
fn listed(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let labels = tree.nodes.iter().filter_map(|n| n.label.clone());
    labels
        .filter(|l| {
            ["Channel ", "Section ", "Quiet"]
                .iter()
                .any(|p| l.starts_with(p))
        })
        .collect()
}

/// What has the keys, as a screen reader hears it.
fn focused(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let on = tree.focus?;
    tree.nodes.into_iter().find(|n| n.key == on)?.label
}

fn toast(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| s.toasts.showing().map(|(said, _)| said.to_string()))
}

/// Put `user` in the voice channel `channel`.
fn seat(o: &mut Opened<'_>, user: UserId, channel: ChannelId) {
    o.shell(|s, _, cx| {
        s.client.pretend_my_seat(VoiceStateDto {
            user_id: user,
            channel_id: channel,
            self_mute: false,
            self_deaf: false,
            sharing: None,
            camera: false,
            terminal: None,
            aside: None,
            muted_by_staff: false,
            second_share: None,
        });
        cx.notify();
    });
}

fn asked(o: &mut Opened<'_>) -> Vec<Asked> {
    o.shell(|s, _, _| std::mem::take(&mut s.channel_list.asked))
}

/// Where what's drawn as `selector` is: `down` of the way from its top to its bottom.
fn at(o: &mut Opened<'_>, selector: String, down: f32) -> Point<Pixels> {
    // Kept for the test's life: the map of what's drawn takes a static name.
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    let bounds = o.cx.debug_bounds(selector);
    let bounds = bounds.unwrap_or_else(|| panic!("{selector} isn't drawn"));
    point(bounds.center().x, bounds.top() + bounds.size.height * down)
}

fn row(o: &mut Opened<'_>, channel: ChannelId, down: f32) -> Point<Pixels> {
    at(o, format!("channel-row-{channel}"), down)
}

fn header(o: &mut Opened<'_>, section: SectionId, down: f32) -> Point<Pixels> {
    at(o, format!("section-{section}"), down)
}

fn carry(o: &mut Opened<'_>, from: Point<Pixels>, to: Point<Pixels>) {
    let left = MouseButton::Left;
    o.cx.simulate_mouse_down(from, left, Modifiers::none());
    for at in [from + point(px(4.0), px(0.0)), to, to] {
        o.cx.simulate_mouse_move(at, left, Modifiers::none());
        o.cx.run_until_parked();
    }
}

fn let_go(o: &mut Opened<'_>, at: Point<Pixels>) {
    o.cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    o.cx.run_until_parked();
}

#[gpui::test]
fn a_member_folds_a_section_and_it_still_says_whats_unread(cx: &mut TestAppContext) {
    let home = home(Role::Member);
    let mut o = home.open(cx);
    let all = [
        "Channel general, open",
        "Channel random",
        "Section Work",
        "Channel design, 1 unread",
        "Channel build",
    ];
    assert_eq!(listed(&mut o), all, "no empty section for a member");
    o.tab_to("Section Work");
    o.press("enter");
    let folded = [
        "Channel general, open",
        "Channel random",
        "Section Work, 1 unread",
    ];
    assert_eq!(listed(&mut o), folded);
    // A reload before it's written doesn't open it again, and one after neither.
    o.shell(|s, _, cx| s.channels_changed(cx));
    assert_eq!(listed(&mut o), folded);
    let work = home.work;
    assert!(o.until(|s| {
        let sections = s.client.sections(s.workspaces[0].id).unwrap();
        sections.iter().any(|s| s.id == work && s.folded)
    }));

    // Stepping leaves out what's folded away; looking for something unread doesn't.
    o.cx.simulate_keystrokes("alt-down alt-down");
    let general = home.channel("general");
    assert_eq!(o.shell(|s, _, _| s.channel), Some(general), "round again");
    o.cx.simulate_keystrokes("alt-shift-down");
    let design = home.channel("design");
    assert_eq!(o.shell(|s, _, _| s.channel), Some(design));
    assert!(
        listed(&mut o)
            .iter()
            .any(|l| l.starts_with("Channel design")),
        "the one you're in shows, folded or not"
    );
}

#[gpui::test]
fn someone_who_doesnt_manage_channels_isnt_offered_to_arrange_them(cx: &mut TestAppContext) {
    let home = home(Role::Moderator);
    let mut o = home.open(cx);
    let (design, general) = (home.channel("design"), home.channel("general"));
    assert_eq!(o.shell(|s, _, _| s.arrange_facts(design)), None);
    let (from, to) = (row(&mut o, design, 0.5), row(&mut o, general, 0.2));
    carry(&mut o, from, to);
    let_go(&mut o, to);
    assert!(asked(&mut o).is_empty());
    let tree = a11y_tree::tree(o.cx);
    assert!(!tree.has("Button", "Menu for Work"));
}

#[gpui::test]
fn on_a_server_without_sections_nothing_offers_to_arrange(cx: &mut TestAppContext) {
    let mut dto = home(Role::Owner).dto;
    dto.sections.clear();
    let design = dto.channels[2].id;
    let mut o = open(cx, vec![dto], vec![]);
    assert_eq!(listed(&mut o).len(), 4, "the flat list");
    assert_eq!(o.shell(|s, _, _| s.arrange_facts(design)), None);
}

#[gpui::test]
fn the_keyboard_moves_a_channel_and_a_section(cx: &mut TestAppContext) {
    let home = home(Role::Admin);
    let mut o = home.open(cx);
    let [general, random, design, build] =
        ["general", "random", "design", "build"].map(|n| home.channel(n));
    o.tab_to("Channel general, open");
    o.cx.simulate_keystrokes("cmd-shift-up");
    assert!(asked(&mut o).is_empty(), "it's first already");
    // The second press comes while the first is on its way.
    o.cx.simulate_keystrokes("cmd-shift-down cmd-shift-down");
    assert_eq!(asked(&mut o), [Asked::Channel(general, None, None)]);
    assert!(o.until(|s| !s.channel_list.changing));

    o.tab_to("Channel build");
    o.cx.simulate_keystrokes("cmd-shift-up");
    let up = Asked::Channel(build, Some(home.work), Some(design));
    assert_eq!(asked(&mut o), [up]);
    assert!(o.until(|s| !s.channel_list.changing));

    o.tab_to("Section Work");
    o.cx.simulate_keystrokes("cmd-shift-down");
    assert_eq!(asked(&mut o), [Asked::Section(home.work, None)]);
    assert!(o.until(|s| !s.channel_list.changing));

    // To another section from its menu: Move is the last row there.
    o.tab_to("Channel random");
    o.cx.simulate_keystrokes("shift-f10 end enter");
    let tree = a11y_tree::tree(o.cx);
    let choices = tree.children_of(tree.labelled("Move #random"));
    let choices = (choices.iter()).filter(|n| n.role.starts_with("MenuItem"));
    let menu: Vec<_> = choices.filter_map(|n| n.label.clone()).collect();
    let there = ["Up", "In no section", "Work", "Empty", "New section"];
    assert_eq!(menu.len(), there.len(), "{menu:?}");
    for (row, says) in menu.iter().zip(there) {
        assert!(row.starts_with(says), "{row}");
    }
    o.cx.simulate_keystrokes("down down enter");
    let to_work = Asked::Channel(random, Some(home.work), None);
    assert_eq!(asked(&mut o), [to_work]);
}

#[gpui::test]
fn a_sections_menu_opens_from_the_keyboard_and_asks_before_deleting(cx: &mut TestAppContext) {
    let home = home(Role::Owner);
    let mut o = home.open(cx);
    // Its ⋯ says whose it is, and opens the same menu.
    o.tab_to("Menu for Work");
    o.press("enter");
    o.cx.simulate_keystrokes("escape");
    o.tab_to("Section Work");
    o.cx.simulate_keystrokes("shift-f10 end enter");
    a11y_tree::tree(o.cx).labelled("Delete the section Work?");
    o.cx.simulate_keystrokes("escape");
    o.cx.simulate_keystrokes("shift-f10 home enter");
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::SectionName)));
    a11y_tree::tree(o.cx).labelled("Rename the section");
    // A name that can't be is said out loud.
    o.cx.simulate_keystrokes("cmd-a backspace enter");
    let tree = a11y_tree::tree(o.cx);
    let said = tree
        .with_role("Alert")
        .into_iter()
        .filter_map(|n| n.label.clone());
    assert_eq!(said.collect::<Vec<_>>(), ["Section name is empty."]);
    o.cx.simulate_keystrokes("escape");
    assert!(!o.shell(|s, _, _| s.modal_is(ModalKind::SectionName)));
}

#[gpui::test]
fn dragging_puts_a_channel_where_the_line_is(cx: &mut TestAppContext) {
    let home = home(Role::Admin);
    let mut o = home.open(cx);
    let [general, random, design, build] =
        ["general", "random", "design", "build"].map(|n| home.channel(n));
    let work = Some(home.work);

    // Below the middle of a row is after it.
    for (to, down, expected) in [
        (build, 0.2, Asked::Channel(general, work, Some(build))),
        (build, 0.8, Asked::Channel(general, work, None)),
        (random, 0.8, Asked::Channel(general, None, None)),
    ] {
        let (from, to) = (row(&mut o, general, 0.5), row(&mut o, to, down));
        carry(&mut o, from, to);
        let_go(&mut o, to);
        assert_eq!(asked(&mut o), [expected]);
        assert!(o.until(|s| !s.channel_list.changing));
    }
    // On a section's name is into it, first; an empty one too.
    for (section, before) in [(home.work, Some(design)), (home.empty, None)] {
        let (from, to) = (row(&mut o, general, 0.5), header(&mut o, section, 0.5));
        carry(&mut o, from, to);
        let_go(&mut o, to);
        let into = Asked::Channel(general, Some(section), before);
        assert_eq!(asked(&mut o), [into]);
        assert!(o.until(|s| !s.channel_list.changing));
    }
    // Where it is already, nothing is asked.
    let (from, to) = (row(&mut o, general, 0.5), row(&mut o, random, 0.2));
    carry(&mut o, from, to);
    let_go(&mut o, to);
    assert!(asked(&mut o).is_empty());
}

#[gpui::test]
fn dragging_a_section_moves_all_of_it_and_escape_calls_it_off(cx: &mut TestAppContext) {
    let home = home(Role::Admin);
    let mut o = home.open(cx);
    let (from, to) = (
        header(&mut o, home.empty, 0.5),
        header(&mut o, home.work, 0.2),
    );
    carry(&mut o, from, to);
    o.cx.simulate_keystrokes("escape");
    let_go(&mut o, to);
    assert!(asked(&mut o).is_empty());

    carry(&mut o, from, to);
    let_go(&mut o, to);
    let first = Asked::Section(home.empty, Some(home.work));
    assert_eq!(asked(&mut o), [first]);
}

#[gpui::test]
fn a_press_that_slips_a_little_opens_the_channel(cx: &mut TestAppContext) {
    let home = home(Role::Admin);
    let mut o = home.open(cx);
    let build = home.channel("build");
    o.tab_to("Section Work");
    let from = row(&mut o, build, 0.5);
    let near = from + point(px(4.0), px(0.0));
    let left = MouseButton::Left;
    o.cx.simulate_mouse_down(from, left, Modifiers::none());
    o.cx.simulate_mouse_move(near, left, Modifiers::none());
    let_go(&mut o, near);
    assert_eq!(o.shell(|s, _, _| s.channel), Some(build));
    assert!(asked(&mut o).is_empty());
    // As a click does, it puts the caret in the message box.
    o.cx.simulate_input("hi");
    let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(written, "hi");
}

/// The first the app hears of it, the pointer is far already: that opens nothing.
#[gpui::test]
fn a_quick_flick_of_a_channel_is_no_press(cx: &mut TestAppContext) {
    let home = home(Role::Admin);
    let mut o = home.open(cx);
    let (build, design) = (home.channel("build"), home.channel("design"));
    let open = o.shell(|s, _, _| s.channel);
    let (from, to) = (row(&mut o, build, 0.5), row(&mut o, design, 0.2));
    let left = MouseButton::Left;
    o.cx.simulate_mouse_down(from, left, Modifiers::none());
    o.cx.simulate_mouse_move(to, left, Modifiers::none());
    o.cx.run_until_parked();
    let_go(&mut o, to);
    assert_eq!(o.shell(|s, _, _| s.channel), open, "opened");
}

#[gpui::test]
fn quiet_is_turned_on_from_the_workspaces_menu_and_opening_brings_back(cx: &mut TestAppContext) {
    let home = home(Role::Member);
    let mut o = home.open(cx);
    let build = home.channel("build");
    // What nobody opened for a while, as the cache would say.
    let gather = |o: &mut Opened<'_>| {
        o.shell(|s, _, cx| {
            let held = s.channel_list.held.values_mut();
            held.for_each(|h| h.unopened = [build].into());
            cx.notify();
        })
    };
    gather(&mut o);
    assert!(!listed(&mut o).iter().any(|l| l.starts_with("Quiet")));

    o.tab_to("Home, workspace menu");
    o.press("enter");
    o.cx.simulate_keystrokes("end up enter");
    assert!(o.shell(|s, _, _| s.channel_list.quiet()));
    gather(&mut o);
    let now = listed(&mut o);
    assert_eq!(now.last().map(String::as_str), Some("Quiet, 1 channel"));
    assert!(!now.contains(&"Channel build".to_owned()));

    o.tab_to("Quiet, 1 channel");
    o.press("enter");
    assert_eq!(listed(&mut o).last().unwrap(), "Channel build");
    o.shell(|s, _, cx| s.select_channel(build, cx));
    let now = listed(&mut o);
    assert!(!now.iter().any(|l| l.starts_with("Quiet")), "{now:?}");
    assert_eq!(now.last().unwrap(), "Channel build, open", "back in Work");
}

#[gpui::test]
fn dragging_someone_in_a_voice_room_never_moves_the_room(cx: &mut TestAppContext) {
    let mut home = home(Role::Admin);
    for channel in &mut home.dto.channels[..2] {
        channel.medium = ChannelMedium::Voice;
    }
    let mut o = home.open(cx);
    let [general, random] = ["general", "random"].map(|n| home.channel(n));
    let (ws, kim) = (home.dto.id, person("Kim"));
    o.rt.block_on(o.cache.store_user(kim.clone()))
        .expect("kept");
    let me = Standing::before_roles(Role::Admin);
    o.shell(|s, _, _| s.client.pretend_hosting(ws, me, false));
    seat(&mut o, kim.id, general);
    let drag_kim = |o: &mut Opened<'_>| {
        let from = at(o, format!("in-voice-{}", kim.id), 0.5);
        let to = row(o, random, 0.8);
        carry(o, from, to);
        let_go(o, to);
    };

    drag_kim(&mut o);
    assert!(asked(&mut o).is_empty(), "their role isn't known yet");
    for level in [Level::Owner, Level::Member] {
        o.shell(|s, _, cx| {
            s.member_roles.arrived_for_tests(ws, &[(kim.id, level)]);
            cx.notify();
        });
        drag_kim(&mut o);
        assert!(asked(&mut o).is_empty(), "{level:?}");
        if level == Level::Owner {
            assert_eq!(toast(&mut o), None, "nobody was moved");
        }
    }
    // Offline it fails, and says so: it was Kim that was to move.
    assert!(o.until(|s| {
        let said = s.toasts.showing();
        said.is_some_and(|(said, _)| said.starts_with("Kim wasn't moved"))
    }));

    let (from, to) = (row(&mut o, general, 0.5), row(&mut o, random, 0.8));
    carry(&mut o, from, to);
    let_go(&mut o, to);
    let last = Asked::Channel(general, None, None);
    assert_eq!(asked(&mut o), [last], "by its own row it still moves");
}

#[gpui::test]
fn a_folded_section_still_shows_the_voice_room_youre_in(cx: &mut TestAppContext) {
    let mut home = home(Role::Member);
    home.dto.channels[3].medium = ChannelMedium::Voice;
    let mut o = home.open(cx);
    let me = o.shell(|s, _, _| s.client.user_id());
    let rooms = |o: &mut Opened<'_>| {
        let tree = a11y_tree::tree(o.cx);
        let labels = tree.nodes.iter().filter_map(|n| n.label.as_ref());
        labels.filter(|l| l.starts_with("Voice channel")).count()
    };
    o.tab_to("Section Work");
    o.press("enter");
    assert_eq!(rooms(&mut o), 0, "you aren't in it");
    seat(&mut o, me, home.channel("build"));
    assert_eq!(rooms(&mut o), 1);
    at(&mut o, format!("in-voice-{me}"), 0.5);
    let design = listed(&mut o).iter().any(|l| l.contains("design"));
    assert!(!design, "the rest stays folded away");
}

#[gpui::test]
fn a_drag_while_another_change_is_under_way_says_so(cx: &mut TestAppContext) {
    let home = home(Role::Admin);
    let mut o = home.open(cx);
    let [general, random] = ["general", "random"].map(|n| home.channel(n));
    o.shell(|s, _, _| s.channel_list.changing = true);
    o.tab_to("Channel general, open");
    o.cx.simulate_keystrokes("cmd-shift-down");
    assert_eq!(toast(&mut o), None, "a held key is no news");

    let (from, to) = (row(&mut o, general, 0.5), row(&mut o, random, 0.8));
    carry(&mut o, from, to);
    let_go(&mut o, to);
    assert!(asked(&mut o).is_empty());
    let still = "Still saving the last change. Try again in a moment.";
    assert_eq!(toast(&mut o).as_deref(), Some(still));
}

#[gpui::test]
fn the_keys_go_to_the_section_their_channel_was_folded_into(cx: &mut TestAppContext) {
    let mut home = home(Role::Admin);
    let mut o = home.open(cx);
    let mut to_work = |o: &mut Opened<'_>, name: &str| {
        let channel = home.channel(name);
        home.dto.sections[0].channels.push(channel);
        let held = o.cache.upsert_directory(vec![home.dto.clone()], Vec::new());
        o.rt.block_on(held).expect("kept");
        o.shell(|s, _, cx| {
            s.channels_changed(cx);
            cx.notify();
        });
    };
    o.tab_to("Channel general, open");
    to_work(&mut o, "general");
    assert_eq!(focused(&mut o).as_deref(), Some("Channel general, open"));

    o.tab_to("Section Work");
    o.press("enter");
    o.tab_to("Channel random");
    to_work(&mut o, "random");
    let on = focused(&mut o).expect("something has the keys");
    assert!(on.starts_with("Section Work"), "{on}");
    o.press("enter");
    assert!(listed(&mut o).contains(&"Channel random".to_owned()));
}

/// What a custom role gives counts, whatever the built-in role.
#[gpui::test]
fn a_role_that_manages_channels_is_offered_to_arrange_them(cx: &mut TestAppContext) {
    let mut home = home(Role::Member);
    home.dto.standing = Some(StandingDto {
        level: Level::Staff,
        switches: vec![Switch::ManageChannels],
        roles: Vec::new(),
    });
    let mut o = home.open(cx);
    let [general, random] = ["general", "random"].map(|n| home.channel(n));
    assert!(o.shell(|s, _, _| s.arrange_facts(general)).is_some());
    let empty = "Section Empty".to_owned();
    assert!(listed(&mut o).contains(&empty), "there to be filled");
    let (from, to) = (row(&mut o, general, 0.5), row(&mut o, random, 0.8));
    carry(&mut o, from, to);
    let_go(&mut o, to);
    let last = Asked::Channel(general, None, None);
    assert_eq!(asked(&mut o), [last]);
}

/// Trying out a role, the private channels are gone, and with them the sections that hold
/// nothing else. No terminal is shared meanwhile, and a question about an added passkey
/// waits; when it's over, all of it is back.
#[gpui::test]
fn trying_out_a_role_shows_the_sections_it_would(cx: &mut TestAppContext) {
    let mut home = home(Role::Admin);
    for channel in &mut home.dto.channels[2..] {
        channel.kind = ChannelKind::Private;
    }
    let mut o = home.open(cx);
    let work = "Section Work".to_owned();
    assert!(listed(&mut o).contains(&work));
    let trial = Trial {
        workspace: home.dto.id,
        standing: Standing::said(Role::Member, Level::Member, Switches::NONE),
        roles: Vec::new(),
        who: "a Member".into(),
    };
    let (asks, no_terminal) = o.shell(|s, window, cx| {
        s.try_out(trial, window, cx);
        s.window_active = true;
        let added = PasskeyDto {
            id: PasskeyId::new(),
            name: "Desk".into(),
            created_at: time::OffsetDateTime::UNIX_EPOCH,
            last_used_at: None,
            works: true,
        };
        s.client.pretend_passkeys(true, Some(vec![added]));
        s.ask_about_added_passkey(window, cx);
        (s.confirming.is_some(), s.no_terminal_while_trying_out())
    });
    assert_eq!((asks, no_terminal), (false, true));
    let theirs = listed(&mut o);
    assert!(
        !theirs.iter().any(|l| l.starts_with("Section")),
        "{theirs:?}"
    );

    let (asks, no_terminal) = o.shell(|s, window, cx| {
        s.stop_trying_out(window, cx);
        (
            s.confirming.take().is_some(),
            s.no_terminal_while_trying_out(),
        )
    });
    assert_eq!((asks, no_terminal), (true, false));
    assert!(listed(&mut o).contains(&work));
}

/// Tab goes down the list as it's drawn, over the sections' names, and back up.
#[gpui::test]
fn tab_walks_the_list_with_its_sections(cx: &mut TestAppContext) {
    let home = home(Role::Admin);
    let mut o = home.open(cx);
    let down = [
        "Channel general, open",
        "Channel random",
        "Section Work",
        "Menu for Work",
        "Channel design, 1 unread",
        "Channel build",
        "Section Empty",
        "Menu for Empty",
    ];
    o.tab_to(down[0]);
    for next in &down[1..] {
        o.cx.simulate_keystrokes("tab");
        assert_eq!(focused(&mut o).as_deref(), Some(*next));
    }
    for back in down.iter().rev().skip(1) {
        o.cx.simulate_keystrokes("shift-tab");
        assert_eq!(focused(&mut o).as_deref(), Some(*back));
    }
    // What's folded away is passed over.
    o.tab_to("Section Work");
    o.press("enter");
    for next in ["Menu for Work", "Section Empty"] {
        o.cx.simulate_keystrokes("tab");
        assert_eq!(focused(&mut o).as_deref(), Some(next));
    }
}

/// Under the last section it would look like one of its channels.
#[gpui::test]
fn starting_a_room_isnt_part_of_the_last_section(cx: &mut TestAppContext) {
    let mut home = home(Role::Member);
    home.dto.may_start_rooms = true;
    let above = |dto: WorkspaceDto, last: &'static str, cx: &mut TestAppContext| {
        let mut o = open(cx, vec![dto.clone()], Vec::new());
        let client = o.shell(|s, _, _| s.client.clone());
        client.pretend_server_has_rooms();
        client.pretend_server_has_sections_for_tests();
        let listed = client.list_for_tests(ListWorkspacesResponse {
            workspaces: vec![dto],
            direct: Vec::new(),
        });
        o.rt.block_on(listed).expect("listed");
        o.shell(|s, _, cx| s.channels_changed(cx));
        let start = o.cx.debug_bounds("start-room").expect("offered");
        start.top() - o.cx.debug_bounds(last).expect("drawn").bottom()
    };
    let gap = above(home.dto.clone(), "row-build", cx);
    assert!(gap > px(20.0), "{gap:?}");
    home.dto.sections.clear();
    let gap = above(home.dto, "row-build", cx);
    assert!(
        gap < px(4.0),
        "without sections it follows the channels: {gap:?}"
    );
}

/// Room for a shaky hand or a trackpad, without pushing the list apart.
#[gpui::test]
fn the_buttons_beside_the_headings_are_24_wide_and_the_headings_stay_put(cx: &mut TestAppContext) {
    let home = home(Role::Owner);
    let mut o = home.open(cx);
    o.shell(|s, _, cx| {
        s.friends_shown = true;
        cx.notify();
    });
    o.cx.run_until_parked();
    for (heading, button) in [
        ("heading-Channels", "new-channel"),
        ("heading-Direct messages", "new-direct"),
        ("heading-Friends", "add-friend"),
    ] {
        let heading = o.cx.debug_bounds(heading).expect("drawn");
        let bounds = o.cx.debug_bounds(button).expect("offered");
        assert_eq!(bounds.size, size(px(24.0), px(24.0)), "{button}");
        // As it was when the button was 20: 4 above and below it, and 8 after it.
        assert_eq!(heading.size.height, px(28.0), "beside {button}");
        let icon = point(heading.right() - px(18.0), heading.center().y);
        assert_eq!(bounds.center(), icon, "{button}");
    }
}
