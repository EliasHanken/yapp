use yapp_bench::tail::Tail;

#[test]
fn keeps_everything_under_the_cap() {
    let mut t = Tail::new(64);
    t.push(b"first line\n");
    t.push(b"second line\n");
    assert_eq!(t.text(), "first line\nsecond line\n");
    assert_eq!(Tail::new(64).text(), "");
}

#[test]
fn keeps_only_the_last_bytes_from_a_line_start() {
    let mut t = Tail::new(32);
    for i in 0..100 {
        t.push(format!("line {i:03}\n").as_bytes());
    }
    let text = t.text();
    // 32 bytes hold the last 3.5 lines of 9 bytes; the cut-off half line is dropped, so
    // the text starts on a line boundary.
    let mut lines = text.lines();
    let note = lines.next().unwrap();
    assert!(note.contains("not kept"), "{text}");
    assert!(note.contains("bytes"), "{text}");
    assert_eq!(
        lines.collect::<Vec<_>>(),
        vec!["line 097", "line 098", "line 099"]
    );
    // The kept part is bounded by the cap (the note is a single short line on top).
    assert!(text.len() <= 32 + note.len() + 1, "{}", text.len());
}

#[test]
fn a_single_long_line_is_kept_as_its_tail() {
    let mut t = Tail::new(8);
    t.push(b"abcdefghijklmnopqrstuvwxyz");
    let text = t.text();
    assert!(text.ends_with("stuvwxyz"), "{text}");
    assert!(
        text.contains("18"),
        "the note counts the dropped bytes: {text}"
    );
}

#[test]
fn split_utf8_at_the_cut_does_not_panic() {
    let mut t = Tail::new(5);
    t.push("ééééé".as_bytes());
    let text = t.text();
    assert!(text.ends_with("éé"), "{text}");
}
