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
