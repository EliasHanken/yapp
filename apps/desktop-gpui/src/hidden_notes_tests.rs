//! Sending a picture whose hidden notes can't be taken out: you're asked first, and it
//! goes only if you say so. Nothing connects here, so what goes fails, and that's said.

use gpui::TestAppContext;
use yapp_domain::Role;
use yapp_picture_notes::Kind;
use yapp_picture_notes::samples::with_notes;

use crate::composer::ComposeTarget;
use crate::shell_fixture::{Opened, open, workspace};

/// #general with "Look" and pictures of these kinds in the draft, the caret in the box.
fn drafted<'a>(
    cx: &'a mut TestAppContext,
    dir: &tempfile::TempDir,
    kinds: &[(&str, Kind)],
) -> Opened<'a> {
    let home = workspace("Home", Role::Member, &["general"]);
    let mut o = open(cx, vec![home], Vec::new());
    let paths: Vec<_> = (kinds.iter())
        .map(|(name, kind)| {
            let path = dir.path().join(name);
            std::fs::write(&path, with_notes(*kind)).expect("written");
            path
        })
        .collect();
    o.shell(|s, window, cx| {
        s.focus_composer(window, cx);
        s.add_files(ComposeTarget::Channel, paths, cx);
    });
    o.cx.simulate_input("Look");
    o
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
    assert!(o.until(|s| s.composer_notice.is_some()), "yes: it goes");
    assert_eq!(question(&mut o), None, "asked once");
    assert_eq!(draft(&mut o), whole, "and stays until it has gone");
}

#[gpui::test]
fn a_picture_that_can_be_cleaned_goes_without_a_question(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("a folder");
    let mut o = drafted(cx, &dir, &[("beach.jpg", Kind::Jpeg)]);
    o.cx.simulate_keystrokes("enter");
    assert!(o.until(|s| s.composer_notice.is_some() || s.confirming.is_some()));
    assert_eq!(question(&mut o), None);
}
