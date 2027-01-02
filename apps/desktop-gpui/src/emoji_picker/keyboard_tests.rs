//! The picker with the keys only: GIFs, emoji and stickers.

use gpui::TestAppContext;
use yapp_domain::Role;

use super::{EmojiPicker, Kind};
use crate::a11y_tree;
use crate::composer::ComposeTarget;
use crate::gif_shelf::testing::gif;
use crate::shell::ModalKind;
use crate::shell_fixture::{Opened, open, workspace};

/// #general with the caret in its message box.
fn writing(cx: &mut TestAppContext) -> Opened<'_> {
    let home = workspace("Home", Role::Owner, &["general"]);
    let mut o = open(cx, vec![home], vec![]);
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o
}

/// The open picker.
fn picker(o: &mut Opened<'_>) -> gpui::Entity<EmojiPicker> {
    o.shell(|s, _, _| s.modal_view(ModalKind::Emoji))
        .expect("the picker is open")
}

/// The picker on `kind`, over the message box.
fn picking(cx: &mut TestAppContext, kind: Kind) -> Opened<'_> {
    let mut o = writing(cx);
    o.shell(|s, window, cx| {
        let target = super::EmojiTarget::Composer(ComposeTarget::Channel);
        s.open_picker(target, kind, window, cx)
    });
    o
}

/// The picker on GIFs that have arrived, the third under the first and the fourth under
/// the second.
fn picking_gifs(cx: &mut TestAppContext) -> Opened<'_> {
    let mut o = picking(cx, Kind::Gifs);
    let shelf = picker(&mut o).read_with(o.cx, |p, _| p.gifs.clone().expect("GIFs"));
    let found = ["Cat", "Dog", "Owl", "Fox"].map(|name| gif(name, 100, 100));
    shelf.update(o.cx, |s, cx| s.pretend_found(found.to_vec(), None, cx));
    o.cx.run_until_parked();
    o
}

/// What the keys are on: the lit one of a grid, else what has focus.
fn on(o: &mut Opened<'_>) -> String {
    let tree = a11y_tree::tree(o.cx);
    let key = tree.active.or(tree.focus);
    let node = tree
        .nodes
        .into_iter()
        .find(|n| Some(&n.key) == key.as_ref());
    node.and_then(|n| n.label.or(n.placeholder))
        .unwrap_or_default()
}

/// What the keys are on after each of `keys`.
fn walk(o: &mut Opened<'_>, keys: &[&str]) -> Vec<String> {
    (keys.iter())
        .map(|key| {
            o.cx.simulate_keystrokes(key);
            on(o)
        })
        .collect()
}

/// The GIF waiting above the message box.
fn drafted(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, _| {
        s.draft_gif(ComposeTarget::Channel)
            .map(|d| d.gif.title.clone())
    })
}

#[gpui::test]
fn arrows_walk_the_gifs_by_where_they_are(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    assert_eq!(
        walk(&mut o, &["down", "right", "down", "left", "up"]),
        ["Cat", "Dog", "Fox", "Owl", "Cat"]
    );
    assert_eq!(walk(&mut o, &["end", "home"]), ["Fox", "Cat"]);
    walk(&mut o, &["up"]);
    let searching = o.shell(|s, window, cx| {
        let picker = s.modal_view::<EmojiPicker>(ModalKind::Emoji).unwrap();
        gpui::Focusable::focus_handle(picker.read(cx), cx).is_focused(window)
    });
    assert!(searching, "up from the first row is the search box");
}

#[gpui::test]
fn enter_puts_the_gif_in_the_message_and_the_keys_with_it(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    walk(&mut o, &["down", "right"]);
    o.press("enter");
    assert_eq!(drafted(&mut o).as_deref(), Some("Dog"));
    let writing = o.shell(|s, window, cx| {
        !s.has_modal()
            && gpui::Focusable::focus_handle(s.composer.input.read(cx), cx).is_focused(window)
    });
    assert!(writing, "back in the message box, to write under it");
}

#[gpui::test]
fn command_s_stars_the_gif_and_takes_the_star_back(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    walk(&mut o, &["down", "cmd-s"]);
    assert_eq!(starred(&mut o), ["Cat"]);
    assert_eq!(on(&mut o), "Cat, starred", "and the keys stay on it");
    walk(&mut o, &["ctrl-s"]);
    assert_eq!(starred(&mut o), Vec::<String>::new());
}

#[gpui::test]
fn a_letter_in_the_grid_goes_on_searching(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    walk(&mut o, &["down", "p", "a"]);
    let shelf = picker(&mut o).read_with(o.cx, |p, _| p.gifs.clone().expect("GIFs"));
    let typed = shelf.read_with(o.cx, |s, cx| s.search_text(cx));
    assert_eq!(typed, "pa");
}

#[gpui::test]
fn tab_goes_round_in_the_picker_with_one_stop_for_each_row_and_the_grid(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    let mut round = walk(&mut o, &["tab"; 4]);
    assert_eq!(walk(&mut o, &["tab"; 4]), round, "and round again");
    round.sort();
    assert_eq!(round, ["Cat", "GIFs", "Search Tests", "Trending"]);
    assert!(o.shell(|s, _, _| s.modal_is(ModalKind::Emoji)));
}

/// Tab to `name`, which one of the rows is on.
fn tab_to(o: &mut Opened<'_>, name: &str) {
    let on_it = (0..8).any(|_| walk(o, &["tab"]) == [name]);
    assert!(on_it, "Tab reaches {name}");
}

#[gpui::test]
fn arrows_turn_to_the_next_kind_and_stay_on_the_kinds(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    tab_to(&mut o, "GIFs");
    assert_eq!(
        walk(&mut o, &["left", "left", "home", "left", "end", "right"]),
        ["Stickers", "Emoji", "All", "All", "GIFs", "GIFs"]
    );
    walk(&mut o, &["left"]);
    assert!(a11y_tree::tree(o.cx).has("Dialog", "Stickers"), "it shows");
}

#[gpui::test]
fn arrows_go_through_the_gifs_sections_and_the_emojis_categories(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    tab_to(&mut o, "Trending");
    assert_eq!(walk(&mut o, &["right", "end"]), ["Favorites", "Recent"]);

    let mut o = picking(cx, Kind::Emoji);
    let first = super::group_name(super::Group::SmileysAndEmotion);
    tab_to(&mut o, first);
    let below = walk(&mut o, &["right", "down"]);
    assert_eq!(below[0], super::group_name(super::Group::PeopleAndBody));
    let people = super::emoji::in_group(super::Group::PeopleAndBody);
    let names: Vec<&str> = people.map(|e| e.name()).collect();
    assert_eq!(names.first(), Some(&below[1].as_str()), "down to them");
    tab_to(&mut o, "Skin tone: default");
    assert_ne!(walk(&mut o, &["right"]), ["Skin tone: default"]);
}

#[gpui::test]
fn the_kinds_have_numbers_while_it_is_open(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    for (keys, name) in [
        ("cmd-1", "Emoji and stickers"),
        ("ctrl-2", "Emoji"),
        ("cmd-3", "Stickers"),
        ("ctrl-4", "GIFs"),
    ] {
        walk(&mut o, &[keys]);
        assert!(
            a11y_tree::tree(o.cx).has("Dialog", name),
            "{keys} is {name}"
        );
    }
}

#[gpui::test]
fn emoji_go_nine_to_a_row(cx: &mut TestAppContext) {
    let mut o = picking(cx, Kind::Emoji);
    let first = walk(&mut o, &["down"]).remove(0);
    let ninth_on = walk(&mut o, &["right"; 8]).pop();
    walk(&mut o, &["home", "down"]);
    let below = on(&mut o);
    let at = |name: &str| {
        let group = super::emoji::in_group(super::Group::SmileysAndEmotion);
        group.map(|e| e.name()).position(|n| n == name)
    };
    assert_eq!(at(&first), Some(0));
    assert_eq!(ninth_on.and_then(|n| at(&n)), Some(8));
    assert_eq!(at(&below), Some(9));
    o.press("enter");
    let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert!(!written.is_empty(), "it's in the message");
}

#[gpui::test]
fn the_grid_scrolls_to_what_the_keys_are_on(cx: &mut TestAppContext) {
    let mut o = picking(cx, Kind::Emoji);
    walk(&mut o, &["down", "end"]);
    let picker = picker(&mut o);
    let hidden = picker.read_with(o.cx, |p, _| p.grid.hidden());
    assert!(!hidden, "the last emoji is in view");
    walk(&mut o, &["home"]);
    assert!(!picker.read_with(o.cx, |p, _| p.grid.hidden()));
}

#[gpui::test]
fn stickers_go_from_shelf_to_shelf_and_enter_sends(cx: &mut TestAppContext) {
    let mut o = picking(cx, Kind::Stickers);
    let shelves = picker(&mut o).read_with(o.cx, |p, _| p.stickers.clone().expect("stickers"));
    shelves.update(o.cx, |s, cx| {
        s.pretend_stickers(&[&["Hi", "Bye"], &["Mine"]], cx)
    });
    o.cx.run_until_parked();
    assert_eq!(
        walk(&mut o, &["down", "right", "down", "up"]),
        ["Hi", "Bye", "Mine", "Hi"]
    );
    o.press("enter");
    assert!(!o.shell(|s, _, _| s.has_modal()), "sent, and closed");
}

#[gpui::test]
fn command_shift_g_opens_the_gifs_and_closes_them(cx: &mut TestAppContext) {
    for keys in ["cmd-shift-g", "ctrl-shift-g"] {
        let mut o = writing(cx);
        o.cx.simulate_keystrokes(keys);
        assert!(a11y_tree::tree(o.cx).has("Dialog", "GIFs"), "{keys}");
        o.cx.simulate_keystrokes(keys);
        assert!(!o.shell(|s, _, _| s.has_modal()), "{keys} again");
    }
}

#[gpui::test]
fn command_enter_sends_the_gif_with_whats_written(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    o.shell(|s, _, cx| {
        s.composer
            .input
            .update(cx, |input, cx| input.set_text("look", cx))
    });
    assert_eq!(o.shell(|s, _, _| s.composer_notice.clone()), None);
    walk(&mut o, &["down", "cmd-enter"]);
    assert!(!o.shell(|s, _, _| s.has_modal()));
    // Offline here, so it says it wasn't sent, and both are in the message still.
    assert!(o.until(|s| s.composer_notice.is_some()));
    assert_eq!(drafted(&mut o).as_deref(), Some("Cat"));
    let written = o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned());
    assert_eq!(written, "look");
}

/// What's in the message box.
fn written(o: &mut Opened<'_>) -> String {
    o.shell(|s, _, cx| s.composer.input.read(cx).text().to_owned())
}

#[gpui::test]
fn enter_held_on_a_gif_only_puts_it_in_the_message(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    walk(&mut o, &["down"]);
    o.hold("enter", 3);
    o.run_jobs();
    assert_eq!(drafted(&mut o).as_deref(), Some("Cat"));
    let said = o.shell(|s, _, _| s.composer_notice.clone());
    assert_eq!(said, None, "nothing was sent");
}

/// The picker's stickers have arrived, over a message that says "look".
fn picking_stickers<'a>(cx: &'a mut TestAppContext, names: &[&[&str]]) -> Opened<'a> {
    let mut o = picking(cx, Kind::Stickers);
    let shelves = picker(&mut o).read_with(o.cx, |p, _| p.stickers.clone().expect("stickers"));
    shelves.update(o.cx, |s, cx| s.pretend_stickers(names, cx));
    o.shell(|s, _, cx| {
        let input = s.composer.input.clone();
        input.update(cx, |input, cx| input.set_text("look", cx))
    });
    o
}

#[gpui::test]
fn enter_held_on_a_sticker_sends_it_and_not_whats_written(cx: &mut TestAppContext) {
    let mut o = picking_stickers(cx, &[&["Hi"], &[]]);
    walk(&mut o, &["down"]);
    o.hold("enter", 3);
    assert!(!o.shell(|s, _, _| s.has_modal()), "sent, and closed");
    assert_eq!(written(&mut o), "look");
}

#[gpui::test]
fn enter_held_in_the_search_box_picks_one_emoji(cx: &mut TestAppContext) {
    let mut o = picking(cx, Kind::Emoji);
    walk(&mut o, &["p", "a", "r", "t", "y"]);
    o.hold("enter", 3);
    assert!(!o.shell(|s, _, _| s.has_modal()));
    assert!(!written(&mut o).is_empty(), "it waits in the message");
}

#[gpui::test]
fn command_s_held_stars_once_and_the_arrows_go_on(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    walk(&mut o, &["down"]);
    o.hold("cmd-s", 1);
    assert_eq!(on(&mut o), "Cat, starred");
    // macOS doesn't say that S came up while ⌘ is still down.
    walk(&mut o, &["cmd-s"]);
    assert_eq!(on(&mut o), "Cat", "pressed again is a press");
    walk(&mut o, &["up"]);
    o.hold("down", 1);
    assert_eq!(on(&mut o), "Owl", "from the box, and on");
}

#[gpui::test]
fn the_keys_stay_on_a_sticker_when_the_other_shelf_arrives(cx: &mut TestAppContext) {
    let mut o = picking_stickers(cx, &[&[], &["Mine", "Ours"]]);
    let shelves = picker(&mut o).read_with(o.cx, |p, _| p.stickers.clone().expect("stickers"));
    assert_eq!(walk(&mut o, &["down", "right"]), ["Mine", "Ours"]);
    shelves.update(o.cx, |s, cx| s.pretend_arrived(0, &["Hi", "Bye"], cx));
    o.cx.run_until_parked();
    assert_eq!(on(&mut o), "Ours");
}

#[gpui::test]
fn command_shift_g_does_nothing_where_you_may_not_write(cx: &mut TestAppContext) {
    let why: [fn(&mut crate::shell::Shell); 2] = [
        |s| s.client.pretend_rules_pending(s.workspaces[0].id),
        |s| {
            let channel = s.channel.expect("open");
            s.client.pretend_timed_out(s.workspaces[0].id, channel)
        },
    ];
    for keep_out in why {
        let mut o = writing(cx);
        o.shell(|s, _, cx| {
            keep_out(s);
            cx.notify();
        });
        o.cx.simulate_keystrokes("cmd-shift-g");
        assert!(!o.shell(|s, _, _| s.has_modal()));
    }
}

#[gpui::test]
fn command_shift_g_does_nothing_over_the_actions(cx: &mut TestAppContext) {
    let mut o = writing(cx);
    walk(&mut o, &["cmd-shift-j", "cmd-shift-g"]);
    assert!(o.shell(|s, _, _| s.actions.is_some() && !s.has_modal()));
}

/// The names of the GIFs kept as favorites.
fn starred(o: &mut Opened<'_>) -> Vec<String> {
    let kept = o.shell(|s, _, cx| s.gif_library.read(cx).favorites().to_vec());
    kept.into_iter().map(|g| g.title).collect()
}

#[gpui::test]
fn on_the_sections_no_gif_is_sent_or_starred(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    tab_to(&mut o, "Trending");
    walk(&mut o, &["cmd-s", "cmd-enter"]);
    assert_eq!(starred(&mut o), Vec::<String>::new());
    assert!(o.shell(|s, _, _| s.has_modal()), "still picking");
    assert_eq!(drafted(&mut o), None);
    // Nor when it's asked for some other way than by a key.
    let shelf = picker(&mut o).read_with(o.cx, |p, _| p.gifs.clone().expect("GIFs"));
    o.cx.update(|window, cx| {
        shelf.update(cx, |s, cx| {
            s.send_lit(&crate::gif_shelf::SendGif, window, cx)
        })
    });
    assert_eq!(drafted(&mut o), None);
}

#[gpui::test]
fn on_x11_a_key_held_down_acts_once_too(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    o.bring_to_front();
    o.cx.update(|_, cx| crate::keys::held::testing::as_on_x11(cx));
    walk(&mut o, &["down"]);
    o.comes_up("down");
    // There a repeat is a press like any other, but for the key-up that isn't there.
    walk(&mut o, &["cmd-s", "cmd-s", "cmd-s"]);
    assert_eq!(starred(&mut o), ["Cat"]);
    o.comes_up("cmd-s");
    walk(&mut o, &["cmd-s"]);
    assert_eq!(starred(&mut o), Vec::<String>::new(), "a press of its own");

    // Let go of while another window was in front: nobody said so here.
    o.cx.deactivate_window();
    o.bring_to_front();
    walk(&mut o, &["cmd-s"]);
    assert_eq!(starred(&mut o), ["Cat"], "it isn't lost");
    o.comes_up("cmd-s");

    walk(&mut o, &["enter", "enter", "enter"]);
    o.run_jobs();
    assert_eq!(drafted(&mut o).as_deref(), Some("Cat"));
    assert_eq!(o.shell(|s, _, _| s.composer_notice.clone()), None);
}

#[gpui::test]
fn on_x11_a_key_that_comes_up_by_another_name_is_up(cx: &mut TestAppContext) {
    let mut o = picking_gifs(cx);
    o.cx.update(|_, cx| crate::keys::held::testing::as_on_x11(cx));
    walk(&mut o, &["down", "cmd-s"]);
    o.comes_up("ß");
    walk(&mut o, &["cmd-s"]);
    assert_eq!(starred(&mut o), Vec::<String>::new());
}

#[gpui::test]
fn the_skin_tones_say_which_one_is_chosen(cx: &mut TestAppContext) {
    let mut o = picking(cx, Kind::Emoji);
    let first = super::group_name(super::Group::PeopleAndBody);
    tab_to(&mut o, super::group_name(super::Group::SmileysAndEmotion));
    assert_eq!(walk(&mut o, &["right"]), [first]);
    let tree = a11y_tree::tree(o.cx);
    let tones = tree.with_role("RadioButton").into_iter();
    let chosen = tones.filter(|n| n.toggled.as_deref() == Some("True"));
    let chosen: Vec<_> = chosen.filter_map(|n| n.label.as_deref()).collect();
    assert_eq!(chosen, ["Skin tone: default"]);
}

#[gpui::test]
fn no_gifs_are_explained_and_a_failure_is_said_at_once(cx: &mut TestAppContext) {
    let mut o = picking(cx, Kind::Gifs);
    let shelf = picker(&mut o).read_with(o.cx, |p, _| p.gifs.clone().expect("GIFs"));
    shelf.update(o.cx, |s, cx| s.pretend_found(Vec::new(), None, cx));
    a11y_tree::tree(o.cx).explains(&["No GIFs found."]);
    const WHY: &str = "Can't reach the server.";
    shelf.update(o.cx, |s, cx| s.pretend_failed(WHY, cx));
    let tree = a11y_tree::tree(o.cx);
    assert!(
        tree.said().contains(&("Assertive", WHY)),
        "{:?}",
        tree.said()
    );
    assert_eq!(tree.times_said(WHY), 1);
}
