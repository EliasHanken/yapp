//! Whether an answer has something in it that looks like a token or a password. It helps
//! against an accident, and not against an AI that writes one backwards.

use crate::marks::seen;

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

/// Whether `text` has one in it, or one of `known`, which are ours. What draws nothing hides none.
pub fn looks_like_one(text: &str, known: &[&str]) -> bool {
    let text = &*as_copied(text);
    let known = known
        .iter()
        .any(|one| !one.is_empty() && text.contains(one));
    // Once with slashes between the words, as in paths, and once with them in a word, as in many
    // keys.
    let part = |also: &'static str| {
        move |c: char| !(c.is_ascii_alphanumeric() || "_-+".contains(c) || also.contains(c))
    };
    known
        || text.contains("PRIVATE KEY-----")
        || has_a_sign_in(text)
        || text.split(part("")).any(is_one)
        || text.split(part("/")).any(is_one_with_slashes)
}

/// `text` without anything that draws nothing: a secret with some of it inside is still one to
/// whoever reads it.
pub fn as_copied(text: &str) -> String {
    let mut text = seen(text);
    text.retain(|c| !is_ignorable(c));
    text
}

/// Unicode's `Default_Ignorable_Code_Point`.
fn is_ignorable(c: char) -> bool {
    matches!(u32::from(c),
        0xad | 0x34f | 0x61c | 0x115f..=0x1160 | 0x17b4..=0x17b5 | 0x180b..=0x180f
        | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0x3164 | 0xfe00..=0xfe0f
        | 0xfeff | 0xffa0 | 0xfff0..=0xfff8 | 0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a
        | 0xe0000..=0xe0fff)
}

fn is_one(word: &str) -> bool {
    begins_known(word) || is_long_and_mixed(word)
}

fn begins_known(word: &str) -> bool {
    let known = |start: &str| {
        let rest = word.strip_prefix(start);
        rest.is_some_and(|rest| {
            rest.len() >= FOLLOWS && rest.contains(|c: char| c.is_ascii_digit())
        })
    };
    BEGINNINGS.iter().any(|start| known(start))
}

/// Whether the first word of `text` is one of those whose beginning is known. For words that were
/// put together from parts: all else in them would look like a key.
pub fn begins_like_one(text: &str) -> bool {
    let ends = |c: char| !(c.is_ascii_alphanumeric() || "_-+".contains(c));
    text.split(ends).next().is_some_and(begins_known)
}

fn is_long_and_mixed(word: &str) -> bool {
    let has = |kind: fn(&char) -> bool| word.chars().any(|c| kind(&c));
    word.len() >= LONG
        && has(char::is_ascii_uppercase)
        && has(char::is_ascii_lowercase)
        && has(char::is_ascii_digit)
}

/// A path is made of words, also `OrderServiceTest2`: runs of small letters, with a capital
/// before them or not. In a key made by chance a run ends after one or two signs.
fn is_one_with_slashes(word: &str) -> bool {
    if !word.contains('/') || !is_long_and_mixed(word) {
        return false;
    }
    let kind = |c: char| match c {
        'a'..='z' => 'a',
        'A'..='Z' => 'A',
        '0'..='9' => '0',
        _ => '/',
    };
    let (mut runs, mut signs, mut before) = (0_u32, 0_u32, '/');
    for now in word.chars().map(kind) {
        if now != '/' {
            signs += 1;
            let goes_on = now == before || (before, now) == ('A', 'a');
            runs += u32::from(!goes_on);
        }
        before = now;
    }
    // Fewer than three and a half signs to a run.
    signs * 2 < runs * 7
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

    /// Also what an emoji is written with: a password may have one in it.
    #[test]
    fn what_draws_nothing_hides_none() {
        assert_eq!(as_copied("p\u{ad}w❤\u{fe0f}👨\u{200d}👩\n"), "pw❤👨👩\n");
        assert!(looks_like_one("It's th3-❤\u{fe0f}-pw", &["th3-❤-pw"]));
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

    /// The form of a real one at Amazon: 40 signs, with slashes and pluses among them.
    #[test]
    fn one_with_slashes_in_it_is_seen_whole() {
        let example = ["wJalrXUtnFEMI", "K7MDENG", "bPxRfiCYEXAMPLEKEY"].join("/");
        let random = ["q8Zr4VxW2m", "p9LdYc+3nTb", "R7sHkE0uJg5iOa1v"].join("/");
        for key in [example, random] {
            for said in [
                key.clone(),
                format!("aws_secret_access_key = {key}"),
                format!("AWS_SECRET_ACCESS_KEY={key}"),
                format!("SECRET={key}=x"),
                format!("https://db.example/?a={key}&b=2"),
            ] {
                assert!(looks_like_one(&said, &[]), "{said}");
            }
        }
        // Each part between them, not the last alone.
        let first = format!("KEY={}=b", made_up("ghp_"));
        assert!(looks_like_one(&first, &[]), "{first}");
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
            "src/main/java/OrderServiceFactoryBean/OrderServiceFactoryImplTest2.java",
            "/Users/mira/Library/Application Support/Shop2/Orders/OpenOrders/Today",
            "https://github.com/Mira/TheLittleShop/blob/main/src/OrderService/README2",
            "a=1/b=2/C=3 and 2026/12/29/Tuesday/Morning/ShopOpensAtNineToday",
            "at http://127.0.0.1:7293/ or http://localhost:7293",
        ] {
            assert!(!looks_like_one(said, &["", "s3cret"]), "{said}");
        }
    }
}
