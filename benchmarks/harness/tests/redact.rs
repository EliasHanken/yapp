use std::path::Path;

use yapp_bench::redact::report_path;

#[test]
fn report_paths_never_carry_the_home_directory() {
    let root = Path::new("/home/someone/src/yapp");
    let home = Some(Path::new("/home/someone"));
    // Inside the repository: relative to it.
    assert_eq!(
        report_path(
            Path::new("/home/someone/src/yapp/target/release/yapp-gpui"),
            root,
            home
        ),
        "target/release/yapp-gpui"
    );
    // Elsewhere under home: `~`.
    assert_eq!(
        report_path(Path::new("/home/someone/Apps/x"), root, home),
        "~/Apps/x"
    );
    // Anywhere else: unchanged.
    assert_eq!(
        report_path(Path::new("/opt/yapp/x"), root, home),
        "/opt/yapp/x"
    );
    assert_eq!(
        report_path(Path::new("/opt/yapp/x"), root, None),
        "/opt/yapp/x"
    );
}

use yapp_bench::redact::{Identity, scrub};

fn someone() -> Identity {
    Identity {
        homes: vec!["/Users/someone".into()],
        user: Some("someone".into()),
        hosts: vec!["someones-laptop.local".into(), "someones-laptop".into()],
    }
}

#[test]
fn scrub_drops_home_user_and_host_like_the_xplat_logs() {
    let text = "error: /Users/someone/src/yapp/x.rs on someones-laptop.local (someones-laptop) by someone\n";
    assert_eq!(
        scrub(text, &someone()),
        "error: ~/src/yapp/x.rs on <host> (<host>) by <user>\n"
    );
    // Git Bash's `HOME` and Windows' `USERPROFILE` name the same folder; a profile
    // folder can differ from the user name, and `{:?}` doubles backslashes.
    let windows = Identity::with_homes(
        &["/c/Users/markus.PC", r"C:\Users\markus.PC"],
        Some("markus".into()),
        vec!["DESKTOP-1234".into()],
    );
    assert_eq!(
        scrub(
            r"C:\Users\markus.PC\yapp\target\release\yapp-gpui.exe on DESKTOP-1234",
            &windows
        ),
        r"~\yapp\target\release\yapp-gpui.exe on <host>"
    );
    assert_eq!(
        scrub(
            r#"path: "C:\\Users\\markus.PC\\yapp" and C:/Users/markus.PC/x"#,
            &windows
        ),
        r#"path: "~\\yapp" and ~/x"#
    );
    assert_eq!(scrub("/c/Users/markus.PC/yapp", &windows), "~/yapp");
}

#[test]
fn scrub_ignores_unknown_or_empty_parts() {
    let none = Identity::with_homes(&["", "/"], Some(String::new()), vec![String::new()]);
    // A home of `/` (some services) would turn every slash into `~`.
    assert_eq!(scrub("nothing/to hide", &none), "nothing/to hide");
    // The current machine's identity is found at all (home and user are always set
    // where the benchmarks run).
    let me = Identity::current();
    assert!(!me.homes.is_empty());
    assert!(me.user.as_deref().is_some_and(|u| !u.is_empty()));
}

fn lines_of(input: &str, max_line: u64, id: &Identity) -> String {
    let mut out = String::new();
    yapp_bench::redact::scrubbed_lines(input.as_bytes(), max_line, id, |l| out.push_str(l));
    out
}

#[test]
fn an_over_long_line_never_leaks_a_secret_cut_at_the_limit() {
    let id = Identity::with_homes(&["/home/abc-def"], None, Vec::new());
    // The 20-byte limit falls inside the home path: "0123456789012/home/a" | "bc-def/x".
    let out = lines_of("0123456789012/home/abc-def/x\nok /home/abc-def\n", 20, &id);
    assert!(!out.contains("bc-def"), "{out}");
    assert!(!out.contains("/home"), "{out}");
    // The rest of the long line is dropped; the next line is whole and scrubbed.
    assert_eq!(out, "0123456789012 [truncated]\nok ~\n");
    // The limit can fall inside a multibyte character of a secret, too.
    let id = Identity::with_homes(&["/home/zoë"], None, Vec::new());
    let out = lines_of("012345678/home/zoë\n", 18, &id);
    assert!(!out.contains("/home/zo"), "{out}");
    // Short lines are whole and scrubbed as usual.
    assert_eq!(lines_of("at /home/zoë\n", 64, &id), "at ~\n");
}
