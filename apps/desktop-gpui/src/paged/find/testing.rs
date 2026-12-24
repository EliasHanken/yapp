//! Test support: whether what's on a page is listed for finding, and marked.

use std::collections::BTreeSet;

use gpui::{App, Global};

use crate::a11y_tree::{A11yNode, A11yTree};

/// The settings drawn since the last page was opened, by their names.
#[derive(Default)]
pub(crate) struct Drawn(pub BTreeSet<&'static str>);

impl Global for Drawn {}

pub(in crate::paged) fn drew(name: &'static str, cx: &mut App) {
    cx.default_global::<Drawn>().0.insert(name);
}

/// Something to choose, or a named card of it.
fn is_setting(node: &A11yNode, not: &[&str]) -> bool {
    let label = node.label.as_deref().unwrap_or_default();
    let preview = label.starts_with("Preview") || label.starts_with("Sample");
    match node.role.as_str() {
        "CheckBox" | "RadioGroup" | "ComboBox" | "Slider" | "Switch" | "SpinButton" => true,
        "Group" => !preview && !not.contains(&label),
        _ => false,
    }
}

/// The settings in `tree` that nothing listed names, nor holds; `not` are groups that are
/// no settings.
pub(crate) fn unlisted(tree: &A11yTree, listed: &[&str], not: &[&str]) -> Vec<String> {
    let is_listed = |node: &A11yNode| {
        // A row that turns something on says what it covers after its name.
        let label = node.label.as_deref().unwrap_or_default();
        let name = label.split(": ").next().unwrap_or_default();
        listed.contains(&name)
    };
    // Whatever is inside a listed one is found with it.
    let mut held: Vec<&A11yNode> = tree.nodes.iter().filter(|n| is_listed(n)).collect();
    let mut inside = BTreeSet::new();
    while let Some(node) = held.pop() {
        if inside.insert(node.key.clone()) {
            held.extend(tree.children_of(node));
        }
    }
    let settings = tree.nodes.iter().filter(|n| is_setting(n, not));
    settings
        .filter(|n| !inside.contains(&n.key))
        .map(|n| format!("{} {:?}", n.role, n.label))
        .collect()
}
