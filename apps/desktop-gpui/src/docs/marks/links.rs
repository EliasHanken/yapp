//! An address pasted over words makes them a link, as people know it from elsewhere.

use std::ops::Range;

use yapp_client_core::format::{PairKind, opens, page_pairs};

use super::{Rewrite, pieces};

/// What's `selected` as a link to `pasted`, with the caret behind it. The words of a link get
/// the new address. `None` where it's to be pasted as words: it's no address that opens, or
/// what's selected is an address itself, is on several lines or in code, or can't be in a link.
pub(crate) fn link_to(text: &str, selected: Range<usize>, pasted: &str) -> Option<Rewrite> {
    let address = pasted.trim();
    let words = text.get(selected.clone())?;
    if !opens(address) || opens(words.trim()) || words.contains('\n') {
        return None;
    }
    // What would end the address too early.
    let address = address
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('[', "%5B");
    let close = format!("]({address})");
    let pieces = pieces(text, &selected);
    let [piece] = pieces.as_slice() else {
        return None;
    };
    let base = piece.base;
    let (from, to) = (selected.start - base, selected.end - base);
    for pair in &piece.pairs {
        let apart = to <= pair.open.start || pair.close.end <= from;
        let inside = pair.open.end <= from && to <= pair.close.start;
        match pair.kind {
            PairKind::Link if inside => {
                let old = base + pair.close.start..base + pair.close.end;
                return Some(ending(vec![(old, close)]));
            }
            PairKind::Link | PairKind::Code if !apart => return None,
            _ => {}
        }
    }
    let (words, _) = piece.free_for(PairKind::Link)?;
    let (start, end) = (base + words.start, base + words.end);
    // Brackets among the words may keep it from being one.
    let line = &text[base..end];
    let made = format!("{}[{}{close}", &line[..words.start], &line[words.clone()]);
    let is_link = page_pairs(&made)
        .iter()
        .any(|p| p.kind == PairKind::Link && p.open.start == words.start);
    is_link.then(|| ending(vec![(start..start, "[".to_owned()), (end..end, close)]))
}

/// `parts`, and the caret behind the last.
fn ending(parts: Vec<(Range<usize>, String)>) -> Rewrite {
    let end = parts.last().map_or(0, |(range, _)| range.end);
    let caret = super::moved(&parts, end, true);
    Rewrite {
        parts,
        selected: caret..caret,
    }
}
