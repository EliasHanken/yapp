//! The Look page as assistive technology and the keyboard get it, and against a server that
//! answers.

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use time::macros::datetime;
use yapp_domain::{Role, Switch, Switches};
use yapp_protocol::look::{IconDto, LastLookDto};

use super::draft::tests::{a_cut, with_letters};
use super::*;
use crate::a11y_tree::{self, A11yTree};
use crate::form::testing::{offline_client, run_jobs_until};
use crate::reach_tests::press;

impl LookPage {
    /// For the tests of what's around the page: it looks like nobody chose anything.
    pub(in crate::running) fn pretend_loaded(&mut self, cx: &mut Context<Self>) {
        self.pretend_looks(LookDto::default(), cx);
    }

    /// The server says it looks like `look`.
    pub(in crate::running) fn pretend_looks(&mut self, look: LookDto, cx: &mut Context<Self>) {
        self._tasks.clear();
        self.told(page_of(look), cx);
    }
}

/// `look`, the second one since the workspace was made.
pub(super) fn page_of(look: LookDto) -> LookPageDto {
    LookPageDto {
        look,
        version: 2,
        changed_by: Some(crate::shell_fixture::person("Mira")),
        changed_at: Some(datetime!(2026-12-20 12:00 UTC)),
        last: Some(LastLookDto {
            look: LookDto::default(),
            until: datetime!(2026-12-27 12:00 UTC),
        }),
        locked: false,
        name_locked: false,
    }
}

fn with_emoji() -> LookDto {
    LookDto {
        colour: Some(ProfileColour::Teal),
        icon: IconDto::Emoji {
            emoji: "🦉".into()
        },
        ..LookDto::default()
    }
}

struct Shown<'a> {
    page: Entity<LookPage>,
    cx: &'a mut VisualTestContext,
    _kept: (tokio::runtime::Runtime, tempfile::TempDir),
}

/// The page of "Night Owls" for someone at `standing`, which looks like `look`.
fn shown(cx: &mut TestAppContext, standing: Standing, look: LookDto) -> Shown<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = offline_client();
    let ws = WorkspaceId::new();
    client.pretend_look(ws, look.clone());
    let handle = rt.handle().clone();
    let (page, cx) = cx.add_window_view(move |window, cx| {
        let named = (ws, "Night Owls".to_owned());
        let mut page = LookPage::new(handle, client, Theme::load(true), named, standing, cx);
        page.told(page_of(look), cx);
        window.focus(&page.focus, cx);
        page
    });
    cx.run_until_parked();
    Shown {
        page,
        cx,
        _kept: (rt, dir),
    }
}

fn owners(cx: &mut TestAppContext, look: LookDto) -> Shown<'_> {
    shown(cx, Standing::built_in(Role::Owner), look)
}

impl Shown<'_> {
    fn tree(&mut self) -> A11yTree {
        self.cx.run_until_parked();
        a11y_tree::tree(self.cx)
    }

    fn drawing(&mut self) -> String {
        let tree = self.tree();
        tree.one("Image").label.clone().unwrap_or_default()
    }

    /// What the save bar says, if there is one.
    fn bar(&mut self) -> Option<String> {
        self.cx.run_until_parked();
        self.page.read_with(self.cx, |p, cx| {
            let changes = p.unsaved(cx);
            (!changes.is_empty()).then(|| changes.join(", "))
        })
    }

    fn click(&mut self, what: &'static str) {
        let at = self.cx.debug_bounds(what).expect("drawn").center();
        self.cx.simulate_click(at, gpui::Modifiers::none());
        self.cx.run_until_parked();
    }

    fn edit(&mut self, edit: impl FnOnce(&mut LookPage, &mut Context<LookPage>)) {
        self.page.update(self.cx, edit);
        self.cx.run_until_parked();
    }

    fn note(&mut self) -> Option<Result<String, String>> {
        self.page.read_with(self.cx, |p, _| p.note.clone())
    }
}

#[gpui::test]
fn the_drawing_follows_what_is_chosen_and_undo_puts_it_back(cx: &mut TestAppContext) {
    let mut s = owners(cx, with_emoji());
    assert_eq!(
        s.drawing(),
        "How Night Owls will look: the emoji owl on teal"
    );
    assert_eq!(s.bar(), None);

    s.click("look-colour-rose");
    s.page.update(s.cx, |p, cx| p.show(Shows::Letters, cx));
    s.edit(|p, cx| p.letters.update(cx, |i, cx| i.set_text("GG", cx)));
    assert_eq!(
        s.drawing(),
        "How Night Owls will look: the letters GG on rose"
    );
    assert_eq!(s.bar().as_deref(), Some("the icon, the colour"));
    s.edit(|p, cx| p.name.update(cx, |i, cx| i.set_text("Owls", cx)));
    assert_eq!(s.bar().as_deref(), Some("the icon, the colour, the name"));

    s.edit(|p, cx| p.undo(cx));
    assert_eq!(
        s.drawing(),
        "How Night Owls will look: the emoji owl on teal"
    );
    assert_eq!(s.bar(), None);
}

#[gpui::test]
fn letters_that_cant_be_an_icons_arent_saved(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.edit(|p, cx| p.letters.update(cx, |i, cx| i.set_text("ABCD", cx)));
    s.edit(|p, cx| p.save(cx));
    let said = s.note().expect("said").expect_err("refused");
    assert!(said.contains("at most 3"), "{said}");
    assert!(!s.page.read_with(s.cx, |p, _| p.busy));
}

#[gpui::test]
fn a_picked_picture_shows_with_its_colour(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.edit(|p, cx| p.take(std::future::ready(Ok(a_cut())), cx));
    let page = s.page.clone();
    let cut = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| !p.cutting);
    assert!(run_jobs_until(&s._kept.0, s.cx, cut));
    assert_eq!(s.drawing(), "How Night Owls will look: a picture on coral");
    let tree = s.tree();
    assert!(tree.has("Button", "Choose another…"));
}

#[gpui::test]
fn pasting_nothing_says_so_and_a_box_keeps_its_own_paste(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.cx.simulate_keystrokes("cmd-v");
    s.cx.run_until_parked();
    let said = s.note().expect("said").expect_err("nothing there");
    assert!(said.contains("no picture"), "{said}");

    s.edit(|p, _| p.note = None);
    let name = s.page.read_with(s.cx, |p, cx| p.name.focus_handle(cx));
    s.cx.update(|window, cx| window.focus(&name, cx));
    s.cx.simulate_keystrokes("cmd-v");
    s.cx.run_until_parked();
    assert_eq!(s.note(), None);
}

#[gpui::test]
fn an_emoji_is_picked_with_the_keys_and_they_come_back(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.edit(|p, cx| p.show(Shows::Emoji, cx));
    let button = s.page.read_with(s.cx, |p, _| p.emoji_button.clone());
    s.cx.update(|window, cx| window.focus(&button, cx));
    press(s.cx, "enter");
    assert!(s.tree().has("Dialog", "Emoji"));
    s.cx.simulate_input("owl");
    s.cx.simulate_keystrokes("enter");
    s.cx.run_until_parked();
    assert_eq!(
        s.drawing().split(" on ").next(),
        Some("How Night Owls will look: the emoji owl")
    );
    assert!(!s.tree().has("Dialog", "Emoji"));
    assert!(s.cx.update(|window, _| button.is_focused(window)));

    press(s.cx, "enter");
    assert!(s.tree().has("Dialog", "Emoji"));
    s.cx.simulate_keystrokes("escape");
    s.cx.run_until_parked();
    assert!(
        !s.tree().has("Dialog", "Emoji"),
        "Escape closes the emoji only"
    );
}

#[gpui::test]
fn each_has_their_part_of_the_page(cx: &mut TestAppContext) {
    let only = |switch| {
        let on = Switches::of(&[switch]);
        Standing::said(Role::Member, yapp_domain::Level::Staff, on)
    };
    let mut s = shown(cx, only(Switch::ChangeLook), LookDto::default());
    let tree = s.tree();
    assert!(tree.has("Group", "Colour") && !tree.has("TextInput", "Name"));
    s.edit(|p, cx| p.follow("Night Owls", only(Switch::ManageWorkspace), cx));
    let tree = s.tree();
    assert!(tree.has("TextInput", "Name") && !tree.has("Group", "Colour"));
}

#[gpui::test]
fn a_look_that_was_taken_away_cant_be_changed(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.edit(|p, cx| {
        let locked = LookPageDto {
            locked: true,
            last: None,
            ..page_of(LookDto::default())
        };
        p.told(locked, cx);
        p.take(std::future::ready(Ok(a_cut())), cx);
    });
    assert!(!s.page.read_with(s.cx, |p, _| p.cutting), "nor by a drop");
    let tree = s.tree();
    assert!(!tree.has("Group", "Icon") && !tree.has("Group", "Colour"));
    assert!(tree.has("TextInput", "Name"), "the name still can");

    s.edit(|p, cx| {
        let chosen = LookPageDto {
            name_locked: true,
            ..page_of(LookDto::default())
        };
        p.told(chosen, cx);
    });
    let tree = s.tree();
    assert!(!tree.has("TextInput", "Name") && tree.has("Group", "Colour"));
}

#[gpui::test]
fn the_last_look_is_offered_while_nothing_would_be_lost(cx: &mut TestAppContext) {
    let mut s = owners(cx, with_emoji());
    let tree = s.tree();
    assert!(tree.has("Button", "Put back the last look"));
    assert!(tree.has("Note", "The name stays as it is."));
    s.click("look-colour-rose");
    assert!(!s.tree().has("Button", "Put back the last look"));
    s.edit(|p, cx| p.make_up(cx));
    assert!(!s.tree().has("Button", "Use the made-up one"), "it is one");
    assert_eq!(s.bar().as_deref(), Some("the icon, the colour"));
}

/// Someone else saved: what isn't saved here stays, and what wasn't touched follows.
#[gpui::test]
fn what_others_change_doesnt_undo_what_you_are_doing(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.edit(|p, cx| p.told(page_of(with_emoji()), cx));
    assert!(s.drawing().contains("the emoji owl"));
    s.click("look-colour-rose");
    s.edit(|p, cx| p.told(page_of(with_letters("OK")), cx));
    assert_eq!(
        s.drawing(),
        "How Night Owls will look: the letters OK on rose"
    );
    assert_eq!(s.bar().as_deref(), Some("the colour"));

    s.edit(|p, cx| p.follow("Day Owls", Standing::built_in(Role::Owner), cx));
    assert!(s.drawing().starts_with("How Day Owls will look"));
    s.edit(|p, cx| p.name.update(cx, |i, cx| i.set_text("My Owls", cx)));
    s.edit(|p, cx| p.follow("Their Owls", Standing::built_in(Role::Owner), cx));
    assert!(s.drawing().starts_with("How My Owls will look"));
}

#[gpui::test]
fn the_keys_reach_it_all_and_it_is_small_in_a_low_window(cx: &mut TestAppContext) {
    let mut s = owners(cx, with_emoji());
    // The window around it hears Tab; that one is walked in `every_page_can_be_walked`.
    let mut stops = Vec::new();
    for _ in 0..40 {
        s.cx.update(|window, cx| window.focus_next(cx));
        let tree = s.tree();
        let on = tree
            .nodes
            .iter()
            .find(|n| Some(&n.key) == tree.focus.as_ref());
        stops.extend(on.and_then(|n| n.label.clone()));
    }
    for stop in [
        "Letters",
        "Emoji",
        "Picture",
        "Rose",
        "Name",
        "Put back the last look",
    ] {
        assert!(stops.iter().any(|s| s == stop), "{stop}: {stops:?}");
    }
    assert!(s.cx.debug_bounds("look-drawing").is_some());
    s.cx.simulate_resize(size(px(760.0), px(400.0)));
    s.cx.run_until_parked();
    assert!(s.cx.debug_bounds("look-drawing-small").is_some());
    let drawing = s.cx.debug_bounds("look-drawing-small").expect("drawn");
    assert!(drawing.size.height < px(60.0));
}
