//! Sending a picture or video whose hidden notes can't be taken out: you're asked first, and it
//! goes only if you say so. Nothing connects here, so what goes fails, and that's said.

use gpui::TestAppContext;
use yapp_domain::{ChannelMedium, Role};
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::with_notes;
use yapp_protocol::http::WorkspaceDto;

use crate::composer::ComposeTarget;
use crate::confirm::{Confirmation, asks};
use crate::shell::Shell;
use crate::shell_fixture::{Opened, open, workspace};

/// #general with "Look" and pictures of these kinds in the draft, the caret in the box.
fn drafted<'a>(
    cx: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    kinds: &[(&str, Kind)],
) -> Opened<'a> {
    drafted_in(
        workspace("Home", Role::Member, &["general"]),
        cx,
        dir,
        kinds,
    )
}

fn drafted_in<'a>(
    home: WorkspaceDto,
    cx: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    kinds: &[(&str, Kind)],
) -> Opened<'a> {
    let mut o = open(cx, vec![home], Vec::new());
    for (name, kind) in kinds {
        add(&mut o, dir, name, *kind);
    }
    o.shell(|s, window, cx| s.focus_composer(window, cx));
    o.cx.simulate_input("Look");
    o
}

/// Add a picture of `kind` called `name` to the draft.
fn add(o: &mut Opened<'_>, dir: &tempfile::TempDir, name: &str, kind: Kind) {
    let path = dir.path().join(name);
    std::fs::write(&path, with_notes(kind)).expect("written");
    o.shell(|s, _, cx| s.add_files(ComposeTarget::Channel, vec![path], cx));
}

fn question(o: &mut Opened<'_>) -> Option<String> {
    o.shell(|s, _, cx| {
        let confirming = s.confirming.as_ref()?;
        Some(confirming.dialog.read(cx).asks().title.clone())
    })
}

/// How many files the draft holds, and its text.
fn draft(o: &mut Opened<'_>) -> (usize, String) {
    o.shell(|s, _, cx| {
        let files = s.composer.model().attachments().len();
        (files, s.composer.input.read(cx).text().to_owned())
    })
}

#[gpui::test]
fn you_are_asked_before_a_picture_goes_with_its_notes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let kinds = [("beach.jpg", Kind::Jpeg), ("boat.heic", Kind::Other)];
    let mut o = drafted(cx, &dir, &kinds);
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some()), "asked");
    let asked = question(&mut o).expect("a question");
    assert_eq!(asked, "Send boat.heic with hidden notes?");

    o.cx.simulate_keystrokes("escape");
    o.run_jobs();
    let whole = (2, "Look".to_owned());
    assert_eq!(draft(&mut o), whole, "no: the draft stays as it was");
    assert!(o.shell(|s, _, _| s.composer_notice.is_none() && s.confirming.is_none()));

    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some()), "asked again");
    o.cx.simulate_keystrokes("enter");
    o.run_jobs();
    assert_eq!(question(&mut o), None, "Enter once more is no yes");
    assert!(o.shell(|s, _, _| s.composer_notice.is_none()), "not sent");
    assert_eq!(draft(&mut o), whole);

    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some()), "and again");
    o.cx.simulate_keystrokes("tab enter");
    assert!(o.until(|s| s.composer_notice.is_some()), "yes: it goes");
    assert_eq!(question(&mut o), None, "asked once");
    assert_eq!(draft(&mut o), whole, "and stays until it has gone");
}

/// It couldn't be sent, which says nothing about the answer. Another picture in its place
/// is another question.
#[gpui::test]
fn a_yes_holds_until_it_has_gone_or_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut o = drafted(cx, &dir, &[("boat.heic", Kind::Other)]);
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some()), "asked");
    o.cx.simulate_keystrokes("tab enter");
    assert!(o.until(|s| s.composer_notice.is_some()), "it didn't go");

    o.shell(|s, _, _| s.composer_notice = None);
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some() || s.composer_notice.is_some()));
    assert_eq!(question(&mut o), None, "answered already");

    let other = [with_notes(Kind::Other), b"more".to_vec()].concat();
    std::fs::write(dir.path().join("boat.heic"), other).expect("written");
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some()), "another picture");
}

#[gpui::test]
fn a_picture_that_can_be_cleaned_goes_without_a_question(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut o = drafted(cx, &dir, &[("beach.jpg", Kind::Jpeg)]);
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.composer_notice.is_some() || s.confirming.is_some()));
    assert_eq!(question(&mut o), None);
}

/// Nothing here can take a WebM apart, so it's asked about like a HEIC.
#[gpui::test]
fn you_are_asked_before_a_video_goes_with_its_notes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut o = drafted(cx, &dir, &[]);
    let path = dir.path().join("screen.webm");
    std::fs::write(&path, b"\x1A\x45\xDF\xA3 and more").expect("written");
    o.shell(|s, _, cx| s.add_files(ComposeTarget::Channel, vec![path], cx));
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some()), "asked");
    let asked = question(&mut o).expect("a question");
    assert_eq!(asked, "Send screen.webm with hidden notes?");
}

/// It comes a moment after Enter, and by then you may be asked something else.
#[gpui::test]
fn it_never_takes_the_place_of_another_question(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut o = drafted(cx, &dir, &[("boat.heic", Kind::Other)]);
    o.cx.simulate_keystrokes("enter");
    o.shell(|s, window, cx| {
        assert!(s.confirming.is_none(), "still looking at the picture");
        let other = Confirmation::new(asks::block("Kim"), cx, |_: &mut Shell, _, _| {});
        s.ask(other, window, cx);
    });
    let asked = question(&mut o);
    assert!(
        o.until(|s| s.composer_notice.is_some()),
        "it's said instead"
    );
    assert!(asked.is_some());
    assert_eq!(question(&mut o), asked);
    assert_eq!(draft(&mut o), (1, "Look".to_owned()));
}

/// A yes is about the pictures it named, so one added since is asked about by itself.
fn asks_again_for_another(o: &mut Opened<'_>, dir: &tempfile::TempDir) {
    let sends = |name: &str| Some(format!("Send {name} with hidden notes?"));
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.confirming.is_some()), "asked");
    assert_eq!(question(o), sends("boat.heic"));
    add(o, dir, "lake.heic", Kind::Other);
    o.cx.simulate_keystrokes("tab enter");
    o.run_jobs();
    assert!(o.until(|s| s.confirming.is_some() || s.composer_notice.is_some()));
    assert_eq!(question(o), sends("lake.heic"));
    o.cx.simulate_keystrokes("tab enter");
    assert!(o.until(|s| s.confirming.is_some() || s.composer_notice.is_some()));
    assert_eq!(question(o), None, "both were asked about");
}

#[gpui::test]
fn a_yes_is_about_the_pictures_it_named(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut o = drafted(cx, &dir, &[("boat.heic", Kind::Other)]);
    asks_again_for_another(&mut o, &dir);
}

#[gpui::test]
fn a_post_asks_as_a_message_does(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut forum = workspace("Home", Role::Member, &["posts"]);
    forum.channels[0].medium = ChannelMedium::Forum;
    let mut o = drafted_in(forum, cx, &dir, &[("boat.heic", Kind::Other)]);
    o.shell(|s, window, cx| {
        let title = s.forum.as_ref().expect("a forum").title.clone();
        title.update(cx, |t, cx| t.set_text("A trip", cx));
        s.focus_composer(window, cx);
    });
    asks_again_for_another(&mut o, &dir);
}
