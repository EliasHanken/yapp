//! `yapp-cli app new <name>`: a new bot project, ready for `app install`, from one of
//! three templates embedded in the CLI (so it works offline, and always matches the
//! CLI's protocol):
//!
//! - **Rust** (the default): `Cargo.toml` on the `yapp-bot` SDK and `src/main.rs`, which
//!   takes its events through the bot gateway (`app dev` runs it).
//! - **TypeScript**: `bot.ts`, `verify.ts` and their test, for Node with no dependencies.
//! - **Python**: `bot.py`, `verify.py` and their test, standard library only.
//!
//! The TypeScript and Python bots take their events as signed webhooks. Every project
//! also holds the manifest, a README and a `.gitignore` that keeps `.yapp/` (the token
//! and webhook secret) out of git. No template holds a token or a secret.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow, bail};
use yapp_app_manifest::ManifestId;

/// Where the SDK comes from, for the project's `Cargo.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sdk {
    /// A checkout of the YAPP repository's `crates/yapp-bot`.
    Path(PathBuf),
    /// The YAPP repository on GitHub.
    Git,
}

/// The repository the SDK is fetched from when no checkout is at hand.
const REPOSITORY: &str = "https://github.com/EliasHanken/yapp";

impl Sdk {
    /// The SDK next to this CLI's source, if it was built from a checkout that still
    /// exists; else the repository.
    pub fn default_for_this_build() -> Sdk {
        let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/yapp-bot");
        match here.canonicalize() {
            Ok(path) if path.join("Cargo.toml").is_file() => Sdk::Path(path),
            _ => Sdk::Git,
        }
    }

    /// The dependency line.
    fn dependency(&self) -> String {
        match self {
            Sdk::Path(path) => format!(
                "yapp-bot = {{ path = {} }}",
                toml_string(&path.display().to_string())
            ),
            Sdk::Git => format!("yapp-bot = {{ git = {} }}", toml_string(REPOSITORY)),
        }
    }
}

/// `text` as a TOML basic string: quoted, with `"`, `\` and control characters escaped
/// and everything else (any Unicode) as it is. Rust's `{:?}` isn't one: for control
/// characters and combining marks it writes `\u{301}`-style escapes, which TOML doesn't
/// read.
fn toml_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What `app new` makes a project from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Template {
    /// A Rust bot on the `yapp-bot` SDK, from wherever `Sdk` says.
    Rust(Sdk),
    /// A TypeScript webhook handler for Node, with no dependencies.
    TypeScript,
    /// A Python webhook handler, standard library only.
    Python,
}

/// The manifest every template shares: they all answer `/hello` with a button.
const MANIFEST: (&str, &str) = ("yapp-app.toml", include_str!("template/yapp-app.toml"));

const RUST: [(&str, &str); 5] = [
    MANIFEST,
    ("Cargo.toml", include_str!("template/rust/Cargo.toml")),
    ("src/main.rs", include_str!("template/rust/main.rs")),
    ("README.md", include_str!("template/rust/README.md")),
    (".gitignore", include_str!("template/rust/gitignore")),
];

const TYPESCRIPT: [(&str, &str); 7] = [
    MANIFEST,
    (
        "package.json",
        include_str!("template/typescript/package.json"),
    ),
    ("bot.ts", include_str!("template/typescript/bot.ts")),
    ("verify.ts", include_str!("template/typescript/verify.ts")),
    (
        "verify.test.ts",
        include_str!("template/typescript/verify.test.ts"),
    ),
    ("README.md", include_str!("template/typescript/README.md")),
    (".gitignore", include_str!("template/typescript/gitignore")),
];

const PYTHON: [(&str, &str); 6] = [
    MANIFEST,
    ("bot.py", include_str!("template/python/bot.py")),
    ("verify.py", include_str!("template/python/verify.py")),
    (
        "test_verify.py",
        include_str!("template/python/test_verify.py"),
    ),
    ("README.md", include_str!("template/python/README.md")),
    (".gitignore", include_str!("template/python/gitignore")),
];

impl Template {
    /// Each file's path in the project, and its text before the placeholders are filled.
    fn files(&self) -> &'static [(&'static str, &'static str)] {
        match self {
            Template::Rust(_) => &RUST,
            Template::TypeScript => &TYPESCRIPT,
            Template::Python => &PYTHON,
        }
    }
}

/// The manifest id `app new` suggests for the bot `name` made by `username`:
/// `<username>.<name>`. A server lets a developer who isn't one of its admins register
/// only ids whose first part is their username as it is, so a username that can't be one
/// part of an id (it holds `.` or `_`, or ends with `-`) gets no suggestion: pass `--id`.
pub fn suggested_id(username: &str, name: &str) -> Result<ManifestId> {
    check_name(name)?;
    let one_part = username.starts_with(|c: char| c.is_ascii_lowercase())
        && !username.ends_with('-')
        && username
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !one_part {
        bail!(
            "a bot's id starts with its developer's username, and {username:?} can't start \
             one (an id's parts take lowercase letters, digits and `-`): pass --id with an \
             id of your own, such as `--id my-name.{name}`"
        );
    }
    ManifestId::parse(&format!("{username}.{name}")).map_err(|_| {
        anyhow!("{username}.{name} is too long for an id: pick a shorter name, or pass --id")
    })
}

/// Make the project `name`, whose manifest id is `id`, in a new folder `dir`. Returns
/// the files written.
pub fn new_project(
    dir: &Path,
    name: &str,
    id: &ManifestId,
    template: &Template,
) -> Result<Vec<PathBuf>> {
    check_name(name)?;
    if dir.exists() {
        bail!(
            "{} already exists; pick another name or folder",
            dir.display()
        );
    }
    let title = title(name);
    let sdk = match template {
        Template::Rust(sdk) => Some(sdk.dependency()),
        Template::TypeScript | Template::Python => None,
    };
    let mut values = vec![("name", name), ("title", &title), ("id", id.as_str())];
    if let Some(sdk) = &sdk {
        values.push(("sdk", sdk));
    }
    let mut written = Vec::new();
    for (file, text) in template.files() {
        let path = dir.join(file);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        std::fs::write(&path, fill(text, &values))
            .with_context(|| format!("writing {}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

/// `text` with each `{{key}}` replaced by its value.
fn fill(text: &str, values: &[(&str, &str)]) -> String {
    values.iter().fold(text.to_owned(), |text, (key, value)| {
        text.replace(&format!("{{{{{key}}}}}"), value)
    })
}

/// A project name: 1 to 32 lowercase letters, digits and `-`, starting with a letter
/// and not ending with `-`. It becomes the crate's or package's name and the end of the
/// suggested manifest id, so it has to suit both.
pub fn check_name(name: &str) -> Result<()> {
    let ok = (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !ok {
        bail!(
            "{name:?} can't be a bot's name: use 1 to 32 lowercase letters, digits and `-`, \
             starting with a letter (like `dice-bot`)"
        );
    }
    Ok(())
}

/// `dice-bot` → `Dice bot`: the name people see.
fn title(name: &str) -> String {
    let spaced = name.replace('-', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => spaced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("yapp-cli-new-{tag}-{}", std::process::id()))
    }

    fn id(s: &str) -> ManifestId {
        ManifestId::parse(s).unwrap()
    }

    fn every_template() -> [Template; 3] {
        [
            Template::Rust(Sdk::Path(PathBuf::from("/opt/yapp/crates/yapp-bot"))),
            Template::TypeScript,
            Template::Python,
        ]
    }

    #[test]
    fn every_template_makes_a_valid_manifest_and_fills_every_placeholder() {
        for (n, template) in every_template().iter().enumerate() {
            let root = temp(&format!("all-{n}"));
            let dir = root.join("dice-bot");
            let files = new_project(&dir, "dice-bot", &id("alice.dice-bot"), template).unwrap();
            assert_eq!(files.len(), template.files().len(), "{template:?}");

            let manifest = std::fs::read_to_string(dir.join("yapp-app.toml")).unwrap();
            let parsed = yapp_app_manifest::Manifest::from_toml(&manifest)
                .unwrap_or_else(|e| panic!("{template:?}: {e}"));
            assert_eq!(parsed.id().as_str(), "alice.dice-bot");
            assert_eq!(parsed.name(), "Dice bot");
            assert_eq!(parsed.commands()[0].name, "hello");

            for file in &files {
                let text = std::fs::read_to_string(file).unwrap();
                assert!(
                    !text.contains("{{"),
                    "{} has a placeholder left: {text}",
                    file.display()
                );
                // `yapp_b_…` in a comment names the kind; a token would follow it.
                let token = text.match_indices("yapp_b_").any(|(at, p)| {
                    text[at + p.len()..].starts_with(|c: char| c.is_ascii_alphanumeric())
                });
                assert!(!token, "{} holds a token", file.display());
            }
            let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
            assert!(ignore.contains("/.yapp/"), "the token stays out of git");
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn the_rust_project_names_its_crate_and_the_sdk() {
        let root = temp("rust");
        let dir = root.join("dice-bot");
        let sdk = Sdk::Path(PathBuf::from("/opt/yapp/crates/yapp-bot"));
        new_project(
            &dir,
            "dice-bot",
            &id("alice.dice-bot"),
            &Template::Rust(sdk),
        )
        .unwrap();
        let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(cargo.contains("name = \"dice-bot\""), "{cargo}");
        assert!(
            cargo.contains("yapp-bot = { path = \"/opt/yapp/crates/yapp-bot\" }"),
            "{cargo}"
        );
        let main = std::fs::read_to_string(dir.join("src/main.rs")).unwrap();
        assert!(main.contains(".command(\"hello\""), "{main}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_typescript_project_is_a_package_with_no_dependencies() {
        let root = temp("ts");
        let dir = root.join("dice-bot");
        new_project(
            &dir,
            "dice-bot",
            &id("alice.dice-bot"),
            &Template::TypeScript,
        )
        .unwrap();
        let package: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(package["name"], "dice-bot");
        assert!(package.get("dependencies").is_none());
        assert!(package.get("devDependencies").is_none());
        let bot = std::fs::read_to_string(dir.join("bot.ts")).unwrap();
        assert!(bot.contains("from \"./verify.ts\""), "{bot}");
        assert!(bot.contains("i.name === \"hello\""), "{bot}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_python_project_uses_the_standard_library_alone() {
        let root = temp("py");
        let dir = root.join("dice-bot");
        new_project(&dir, "dice-bot", &id("alice.dice-bot"), &Template::Python).unwrap();
        let bot = std::fs::read_to_string(dir.join("bot.py")).unwrap();
        assert!(bot.contains("from verify import "), "{bot}");
        assert!(bot.contains("== \"hello\""), "{bot}");
        for file in ["bot.py", "verify.py", "test_verify.py"] {
            let text = std::fs::read_to_string(dir.join(file)).unwrap();
            for line in text
                .lines()
                .filter(|l| l.starts_with("import ") || l.starts_with("from "))
            {
                let module = line.split_whitespace().nth(1).unwrap();
                let top = module.split('.').next().unwrap();
                assert!(
                    [
                        "calendar",
                        "collections",
                        "hashlib",
                        "hmac",
                        "http",
                        "json",
                        "os",
                        "re",
                        "stat",
                        "sys",
                        "tempfile",
                        "threading",
                        "time",
                        "unittest",
                        "urllib",
                        "bot",
                        "verify",
                    ]
                    .contains(&top),
                    "{file} imports {module}, outside the standard library"
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn it_never_writes_over_a_folder() {
        let root = temp("taken");
        std::fs::create_dir_all(root.join("taken")).unwrap();
        let err = new_project(
            &root.join("taken"),
            "taken",
            &id("a.taken"),
            &Template::Python,
        )
        .unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_suggested_id_starts_with_the_username() {
        assert_eq!(
            suggested_id("alice", "dice").unwrap().as_str(),
            "alice.dice"
        );
        assert_eq!(
            suggested_id("bob-2", "dice-bot").unwrap().as_str(),
            "bob-2.dice-bot"
        );
        // Usernames may hold `.` and `_`, which an id's part can't: never rewritten, since
        // a rewrite could give two people one prefix.
        for username in ["a.b", "a_b", "2ab", "ab-", ""] {
            let err = suggested_id(username, "dice").unwrap_err().to_string();
            assert!(err.contains("--id"), "{username:?}: {err}");
        }
        let long = "a".repeat(32);
        let err = suggested_id(&long, &"b".repeat(32))
            .unwrap_err()
            .to_string();
        assert!(err.contains("too long"), "{err}");
        assert!(
            suggested_id("alice", "Dice").is_err(),
            "the name is checked first"
        );
    }

    #[test]
    fn names_suit_a_crate_and_a_manifest_id() {
        for good in ["a", "dice", "dice-bot", "bot2"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "Dice",
            "2dice",
            "dice-",
            "dice_bot",
            "dice bot",
            &"a".repeat(33),
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_sdk_path_is_a_toml_string_whatever_it_holds() {
        // `ë`, then `e` and a combining accent, which `{:?}` would write as `\u{301}`.
        let sdk = Sdk::Path(PathBuf::from("/Users/zoë/ze\u{301}/my \"bots\"\\yapp\tbot"));
        assert_eq!(
            sdk.dependency(),
            "yapp-bot = { path = \"/Users/zoë/ze\u{301}/my \\\"bots\\\"\\\\yapp\\u0009bot\" }"
        );
    }

    #[test]
    fn the_git_sdk_points_at_the_repository() {
        assert_eq!(
            Sdk::Git.dependency(),
            "yapp-bot = { git = \"https://github.com/EliasHanken/yapp\" }"
        );
    }
}
