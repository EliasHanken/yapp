//! Whether an answer has something in it that looks like a token or a password. It helps
//! against an accident, and not against an AI that writes one backwards.

/// How known ones begin.
const BEGINNINGS: [&str; 18] = [
    "yapp_",
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "npm_",
    "AKIA",
    "AIza",
    "eyJ",
];
/// So much has to follow: `sk-` alone is a word.
const FOLLOWS: usize = 12;
/// From here on a word with capitals, small letters and figures in it isn't one that people
/// write. A commit's hash has no capitals.
const LONG: usize = 32;

/// Whether `text` has one in it, or one of `known`, which are ours.
pub fn looks_like_one(text: &str, known: &[&str]) -> bool {
    let known = known
        .iter()
        .any(|one| !one.is_empty() && text.contains(one));
    let part = |c: char| !(c.is_ascii_alphanumeric() || "_-+=".contains(c));
    known
        || text.contains("PRIVATE KEY-----")
        || has_a_sign_in(text)
        || text.split(part).any(is_one)
}

fn is_one(word: &str) -> bool {
    // `KEY=…` is one word here.
    let ends = word.trim_end_matches('=');
    let word = ends.rsplit_once('=').map_or(ends, |(_, value)| value);
    let known = |start: &str| {
        let rest = word.strip_prefix(start);
        rest.is_some_and(|rest| {
            rest.len() >= FOLLOWS && rest.contains(|c: char| c.is_ascii_digit())
        })
    };
    let has = |kind: fn(&char) -> bool| word.chars().any(|c| kind(&c));
    BEGINNINGS.iter().any(|start| known(start))
        || (word.len() >= LONG
            && has(char::is_ascii_uppercase)
            && has(char::is_ascii_lowercase)
            && has(char::is_ascii_digit))
}

/// `https://mira:password@…`
fn has_a_sign_in(text: &str) -> bool {
    text.split("://").skip(1).any(|rest| {
        let end = rest.find(|c: char| c == '/' || c.is_whitespace());
        let host = &rest[..end.unwrap_or(rest.len())];
        let who = host
            .rsplit_once('@')
            .and_then(|(who, _)| who.split_once(':'));
        who.is_some_and(|(_, password)| !password.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Put together here, so that no scanner takes this file for a leak.
    fn made_up(start: &str) -> String {
        format!("{start}T3st0nlyN0tReal42q8Zr")
    }

    #[test]
    fn what_looks_like_a_token_is_held_back() {
        for start in BEGINNINGS {
            let token = made_up(start);
            for said in [
                token.clone(),
                format!("It's `{token}`."),
                format!("KEY={token}"),
                format!("{{\"key\":\"{token}\"}}"),
                format!("see x/{token}/y"),
            ] {
                assert!(looks_like_one(&said, &[]), "{said}");
            }
        }
        for said in [
            &format!("-----BEGIN RSA {}", "PRIVATE KEY-----"),
            "postgres://mira:hunter2@db.example/shop",
            "wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY",
            "it says 7ruth",
        ] {
            assert!(looks_like_one(said, &["7ruth", ""]), "{said}");
        }
    }

    #[test]
    fn what_people_write_goes_through() {
        for said in [
            "",
            "Done in 1cfb45527a0c6e2f1b3d4a5968778695a4b3c2d1, see src/shop.rs:14.",
            "0193b700-0000-7000-8000-000000000001",
            "https://github.com/mira/shop/pull/12 and mail mira@shop.example",
            "a sk- prefix, the yapp_agent_channel database and npm_config_registry",
            "the_settings_are_written_like_this_and_a_project_with_more_is_refused",
            "docs/plans/2026-12-29-agents-console.md#how-its-tested-without-a-paid-ai",
            "at http://127.0.0.1:7293/ or http://localhost:7293",
        ] {
            assert!(!looks_like_one(said, &["", "s3cret"]), "{said}");
        }
    }
}
