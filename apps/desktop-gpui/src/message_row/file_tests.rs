//! The right-click menu of a picture, a video or a file in a message: its own rows, then
//! the message's.

use gpui::{Modifiers, MouseButton, TestAppContext};
use yapp_domain::{Role, Standing};
use yapp_protocol::http::{AttachmentDto, MessageDto};

use crate::a11y_tree;
use crate::attachments::LocalFile;
use crate::composer::ComposeTarget;
use crate::gallery::testing::image;
use crate::shell_fixture::{Opened, message, open, person, workspace};

const PICTURE: [&str; 5] = [
    "Open",
    "Copy image",
    "Save…",
    "Show in folder",
    "Open in default app",
];
/// The message's, on this server.
const MESSAGE: [&str; 2] = ["Copy text", "Report…"];

/// General with one message from Mira holding `files`, the pictures among them here.
fn holding(cx: &mut TestAppContext, files: Vec<AttachmentDto>) -> (Opened<'_>, MessageDto) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let mut said = message(home.channels[0].id, 1, &person("Mira"), "look");
    said.attachments = files;
    let mut o = open(cx, vec![home.clone()], vec![said.clone()]);
    let files = said.attachments.clone();
    // The look for them ends first, or it would say that they couldn't be fetched.
    assert!(o.until(|s| !(s.local_files.values()).any(|f| matches!(f, LocalFile::Loading))));
    o.shell(|s, window, cx| {
        s.client
            .pretend_all_to_run(home.id, Standing::before_roles(Role::Owner));
        s.left_at.details_open = false;
        for file in files.iter().filter(|f| f.image.is_some()) {
            let here = LocalFile::Ready("/nowhere/picture.png".into());
            s.local_files.insert(file.id, here);
        }
        s.focus_composer(window, cx);
    });
    (o, said)
}

pub(crate) fn notes() -> AttachmentDto {
    AttachmentDto {
        image: None,
        content_type: "application/pdf".into(),
        ..image("notes.pdf")
    }
}

fn right_click(o: &mut Opened<'_>, on: &'static str) {
    let at = o.cx.debug_bounds(on).expect("drawn").center();
    let none = Modifiers::none();
    o.cx.simulate_mouse_down(at, MouseButton::Right, none);
    o.cx.simulate_mouse_up(at, MouseButton::Right, none);
    o.cx.run_until_parked();
}

/// The open menus' names.
fn menus(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let menus = tree.with_role("Menu").into_iter();
    menus.filter_map(|m| m.label.clone()).collect()
}

/// The open menu's rows.
fn rows(o: &mut Opened<'_>) -> Vec<String> {
    let tree = a11y_tree::tree(o.cx);
    let rows = tree.with_role("MenuItem").into_iter();
    rows.filter_map(|r| r.label.clone()).collect()
}

#[gpui::test]
fn a_picture_has_its_own_rows_over_its_messages(cx: &mut TestAppContext) {
    let (mut o, _) = holding(cx, vec![image("cat.png")]);
    right_click(&mut o, "picture-cat.png");
    assert_eq!(
        menus(&mut o),
        ["Image: cat.png"],
        "and not the message's too"
    );
    assert_eq!(rows(&mut o), [&PICTURE[..], &MESSAGE[..]].concat());

    right_click(&mut o, "text-0");
    assert_eq!(menus(&mut o), ["Message"]);
    assert_eq!(rows(&mut o), MESSAGE, "beside it, the message's alone");
}

#[gpui::test]
fn the_rows_are_for_the_picture_under_the_pointer(cx: &mut TestAppContext) {
    let (mut o, _) = holding(cx, vec![image("cat.png"), image("dog.png")]);
    right_click(&mut o, "picture-dog.png");
    o.cx.simulate_keystrokes("down enter");
    o.cx.run_until_parked();
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("Dialog", "Image: dog.png"));
}

#[gpui::test]
fn the_menu_key_on_a_picture_opens_its_menu_and_gives_the_keys_back(cx: &mut TestAppContext) {
    let (mut o, _) = holding(cx, vec![image("cat.png")]);
    o.tab_to("Open cat.png");
    o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(menus(&mut o), ["Image: cat.png"]);
    o.cx.simulate_keystrokes("escape");
    assert_eq!(menus(&mut o), [""; 0]);
    let tree = a11y_tree::tree(o.cx);
    let on = tree
        .nodes
        .iter()
        .find(|n| Some(&n.key) == tree.focus.as_ref());
    assert_eq!(on.and_then(|n| n.label.as_deref()), Some("Open cat.png"));

    o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
    o.cx.simulate_keystrokes("shift-f10");
    assert_eq!(menus(&mut o), ["Message"], "on the message, its own");
}

#[gpui::test]
fn a_picture_that_didnt_load_offers_another_try(cx: &mut TestAppContext) {
    let (mut o, said) = holding(cx, vec![image("cat.png")]);
    let id = said.attachments[0].id;
    o.shell(|s, _, cx| {
        s.local_files.insert(id, LocalFile::Failed);
        cx.notify();
    });
    right_click(&mut o, "picture-cat.png");
    assert_eq!(rows(&mut o)[..2], ["Try again", "Save…"]);
    o.cx.simulate_keystrokes("down enter");
    let trying = o.shell(|s, _, _| matches!(s.local_files.get(&id), Some(LocalFile::Loading)));
    assert!(trying);
}

#[gpui::test]
fn a_file_can_be_saved_from_its_menu(cx: &mut TestAppContext) {
    let (mut o, said) = holding(cx, vec![notes()]);
    let kept = said.attachments[0].clone();
    let client = o.shell(|s, _, _| s.client.clone());
    o.rt.block_on(client.pretend_downloaded(&kept, b"the notes".to_vec()))
        .expect("a copy held");
    right_click(&mut o, "file-notes.pdf");
    assert_eq!(menus(&mut o), ["File: notes.pdf"]);
    assert_eq!(rows(&mut o), [&["Save…"][..], &MESSAGE[..]].concat());
    let folder = tempfile::tempdir().unwrap();
    let saved = folder.path().join("notes.pdf");
    o.cx.simulate_keystrokes("down enter");
    let to = saved.clone();
    o.cx.simulate_new_path_selection(move |_| Some(to.clone()));
    assert!(o.until(|_| saved.exists()));
}

/// The message is on screen twice: in the channel, and over its thread.
#[gpui::test]
fn a_picture_atop_a_thread_has_its_own_rows_and_one_menu(cx: &mut TestAppContext) {
    let (mut o, said) = holding(cx, vec![image("cat.png")]);
    o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        let root = s.client.message(said.id).unwrap().expect("held");
        s.open_thread(&root, window, cx);
        // Only the thread's is left to find.
        s.list = None;
        cx.notify();
    });
    right_click(&mut o, "picture-cat.png");
    assert_eq!(menus(&mut o), ["Image: cat.png"]);
    assert_eq!(rows(&mut o), PICTURE, "the message's are on its row");
}

/// A right-click in one place doesn't open it in the other.
#[gpui::test]
fn a_message_shown_in_both_places_opens_one_menu(cx: &mut TestAppContext) {
    let home = workspace("Home", Role::Owner, &["general"]);
    let channel = home.channels[0].id;
    let mira = person("Mira");
    let root = message(channel, 1, &mira, "look");
    let mut both = message(channel, 2, &mira, "here too");
    both.thread_root = Some(root.id);
    both.thread_seq = Some(crate::shell_fixture::seq(1));
    let id = both.id;
    let mut o = open(cx, vec![home], vec![root.clone(), both]);
    let local_id = o.shell(|s, window, cx| {
        s.client.pretend_server_has_threads(true);
        s.left_at.details_open = false;
        let root = s.client.message(root.id).unwrap().expect("held");
        s.open_thread(&root, window, cx);
        s.client.message(id).unwrap().expect("held").local_id
    });
    let press = gpui::MouseDownEvent {
        button: MouseButton::Right,
        ..Default::default()
    };
    for pane in [ComposeTarget::Channel, ComposeTarget::Thread] {
        o.shell(|s, window, cx| s.row_right_clicked(local_id, pane, &press, window, cx));
        assert_eq!(menus(&mut o), ["Message"], "{pane:?}");
    }
}
