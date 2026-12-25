//! The list, and what's done of it.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use serde::Deserialize;
use yapp_bot::types::UserId;

/// `tour.toml`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct List {
    pub title: String,
    #[serde(default)]
    pub text: Option<String>,
    /// Whose messages and reactions tick things, by username; everyone's if it's left out.
    #[serde(default)]
    pub by: Option<Vec<String>>,
    pub things: Vec<Thing>,
}

/// Something to try.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thing {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub seen: Option<Seen>,
}

/// What the bot can see for itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seen {
    Message,
    Reaction,
}

/// Who did what first, by the thing's id.
pub type Done = BTreeMap<String, UserId>;

impl List {
    pub fn read(path: &Path) -> Result<List> {
        let text = std::fs::read_to_string(path);
        let text = text.with_context(|| format!("reading {}", path.display()))?;
        List::from_toml(&text).with_context(|| path.display().to_string())
    }

    /// Read a list and check that its page is one YAPP takes.
    pub fn from_toml(text: &str) -> Result<List> {
        let list: List = toml::from_str(text)?;
        ensure!(!list.things.is_empty(), "there's nothing on the list");
        // With somebody at every thing, the page is as long as it gets.
        let who = UserId::new();
        let all: Done = list.things.iter().map(|t| (t.id.clone(), who)).collect();
        ensure!(all.len() == list.things.len(), "an id is used twice");
        for done in [Done::new(), all] {
            let page = crate::page::page(&list, &done);
            if let Some(problem) = page.problems().first() {
                anyhow::bail!("{}: {} {}", problem.at, problem.what, problem.fix);
            }
        }
        Ok(list)
    }

    /// What `seen` ticks and isn't done yet.
    pub fn waiting(&self, seen: Seen, done: &Done) -> Vec<String> {
        let of = self.things.iter().filter(|t| t.seen == Some(seen));
        let ids = of.map(|t| t.id.clone());
        ids.filter(|id| !done.contains_key(id)).collect()
    }

    pub fn has(&self, id: &str) -> bool {
        self.things.iter().any(|t| t.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_beside_this_is_one_to_start_from() {
        let list = List::from_toml(include_str!("../tour.toml")).unwrap();
        assert_eq!(list.waiting(Seen::Message, &Done::new()), ["hello"]);
        let done = Done::from([("hello".to_owned(), UserId::new())]);
        assert!(list.waiting(Seen::Message, &done).is_empty());
        assert_eq!(list.waiting(Seen::Reaction, &done), ["react"]);
    }

    #[test]
    fn a_list_that_cant_be_shown_is_refused_at_the_start() {
        let refused = |things: &str| {
            let list = List::from_toml(&format!("title = \"T\"\n{things}"));
            format!("{:#}", list.unwrap_err())
        };
        let thing = "[[things]]\nid = \"a\"\ntitle = \"A\"\n";
        assert!(refused("things = []").contains("nothing on the list"));
        assert!(refused(&thing.repeat(2)).contains("used twice"));
        // What YAPP wouldn't take, in its own words.
        let spaces = thing.replace("\"a\"", "\"a b\"");
        assert!(refused(&spaces).contains("rows"), "{}", refused(&spaces));
        assert!(refused(&thing.replace("title", "tilte")).contains("tilte"));
    }
}
