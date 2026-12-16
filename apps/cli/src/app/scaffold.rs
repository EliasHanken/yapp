//! `yapp-cli app new <name>`: a new bot project, ready for `app install` and `app dev`.
//! It holds a manifest, a `Cargo.toml` on the `yapp-bot` SDK, a `main.rs` answering
//! `/hello`, a README and a `.gitignore` that keeps `.yapp/` (the token) out of git.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};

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
            // `{:?}` escapes as a TOML basic string needs (backslashes, quotes).
            Sdk::Path(path) => format!("yapp-bot = {{ path = {:?} }}", path.display().to_string()),
            Sdk::Git => format!("yapp-bot = {{ git = {REPOSITORY:?} }}"),
        }
    }
}

const FILES: [(&str, &str); 5] = [
    ("yapp-app.toml", include_str!("template/yapp-app.toml")),
    ("Cargo.toml", include_str!("template/Cargo.toml")),
    ("src/main.rs", include_str!("template/main.rs")),
    ("README.md", include_str!("template/README.md")),
    (".gitignore", include_str!("template/gitignore")),
];

/// Make the project `name` in a new folder `dir`. Returns the files written.
pub fn new_project(dir: &Path, name: &str, sdk: &Sdk) -> Result<Vec<PathBuf>> {
    check_name(name)?;
    if dir.exists() {
        bail!(
            "{} already exists; pick another name or folder",
            dir.display()
        );
    }
    let title = title(name);
    let dependency = sdk.dependency();
    let mut written = Vec::new();
    for (file, template) in FILES {
        let path = dir.join(file);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = template
            .replace("{{name}}", name)
            .replace("{{title}}", &title)
            .replace("{{sdk}}", &dependency);
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

/// A project name: 1 to 32 lowercase letters, digits and `-`, starting with a letter
/// and not ending with `-`. It becomes the crate's name and the end of the manifest id,
/// so it has to suit both.
fn check_name(name: &str) -> Result<()> {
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

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("yapp-cli-new-{}", std::process::id()))
    }

    #[test]
    fn a_new_project_has_a_valid_manifest_and_names_the_sdk() {
        let root = temp().join("a");
        let dir = root.join("dice-bot");
        let sdk = Sdk::Path(PathBuf::from("/opt/yapp/crates/yapp-bot"));
        let files = new_project(&dir, "dice-bot", &sdk).unwrap();
        assert_eq!(files.len(), 5);

        let manifest = std::fs::read_to_string(dir.join("yapp-app.toml")).unwrap();
        let parsed = yapp_app_manifest::Manifest::from_toml(&manifest).unwrap();
        assert_eq!(parsed.id().as_str(), "local.dice-bot");
        assert_eq!(parsed.name(), "Dice bot");
        assert_eq!(parsed.commands()[0].name, "hello");

        let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(cargo.contains("name = \"dice-bot\""), "{cargo}");
        assert!(
            cargo.contains("yapp-bot = { path = \"/opt/yapp/crates/yapp-bot\" }"),
            "{cargo}"
        );
        let main = std::fs::read_to_string(dir.join("src/main.rs")).unwrap();
        assert!(main.contains(".command(\"hello\""), "{main}");
        assert!(!main.contains("{{"), "every placeholder filled");
        let ignore = std::fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert!(ignore.contains("/.yapp/"), "the token stays out of git");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn it_never_writes_over_a_folder() {
        let root = temp().join("b");
        std::fs::create_dir_all(root.join("taken")).unwrap();
        let err = new_project(&root.join("taken"), "taken", &Sdk::Git).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        std::fs::remove_dir_all(root).unwrap();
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
    fn the_git_sdk_points_at_the_repository() {
        assert_eq!(
            Sdk::Git.dependency(),
            "yapp-bot = { git = \"https://github.com/EliasHanken/yapp\" }"
        );
    }
}
