//! The decisions about apps that need no database: plain functions, tested here.

use std::collections::BTreeSet;

use uuid::Uuid;
use yapp_app_manifest::{Action, Manifest, Scope};
use yapp_domain::Username;
use yapp_protocol::apps::{AppActionDto, Approval};

use crate::error::AppError;

/// Longest username (`yapp_domain::Username`).
const USERNAME_CHARS: usize = 32;

/// How many of a kind get a number, itself included: `poll-bot` to `poll-bot-5`.
pub const NUMBERED: usize = 5;

/// What to put after a name that may be taken, best first: nothing, `-2`, `-3`, … and after
/// [`NUMBERED`] of them, what nobody else is likely to have.
pub fn endings() -> impl Iterator<Item = String> {
    (1_usize..).map(|nth| match nth {
        1 => String::new(),
        ..=NUMBERED => format!("-{nth}"),
        _ => format!("-{}", &Uuid::new_v4().simple().to_string()[..6]),
    })
}

/// The usernames a bot may get, best first: the last segment of its app's manifest id with
/// `-bot` (`poll-bot`) and one of the [`endings`]. The segment is cut to fit. `segment`
/// follows the manifest id rules (lowercase letters, digits and `-`, starting with a letter).
pub fn bot_usernames(segment: &str) -> impl Iterator<Item = Username> {
    endings().map(move |ending| bot_username(segment, &format!("-bot{ending}")))
}

fn bot_username(segment: &str, suffix: &str) -> Username {
    let stem: String = segment
        .chars()
        .take(USERNAME_CHARS - suffix.len())
        .collect();
    let name = format!("{}{suffix}", stem.trim_end_matches('-'));
    #[allow(clippy::expect_used)] // a non-empty stem of safe characters, cut to fit
    Username::parse(&name).expect("a bot username always fits the username rules")
}

/// What a newly uploaded version means for an installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upgrade {
    /// It asks for nothing that wasn't approved: the installation moves to it now.
    Automatic,
    /// It asks for more: the installation keeps its version until an admin approves.
    NeedsApproval,
}

/// [`Upgrade`] for an installation offered `offered`. An admin approved its `scopes`, and what it
/// asks people a yes for by id and title: an action that's new, or called something else now,
/// waits for one too. None in `actions`: this server can't read what was approved.
pub fn upgrade(scopes: &BTreeSet<Scope>, actions: &[Action], offered: &Manifest) -> Upgrade {
    if offered.scopes().is_subset(scopes) && offered.actions().iter().all(|a| actions.contains(a)) {
        Upgrade::Automatic
    } else {
        Upgrade::NeedsApproval
    }
}

/// Does `approval` name exactly `version` and all that its `manifest` asks for, as the admin was
/// shown it? The order things are listed in doesn't matter; repeating one, or naming one the
/// version doesn't ask for (known or not), does, and so does any other letter in a title.
pub fn check_approval(
    approval: &Approval,
    version: &str,
    manifest: &Manifest,
) -> Result<(), AppError> {
    let mut scopes: Vec<&str> = approval.scopes.iter().map(String::as_str).collect();
    let mut asked: Vec<&str> = manifest.scopes().iter().map(|s| s.as_str()).collect();
    scopes.sort_unstable();
    asked.sort_unstable();
    if approval.version != version || scopes != asked {
        return Err(AppError::ManifestChanged);
    }
    // Without `..`, so that an action with one more field doesn't compile before it's compared here
    // too: an app that doesn't know the field would approve it unseen.
    let seen = (approval.actions.iter()).map(|AppActionDto { id, title }| (id, title));
    let mut seen: Vec<_> = seen.collect();
    let mut asked: Vec<_> = (manifest.actions().iter().map(|a| (&a.id, &a.title))).collect();
    // An app from before the actions sends none, whatever its admin would think of them.
    if seen.is_empty() && !asked.is_empty() {
        return Err(AppError::Conflict(
            "this app asks people for a yes, and the YAPP you use can't show you to what: update \
             YAPP, then look at the app again",
        ));
    }
    seen.sort_unstable();
    asked.sort_unstable();
    match seen == asked {
        true => Ok(()),
        false => Err(AppError::ManifestChanged),
    }
}

/// Scope names in canonical order, as stored and sent.
pub fn scope_names(scopes: &BTreeSet<Scope>) -> Vec<String> {
    scopes.iter().map(|s| s.as_str().to_owned()).collect()
}

/// Scopes from their stored names. Names this server doesn't know are left out, so a
/// scope it can't check is never granted.
pub fn scopes_from(names: &[String]) -> BTreeSet<Scope> {
    names.iter().filter_map(|n| Scope::parse(n)).collect()
}

/// The audit detail for a version: `Poll 1.2.0: commands, messages:write`.
pub fn version_detail(name: &str, version: &str, scopes: &BTreeSet<Scope>) -> String {
    let scopes: Vec<&str> = scopes.iter().map(|s| s.as_str()).collect();
    if scopes.is_empty() {
        format!("{name} {version}: no scopes")
    } else {
        format!("{name} {version}: {}", scopes.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(scopes: &[Scope]) -> BTreeSet<Scope> {
        scopes.iter().copied().collect()
    }

    fn manifest(scopes: &[&str], actions: &[(&str, &str)]) -> Manifest {
        let mut toml = format!(
            "manifest = 1\nid = \"com.example.shop\"\nname = \"Shop\"\nversion = \"1.0.0\"\n\
             host_api = \"^1\"\nscopes = {scopes:?}\n"
        );
        for (id, title) in actions {
            toml += &format!("[[actions]]\nid = \"{id}\"\ntitle = \"{title}\"\n");
        }
        Manifest::from_toml(&toml).unwrap()
    }

    fn approval(version: &str, scopes: &[&str]) -> Approval {
        Approval {
            version: version.into(),
            scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
            actions: Vec::new(),
        }
    }

    #[test]
    fn a_bot_is_named_after_its_app_and_numbered_when_taken() {
        let named = |segment: &str| -> Vec<String> {
            let names = bot_usernames(segment).take(NUMBERED + 2);
            names.map(|name| name.as_str().to_owned()).collect()
        };
        let poll = named("poll");
        assert_eq!(poll[..2], ["poll-bot", "poll-bot-2"]);
        assert_eq!(poll[NUMBERED - 1], format!("poll-bot-{NUMBERED}"));
        // Then one that's most likely free.
        assert_eq!(poll[NUMBERED].len(), "poll-bot-".len() + 6);
        assert_ne!(poll[NUMBERED], poll[NUMBERED + 1]);
        assert!(named(&"a".repeat(62)).iter().all(|name| name.len() == 32));
        // Cut where a `-` would end the stem: no `--bot`.
        let cut_at_dash = format!("{}-xyz", "a".repeat(27));
        assert_eq!(named(&cut_at_dash)[0], format!("{}-bot", "a".repeat(27)));
    }

    #[test]
    fn an_upgrade_is_automatic_only_within_what_was_approved() {
        let approved = manifest(&["messages:read", "messages:write"], &[]);
        let upgrade = |offered| upgrade(approved.scopes(), &[], &manifest(offered, &[]));
        assert_eq!(
            upgrade(&["messages:read", "messages:write"]),
            Upgrade::Automatic
        );
        assert_eq!(upgrade(&["messages:read"]), Upgrade::Automatic);
        assert_eq!(upgrade(&[]), Upgrade::Automatic);
        assert_eq!(
            upgrade(&["messages:read", "members:read"]),
            Upgrade::NeedsApproval
        );
    }

    #[test]
    fn an_upgrade_waits_when_an_action_is_new_or_called_something_else() {
        let (order, restart) = (("order", "Send an order"), ("restart", "Restart it"));
        let approved = manifest(&["asks", "messages:write"], &[order, restart]);
        let to = |actions: &[_]| {
            let offered = manifest(&["asks", "messages:write"], actions);
            upgrade(approved.scopes(), approved.actions(), &offered)
        };
        assert_eq!(to(&[restart, order]), Upgrade::Automatic);
        assert_eq!(to(&[order]), Upgrade::Automatic);
        assert_eq!(to(&[order, ("more", "More")]), Upgrade::NeedsApproval);
        assert_eq!(to(&[("order", "Send a greeting")]), Upgrade::NeedsApproval);
        assert_eq!(to(&[("order", "Restart it")]), Upgrade::NeedsApproval);
    }

    #[test]
    fn an_approval_names_the_exact_version_and_scopes() {
        let app = manifest(&["messages:read", "commands"], &[]);
        let counts = |version, scopes: &[&str]| {
            check_approval(&approval(version, scopes), "1.0.0", &app).is_ok()
        };
        assert!(counts("1.0.0", &["messages:read", "commands"]));
        assert!(!counts("1.0.1", &["messages:read", "commands"]));
        assert!(!counts("1.0.0", &["messages:read"]));
        let twice = ["messages:read", "commands", "commands"];
        assert!(!counts("1.0.0", &twice));
        assert!(!counts("1.0.0", &["messages:read", "commands", "admin"]));
        let nothing = manifest(&[], &[]);
        assert!(check_approval(&approval("1.0.0", &[]), "1.0.0", &nothing).is_ok());
    }

    #[test]
    fn an_approval_names_the_exact_actions() {
        let (order, restart) = (("order", "Send an order"), ("restart", "Restart it"));
        let asks = ["asks", "messages:write"];
        let check = |has: &[_], names: &[(&str, &str)]| {
            let actions = names.iter().map(|(id, title)| AppActionDto {
                id: (*id).to_owned(),
                title: (*title).to_owned(),
            });
            let approval = Approval {
                actions: actions.collect(),
                ..approval("1.0.0", &asks)
            };
            check_approval(&approval, "1.0.0", &manifest(&asks, has))
        };
        assert!(check(&[order, restart], &[restart, order]).is_ok());
        for other in [
            &[order][..],
            &[order, order],
            &[order, restart, restart],
            &[order, ("restart", "Restart  it")],
            &[("order", "Restart it"), ("restart", "Send an order")],
        ] {
            let refused = check(&[order, restart], other);
            assert!(matches!(refused, Err(AppError::ManifestChanged)));
        }
        // It's told what to do about it, not that the app changed.
        let old = check(&[order], &[]);
        assert!(matches!(old, Err(AppError::Conflict(why)) if why.contains("update YAPP")));
        // Nor one that asks for nothing, as the admin saw another app then.
        let fixed = manifest(&["messages:write"], &[]);
        let approval = Approval {
            actions: vec![AppActionDto {
                id: "order".into(),
                title: "Send an order".into(),
            }],
            ..approval("1.0.0", &["messages:write"])
        };
        assert!(check_approval(&approval, "1.0.0", &fixed).is_err());
    }

    #[test]
    fn unknown_stored_scopes_are_never_granted() {
        let names = vec!["messages:read".to_owned(), "everything".to_owned()];
        assert_eq!(scopes_from(&names), set(&[Scope::MessagesRead]));
        assert_eq!(
            scope_names(&set(&[Scope::Widgets, Scope::Commands])),
            ["commands", "widgets"]
        );
    }

    #[test]
    fn the_audit_detail_names_the_version_and_its_scopes() {
        assert_eq!(
            version_detail("Poll", "1.2.0", &set(&[Scope::Commands])),
            "Poll 1.2.0: commands"
        );
        assert_eq!(
            version_detail("Poll", "1.2.0", &set(&[])),
            "Poll 1.2.0: no scopes"
        );
    }
}
