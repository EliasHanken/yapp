//! The decisions about apps that need no database: plain functions, tested here.

use std::collections::BTreeSet;

use yapp_app_manifest::Scope;
use yapp_domain::Username;
use yapp_protocol::apps::Approval;

/// Longest username (`yapp_domain::Username`).
const USERNAME_CHARS: usize = 32;

/// The username a bot gets on its `attempt`th try (from 1): the last segment of its
/// app's manifest id with `-bot` (`poll-bot`), then `poll-bot-2`, `poll-bot-3`, … when
/// that's taken. The segment is cut to fit. `segment` follows the manifest id rules
/// (lowercase letters, digits and `-`, starting with a letter).
pub fn bot_username(segment: &str, attempt: u32) -> Username {
    let suffix = match attempt {
        0 | 1 => "-bot".to_owned(),
        n => format!("-bot-{n}"),
    };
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

/// [`Upgrade`] for an installation approved for `approved`, offered `offered`.
pub fn upgrade(approved: &BTreeSet<Scope>, offered: &BTreeSet<Scope>) -> Upgrade {
    if offered.is_subset(approved) {
        Upgrade::Automatic
    } else {
        Upgrade::NeedsApproval
    }
}

/// Does `approval` name exactly `version` and `scopes`, as the admin was shown them?
/// The order scopes are listed in doesn't matter; repeating one, or naming one the
/// version doesn't ask for (known or not), does.
pub fn approval_matches(approval: &Approval, version: &str, scopes: &BTreeSet<Scope>) -> bool {
    let named: BTreeSet<&str> = approval.scopes.iter().map(String::as_str).collect();
    approval.version == version
        && named.len() == approval.scopes.len()
        && named == scopes.iter().map(|s| s.as_str()).collect()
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

    fn approval(version: &str, scopes: &[&str]) -> Approval {
        Approval {
            version: version.into(),
            scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn a_bot_is_named_after_its_app_and_numbered_when_taken() {
        assert_eq!(bot_username("poll", 1).as_str(), "poll-bot");
        assert_eq!(bot_username("poll", 2).as_str(), "poll-bot-2");
        let long = "a".repeat(62);
        assert_eq!(bot_username(&long, 1).as_str().len(), 32);
        assert_eq!(bot_username(&long, u32::MAX).as_str().len(), 32);
        // Cut where a `-` would end the stem: no `--bot`.
        let cut_at_dash = format!("{}-xyz", "a".repeat(27));
        assert_eq!(
            bot_username(&cut_at_dash, 1).as_str(),
            format!("{}-bot", "a".repeat(27))
        );
    }

    #[test]
    fn an_upgrade_is_automatic_only_within_what_was_approved() {
        let approved = set(&[Scope::MessagesRead, Scope::MessagesWrite]);
        assert_eq!(upgrade(&approved, &approved), Upgrade::Automatic);
        assert_eq!(
            upgrade(&approved, &set(&[Scope::MessagesRead])),
            Upgrade::Automatic
        );
        assert_eq!(upgrade(&approved, &set(&[])), Upgrade::Automatic);
        assert_eq!(
            upgrade(&approved, &set(&[Scope::MessagesRead, Scope::MembersRead])),
            Upgrade::NeedsApproval
        );
    }

    #[test]
    fn an_approval_names_the_exact_version_and_scopes() {
        let scopes = set(&[Scope::MessagesRead, Scope::Commands]);
        assert!(approval_matches(
            &approval("1.0.0", &["messages:read", "commands"]),
            "1.0.0",
            &scopes
        ));
        assert!(!approval_matches(
            &approval("1.0.1", &["messages:read", "commands"]),
            "1.0.0",
            &scopes
        ));
        assert!(!approval_matches(
            &approval("1.0.0", &["messages:read"]),
            "1.0.0",
            &scopes
        ));
        assert!(!approval_matches(
            &approval("1.0.0", &["messages:read", "commands", "commands"]),
            "1.0.0",
            &scopes
        ));
        assert!(!approval_matches(
            &approval("1.0.0", &["messages:read", "commands", "admin"]),
            "1.0.0",
            &scopes
        ));
        assert!(approval_matches(
            &approval("1.0.0", &[]),
            "1.0.0",
            &set(&[])
        ));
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
