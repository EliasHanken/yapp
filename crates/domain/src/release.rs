//! How a build names its release, for the server's `ready` and the app's About and updates page:
//! the package version, and the commit when a release build sets `YAPP_BUILD_COMMIT` at
//! compile time (beta slice 2). Never anything about the machine that built it.

/// `0.0.1`, or `0.0.1 (abc1234)`: the commit's first 12 characters when it is a plain
/// hex id. Anything else set by mistake (a path, a sentence) is left out, not shown.
pub fn release_label(version: &str, commit: Option<&str>) -> String {
    match commit.map(str::trim) {
        Some(c) if !c.is_empty() && c.chars().all(|ch| ch.is_ascii_hexdigit()) => {
            format!("{version} ({})", &c[..c.len().min(12)])
        }
        _ => version.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hex_commit_is_shortened_and_anything_else_left_out() {
        assert_eq!(release_label("0.0.1", None), "0.0.1");
        assert_eq!(release_label("0.0.1", Some("")), "0.0.1");
        assert_eq!(release_label("0.0.1", Some("abc1234")), "0.0.1 (abc1234)");
        assert_eq!(
            release_label("0.0.1", Some("7b2d7ff0123456789abcdef")),
            "0.0.1 (7b2d7ff01234)"
        );
        assert_eq!(release_label("0.0.1", Some("/home/ci/build")), "0.0.1");
        assert_eq!(release_label("0.0.1", Some("main dirty")), "0.0.1");
    }
}
