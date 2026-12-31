//! What a drawing may be made of. It's a short list, and everything that isn't on it is refused:
//! nothing in it stands for something else, so what's looked at here and later is all that there is.

use std::collections::HashSet;

use resvg::usvg::roxmltree::{Document, Node, ParsingOptions};

use crate::checked::{HELD_BACK, looks_like_a_token};

use super::{MOST_DEEP, MOST_NODES, TOO_MUCH};

const ALLOWED: &str = "A drawing is made of svg, g, defs, title, desc, rect, circle, ellipse, line, \
    polyline, polygon, path, text, tspan, linearGradient, radialGradient and stop, with the \
    attributes for their place, size, colours, lines, letters and transform. No style, class, use, \
    clip, mask, pattern, filter, marker, image or link.";

const ELEMENTS: [&str; 17] = [
    "svg",
    "g",
    "defs",
    "title",
    "desc",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "path",
    "text",
    "tspan",
    "linearGradient",
    "radialGradient",
    "stop",
];

const ATTRIBUTES: [&str; 52] = [
    // The drawing itself.
    "id",
    "width",
    "height",
    "viewBox",
    "preserveAspectRatio",
    "version",
    "role",
    // Where it is, and its shape.
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "dx",
    "dy",
    "points",
    "d",
    "transform",
    // How it's filled and lined.
    "opacity",
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-width",
    "stroke-opacity",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    // Its letters.
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "letter-spacing",
    "text-anchor",
    "dominant-baseline",
    "text-rendering",
    // Its gradients.
    "fx",
    "fy",
    "offset",
    "stop-color",
    "stop-opacity",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "shape-rendering",
];

/// The AI's SVG, with nothing in it that looks like a token. What it comes to when it's drawn is
/// looked at once it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source(String);

impl Source {
    pub fn new(svg: &str, secrets: &[String]) -> Result<Source, String> {
        match said(svg)
            .iter()
            .any(|part| looks_like_a_token(part, secrets))
        {
            true => Err(HELD_BACK.to_owned()),
            false => Ok(Source(svg.to_owned())),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What's said in the source, without the shapes: their numbers look like a key, and nobody reads
/// them.
fn said(svg: &str) -> Vec<&str> {
    let (mut said, mut rest) = (Vec::new(), svg);
    let begins = |rest: &str| {
        let shapes = [" d=\"", " d='", " points=\"", " points='"];
        let at = shapes.iter().filter_map(|shape| {
            let at = rest.find(shape)?;
            Some((at, at + shape.len()))
        });
        at.min()
    };
    while let Some((from, to)) = begins(rest) {
        let quote = &rest[to - 1..to];
        let Some(end) = rest[to..].find(quote) else {
            break;
        };
        said.push(&rest[..from]);
        // What isn't a shape's is looked at all the same.
        let inside = &rest[to..to + end];
        if !inside.chars().all(is_of_a_shape) {
            said.push(inside);
        }
        rest = &rest[to + end + 1..];
    }
    said.push(rest);
    said
}

fn is_of_a_shape(c: char) -> bool {
    c.is_ascii_digit() || c.is_ascii_whitespace() || "MmLlHhVvCcSsQqTtAaZzEe+-.,".contains(c)
}

/// `svg` as XML, if it's made of what's allowed and nothing else.
pub fn read(svg: &str) -> Result<Document<'_>, String> {
    let options = ParsingOptions {
        // With it go entities, that stand for something else as well.
        allow_dtd: false,
        nodes_limit: MOST_NODES as u32,
        ..ParsingOptions::default()
    };
    let xml = Document::parse_with_options(svg, options);
    let xml = xml.map_err(|e| format!("It can't be read: {e}."))?;
    let mut ids = HashSet::new();
    // Each with how deep it lies. Without calling itself: how deep that goes isn't known yet.
    let mut open = vec![(xml.root(), 0)];
    while let Some((node, deep)) = open.pop() {
        if deep > MOST_DEEP {
            return Err(TOO_MUCH.to_owned());
        }
        if let Some(what) = not_allowed(&node) {
            return Err(format!("Leave out {what}. {ALLOWED}"));
        }
        if let Some(id) = node.attribute("id")
            && !ids.insert(id)
        {
            return Err(format!("The id {id:?} is there twice. Give each its own."));
        }
        open.extend(node.children().map(|child| (child, deep + 1)));
    }
    Ok(xml)
}

/// The first thing about `node` itself that isn't on the list.
fn not_allowed(node: &Node<'_, '_>) -> Option<String> {
    if node.is_pi() {
        return Some("what stands in <? ?>".to_owned());
    }
    if !node.is_element() {
        return None;
    }
    let name = node.tag_name().name();
    let is_the_first = node.parent().is_some_and(|parent| parent.is_root());
    if !ELEMENTS.contains(&name) || (name == "svg") != is_the_first {
        return Some(format!("<{name}>"));
    }
    let not = node.attributes().find(|one| {
        let is_known = one.namespace().is_none() && ATTRIBUTES.contains(&one.name());
        !is_known || !is_plain(one.name(), one.value())
    });
    not.map(|one| format!("{}={:?}", one.name(), one.value()))
}

/// Whether `value` names nothing but a gradient of the drawing.
fn is_plain(name: &str, value: &str) -> bool {
    let value = value.trim();
    let gradient = matches!(name, "fill" | "stroke")
        .then(|| value.strip_prefix("url(#")?.strip_suffix(')'))
        .flatten();
    let is_name = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    match gradient {
        Some(id) => id.chars().all(is_name),
        None => !value.contains("url") && !value.contains('\\'),
    }
}
