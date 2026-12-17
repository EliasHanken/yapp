//! A widget's content (M3 slice 6, ADR-0016 section 8), checked strictly before it's
//! stored: which nodes, how many, how deep, how long, and nothing hidden. Plain text
//! and numbers only, so the app draws it in its own style and fetches nothing.

use std::collections::HashSet;

use yapp_domain::has_hidden_characters;
use yapp_protocol::interactions::ButtonStyle;
use yapp_protocol::widgets::{KeyValueRow, WidgetNode};

use crate::apps::components::{custom, label};
use crate::error::AppError;

/// Nodes in one widget, at every depth (list items and rows count).
pub const MAX_NODES: usize = 64;
/// How deep lists nest: a list in a list in the widget, no deeper.
pub const MAX_DEPTH: usize = 3;
/// Buttons in one widget.
pub const MAX_BUTTONS: usize = 5;
/// A heading, a key or a progress label, in characters.
pub const SHORT_CHARS: usize = 80;
/// A value in a key–value row, in characters.
pub const VALUE_CHARS: usize = 200;
/// A text node, in characters.
pub const TEXT_CHARS: usize = 1_000;
/// Lines in a text node.
pub const TEXT_LINES: usize = 10;
/// The largest `max` of a progress bar.
pub const PROGRESS_MAX: u32 = 1_000_000;
/// All a widget's text together, in characters.
pub const TOTAL_CHARS: usize = 4_000;

/// A widget's content, checked: what a bot may store and people see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WidgetTree(Vec<WidgetNode>);

impl WidgetTree {
    /// Check `content` as a bot sent it.
    pub fn parse(content: Vec<WidgetNode>) -> Result<Self, AppError> {
        let mut tally = Tally::default();
        nodes(&content, 1, "content", &mut tally).map_err(AppError::InvalidRequest)?;
        Ok(WidgetTree(content))
    }

    pub fn as_slice(&self) -> &[WidgetNode] {
        &self.0
    }

    pub fn into_vec(self) -> Vec<WidgetNode> {
        self.0
    }
}

/// Whether `content` has a button `custom_id` (people press only what's there).
pub fn has_button(content: &[WidgetNode], custom_id: &str) -> bool {
    content.iter().any(|node| match node {
        WidgetNode::Button { custom_id: id, .. } => id == custom_id,
        WidgetNode::List { items } => has_button(items, custom_id),
        _ => false,
    })
}

#[derive(Default)]
struct Tally<'a> {
    nodes: usize,
    chars: usize,
    buttons: HashSet<&'a str>,
}

impl<'a> Tally<'a> {
    fn count(&mut self, at: &str) -> Result<(), String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(format!(
                "{at}: a widget has at most {MAX_NODES} nodes, rows and items included"
            ));
        }
        Ok(())
    }

    fn text(&mut self, text: &str, at: &str) -> Result<(), String> {
        self.chars += text.chars().count();
        if self.chars > TOTAL_CHARS {
            return Err(format!(
                "{at}: a widget holds at most {TOTAL_CHARS} characters of text"
            ));
        }
        Ok(())
    }
}

fn nodes<'a>(
    list: &'a [WidgetNode],
    depth: usize,
    at: &str,
    tally: &mut Tally<'a>,
) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!("{at}: lists nest at most {} deep", MAX_DEPTH - 1));
    }
    for (i, node) in list.iter().enumerate() {
        let at = format!("{at}[{i}]");
        tally.count(&at)?;
        node_ok(node, depth, &at, tally)?;
    }
    Ok(())
}

fn node_ok<'a>(
    node: &'a WidgetNode,
    depth: usize,
    at: &str,
    tally: &mut Tally<'a>,
) -> Result<(), String> {
    match node {
        WidgetNode::Heading { text } => {
            line(text, SHORT_CHARS).map_err(|e| format!("{at}.text: {e}"))?;
            tally.text(text, at)
        }
        WidgetNode::Text { text } => {
            paragraph(text).map_err(|e| format!("{at}.text: {e}"))?;
            tally.text(text, at)
        }
        WidgetNode::List { items } => {
            if items.is_empty() {
                return Err(format!("{at}.items: at least one"));
            }
            nodes(items, depth + 1, &format!("{at}.items"), tally)
        }
        WidgetNode::KeyValue { rows } => {
            if rows.is_empty() {
                return Err(format!("{at}.rows: at least one"));
            }
            for (j, KeyValueRow { key, value }) in rows.iter().enumerate() {
                let at = format!("{at}.rows[{j}]");
                tally.count(&at)?;
                line(key, SHORT_CHARS).map_err(|e| format!("{at}.key: {e}"))?;
                line(value, VALUE_CHARS).map_err(|e| format!("{at}.value: {e}"))?;
                tally.text(key, &at)?;
                tally.text(value, &at)?;
            }
            Ok(())
        }
        WidgetNode::Progress {
            label: name,
            value,
            max,
        } => {
            if *max == 0 || *max > PROGRESS_MAX || value > max {
                return Err(format!(
                    "{at}: max from 1 to {PROGRESS_MAX}, value from 0 to max"
                ));
            }
            if let Some(name) = name {
                line(name, SHORT_CHARS).map_err(|e| format!("{at}.label: {e}"))?;
                tally.text(name, at)?;
            }
            Ok(())
        }
        WidgetNode::Button {
            custom_id,
            label: text,
            style,
        } => {
            label(text).map_err(|e| format!("{at}.label: {e}"))?;
            custom(custom_id).map_err(|e| format!("{at}.custom_id: {e}"))?;
            if *style == ButtonStyle::Unknown {
                return Err(format!("{at}.style: primary, secondary or danger"));
            }
            if !tally.buttons.insert(custom_id) {
                return Err(format!("{at}.custom_id: used twice in this widget"));
            }
            if tally.buttons.len() > MAX_BUTTONS {
                return Err(format!("{at}: a widget has at most {MAX_BUTTONS} buttons"));
            }
            tally.text(text, at)
        }
        WidgetNode::Divider => Ok(()),
        WidgetNode::Unknown => Err(format!(
            "{at}: heading, text, list, key_value, progress, button or divider"
        )),
    }
}

/// One line of 1 to `max` characters, not blank, nothing hidden.
fn line(text: &str, max: usize) -> Result<(), String> {
    if text.trim().is_empty() || text.chars().count() > max {
        return Err(format!("1 to {max} characters"));
    }
    if text.chars().any(char::is_control) {
        return Err("one line".into());
    }
    if has_hidden_characters(text) {
        return Err("nothing invisible".into());
    }
    Ok(())
}

/// A paragraph: up to [`TEXT_CHARS`] characters on up to [`TEXT_LINES`] lines, not
/// blank, nothing hidden.
fn paragraph(text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.chars().count() > TEXT_CHARS {
        return Err(format!("1 to {TEXT_CHARS} characters"));
    }
    if text.split('\n').count() > TEXT_LINES {
        return Err(format!("at most {TEXT_LINES} lines"));
    }
    let hidden = text
        .split('\n')
        .any(|l| l.chars().any(char::is_control) || has_hidden_characters(l));
    if hidden {
        return Err("nothing invisible (line breaks are fine)".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> WidgetNode {
        WidgetNode::Text { text: t.into() }
    }

    fn button(id: &str) -> WidgetNode {
        WidgetNode::Button {
            custom_id: id.into(),
            label: "Vote".into(),
            style: ButtonStyle::Primary,
        }
    }

    fn list(items: Vec<WidgetNode>) -> WidgetNode {
        WidgetNode::List { items }
    }

    fn ok(content: Vec<WidgetNode>) -> bool {
        WidgetTree::parse(content).is_ok()
    }

    #[test]
    fn every_kind_of_node_passes_when_its_parts_are_right() {
        let content = vec![
            WidgetNode::Heading {
                text: "Lunch poll".into(),
            },
            text("Where shall we go?\nVote below."),
            list(vec![text("Pizza"), list(vec![text("Margherita")])]),
            WidgetNode::KeyValue {
                rows: vec![KeyValueRow {
                    key: "Votes".into(),
                    value: "12".into(),
                }],
            },
            WidgetNode::Progress {
                label: Some("Turnout".into()),
                value: 12,
                max: 20,
            },
            button("vote:pizza"),
            WidgetNode::Divider,
        ];
        assert!(ok(content.clone()));
        assert!(has_button(&content, "vote:pizza"));
        assert!(!has_button(&content, "vote:tacos"));
        assert!(ok(Vec::new()), "an empty widget shows nothing");
    }

    #[test]
    fn size_and_depth_are_limited() {
        assert!(
            !ok(vec![list(vec![list(vec![list(vec![text("deep")])])])]),
            "too deep"
        );
        assert!(ok(vec![list(vec![list(vec![text("deep enough")])])]));
        assert!(ok(vec![WidgetNode::Divider; MAX_NODES]));
        assert!(!ok(vec![WidgetNode::Divider; MAX_NODES + 1]));
        let rows = (0..MAX_NODES)
            .map(|i| KeyValueRow {
                key: format!("k{i}"),
                value: "v".into(),
            })
            .collect();
        assert!(
            !ok(vec![WidgetNode::KeyValue { rows }]),
            "rows count as nodes"
        );
        let long = "x".repeat(TEXT_CHARS);
        assert!(ok(vec![text(&long)]));
        assert!(!ok(vec![text(&format!("{long}x"))]));
        let much = vec![text(&long); TOTAL_CHARS / TEXT_CHARS + 1];
        assert!(!ok(much), "all text together");
        assert!(!ok(vec![text(&"line\n".repeat(TEXT_LINES + 1))]));
        let buttons = (0..=MAX_BUTTONS)
            .map(|i| button(&format!("b{i}")))
            .collect();
        assert!(!ok(buttons));
        assert!(!ok(vec![button("same"), button("same")]));
    }

    #[test]
    fn nothing_hidden_blank_or_unknown_gets_in() {
        assert!(!ok(vec![text("look\u{202E}here")]), "a bidi override");
        assert!(!ok(vec![text("bell\u{7}")]));
        assert!(!ok(vec![WidgetNode::Heading {
            text: "two\nlines".into()
        }]));
        assert!(!ok(vec![WidgetNode::Heading { text: "  ".into() }]));
        assert!(!ok(vec![list(Vec::new())]));
        assert!(!ok(vec![WidgetNode::KeyValue { rows: Vec::new() }]));
        assert!(!ok(vec![WidgetNode::Unknown]));
        assert!(!ok(vec![WidgetNode::Progress {
            label: None,
            value: 3,
            max: 2
        }]));
        assert!(!ok(vec![WidgetNode::Progress {
            label: None,
            value: 0,
            max: 0
        }]));
        assert!(!ok(vec![WidgetNode::Button {
            custom_id: "has space".into(),
            label: "Go".into(),
            style: ButtonStyle::Secondary
        }]));
        assert!(!ok(vec![WidgetNode::Button {
            custom_id: "go".into(),
            label: "Go".into(),
            style: ButtonStyle::Unknown
        }]));
    }
}
