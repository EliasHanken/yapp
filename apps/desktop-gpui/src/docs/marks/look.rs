//! What each format is called, its icon and its keys: the same in the menu and in the bar.

use super::Markup;
use crate::icons::Icon;
use crate::keys;

impl Markup {
    /// Its icon and its name.
    pub(crate) fn look(self) -> (Icon, &'static str) {
        match self {
            Markup::Bold => (Icon::Bold, "Bold"),
            Markup::Italic => (Icon::Italic, "Italic"),
            Markup::Strike => (Icon::Strike, "Strikethrough"),
            Markup::Code => (Icon::Code, "Code"),
            Markup::Link => (Icon::Link, "Link"),
            Markup::Heading(1) => (Icon::HeadingOne, "Heading 1"),
            Markup::Heading(2) => (Icon::HeadingTwo, "Heading 2"),
            Markup::Heading(_) => (Icon::HeadingThree, "Heading 3"),
            Markup::Bullets => (Icon::Bullets, "List"),
            Markup::Numbers => (Icon::Numbers, "Numbered list"),
            Markup::Tasks => (Icon::Tasks, "Task list"),
            Markup::Quote => (Icon::Quote, "Quote"),
            Markup::CodeBlock => (Icon::CodeBlock, "Code block"),
            Markup::Table => (Icon::Table, "Table"),
            Markup::Divider => (Icon::Divider, "Divider"),
        }
    }

    pub(crate) fn keys(self) -> Option<&'static str> {
        match self {
            Markup::Bold => Some(keys::BOLD.shown()),
            Markup::Italic => Some(keys::ITALIC.shown()),
            Markup::Strike => Some(keys::STRIKE.shown()),
            Markup::Code => Some(keys::CODE.shown()),
            Markup::Link => Some(keys::LINK.shown()),
            _ => None,
        }
    }
}
