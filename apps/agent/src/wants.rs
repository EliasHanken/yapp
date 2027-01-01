//! What an AI tool asks its person about, in our words and not in the tool's: so the questions are the
//! same whichever tool it is. How one tool says it is for that tool to read
//! ([`crate::tool::Tool::wants`]).

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wants {
    Command {
        command: String,
        /// Without the sandbox around it.
        outside: bool,
        /// It goes on beside whatever comes next.
        in_background: bool,
        /// How long it may run, in milliseconds, if that was said.
        runs_for: Option<u64>,
    },
    /// Its commands would like to reach this host.
    Site(String),
    /// It would like to read what's at this address.
    Page(String),
    /// It would like to write this into a file.
    Change {
        file: String,
        text: String,
        replaces: Replaces,
    },
    /// Something that nobody can be asked about yet.
    Else,
}

/// What goes away for a new text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replaces {
    /// All that's in the file, if it's there.
    All,
    Once(String),
    Everywhere(String),
}

/// Claude Code's questions, by the name of its tool and what it's called with. What doesn't read right
/// is nothing that could get a yes.
pub fn of_claude(tool: &str, with: &Value) -> Wants {
    wants(tool, with).unwrap_or(Wants::Else)
}

fn wants(tool: &str, with: &Value) -> Option<Wants> {
    let word = |name: &str| with[name].as_str().map(str::to_owned);
    // What we don't know can't be shown, so there's no yes to it.
    let has_only = |known: &[&str]| {
        let all = with.as_object();
        all.is_some_and(|all| all.keys().all(|name| known.contains(&name.as_str())))
    };
    // A flag that decides what's shown is there as one, or not at all.
    let flag = |name: &str| match &with[name] {
        Value::Null => Some(false),
        flag => flag.as_bool(),
    };
    let known: &[&str] = match tool {
        "Bash" => &[
            "command",
            "description",
            "timeout",
            "run_in_background",
            "dangerouslyDisableSandbox",
        ],
        "SandboxNetworkAccess" => &["host"],
        "WebFetch" => &["url", "prompt"],
        "Write" => &["file_path", "content"],
        "Edit" => &["file_path", "old_string", "new_string", "replace_all"],
        _ => return None,
    };
    if !has_only(known) {
        return None;
    }
    Some(match tool {
        "Bash" => Wants::Command {
            command: word("command")?,
            outside: is_set(&with["dangerouslyDisableSandbox"]),
            in_background: flag("run_in_background")?,
            runs_for: match &with["timeout"] {
                Value::Null => None,
                long => Some(long.as_u64()?),
            },
        },
        "SandboxNetworkAccess" => Wants::Site(word("host").filter(|host| is_host(host))?),
        "WebFetch" => Wants::Page(word("url")?),
        "Write" => Wants::Change {
            file: word("file_path")?,
            text: word("content")?,
            replaces: Replaces::All,
        },
        _ => {
            let old = word("old_string")?;
            Wants::Change {
                file: word("file_path")?,
                text: word("new_string")?,
                replaces: match flag("replace_all")? {
                    true => Replaces::Everywhere(old),
                    false => Replaces::Once(old),
                },
            }
        }
    })
}

/// Anything but a plain no: a value that we don't know can't pass for one.
fn is_set(flag: &Value) -> bool {
    !matches!(flag, Value::Null | Value::Bool(false))
}

/// A name or a number that a program connects to, and nothing that only looks like one: a letter from
/// another alphabet could stand for a plain one.
fn is_host(host: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._:[]".contains(c);
    !host.is_empty() && host.len() <= 253 && host.chars().all(plain)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_flag_that_isnt_a_plain_no_is_outside() {
        let outside = |flag: Value| {
            let with = json!({ "command": "make it", "dangerouslyDisableSandbox": flag });
            matches!(
                of_claude("Bash", &with),
                Wants::Command { outside: true, .. }
            )
        };
        assert!(!outside(json!(false)) && !outside(Value::Null));
        for flag in [
            json!(true),
            json!("true"),
            json!("false"),
            json!(0),
            json!({}),
        ] {
            assert!(outside(flag.clone()), "{flag}");
        }
    }

    #[test]
    fn a_host_is_only_what_looks_like_what_it_is() {
        for host in [
            "registry.example.com",
            "127.0.0.1:8080",
            "[::1]",
            "xn--pple-43d.com",
        ] {
            let site = of_claude("SandboxNetworkAccess", &json!({ "host": host }));
            assert_eq!(site, Wants::Site(host.into()));
        }
        let long = "a".repeat(254);
        for host in [
            "",
            "a b",
            "exa\u{43c}ple.com",
            "x.com\nYes",
            "x.com/y",
            "a\u{202e}b",
            &long,
        ] {
            let site = of_claude("SandboxNetworkAccess", &json!({ "host": host }));
            assert_eq!(site, Wants::Else, "{host}");
        }
    }

    #[test]
    fn what_isnt_known_or_whole_is_nothing_to_ask_about() {
        for (tool, with) in [
            ("Bash", json!({})),
            ("Write", json!({ "file_path": "/a" })),
            ("Edit", json!({ "new_string": "x" })),
            // Nobody would hear what goes away.
            ("Edit", json!({ "file_path": "/a", "new_string": "x" })),
            (
                "Edit",
                json!({ "file_path": "/a", "old_string": 1, "new_string": "x" }),
            ),
            (
                "Edit",
                json!({ "file_path": "/a", "old_string": "y", "new_string": "x",
                "replace_all": "yes" }),
            ),
            (
                "Write",
                json!({ "file_path": "/a", "content": "x", "also": "/b" }),
            ),
            ("Bash", json!({ "command": "make it", "in": "/elsewhere" })),
            ("Bash", json!({ "command": "make it", "timeout": "long" })),
            (
                "Bash",
                json!({ "command": "make it", "run_in_background": 1 }),
            ),
            ("WebFetch", json!({ "url": "https://x.com", "headers": {} })),
            ("WebFetch", json!({ "url": 7 })),
            ("Teleport", json!({ "command": "make it" })),
            ("", Value::Null),
        ] {
            assert_eq!(of_claude(tool, &with), Wants::Else, "{tool}");
        }
    }

    #[test]
    fn a_change_says_what_goes_away() {
        let replaces = |all: Value| {
            let with = json!({ "file_path": "/a", "old_string": "y", "new_string": "x",
                "replace_all": all });
            match of_claude("Edit", &with) {
                Wants::Change { replaces, .. } => replaces,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(replaces(json!(true)), Replaces::Everywhere("y".into()));
        for once in [json!(false), Value::Null] {
            assert_eq!(replaces(once), Replaces::Once("y".into()));
        }
    }
}
