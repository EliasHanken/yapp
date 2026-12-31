//! What the server writes for an app it makes: the manifest its maker never sees, and an id for
//! it.

use serde_json::{Value, json};
use uuid::Uuid;
use yapp_app_manifest::developer::{id_prefix, reserved_word_in};
use yapp_app_manifest::{Manifest, Problem, Scope, Version};
use yapp_domain::plain_letters;

use crate::apps::developers::{Developer, NameProblem};
use crate::apps::official::OfficialBots;
use crate::apps::{registry, rules};
use crate::error::AppError;

/// Its one panel.
pub(in crate::apps) const PANEL: &str = "panel";
/// The longest the last part of an id gets, which leaves room for any username before it and
/// one of the [`rules::endings`] after it.
const SLUG_CHARS: usize = 24;

/// What `developer` calls it, as an app may be called.
pub(in crate::apps) fn name(
    typed: &str,
    developer: &Developer,
    official: &OfficialBots,
) -> Result<String, AppError> {
    let name = typed.trim().to_owned();
    if let Some(problem) = developer.name_problem(&name, official) {
        return Err(AppError::InvalidManifest(match problem {
            NameProblem::Letters => "a name can have Latin, Greek and Cyrillic letters, digits, \
                                     spaces, emoji and punctuation for now"
                .to_owned(),
            NameProblem::Word(word) => {
                format!("a name can't have \"{word}\" in it, so nobody takes it for YAPP's own")
            }
            NameProblem::Taken(bot) => {
                format!("that reads like {bot}, a bot that comes with YAPP: pick another name")
            }
        }));
    }
    Ok(name)
}

/// The manifest of a new app `id` called `name`: one panel called `tab`, and no more rights
/// than asked for.
pub(in crate::apps) fn write(
    id: &str,
    name: &str,
    tab: &str,
    writes: bool,
) -> Result<Manifest, AppError> {
    let mut scopes = vec![Scope::Widgets.as_str()];
    if writes {
        scopes.push(Scope::MessagesWrite.as_str());
    }
    let manifest = json!({
        "manifest": 1,
        "id": id,
        "name": name,
        "version": "1.0.0",
        "host_api": "^1",
        "scopes": scopes,
        "widgets": [{ "id": PANEL, "slot": "channel.panel", "title": tab }],
    });
    read(&manifest)
}

/// The manifest of a new bot `id` called `name` that answers `command`, for everyone too if it
/// `writes`. It can't read what's written in the chat.
pub(in crate::apps) fn write_bot(
    id: &str,
    name: &str,
    command: &str,
    writes: bool,
) -> Result<Manifest, AppError> {
    let mut scopes = vec![Scope::Commands.as_str()];
    if writes {
        scopes.push(Scope::MessagesWrite.as_str());
    }
    read(&json!({
        "manifest": 1,
        "id": id,
        "name": name,
        "version": "1.0.0",
        "host_api": "^1",
        "scopes": scopes,
        "commands": [{ "name": command, "description": format!("Write to {name}"), "usage": "[message]" }],
    }))
}

/// The manifest of a new agent `id` called `name`, which may do what `scopes` say where it's let
/// in. It names no events: its connection brings it none.
pub(in crate::apps) fn write_agent(
    id: &str,
    name: &str,
    scopes: &[Scope],
) -> Result<Manifest, AppError> {
    let scopes: Vec<&str> = scopes.iter().map(|s| s.as_str()).collect();
    read(&json!({
        "manifest": 1,
        "id": id,
        "name": name,
        "version": "1.0.0",
        "host_api": "^1",
        "scopes": scopes,
    }))
}

fn read(manifest: &Value) -> Result<Manifest, AppError> {
    Manifest::from_json(&manifest.to_string()).map_err(|errors| {
        // All but the name is the server's own.
        let why = errors.errors().first().map(|e| &e.problem);
        AppError::InvalidManifest(match why {
            Some(Problem::Empty) => "give it a name".to_owned(),
            Some(Problem::TooLong { max }) => format!("a name has {max} characters at most"),
            Some(Problem::ControlCharacters) => {
                "a name can't have invisible characters in it".to_owned()
            }
            Some(problem) => format!("pick another name: {problem}"),
            None => "pick another name".to_owned(),
        })
    })
}

/// `manifest`, one version on, with `scope` too. `None` if it has that already.
pub(in crate::apps) fn with_scope(
    manifest: &Manifest,
    scope: Scope,
) -> Result<Option<Manifest>, AppError> {
    if manifest.scopes().contains(&scope) {
        return Ok(None);
    }
    let mut next: Value = registry::manifest_value(&manifest.to_canonical_json())?;
    let scopes = manifest.scopes().iter().copied().chain([scope]);
    next["scopes"] = scopes.map(Scope::as_str).collect();
    let version = manifest.version();
    next["version"] = Version::new(version.major, version.minor + 1, 0)
        .to_string()
        .into();
    let next = Manifest::from_json(&next.to_string())
        .map_err(|e| AppError::Internal(anyhow::anyhow!("a made manifest doesn't read: {e}")))?;
    Ok(Some(next))
}

/// Ids for `developer`'s app called `name`, best first: under their username as everyone's are,
/// or under a name nobody has if it can't start an id. The last part, which the bot's username
/// comes from, never reads like YAPP's own: it leaves out letters that `name` was let through
/// for. Then, or if none are left, it's `otherwise`.
pub(in crate::apps) fn ids(
    name: &str,
    otherwise: &'static str,
    developer: &Developer,
    official: &OfficialBots,
) -> impl Iterator<Item = String> {
    let free = |id: &str| reserved_word_in(id).is_none() && official.named_in(id).is_none();
    let slug = Some(slug(name, otherwise)).filter(|slug| developer.admin || free(slug));
    let slug = slug.unwrap_or_else(|| otherwise.to_owned());
    let theirs = id_prefix(&developer.username).ok();
    let theirs = theirs.filter(|prefix| free(&format!("{prefix}.{slug}")));
    let prefix = match theirs {
        Some(prefix) => prefix.to_owned(),
        None => format!("made-{}", &Uuid::new_v4().simple().to_string()[..8]),
    };
    rules::endings().map(move |ending| format!("{prefix}.{slug}{ending}"))
}

/// `name` as the last part of an id: `Who's in?` is `who-s-in`. Other alphabets have no
/// letters for one, so it may be `otherwise`.
fn slug(name: &str, otherwise: &str) -> String {
    let mut slug = plain_letters(name);
    if !slug.starts_with(|c: char| c.is_ascii_lowercase()) {
        if !slug.is_empty() {
            slug.insert(0, '-');
        }
        slug.insert_str(0, otherwise);
    }
    slug.truncate(SLUG_CHARS);
    slug.trim_end_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use yapp_domain::UserId;

    use super::*;
    use crate::apps::rules::NUMBERED;

    fn developer(username: &str) -> Developer {
        Developer {
            id: UserId::new(),
            username: username.to_owned(),
            admin: false,
            barred: false,
        }
    }

    #[test]
    fn a_name_makes_a_part_of_an_id() {
        for (name, expected) in [
            ("Thursday", "thursday"),
            ("Who's in?", "who-s-in"),
            ("Treningsøkt på lørdag", "treningsokt-pa-lordag"),
            ("5-a-side", "panel-5-a-side"),
            ("跑步", "panel"),
            ("!!!", "panel"),
            (
                "The mill, and all the others there",
                "the-mill-and-all-the-oth",
            ),
            ("aaaaaaaaaaaaaaaaaaaaaaa b", "aaaaaaaaaaaaaaaaaaaaaaa"),
        ] {
            assert_eq!(slug(name, PANEL), expected, "{name}");
        }
    }

    #[test]
    fn every_id_reads_whoever_makes_it() {
        let official = OfficialBots::default();
        for username in ["ada", "ada_l", "9lives", "staffan", &"a".repeat(32)] {
            let ada = developer(username);
            let ids: Vec<String> = ids("Thursday", PANEL, &ada, &official)
                .take(NUMBERED + 2)
                .collect();
            for id in &ids {
                let manifest = write(id, "Thursday", "Thursday", false).unwrap();
                assert_eq!(manifest.id().as_str(), id);
            }
            let own = username == "ada" || username.len() == 32;
            assert_eq!(ids[0] == format!("{username}.thursday"), own, "{}", ids[0]);
            assert!(own || ids[0].starts_with("made-"), "{}", ids[0]);
            assert!(ids[1].ends_with(".thursday-2"));
            assert!(ids[NUMBERED - 1].ends_with(&format!(".thursday-{NUMBERED}")));
            // Then nobody has it.
            let ending = ids[NUMBERED].rsplit('-').next().unwrap();
            assert_eq!(ending.len(), 6);
            assert_ne!(ids[NUMBERED], ids[NUMBERED + 1]);
        }
    }

    /// A letter that an id leaves out may be all that kept a name from being one of YAPP's own.
    #[test]
    fn no_id_reads_like_yapps_own() {
        let official = OfficialBots::default();
        let ada = developer("ada");
        for typed in ["off\u{436}icial", "Off\u{436}icial news", "sup\u{436}port"] {
            let name = name(typed, &ada, &official).unwrap();
            let id = ids(&name, PANEL, &ada, &official).next().unwrap();
            assert_eq!(id, "ada.panel", "{typed}");
        }
    }

    #[test]
    fn it_asks_for_no_more_than_it_needs() {
        let quiet = write("ada.thursday", "Thursday", "Thursday", false).unwrap();
        assert_eq!(Vec::from_iter(quiet.scopes()), [&Scope::Widgets]);
        assert!(quiet.events().is_empty());

        let writes = with_scope(&quiet, Scope::MessagesWrite).unwrap().unwrap();
        assert_eq!(writes.version().to_string(), "1.1.0");
        assert_eq!(writes.widgets(), quiet.widgets());
        let asked = write("ada.thursday", "Thursday", "Thursday", true).unwrap();
        assert_eq!(writes.scopes(), asked.scopes());
        assert!(with_scope(&writes, Scope::MessagesWrite).unwrap().is_none());
    }

    #[test]
    fn a_bot_gets_what_is_written_to_it_and_no_more() {
        let quiet = write_bot("ada.plants", "Plants", "plants", false).unwrap();
        assert_eq!(Vec::from_iter(quiet.scopes()), [&Scope::Commands]);
        assert!(quiet.events().is_empty() && quiet.widgets().is_empty());
        let commands: Vec<_> = quiet.commands().iter().map(|c| c.name.as_str()).collect();
        assert_eq!(commands, ["plants"]);
        let writes = write_bot("ada.plants", "Plants", "plants", true).unwrap();
        assert_eq!(writes.scopes().len(), 2);
        assert!(writes.scopes().contains(&Scope::MessagesWrite));
        // The longest name there is fits.
        let long = "a".repeat(32);
        write_bot("ada.plants", &long, &long, false).unwrap();
    }

    #[test]
    fn a_name_that_wont_do_is_said_in_words() {
        let ada = developer("ada");
        let official = OfficialBots::default();
        let said = |typed: &str| {
            let name = name(typed, &ada, &official);
            let made = name.and_then(|name| write("ada.x", &name, &name, false));
            made.err().map(|e| e.to_string())
        };
        assert_eq!(said(" Thursday "), None);
        for (typed, expected) in [
            ("  ", "give it a name"),
            (&"a".repeat(33), "32 characters at most"),
            ("Thurs\u{200b}day", "invisible"),
            ("Official news", "\"official\""),
            ("Chat", "names of YAPP's own"),
            ("Շ", "Latin, Greek and Cyrillic"),
        ] {
            let said = said(typed).unwrap();
            assert!(said.contains(expected), "{typed}: {said}");
            assert!(!said.starts_with("name:"), "{said}");
        }
    }
}
