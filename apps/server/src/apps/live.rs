//! Whether an app runs at all, as one SQL fragment (ADR-0016's 2026-12-20 amendment §5).
//! An app stops when an instance admin kills it or its developer pauses it; an
//! installation also stops while its workspace's admins disable it. Every query that
//! decides whether a bot may act or hear something reads these, never the columns
//! themselves, so no place can honour the kill and forget the pause.

/// App `a` runs: not killed by an instance admin, not paused by its developer.
macro_rules! app_live {
    () => {
        "(a.killed_at IS NULL AND a.paused_at IS NULL)"
    };
}
pub(crate) use app_live;

/// Installation `i` of app `a` runs: enabled in its workspace, and its app live.
macro_rules! installation_live {
    () => {
        concat!("(i.enabled AND ", crate::apps::live::app_live!(), ")")
    };
}
pub(crate) use installation_live;

/// Installation `i` of app `a` may be sent events. An app with an address of its own gets them
/// there without showing its token, and so only while there is one: with that ended it gets none
/// until its bot has a new one. The others show it to the gateway.
macro_rules! may_hear {
    () => {
        "(a.webhook_url IS NULL \
          OR EXISTS (SELECT 1 FROM bot_tokens t WHERE t.installation_id = i.id))"
    };
}
pub(crate) use may_hear;

/// SQL predicate: `$person` may know of the bot `$bot`. One that's being tried is its maker's
/// alone; anyone who is no such bot passes. `NULL` for `$person` is somebody who made none.
macro_rules! known_to {
    ($bot:literal, $person:literal) => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM app_installations ti JOIN apps ta ON ta.id = ti.app_id \
             WHERE ti.bot_id = ",
            $bot,
            " AND ti.trying AND (ta.developer_id = ",
            $person,
            ") IS NOT TRUE)"
        )
    };
}
pub(crate) use known_to;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{dir:?}: {e}")) {
            let path = entry.map(|e| e.path()).unwrap_or_default();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(path);
            }
        }
    }

    /// No query checks the kill or the pause by hand: a new place that reads one
    /// column and not the other is the bug this module exists to prevent.
    #[test]
    fn only_this_module_reads_whether_an_app_runs() {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&src, &mut files);
        let this = src.join("apps").join("live.rs");
        let by_hand: Vec<String> = files
            .iter()
            .filter(|f| **f != this)
            .filter(|f| {
                let text = std::fs::read_to_string(f).unwrap_or_default();
                text.contains("killed_at IS NULL") || text.contains("paused_at IS NULL")
            })
            .map(|f| f.display().to_string())
            .collect();
        assert!(
            by_hand.is_empty(),
            "use app_live! or installation_live! in {by_hand:?}"
        );
    }
}
