//! The Sounds page as the keyboard and assistive technology get it, on an offline client: a
//! sound is made as far as sending it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Entity, InteractiveElement as _, IntoElement, KeyUpEvent, Keystroke, ParentElement as _,
    Render, Styled as _, TestAppContext, VisualTestContext, div, size,
};
use yapp_domain::{ReactionEmoji, Role, SoundName, Switch, Switches};

use super::*;
use crate::a11y_tree;

/// The page as the window around it has it: Tab goes through it.
struct Around {
    page: Entity<SoundsPage>,
    focus: FocusHandle,
}

impl Render for Around {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::form::trap_focus(div().id("window").size_full(), &self.focus)
            .child(self.page.clone())
    }
}

mod in_a_call;

struct Page<'a> {
    view: Entity<SoundsPage>,
    cx: &'a mut VisualTestContext,
    client: ClientHandle,
    asked: Rc<RefCell<Vec<SoundsEvent>>>,
    rt: tokio::runtime::Runtime,
    dir: tempfile::TempDir,
}

/// A tone that lasts `millis`, as a WAV file.
fn wav(millis: u32) -> Vec<u8> {
    let mut data = Vec::new();
    for i in 0..8 * millis {
        let tone = (i as f32 * 0.3).sin() * 8_000.0;
        data.extend((tone as i16).to_le_bytes());
    }
    let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    file.extend(8_000_u32.to_le_bytes());
    file.extend(16_000_u32.to_le_bytes());
    file.extend([2, 0, 16, 0]);
    file.extend(b"data");
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(data);
    file
}

/// Two sounds on `page`, and one that's being added, with its file read.
pub(in crate::running) fn fill_in(
    page: &mut SoundsPage,
    adding: bool,
    cx: &mut Context<SoundsPage>,
) {
    page.arrived(vec![sound("Horn", None), sound("Gong", None)], cx);
    if adding {
        page.add(cx);
        file_comes(page, 9_000, cx);
    }
    cx.notify();
}

/// The file of the sound that's being added is there, and lasts `millis`.
pub(in crate::running) fn file_comes(
    page: &mut SoundsPage,
    millis: u32,
    cx: &mut Context<SoundsPage>,
) {
    let (form, _) = page.form.as_ref().expect("theirs to add");
    form.update(cx, |form, cx| {
        let read = form::draw(&wav(millis)).map_err(|e| e.to_string());
        form.file_read(std::path::Path::new("Bell.wav"), read, cx);
    });
}

/// The page that changes the first of them.
pub(in crate::running) fn change_first(page: &mut SoundsPage, cx: &mut Context<SoundsPage>) {
    let first = page.sounds.loaded().expect("filled in")[0].clone();
    page.change(first, cx);
}

fn sound(name: &str, by: Option<UserId>) -> SoundDto {
    SoundDto {
        id: SoundId::new(),
        workspace_id: WorkspaceId::new(),
        name: SoundName::parse(name).unwrap(),
        emoji: None,
        duration_ms: 1_200,
        created_by: by,
    }
}

/// Someone whose role lets them add emoji and sounds.
fn adds() -> Standing {
    Standing::new(
        Role::Member,
        Switches::NONE,
        Switches::of(&[Switch::AddEmoji]),
    )
}

fn page(cx: &mut TestAppContext, me: Standing) -> Page<'_> {
    cx.update(crate::keys::bind_keys);
    let (rt, client, dir) = crate::form::testing::offline_client();
    let (handle, theirs) = (crate::job::Jobs::on(rt.handle()), client.clone());
    let (around, cx) = cx.add_window_view(|_, cx| Around {
        page: cx.new(|cx| {
            let here = (WorkspaceId::new(), "Gamers".into());
            let mut page = SoundsPage::new(handle, theirs, Theme::load(true), here, me, cx);
            page.sounds = Remote::Loaded(Vec::new());
            page
        }),
        focus: cx.focus_handle(),
    });
    let view = around.read_with(cx, |around, _| around.page.clone());
    let asked = Rc::<RefCell<Vec<SoundsEvent>>>::default();
    let log = asked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &SoundsEvent, _| {
            log.borrow_mut().push(match event {
                SoundsEvent::Confirm(question) => SoundsEvent::Confirm(question.clone()),
                SoundsEvent::Opened => SoundsEvent::Opened,
                SoundsEvent::Back => SoundsEvent::Back,
            })
        })
        .detach();
    });
    Page {
        view,
        cx,
        client,
        asked,
        rt,
        dir,
    }
}

impl Page<'_> {
    fn on(&mut self, act: impl FnOnce(&mut SoundsPage, &mut Context<SoundsPage>)) {
        self.view.update(self.cx, act);
        self.cx.run_until_parked();
    }

    fn on_form(&mut self, act: impl FnOnce(&mut SoundForm, &mut Context<SoundForm>)) {
        let form = self.form().expect("open");
        form.update(self.cx, act);
        self.cx.run_until_parked();
    }

    fn form(&mut self) -> Option<Entity<SoundForm>> {
        (self.view).read_with(self.cx, |p, _| Some(p.form.as_ref()?.0.clone()))
    }

    fn arrive(&mut self, sounds: Vec<SoundDto>) {
        self.on(|p, cx| {
            p.arrived(sounds, cx);
            cx.notify();
        });
    }

    fn labels(&mut self, role: &str) -> Vec<String> {
        let tree = a11y_tree::tree(self.cx);
        let nodes = tree.with_role(role);
        nodes.iter().filter_map(|n| n.label.clone()).collect()
    }

    fn keys(&mut self, keys: &str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    fn click(&mut self, what: &'static str) {
        let at = self.cx.debug_bounds(what).expect(what).center();
        self.cx.simulate_click(at, Default::default());
        self.cx.run_until_parked();
    }

    fn focused(&mut self) -> Option<String> {
        let tree = a11y_tree::tree(self.cx);
        let on = (tree.nodes.iter()).find(|n| Some(&n.key) == tree.focus.as_ref());
        on.and_then(|n| n.label.clone())
    }

    /// Press what has the keys: it acts as Enter comes up.
    fn press(&mut self) {
        let keystroke = Keystroke::parse("enter").unwrap();
        self.cx.simulate_keystrokes("enter");
        self.cx.simulate_event(KeyUpEvent { keystroke });
        self.cx.run_until_parked();
    }

    /// Until `is` is so: files are read and sounds made beside the page.
    fn until(&mut self, mut is: impl FnMut(&mut Self) -> bool) -> bool {
        (0..2_000).any(|_| {
            crate::form::testing::run_jobs_until(&self.rt, self.cx, {
                let mut rounds = 0;
                move |_| {
                    rounds += 1;
                    rounds > 1
                }
            });
            is(self)
        })
    }

    /// A WAV that lasts `millis`.
    fn wav(&self, name: &str, millis: u32) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, wav(millis)).unwrap();
        path
    }

    /// Adding a sound, with a file that lasts `millis` read.
    fn adding(&mut self, name: &str, millis: u32) {
        let path = self.wav(name, millis);
        self.on(|p, cx| p.add(cx));
        self.on_form(|f, cx| f.take_file(path, cx));
        assert!(self.until(|p| p.part().is_some()), "the file is read");
    }

    /// Which part of the file is the sound, in milliseconds.
    fn part(&mut self) -> Option<(u128, u128)> {
        let form = self.form()?;
        form.read_with(self.cx, |f, _| {
            let What::Add { file, .. } = &f.what else {
                return None;
            };
            let part = file.read.as_ref()?.part;
            Some((part.start().as_millis(), part.length().as_millis()))
        })
    }

    fn problem(&mut self) -> Option<String> {
        let form = self.form()?;
        form.read_with(self.cx, |f, _| f.problem.clone())
    }
}

#[gpui::test]
fn the_list_says_who_added_each_and_offers_what_is_yours(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    let (me, boss) = (p.client.user_id(), UserId::new());
    let sounds = vec![
        sound("Horn", Some(me)),
        sound("Gong", Some(boss)),
        sound("Door", Some(UserId::new())),
        sound("Bell", None),
    ];
    p.arrive(sounds);
    assert_eq!(
        p.labels("ListItem"),
        ["Horn, 1.2 s", "Gong, 1.2 s", "Door, 1.2 s", "Bell, 1.2 s"]
    );
    assert!(p.labels("Button").contains(&"Change Horn".into()));
    assert!(!p.labels("Button").contains(&"Change Door".into()));

    let owner = Standing::built_in(Role::Owner).level();
    let here = [
        (me, ("Kim".to_owned(), adds().level())),
        (boss, ("Ada".to_owned(), owner)),
    ];
    p.on(|p, cx| p.set_people(here.into(), cx));
    assert_eq!(
        p.labels("ListItem"),
        [
            "Horn, 1.2 s, added by Kim",
            "Gong, 1.2 s, added by Ada",
            "Door, 1.2 s, added by someone who left",
            "Bell, 1.2 s, added by someone who left"
        ]
    );
    let buttons = p.labels("Button");
    // Members act on nobody else's, as the server has it.
    let theirs = [
        ("Horn", true),
        ("Gong", false),
        ("Door", false),
        ("Bell", false),
    ];
    for (name, yours) in theirs {
        assert!(buttons.contains(&format!("Hear {name} yourself")));
        assert_eq!(buttons.contains(&format!("Change {name}")), yours, "{name}");
        assert_eq!(buttons.contains(&format!("Delete {name}")), yours, "{name}");
    }
    assert!(p.labels("Switch").is_empty(), "not theirs to turn");

    p.on(|p, cx| p.set_standing(Standing::built_in(Role::Owner), cx));
    for name in ["Horn", "Gong", "Door", "Bell"] {
        assert!(p.labels("Button").contains(&format!("Delete {name}")));
    }
    assert_eq!(p.labels("Switch").len(), 1);
}

#[gpui::test]
fn thirty_are_all_there_can_be(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    assert!(p.cx.debug_bounds("sound-add").is_some());
    let all = (0..MAX_SOUNDS_PER_WORKSPACE).map(|i| sound(&format!("No. {i}"), None));
    p.arrive(all.collect());
    assert!(p.cx.debug_bounds("sound-add").is_none());
    p.on(|p, cx| p.add(cx));
    assert!(p.form().is_none());
}

#[gpui::test]
fn a_sound_is_made_with_the_keys_alone(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    p.on(|p, cx| p.add(cx));
    assert_eq!(p.focused().as_deref(), Some("Choose a file…"));
    let path = p.wav("Sad_trombone.wav", 9_000);
    p.on_form(|f, cx| f.take_file(path, cx));
    assert!(p.until(|p| p.part().is_some()));
    assert_eq!(p.part(), Some((0, 5_000)), "as much as there can be");
    let name = p.form().unwrap();
    let name = name.read_with(p.cx, |f, cx| f.name.read(cx).text().to_owned());
    assert_eq!(name, "Sad trombone");

    // Back from Another file… and Hear it to the two sliders.
    p.keys("shift-tab shift-tab");
    assert_eq!(p.focused().as_deref(), Some("Length"));
    p.keys("home shift-right");
    assert_eq!(p.part(), Some((0, 1_100)));
    p.keys("shift-tab");
    assert_eq!(p.focused().as_deref(), Some("Starts at"));
    p.keys("right right shift-right");
    assert_eq!(p.part(), Some((1_200, 1_100)));
    p.keys("end");
    assert_eq!(p.part(), Some((8_900, 100)), "the last there is");
    p.keys("home");
    assert_eq!(p.part(), Some((0, 1_100)));

    // It says what's missing, and is sent once nothing is: there's no server here.
    p.click("sound-save");
    let missing = p.problem().unwrap();
    assert!(missing.contains("allowed to share"), "{missing}");
    p.click("sound-may-share");
    assert_eq!(p.problem(), None);
    p.click("sound-save");
    assert!(p.until(|p| p.problem().is_some()), "it was asked for");
    assert!(p.part().is_some(), "and nothing is lost");
}

#[gpui::test]
fn what_is_missing_is_said_in_order(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    p.on(|p, cx| p.add(cx));
    let add = a11y_tree::tree(p.cx).labelled("Add sound").clone();
    assert!(!add.disabled, "a screen reader can press it too");
    p.click("sound-save");
    assert_eq!(p.problem().as_deref(), Some("Choose a file first."));
    p.on(|p, cx| p.go_back(cx));
    p.adding("---.wav", 500);
    p.click("sound-save");
    assert_eq!(p.problem().as_deref(), Some("Give the sound a name."));
}

#[gpui::test]
fn a_file_that_cant_be_used_says_why(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    p.on(|p, cx| p.add(cx));
    let path = p.dir.path().join("song.mp3");
    std::fs::write(&path, b"ID3 and so on").unwrap();
    p.on_form(|f, cx| f.take_file(path, cx));
    assert!(p.until(|p| !p.labels("Alert").is_empty()));
    assert!(p.labels("Alert")[0].contains("damaged"));
    assert!(p.labels("Button").contains(&"Choose a file…".into()));
}

#[gpui::test]
fn a_wrong_file_leaves_the_one_there_is_and_its_part(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    p.adding("horn.wav", 9_000);
    p.keys("shift-tab shift-tab shift-tab right right");
    let part = p.part();
    assert_eq!(part, Some((200, 5_000)));
    let path = p.dir.path().join("song.mp3");
    std::fs::write(&path, b"ID3 and so on").unwrap();
    p.on_form(|f, cx| {
        f.take_file(path, cx);
        f.choose_file(cx);
    });
    assert!(!p.cx.did_prompt_for_paths(), "one at a time");
    assert_eq!(p.part(), part, "while the other is read");
    p.click("sound-save");
    let waits = p.problem().unwrap();
    assert!(waits.contains("being read"), "{waits}");
    assert!(p.until(|p| p.labels("Alert").iter().any(|why| why.contains("damaged"))));
    assert_eq!((p.part(), p.problem()), (part, None));
    // Said where you chose it.
    let bounds = |p: &mut Page<'_>, what| p.cx.debug_bounds(what).expect(what);
    let button = bounds(&mut p, "sound-choose");
    let why = bounds(&mut p, "sound-refused");
    let gap = f32::from(why.top() - button.bottom());
    assert!((0.0..=20.0).contains(&gap), "{gap}");
    p.click("sound-choose");
    assert!(p.cx.did_prompt_for_paths(), "now it can be another");

    let path = p.wav("bell.wav", 2_000);
    p.on_form(|f, cx| f.take_file(path, cx));
    assert!(p.until(|p| p.part() == Some((0, 2_000))), "a good one");
    assert!(p.cx.debug_bounds("sound-refused").is_none());
}

#[gpui::test]
fn the_name_follows_the_file_until_you_type_one(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    p.adding("Sad_trombone.wav", 1_000);
    let another = |p: &mut Page<'_>, file: &str, millis| {
        let path = p.wav(file, millis);
        p.on_form(|f, cx| f.take_file(path, cx));
        let whole = Some((0, u128::from(millis)));
        assert!(p.until(|p| p.part() == whole), "{file}");
        let form = p.form().unwrap();
        form.read_with(p.cx, |f, cx| f.name.read(cx).text().to_owned())
    };
    assert_eq!(another(&mut p, "door-bell.wav", 1_100), "door bell");
    assert_eq!(
        another(&mut p, "---.wav", 1_200),
        "",
        "not the one before's"
    );
    assert_eq!(another(&mut p, "gong.wav", 1_300), "gong");
    p.on_form(|f, cx| f.name.update(cx, |name, cx| name.set_text("Dinner", cx)));
    assert_eq!(another(&mut p, "horn.wav", 1_400), "Dinner");
    assert_eq!(another(&mut p, "bell.wav", 1_500), "Dinner");
}

#[gpui::test]
fn an_emoji_is_picked_beside_it_and_the_keys_come_back(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    p.on(|p, cx| p.add(cx));
    p.click("sound-emoji");
    assert!(p.labels("Dialog").contains(&"Emoji".into()));
    p.keys("escape");
    assert!(!p.labels("Dialog").contains(&"Emoji".into()));
    assert_eq!(p.focused().as_deref(), Some("Pick an emoji"));

    p.press();
    p.cx.simulate_input("party popper");
    p.keys("enter");
    let party = ReactionEmoji::parse("🎉").unwrap();
    let form = p.form().unwrap();
    assert_eq!(form.read_with(p.cx, |f, _| f.emoji.clone()), Some(party));
    let now = Some("Emoji: party popper. Pick another");
    assert_eq!(p.focused().as_deref(), now);
}

#[gpui::test]
fn changing_one_goes_back_to_it_unless_its_gone(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    let me = p.client.user_id();
    let (horn, gong) = (sound("Horn", Some(me)), sound("Gong", Some(me)));
    p.arrive(vec![horn.clone(), gong.clone()]);
    let title = |p: &mut Page<'_>| p.view.read_with(p.cx, |p, cx| p.inner_page(cx));
    p.on(|p, cx| p.change(gong.clone(), cx));
    assert_eq!(title(&mut p).as_deref(), Some("Gong"));
    assert_eq!(p.focused().as_deref(), Some("Name"));
    assert!(
        p.cx.debug_bounds("sound-choose").is_none(),
        "its file stays"
    );
    p.on(|p, cx| p.go_back(cx));
    assert_eq!(title(&mut p), None);
    assert_eq!(p.focused().as_deref(), Some("Change Gong"));

    p.on(|p, cx| p.change(gong, cx));
    p.arrive(vec![horn]);
    assert_eq!(title(&mut p), None, "someone deleted it");
    assert!(p.labels("Alert").contains(&"Gong was deleted.".into()));
}

#[gpui::test]
fn one_that_is_taken_down_stops(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    let horn = sound("Horn", None);
    p.arrive(vec![horn.clone()]);
    p.on(|p, cx| p.hear(&horn, cx));
    assert!(p.view.read_with(p.cx, |p, _| p.hearing.is_of(horn.id)));
    p.arrive(Vec::new());
    assert!(!p.view.read_with(p.cx, |p, _| p.hearing.is_on()));
}

#[gpui::test]
fn it_fits_the_narrowest_window(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner));
    p.cx.simulate_resize(size(gpui::px(340.0), gpui::px(900.0)));
    let long = "W".repeat(32);
    p.arrive(vec![sound(&long, None)]);
    let inside = |p: &mut Page<'_>, what: &'static str| {
        let at = p.cx.debug_bounds(what).expect(what);
        assert!(f32::from(at.right()) <= 340.0, "{what}: {at:?}");
    };
    inside(&mut p, "sound-add");
    p.adding(&format!("{long}.wav"), 9_000);
    for what in ["sound-start", "sound-length", "sound-hear", "sound-save"] {
        inside(&mut p, what);
    }
    // Wider than the page: it's over it, and all in the window.
    let room = size(gpui::px(crate::NARROWEST_WINDOW), gpui::px(400.0));
    p.cx.simulate_resize(room);
    let form = p.form().unwrap();
    p.cx.update(|window, cx| {
        form.update(cx, |form, cx| form.toggle_picker(None, window, cx));
    });
    p.cx.run_until_parked();
    let picker = p.cx.debug_bounds("sound-emoji-picker").expect("open");
    let all = gpui::Bounds::new(Default::default(), room);
    assert!(all.contains(&picker.origin) && all.contains(&picker.bottom_right()));
}

#[gpui::test]
fn what_would_be_lost_is_asked_about_first(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    let horn = sound("Horn", Some(p.client.user_id()));
    p.arrive(vec![horn.clone()]);
    let asks = |p: &mut Page<'_>| {
        let loses = p.view.read_with(p.cx, |p, cx| p.loses(cx));
        loses.map(|(ask, stay)| (ask.title, stay))
    };
    p.on(|p, cx| p.add(cx));
    assert_eq!(asks(&mut p), None, "nothing's there yet");
    p.on(|p, cx| p.go_back(cx));
    p.adding("bell.wav", 1_000);
    let discard = ("Discard this sound?".to_owned(), "Keep it");
    assert_eq!(asks(&mut p), Some(discard));
    p.on(|p, cx| p.add(cx));
    assert!(p.part().is_some(), "Add a sound… keeps the one there is");

    p.on(|p, cx| p.go_back(cx));
    p.on(|p, cx| p.change(horn, cx));
    assert_eq!(asks(&mut p), None, "as it was");
    p.on_form(|f, cx| f.name.update(cx, |name, cx| name.set_text("Honk", cx)));
    let discard = ("Discard your changes to Horn?".to_owned(), "Keep it");
    assert_eq!(asks(&mut p), Some(discard));
}

#[gpui::test]
fn cancel_while_it_is_sent_gives_it_up(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    p.adding("bell.wav", 5_000);
    p.click("sound-may-share");
    p.click("sound-save");
    assert!(p.labels("Button").contains(&"Saving…".into()));
    p.asked.borrow_mut().clear();
    p.click("sound-cancel");
    let asked = p.asked.borrow_mut().pop();
    assert!(
        matches!(asked, Some(SoundsEvent::Back)),
        "the panel's to ask"
    );
    p.on(|p, cx| p.asked_to_leave(cx));
    assert!(p.labels("Button").contains(&"Add sound".into()));
    // There's no server: had it gone on, it would have said so.
    crate::form::testing::run_jobs(&p.rt, p.cx);
    assert_eq!(p.problem(), None);
    assert!(p.part().is_some(), "it's all there, to add after all");
}

#[gpui::test]
fn someone_who_may_not_any_more_finds_it_closed(cx: &mut TestAppContext) {
    let member = Standing::built_in(Role::Member);
    let mut p = page(cx, adds());
    let horn = sound("Horn", Some(p.client.user_id()));
    p.arrive(vec![horn.clone()]);
    p.adding("bell.wav", 1_000);
    p.on(|p, cx| p.set_standing(adds(), cx));
    assert!(p.form().is_some(), "nothing changed");
    p.on(|p, cx| p.set_standing(member, cx));
    assert!(p.form().is_none());
    let said = "You can't do that here any more.";
    assert!(p.labels("Alert").contains(&said.into()));

    p.on(|p, cx| p.set_standing(adds(), cx));
    p.on(|p, cx| p.change(horn, cx));
    p.on(|p, cx| p.set_standing(member, cx));
    assert!(p.form().is_none());
}

/// Whoever manages the workspace, without the switch for emoji.
#[gpui::test]
fn whoever_manages_the_workspace_changes_all_and_adds_none(cx: &mut TestAppContext) {
    let manages = Switches::of(&[Switch::ManageWorkspace]);
    let mut p = page(cx, Standing::new(Role::Member, Switches::NONE, manages));
    p.arrive(vec![sound("Horn", Some(UserId::new()))]);
    let buttons = p.labels("Button");
    assert!(buttons.contains(&"Change Horn".into()));
    assert!(buttons.contains(&"Delete Horn".into()));
    assert!(p.cx.debug_bounds("sound-add").is_none());
}

#[gpui::test]
fn after_deleting_one_the_keys_are_on_the_next(cx: &mut TestAppContext) {
    let mut p = page(cx, Standing::built_in(Role::Owner));
    let sounds = ["Horn", "Gong", "Door"].map(|name| sound(name, None));
    p.arrive(sounds.to_vec());
    let delete = |p: &mut Page<'_>, gone: usize, left: Vec<SoundDto>| {
        let sound = sounds[gone].clone();
        let had = p
            .view
            .read_with(p.cx, |p, _| p.rows[&sound.id].change.clone());
        p.cx.update(|window, cx| window.focus(&had, cx));
        p.on(|p, cx| p.ask_to_delete(sound, cx));
        let Some(SoundsEvent::Confirm(question)) = p.asked.borrow_mut().pop() else {
            panic!("it asks");
        };
        p.cx.update(|window, cx| (question.on_yes)(window, cx));
        // The list says so before the answer is there.
        p.arrive(left);
    };
    delete(&mut p, 1, vec![sounds[0].clone(), sounds[2].clone()]);
    assert_eq!(p.focused().as_deref(), Some("Hear Door yourself"));
    p.on(|p, _| p.busy = false);
    delete(&mut p, 2, vec![sounds[0].clone()]);
    assert_eq!(p.focused().as_deref(), Some("Add a sound…"));
}

#[gpui::test]
fn the_emoji_button_closes_the_picker_it_opened(cx: &mut TestAppContext) {
    let mut p = page(cx, adds());
    // Room for the picker below its button.
    p.cx.simulate_resize(size(gpui::px(900.0), gpui::px(1200.0)));
    p.on(|p, cx| p.add(cx));
    crate::menu_button_tests::toggles(p.cx, "sound-emoji");
}
