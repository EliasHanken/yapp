//! A source path as a report may show it: never the build machine's folders.

/// `path` without anything that says whose machine built it:
/// - a Cargo registry path becomes `<cargo>/<crate>-<version>/…`;
/// - a Rust standard library path becomes `<rust>/…`;
/// - a path inside this repo keeps only its repo-relative part (`apps/…`, `crates/…`);
/// - anything else keeps only its file name.
pub fn repo_relative(path: &str) -> String {
    let path = path.replace('\\', "/");
    if let Some((_, rest)) = path.split_once("/registry/src/") {
        // `index.crates.io-1949cf8c6b5b557f/serde-1.0.228/src/de.rs`
        let rest = rest.split_once('/').map_or(rest, |(_, r)| r);
        return format!("<cargo>/{rest}");
    }
    if let Some((_, rest)) = path.split_once("/lib/rustlib/src/rust/") {
        return format!("<rust>/{rest}");
    }
    if let Some((_, rest)) = path.split_once("/rustc/") {
        // `/rustc/<commit>/library/core/src/panicking.rs`
        let rest = rest.split_once('/').map_or(rest, |(_, r)| r);
        return format!("<rust>/{rest}");
    }
    let parts: Vec<&str> = path.split('/').collect();
    if let Some(at) = parts
        .iter()
        .position(|p| matches!(*p, "apps" | "crates" | "benchmarks" | "examples"))
    {
        return parts[at..].join("/");
    }
    parts.last().copied().unwrap_or_default().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_paths_keep_only_the_repo_relative_part() {
        let cases = [
            (
                "/Users/someone/dev/yapp/apps/desktop-gpui/src/shell.rs",
                "apps/desktop-gpui/src/shell.rs",
            ),
            (
                "/home/ci/work/yapp/.claude/worktrees/x/crates/client-core/src/engine.rs",
                "crates/client-core/src/engine.rs",
            ),
            (
                "C:\\Users\\someone\\yapp\\crates\\crash\\src\\lib.rs",
                "crates/crash/src/lib.rs",
            ),
            (
                "/Users/someone/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/serde-1.0.228/src/de.rs",
                "<cargo>/serde-1.0.228/src/de.rs",
            ),
            (
                "/rustc/4eb161250e340c8f48f66e2b929ef4a5bed7c181/library/core/src/panicking.rs",
                "<rust>/library/core/src/panicking.rs",
            ),
            (
                "/Users/someone/.rustup/toolchains/stable/lib/rustlib/src/rust/library/std/src/rt.rs",
                "<rust>/library/std/src/rt.rs",
            ),
            ("/Users/someone/elsewhere/build.rs", "build.rs"),
            ("apps/server/src/main.rs", "apps/server/src/main.rs"),
        ];
        for (path, want) in cases {
            assert_eq!(repo_relative(path), want, "{path}");
        }
    }
}
