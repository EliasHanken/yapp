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
        home: Some("/Users/someone".into()),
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
    let windows = Identity {
        home: Some(r"C:\Users\markus".into()),
        user: Some("markus".into()),
        hosts: vec!["DESKTOP-1234".into()],
    };
    assert_eq!(
        scrub(
            r"C:\Users\markus\yapp\target\release\yapp-gpui.exe on DESKTOP-1234",
            &windows
        ),
        r"~\yapp\target\release\yapp-gpui.exe on <host>"
    );
}

#[test]
fn scrub_ignores_unknown_or_empty_parts() {
    let none = Identity {
        home: None,
        user: Some(String::new()),
        hosts: vec![String::new()],
    };
    assert_eq!(scrub("nothing to hide", &none), "nothing to hide");
    // The current machine's identity is found at all (home and user are always set
    // where the benchmarks run).
    let me = Identity::current();
    assert!(me.home.is_some());
    assert!(me.user.as_deref().is_some_and(|u| !u.is_empty()));
}
