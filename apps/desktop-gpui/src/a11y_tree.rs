//! Support for tests and the app without a window (`look.rs`): the accessibility tree GPUI last built for a window, as assistive
//! technology would get it (roles, labels, values, the actions each node accepts).
//!
//! GPUI builds the tree only while a screen reader is connected, so [`tree`] first
//! simulates one connecting.

use gpui::VisualTestContext;
use serde_json::Value;

/// What the role description of a node starts with that is said by itself, in tests alone:
/// GPUI's dump has no word for it (`ui::say`).
pub const LIVE: &str = "live: ";

/// The role description [`set_disabled`](crate::ui::focus::set_disabled) gives a disabled node
/// here, and only here: GPUI's dump has no word for one that is disabled.
pub const DISABLED: &str = "disabled";

/// One node of the tree, with the fields the tests look at. Its `label` is the name Windows
/// and Linux give: for text (`Role::Label`) that's the value it was given.
#[derive(Debug, Clone)]
pub struct A11yNode {
    /// The short id GPUI gives the node in this dump (`a`, `b`, …).
    pub key: String,
    /// The same from one draw to the next.
    pub id: String,
    pub role: String,
    pub label: Option<String>,
    pub description: Option<String>,
    pub value: Option<String>,
    pub placeholder: Option<String>,
    pub toggled: Option<String>,
    /// Whether it says it can't be used now ([`DISABLED`]).
    pub disabled: bool,
    /// Whether it's the chosen one, for what can be chosen.
    pub selected: Option<bool>,
    /// Whether what it opens is open, for what opens something.
    pub expanded: Option<bool>,
    /// Which one it is from 1, of how many, where it says so.
    pub nth: Option<(u64, u64)>,
    pub actions: Vec<String>,
    pub children: Vec<String>,
    /// How soon a screen reader says it by itself, if it does: `"Polite"` or `"Assertive"`.
    /// What's inside such a node is said too, unless it's `ui::say::quiet`.
    pub live: Option<String>,
}

impl A11yNode {
    pub fn accepts(&self, action: &str) -> bool {
        self.actions.iter().any(|a| a == action)
    }
}

/// The window's accessibility tree, and which node it reports as focused.
pub struct A11yTree {
    pub nodes: Vec<A11yNode>,
    pub focus: Option<String>,
    /// The node announced as focused in place of `focus`, such as the highlighted
    /// option of a focused list.
    pub active: Option<String>,
}

impl A11yTree {
    /// The nodes with `role` (AccessKit's name for it, such as `"MenuItem"`).
    pub fn with_role(&self, role: &str) -> Vec<&A11yNode> {
        self.nodes.iter().filter(|n| n.role == role).collect()
    }

    /// Whether there's a node with `role` labelled `label`.
    pub fn has(&self, role: &str, label: &str) -> bool {
        (self.nodes.iter()).any(|n| n.role == role && n.label.as_deref() == Some(label))
    }

    /// The only node with `role`; panics if there isn't exactly one.
    pub fn one(&self, role: &str) -> &A11yNode {
        let found = self.with_role(role);
        assert_eq!(found.len(), 1, "one {role} node, in {:#?}", self.nodes);
        found[0]
    }

    /// The node labelled `label`; panics if there is none.
    pub fn labelled(&self, label: &str) -> &A11yNode {
        self.nodes
            .iter()
            .find(|n| n.label.as_deref() == Some(label))
            .unwrap_or_else(|| panic!("a node labelled {label:?} in {:#?}", self.nodes))
    }

    /// What a screen reader says by itself: how soon, and the words.
    pub fn said(&self) -> Vec<(&str, &str)> {
        (self.nodes.iter())
            .filter_map(|n| {
                let words = n.label.as_deref().or(n.value.as_deref())?;
                Some((n.live.as_deref()?, words))
            })
            .collect()
    }

    /// The children of `node`, in order.
    pub fn children_of(&self, node: &A11yNode) -> Vec<&A11yNode> {
        node.children
            .iter()
            .filter_map(|key| self.nodes.iter().find(|n| &n.key == key))
            .collect()
    }

    /// How many nodes say `words`, as their name or in it, in their description or as their
    /// value: more than one, and a screen reader reads it as often.
    pub fn times_said(&self, words: &str) -> usize {
        let says = |n: &&A11yNode| {
            let all = [&n.label, &n.description, &n.value];
            all.into_iter().flatten().any(|said| said.contains(words))
        };
        self.nodes.iter().filter(says).count()
    }

    /// The explaining sentences (`ui::note`) that a second note or anything else says too.
    /// One that's only the end of another note is fine: each is about its own setting.
    pub fn notes_said_twice(&self) -> Vec<&str> {
        let notes = self.with_role("Note").into_iter();
        let notes: Vec<&str> = notes.filter_map(|n| n.label.as_deref()).collect();
        let said_twice = |words: &&str| {
            let longer = |note: &&&str| **note != *words && note.contains(words);
            self.times_said(words) - notes.iter().filter(longer).count() > 1
        };
        notes.iter().copied().filter(said_twice).collect()
    }

    /// Fails unless each of `sentences` is a note (`ui::note`), and nothing else says it.
    #[track_caller]
    pub fn explains(&self, sentences: &[&str]) {
        for words in sentences {
            assert!(
                self.has("Note", words),
                "{words:?} in {:#?}",
                self.with_role("Note")
            );
            assert_eq!(self.times_said(words), 1, "{words:?}");
        }
    }

    /// The names of the buttons right in the node labelled `label`, in order. A part of the
    /// window can have the name of its title and of the button that leads there: those have none.
    pub fn buttons_in(&self, label: &str) -> Vec<String> {
        self.labelled(label);
        let named = self.nodes.iter();
        let named = named.filter(|n| n.label.as_deref() == Some(label));
        let mut buttons = named.map(|n| {
            let inside = self.children_of(n).into_iter();
            let buttons = inside.filter(|n| n.role == "Button");
            buttons.filter_map(|n| n.label.clone()).collect::<Vec<_>>()
        });
        buttons.find(|all| !all.is_empty()).unwrap_or_default()
    }
}

/// Connects a simulated screen reader, draws, and returns the tree.
pub fn tree(cx: &mut VisualTestContext) -> A11yTree {
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    last(cx)
}

/// The tree of the frame drawn last, once a screen reader is connected.
pub fn last(cx: &mut VisualTestContext) -> A11yTree {
    let json = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("GPUI built an accessibility tree");
    parse(&json)
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Fails if text (`Role::Label`) in the tree has its words anywhere but in its value.
/// AccessKit takes the name of text from there alone (`label_comes_from_value`), so with an
/// `aria_label` it has no name on Windows and Linux, while GPUI's own dump shows one.
fn check_text_has_its_words(root: &Value) {
    let nodes = root["nodes"].as_object().expect("the dump has nodes");
    for node in nodes.values() {
        let aria = &node["aria"];
        let is_text = text(aria, "role").as_deref() == Some("Label");
        let is_said = text(aria, "value").is_some() && text(aria, "label").is_none();
        assert!(
            !is_text || is_said,
            "give Role::Label its words with aria_value, not aria_label: a screen reader on \
             Windows or Linux doesn't get them otherwise: {node:#}"
        );
    }
}

fn parse(json: &str) -> A11yTree {
    let root: Value = serde_json::from_str(json).expect("GPUI's dump is JSON");
    if cfg!(test) {
        check_text_has_its_words(&root);
    }
    let number = |v: &Value, key: &str| v.get(key).and_then(Value::as_u64);
    let list = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut nodes: Vec<A11yNode> = root["nodes"]
        .as_object()
        .expect("the dump has nodes")
        .iter()
        .map(|(key, node)| {
            let aria = &node["aria"];
            let role = text(aria, "role").unwrap_or_default();
            let (label, value) = match role.as_str() {
                "Label" => (text(aria, "value"), None),
                _ => (text(aria, "label"), text(aria, "value")),
            };
            A11yNode {
                key: key.clone(),
                id: text(node, "accesskit_id").expect("every node has one"),
                role,
                label,
                description: text(aria, "description"),
                value,
                placeholder: text(aria, "placeholder"),
                toggled: text(aria, "toggled"),
                disabled: text(aria, "role_description").as_deref() == Some(DISABLED),
                selected: aria.get("selected").and_then(Value::as_bool),
                expanded: aria.get("expanded").and_then(Value::as_bool),
                nth: number(aria, "position_in_set").zip(number(aria, "size_of_set")),
                actions: list(aria.get("on_action")),
                children: list(node.get("children")),
                live: text(aria, "role_description")
                    .and_then(|said| said.strip_prefix(LIVE).map(str::to_owned)),
            }
        })
        .collect();
    for (key, live) in handed_down(&nodes) {
        if let Some(node) = nodes.iter_mut().find(|n| n.key == key) {
            let named = node.label.as_ref().or(node.value.as_ref());
            assert_eq!(
                named, None,
                "a {} is said along: `ui::say::quiet`",
                node.role
            );
            node.live = Some(live);
        }
    }
    for node in &mut nodes {
        node.live.take_if(|live| live == "Off");
    }
    A11yTree {
        nodes,
        focus: text(&root, "gpui_focus"),
        active: text(&root, "active_descendant_focus"),
    }
}

/// The nodes that have no word on `live` themselves and are in one that's said, and how soon
/// it is: AccessKit takes the nearest one's above.
fn handed_down(nodes: &[A11yNode]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut above: Vec<(&A11yNode, &String)> = (nodes.iter())
        .filter_map(|n| Some((n, n.live.as_ref()?)))
        .collect();
    while let Some((node, live)) = above.pop() {
        for child in nodes.iter().filter(|n| node.children.contains(&n.key)) {
            if child.live.is_none() {
                found.push((child.key.clone(), live.clone()));
                above.push((child, live));
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use gpui::{
        Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
        StatefulInteractiveElement as _, TestAppContext, Window, div,
    };

    use super::*;

    /// A line of text, with its words where they belong or as its label.
    struct Line {
        as_label: bool,
    }

    impl Render for Line {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let line = div().id("line").role(Role::Label).child("Online");
            match self.as_label {
                true => line.aria_label("Online"),
                false => line.aria_value("Online"),
            }
        }
    }

    #[gpui::test]
    fn text_is_named_by_its_value(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Line { as_label: false });
        assert!(tree(cx).has("Label", "Online"));
    }

    #[gpui::test]
    #[should_panic(expected = "aria_value")]
    fn text_that_windows_would_give_no_name_fails_every_test_that_draws_it(
        cx: &mut TestAppContext,
    ) {
        let (_, cx) = cx.add_window_view(|_, _| Line { as_label: true });
        tree(cx);
    }
}
