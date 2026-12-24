//! The Look page as assistive technology and the keyboard get it, and against a server that
//! answers.

use gpui::{ClipboardItem, Entity, TestAppContext, VisualTestContext, px, size};
use time::macros::datetime;
use yapp_domain::{Role, Switch, Switches};
use yapp_protocol::look::{IconDto, LastLookDto};
use yapp_rendition::samples::png;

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

    /// The server couldn't be asked.
    pub(in crate::running) fn pretend_unanswered(&mut self, cx: &mut Context<Self>) {
        self._tasks.clear();
        self.saved = Remote::Failed("Can't reach the server.".into());
        cx.notify();
    }

    /// How often the server was asked how it looks, since then.
    pub(in crate::running) fn times_asked(&self) -> usize {
        self._tasks.len()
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
    let handle = crate::job::Jobs::on(rt.handle());
    let (page, cx) = cx.add_window_view(move |window, cx| {
        let named = (ws, "Night Owls".to_owned());
        let mut page = LookPage::new(handle, client, Theme::load(true), named, standing, cx);
        // Only who may change it is told all about it.
        if page.may.look {
            page.told(page_of(look), cx);
        }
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

/// Someone with that one switch.
fn only(switch: Switch) -> Standing {
    let on = Switches::of(&[switch]);
    Standing::said(Role::Member, yapp_domain::Level::Staff, on)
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

    fn type_in(&mut self, letters: &str, name: &str) {
        let (letters, name) = (letters.to_owned(), name.to_owned());
        self.edit(|p, cx| {
            p.letters.update(cx, |i, cx| i.set_text(letters, cx));
            p.name.update(cx, |i, cx| i.set_text(name, cx));
        });
    }

    fn too(&mut self) -> Option<String> {
        self.page.read_with(self.cx, |p, cx| p.changed_too(cx))
    }

    /// Wait until no picture is being made ready.
    fn until_ready(&mut self) {
        let page = self.page.clone();
        let ready = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.cutting.is_none());
        assert!(run_jobs_until(&self._kept.0, self.cx, ready));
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
    s.edit(|p, cx| p.take(LookPlace::Icon, std::future::ready(Ok(a_cut())), cx));
    s.until_ready();
    assert_eq!(s.drawing(), "How Night Owls will look: a picture on coral");
    let tree = s.tree();
    assert!(tree.has("Button", "Choose another…"));
}

#[gpui::test]
fn the_banner_shows_in_the_drawing_and_its_words(cx: &mut TestAppContext) {
    let mut s = owners(cx, with_emoji());
    assert_eq!(s.cx.debug_bounds("workspace-banner"), None);
    s.edit(|p, cx| p.put_under(Under::Drawn, cx));
    let icon = "How Night Owls will look: the emoji owl on teal";
    assert_eq!(s.drawing(), format!("{icon}, with a drawn banner"));
    assert_eq!(s.bar().as_deref(), Some("the banner"));
    for place in ["workspace-banner", "look-welcome-banner"] {
        assert!(s.cx.debug_bounds(place).is_some(), "{place}");
    }
    s.edit(|p, cx| p.take(LookPlace::Banner, std::future::ready(Ok(a_cut())), cx));
    s.until_ready();
    let with_picture = format!("{icon}, with a picture as its banner");
    assert_eq!(s.drawing(), with_picture);
    s.edit(|p, cx| p.undo(cx));
    assert_eq!(s.drawing(), icon);
    assert_eq!(s.cx.debug_bounds("look-welcome-banner"), None);
}

/// The Banner part takes what's pasted while it has the keys, and the rest of the page takes
/// it for the icon.
#[gpui::test]
fn a_paste_goes_to_the_part_you_are_in(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    let picture = image::RgbaImage::from_pixel(96, 32, image::Rgba([90, 40, 160, 255]));
    let picture = gpui::Image::from_bytes(gpui::ImageFormat::Png, png(&picture));
    // The test's own clipboard.
    s.cx.write_to_clipboard(ClipboardItem::new_image(&picture));
    let on_none = |s: &mut Shown<'_>| {
        let tree = s.tree();
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.as_deref()) == Some("None")
    };
    let reached = (0..60).any(|_| {
        s.cx.update(|window, cx| window.focus_next(cx));
        on_none(&mut s)
    });
    assert!(reached, "the keys get to the Banner part");
    s.cx.simulate_keystrokes("cmd-v");
    s.until_ready();
    assert_eq!(s.bar().as_deref(), Some("the banner"));

    s.edit(|p, cx| p.undo(cx));
    let page = s.page.read_with(s.cx, |p, _| p.focus.clone());
    s.cx.update(|window, cx| window.focus(&page, cx));
    s.cx.simulate_keystrokes("cmd-v");
    s.until_ready();
    assert_eq!(s.bar().as_deref(), Some("the icon, the colour"));
}

#[gpui::test]
fn a_second_picture_while_one_is_made_ready_isnt_lost_in_silence(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.edit(|p, cx| {
        p.take(LookPlace::Icon, std::future::ready(Ok(a_cut())), cx);
        p.take(LookPlace::Banner, std::future::ready(Ok(a_cut())), cx);
    });
    assert_eq!(s.note(), Some(Err(STILL_AT_IT.into())));
    s.until_ready();
    assert_eq!(s.note(), None);
    assert_eq!(s.bar().as_deref(), Some("the icon, the colour"));
}

/// A picture that was tried out and isn't any more leaves nothing on the GPU.
#[gpui::test]
fn pictures_tried_out_are_given_back(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    let tried = |s: &mut Shown<'_>, place| {
        let cut = a_cut();
        let picture = cut.picture.clone();
        s.edit(|p, cx| p.take(place, std::future::ready(Ok(cut)), cx));
        s.until_ready();
        picture
    };
    let on_the_gpu = |s: &mut Shown<'_>, picture: &Arc<RenderImage>| {
        s.edit(|_, cx| cx.notify());
        s.cx.update(|window, _| window.has_image_atlas_entry(picture))
    };
    for place in [LookPlace::Icon, LookPlace::Banner] {
        let first = tried(&mut s, place);
        assert!(on_the_gpu(&mut s, &first), "{place:?}: it's drawn");
        let second = tried(&mut s, place);
        assert!(!on_the_gpu(&mut s, &first), "{place:?}: another came");
        assert!(on_the_gpu(&mut s, &second));
        s.edit(|p, cx| p.undo(cx));
        assert!(!on_the_gpu(&mut s, &second), "{place:?}: it's undone");
    }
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
        p.take(LookPlace::Icon, std::future::ready(Ok(a_cut())), cx);
    });
    assert!(
        s.page.read_with(s.cx, |p, _| p.cutting.is_none()),
        "nor by a drop"
    );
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

/// Yours would undo theirs unseen, so it's said beside Save.
#[gpui::test]
fn it_says_what_others_changed_of_what_you_change(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.click("look-colour-rose");
    assert_eq!(s.too(), None);
    s.edit(|p, cx| p.told(page_of(with_emoji()), cx));
    let mira = "Mira changed the colour too. Saving uses yours.";
    assert_eq!(s.too().as_deref(), Some(mira));

    s.type_in("", "My Owls");
    s.edit(|p, cx| p.follow("Day Owls", Standing::built_in(Role::Owner), cx));
    let both = "Mira changed the colour too. Someone changed the name too, to Day Owls. Saving \
                uses yours.";
    assert_eq!(s.too().as_deref(), Some(both));
    s.edit(|p, cx| p.undo(cx));
    assert_eq!(s.too(), None);
    assert!(s.drawing().starts_with("How Day Owls will look"));
}

#[gpui::test]
fn who_cant_change_the_look_sees_the_one_it_has(cx: &mut TestAppContext) {
    let mut s = shown(cx, only(Switch::ManageWorkspace), with_emoji());
    assert_eq!(
        s.drawing(),
        "How Night Owls will look: the emoji owl on teal"
    );
    let now_is = |s: &mut Shown<'_>, look: LookDto, may| {
        s.edit(|p, cx| {
            p.client.pretend_look(p.workspace, look);
            p.follow("Night Owls", may, cx);
        });
        s.drawing()
    };
    let letters = LookDto {
        colour: Some(ProfileColour::Teal),
        ..with_letters("OK")
    };
    let drawn = now_is(&mut s, letters, only(Switch::ManageWorkspace));
    assert_eq!(drawn, "How Night Owls will look: the letters OK on teal");
}

#[gpui::test]
fn who_can_no_longer_change_the_look_sees_the_one_it_has(cx: &mut TestAppContext) {
    let mut s = owners(cx, with_emoji());
    s.click("look-colour-rose");
    s.edit(|p, cx| p.follow("Night Owls", only(Switch::ManageWorkspace), cx));
    assert_eq!(
        s.drawing(),
        "How Night Owls will look: the emoji owl on teal"
    );
    assert_eq!(s.bar(), None);
}

/// The page fills its boxes in after a save too: that doesn't take the reason away.
#[gpui::test]
fn why_a_save_failed_stays_until_something_is_typed(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.click("look-colour-rose");
    s.edit(|p, cx| {
        let sent = p.unsaved_now(cx);
        let went = Went {
            page: Some(page_of(with_letters("OK"))),
            failed: Some("No connection.".into()),
            ..Went::default()
        };
        p.went(went, &sent, cx);
    });
    assert_eq!(s.note(), Some(Err("No connection.".into())));
    assert_eq!(s.bar().as_deref(), Some("the colour"));
    s.type_in("OK", "Owls");
    assert_eq!(s.note(), None);
}

#[gpui::test]
fn a_name_that_cant_be_saved_keeps_the_look_from_being_saved(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.click("look-colour-rose");
    s.type_in("", " ");
    s.edit(|p, cx| p.save(cx));
    assert!(!s.page.read_with(s.cx, |p, _| p.busy), "nothing was sent");
    let said = s.note().expect("said").expect_err("refused");
    assert!(said.contains("name is empty"), "{said}");
}

#[gpui::test]
fn what_is_typed_during_a_save_stays(cx: &mut TestAppContext) {
    let saved = |look: LookDto, name: &str| Went {
        page: Some(page_of(look)),
        look_done: true,
        name: Some(name.to_owned()),
        failed: None,
    };
    let mut s = owners(cx, LookDto::default());
    s.type_in("GG", "Owls");
    let sent = s.page.read_with(s.cx, |p, cx| p.unsaved_now(cx));
    s.type_in("GO", "Owls Club");
    s.edit(|p, cx| p.went(saved(with_letters("GG"), "Owls"), &sent, cx));
    assert!(s.drawing().contains("Owls Club will look: the letters GO"));
    assert_eq!(s.bar().as_deref(), Some("the icon, the name"));

    let sent = s.page.read_with(s.cx, |p, cx| p.unsaved_now(cx));
    s.edit(|p, cx| p.went(saved(with_letters("GO"), "Owls Club"), &sent, cx));
    assert_eq!(s.bar(), None);
    assert_eq!(s.note(), Some(Ok("Saved.".into())));
}

#[gpui::test]
fn an_older_answer_that_comes_later_says_nothing(cx: &mut TestAppContext) {
    let mut s = owners(cx, LookDto::default());
    s.edit(|p, cx| {
        let newer = LookPageDto {
            version: 3,
            ..page_of(with_emoji())
        };
        p.told(newer, cx);
        p.told(page_of(with_letters("OK")), cx);
    });
    assert!(s.drawing().contains("the emoji owl"));
}

#[test]
fn a_save_whose_answer_got_lost_was_done() {
    let page = page_of(with_emoji());
    let mira = page.changed_by.as_ref().expect("Mira").id;
    let went = |asked: &LookDto, version, you| {
        let why = "No connection.".to_owned();
        Went::refused(why, Some(page.clone()), (version, Some(asked)), you)
    };
    let done = went(&with_emoji(), 1, mira);
    assert!(done.look_done && done.failed.is_none());

    let other = with_letters("OK");
    let said = |went: Went| went.failed.expect("refused");
    assert!(said(went(&other, 1, mira)).starts_with("You changed the look somewhere else"));
    assert!(said(went(&other, 1, UserId::new())).starts_with("Mira changed the look"));
    assert_eq!(said(went(&other, 2, mira)), "No connection.");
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
