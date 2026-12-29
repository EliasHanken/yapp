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

/// One node of the tree, with the fields the tests look at.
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

    /// The names of the buttons right in the node labelled `label`, in order.
    pub fn buttons_in(&self, label: &str) -> Vec<String> {
        let inside = self.children_of(self.labelled(label)).into_iter();
        inside
            .filter(|n| n.role == "Button")
            .filter_map(|n| n.label.clone())
            .collect()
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

fn parse(json: &str) -> A11yTree {
    let root: Value = serde_json::from_str(json).expect("GPUI's dump is JSON");
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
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
            A11yNode {
                key: key.clone(),
                id: text(node, "accesskit_id").expect("every node has one"),
                role: text(aria, "role").unwrap_or_default(),
                label: text(aria, "label"),
                description: text(aria, "description"),
                value: text(aria, "value"),
                placeholder: text(aria, "placeholder"),
                toggled: text(aria, "toggled"),
                disabled: text(aria, "role_description").as_deref() == Some(DISABLED),
                selected: aria.get("selected").and_then(Value::as_bool),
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
