//! Stepping past the rows on screen, what the viewer says when something fails, and its
//! zoom buttons.

mod menu;

use std::path::Path;

use gpui::TestAppContext;
use yapp_domain::Role;
use yapp_protocol::http::{AttachmentDto, MessageDto, UserDto, WorkspaceDto};

use crate::a11y_tree;
use crate::attachments::LocalFile;
use crate::gallery::testing::image;
use crate::image_zoom::Zoom;
use crate::shell::Shell;
use crate::shell_fixture::{Opened, message, open, person, workspace};

/// `#general` of a workspace, and its messages `held`, those in `images` with an image
/// named after their number.
fn general(
    held: std::ops::RangeInclusive<i64>,
    images: &[i64],
    by: impl Fn(i64) -> UserDto,
) -> (WorkspaceDto, Vec<MessageDto>) {
    let home = workspace("Home", Role::Member, &["general"]);
    let channel = home.channels[0].id;
    let messages = held.map(|n| {
        let mut m = message(channel, n, &by(n), "hello");
        if images.contains(&n) {
            m.attachments = vec![image(&format!("{n}.png"))];
        }
        m
    });
    let messages = messages.collect();
    (home, messages)
}

/// Open the viewer on the newest message's image, with what's held beside it found.
fn view_newest(o: &mut Opened<'_>, messages: &[MessageDto]) {
    let newest = messages.last().unwrap().attachments[0].clone();
    o.shell(|s, window, cx| s.open_image_viewer(newest, window, cx));
    assert!(settled(o), "the look at what's held ends");
}

/// Wait until the viewer isn't looking for images.
fn settled(o: &mut Opened<'_>) -> bool {
    let settled = o.until(|s| {
        s.image_viewer
            .as_ref()
            .is_some_and(|v| !v.beyond.is_looking())
    });
    o.cx.run_until_parked();
    settled
}

fn step(o: &mut Opened<'_>, key: &str) {
    o.cx.simulate_keystrokes(key);
    assert!(settled(o));
}

fn shows(o: &mut Opened<'_>, name: &str) -> bool {
    a11y_tree::tree(o.cx).has("Dialog", &format!("Image: {name}"))
}

fn can_go_back(o: &mut Opened<'_>) -> bool {
    a11y_tree::tree(o.cx).has("Button", "Previous image")
}

/// What stands for an image that isn't here, as none is in these tests.
const NOT_LOADED: &str = "Couldn't load this image";

/// What else the viewer says failed, as a screen reader is told at once.
fn failure(o: &mut Opened<'_>) -> Option<String> {
    let tree = a11y_tree::tree(o.cx);
    let dialog = tree.one("Dialog");
    let alert =
        |n: &&&a11y_tree::A11yNode| n.role == "Alert" && n.label.as_deref() != Some(NOT_LOADED);
    let mut below = tree.children_of(dialog);
    let mut at = 0;
    while at < below.len() {
        let more = tree.children_of(below[at]);
        below.extend(more);
        at += 1;
    }
    below.iter().find(alert).and_then(|n| n.label.clone())
}

#[gpui::test]
fn stepping_back_goes_past_the_rows_on_screen(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(1..=600, &[2, 300, 600], |_| mira.clone());
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    step(&mut o, "left");
    assert!(shows(&mut o, "300.png"));
    step(&mut o, "left");
    assert!(shows(&mut o, "2.png"));
    assert!(!can_go_back(&mut o), "the first image of the channel");
    step(&mut o, "right");
    assert!(shows(&mut o, "300.png"));
}

#[gpui::test]
fn images_of_people_you_blocked_are_passed_over(cx: &mut TestAppContext) {
    let (mira, spam) = (person("Mira"), person("Spam"));
    let blocked = spam.id;
    let (home, messages) = general(1..=300, &[1, 150, 300], |n| match n {
        150 => spam.clone(),
        _ => mira.clone(),
    });
    let mut o = open(cx, vec![home], messages.clone());
    o.shell(|s, _, _| s.client.pretend_blocked(blocked));
    view_newest(&mut o, &messages);
    step(&mut o, "left");
    assert!(shows(&mut o, "1.png"));
}

#[gpui::test]
fn an_image_that_didnt_load_says_so_at_once(cx: &mut TestAppContext) {
    let (home, messages) = general(1..=1, &[1], |_| person("Mira"));
    let id = messages[0].attachments[0].id;
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    o.shell(|s, _, cx| {
        s.local_files.insert(id, LocalFile::Failed);
        cx.notify();
    });
    let tree = a11y_tree::tree(o.cx);
    assert!(
        tree.said().contains(&("Assertive", NOT_LOADED)),
        "{:?}",
        tree.said()
    );
}

/// The start of the channel isn't held, and the server can't be reached.
#[gpui::test]
fn stepping_back_without_the_server_says_so_in_the_viewer(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(101..=300, &[300], |_| mira.clone());
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    assert!(can_go_back(&mut o), "there may be older ones on the server");
    assert_eq!(failure(&mut o), None, "and it doesn't ask until you do");
    step(&mut o, "left");
    assert!(shows(&mut o, "300.png"));
    let line = failure(&mut o).expect("a line about it");
    assert!(line.starts_with("Couldn't look for older images"), "{line}");
    assert!(can_go_back(&mut o), "to try again");
}

fn is_looking(o: &mut Opened<'_>) -> bool {
    o.shell(|s, _, _| (s.image_viewer.as_ref()).is_some_and(|v| v.beyond.is_looking()))
}

#[gpui::test]
fn an_arrow_held_down_goes_through_the_images_here_and_loads_no_more(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(101..=300, &[250, 260, 300], |_| mira.clone());
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    step(&mut o, "left");
    assert!(shows(&mut o, "260.png"));
    o.goes_on("left", 1);
    assert!(settled(&mut o));
    assert!(shows(&mut o, "250.png"));
    o.goes_on("left", 3);
    assert!(!is_looking(&mut o), "not until it's pressed again");
    assert_eq!(failure(&mut o), None);
    o.cx.simulate_keystrokes("left");
    assert!(is_looking(&mut o));
}

#[gpui::test]
fn closing_the_viewer_stops_the_look_through_history(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(101..=300, &[300], |_| mira.clone());
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    // What opening the channel began is over.
    o.run_jobs();
    let jobs = |o: &Opened<'_>| o.rt.metrics().num_alive_tasks();
    let before = jobs(&o);
    o.cx.simulate_keystrokes("left");
    assert_eq!(jobs(&o), before + 1, "it looks");
    o.cx.simulate_keystrokes("escape");
    assert!(o.shell(|s, _, _| s.image_viewer.is_none()));
    // Enough for a stopped one to go, too little for an answer.
    o.rt.block_on(tokio::task::yield_now());
    assert_eq!(jobs(&o), before);
}

/// Messages 6 to 100 aren't held, and the server can't be reached.
#[gpui::test]
fn stepping_on_doesnt_pass_over_messages_that_arent_here(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, mut messages) = general(1..=300, &[5, 300], |_| mira.clone());
    messages.retain(|m| !(6..=100).contains(&m.seq.expect("sent").get()));
    let mut o = open(cx, vec![home], messages.clone());
    // As if you had scrolled up there.
    o.shell(|s, _, _| s.list.as_mut().and_then(|l| l.row(4)));
    view_newest(&mut o, &messages[..5]);
    step(&mut o, "right");
    assert!(shows(&mut o, "5.png"), "not the one after the gap");
    let line = failure(&mut o).expect("a line about it");
    assert!(line.starts_with("Couldn't look for newer images"), "{line}");
}

/// Save `file` in `folder`, as Download does.
fn save(o: &mut Opened<'_>, file: &AttachmentDto, folder: &Path) {
    let file = file.clone();
    o.shell(|s, _, cx| s.save_file(file, cx));
    o.cx.simulate_new_path_selection(|_| Some(folder.join("1.png")));
}

/// Wait until the viewer says something (`said`), or nothing.
fn note_is(o: &mut Opened<'_>, said: bool) -> bool {
    o.until(|s| (s.image_viewer.as_ref()).is_some_and(|v| v.note.is_some() == said))
}

/// Its caption is all you see: the line under the composer is behind the viewer.
#[gpui::test]
fn a_download_that_fails_says_so_where_you_see_it(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(1..=1, &[1], |_| mira.clone());
    let file = messages[0].attachments[0].clone();
    let folder = tempfile::tempdir().unwrap();
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    save(&mut o, &file, folder.path());
    assert!(note_is(&mut o, true));
    let line = failure(&mut o).expect("a line about it");
    assert!(line.starts_with("Not saved"), "{line}");
    o.shell(|s, _, _| assert_eq!(s.composer_notice, None, "said once"));

    o.shell(|s, window, cx| s.close_image_viewer(window, cx));
    save(&mut o, &file, folder.path());
    assert!(o.until(|s| s.composer_notice.is_some()), "without a viewer");
}

/// The line is about the try before.
#[gpui::test]
fn trying_the_image_again_takes_the_failure_away(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(1..=1, &[1], |_| mira.clone());
    let file = messages[0].attachments[0].clone();
    let folder = tempfile::tempdir().unwrap();
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    save(&mut o, &file, folder.path());
    assert!(note_is(&mut o, true));
    // Showing it fails by itself, maybe after saving it did.
    let shown = |s: &mut Shell| matches!(s.local_files.get(&file.id), Some(LocalFile::Failed));
    assert!(o.until(shown));
    o.tab_to("Try again");
    o.press("enter");
    assert_eq!(failure(&mut o), None);
}

#[gpui::test]
fn a_download_that_works_takes_the_failure_away(cx: &mut TestAppContext) {
    let mira = person("Mira");
    let (home, messages) = general(1..=1, &[1], |_| mira.clone());
    let file = messages[0].attachments[0].clone();
    let folder = tempfile::tempdir().unwrap();
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    save(&mut o, &file, folder.path());
    assert!(note_is(&mut o, true));
    let client = o.shell(|s, _, _| s.client.clone());
    let kept = client.pretend_downloaded(&file, b"an image".to_vec());
    o.rt.block_on(kept).expect("a copy held");
    save(&mut o, &file, folder.path());
    let saved = folder.path().join("1.png");
    assert!(o.until(|_| saved.exists()));
    assert!(note_is(&mut o, false), "it's saved now");
}

const NO_SMALLER: &str = "It's at its smallest";
const NO_LARGER: &str = "It's at its largest";

/// The viewer open on a small image by itself.
fn view_one(cx: &mut TestAppContext) -> Opened<'_> {
    let mira = person("Mira");
    let (home, messages) = general(1..=1, &[1], |_| mira.clone());
    let mut o = open(cx, vec![home], messages.clone());
    view_newest(&mut o, &messages);
    o
}

fn zoom(o: &mut Opened<'_>) -> Zoom {
    o.shell(|s, _, _| s.image_viewer.as_ref().expect("it's open").zoom)
}

/// What a screen reader adds to the name of the button called `label`.
fn says(o: &mut Opened<'_>, label: &str) -> Option<String> {
    a11y_tree::tree(o.cx).labelled(label).description.clone()
}

#[gpui::test]
fn the_zoom_buttons_do_what_their_keys_do(cx: &mut TestAppContext) {
    let mut o = view_one(cx);
    o.cx.simulate_keystrokes("+");
    let once = zoom(&mut o);
    o.cx.simulate_keystrokes("+");
    let twice = zoom(&mut o);
    o.cx.simulate_keystrokes("0");
    assert!(zoom(&mut o).is_fitted());

    o.tab_to("Zoom in");
    o.press("enter");
    assert_eq!(zoom(&mut o), once);
    o.press("enter");
    assert_eq!(zoom(&mut o), twice, "it still has the keys");
    o.tab_to("Zoom out");
    o.press("enter");
    o.press("enter");
    assert!(zoom(&mut o).is_fitted());
}

/// They stay where they are, so nothing slides under the next press.
#[gpui::test]
fn a_zoom_button_with_nowhere_to_go_says_so_and_does_nothing(cx: &mut TestAppContext) {
    let mut o = view_one(cx);
    assert_eq!(says(&mut o, "Zoom out").as_deref(), Some(NO_SMALLER));
    assert_eq!(says(&mut o, "Zoom in"), None);
    o.tab_to("Zoom out");
    o.press("enter");
    assert_eq!(zoom(&mut o), Zoom::FIT);

    o.tab_to("Zoom in");
    for _ in 0..20 {
        o.press("enter");
    }
    let largest = zoom(&mut o);
    assert_eq!(says(&mut o, "Zoom in").as_deref(), Some(NO_LARGER));
    assert_eq!(says(&mut o, "Zoom out"), None);
    o.press("enter");
    assert_eq!(zoom(&mut o), largest);
}

#[gpui::test]
fn an_image_that_doesnt_say_its_size_has_no_zoom_buttons(cx: &mut TestAppContext) {
    let mut o = view_one(cx);
    let mut unsized_image = image("unknown.png");
    unsized_image.image = None;
    o.shell(|s, window, cx| s.open_image_viewer(unsized_image, window, cx));
    let tree = a11y_tree::tree(o.cx);
    assert!(tree.has("Button", "Close"));
    assert!(!tree.has("Button", "Zoom in") && !tree.has("Button", "Zoom out"));
}
