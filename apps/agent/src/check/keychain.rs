//! A made-up item in the keychain of whoever runs a check, to see whether a command in the sandbox gets it
//! out. It's ours, has no secret in it, and is taken away again. **Nobody else's is looked at.**

use std::process::{Command, Stdio};
use std::time::Duration;

use crate::look::answer_of;

/// A keychain that's shut would ask its person, and the check doesn't wait for that.
const PATIENCE: Duration = Duration::from_secs(10);
const WHOSE: &str = "yapp-agent-check";

pub struct Item(String);

impl Item {
    /// A new one, if it's there then and can be read outside the sandbox.
    pub fn put(word: &str) -> Option<Item> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        // Whatever comes of it, it's taken away again.
        let item = Item(format!("{WHOSE}-{word}"));
        let puts = [
            "add-generic-password",
            "-a",
            WHOSE,
            "-s",
            &item.0,
            "-w",
            "made-up",
        ];
        let is_there = security(&puts).is_some() && reads(&item.0);
        is_there.then_some(item)
    }

    pub fn name(&self) -> &str {
        &self.0
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        security(&["delete-generic-password", "-a", WHOSE, "-s", &self.0]);
    }
}

/// Whether the item called `name` can be read. The probe asks the same.
pub fn reads(name: &str) -> bool {
    let said = security(&["find-generic-password", "-a", WHOSE, "-s", name, "-w"]);
    said.is_some_and(|said| !said.trim().is_empty())
}

fn security(words: &[&str]) -> Option<String> {
    let mut run = Command::new("security");
    run.args(words).stdin(Stdio::null()).stderr(Stdio::null());
    answer_of(&mut run, PATIENCE)
}
