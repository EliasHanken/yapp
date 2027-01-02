//! Docs at rest: nothing is drawn while nobody does anything.

use super::*;
use crate::at_rest;

#[gpui::test]
fn the_list_a_page_and_writing_on_one(cx: &mut TestAppContext) {
    let mut f = with_raids(cx, true);
    at_rest::watch(&f.o.shell, f.o.cx);
    f.at_docs();
    f.sees("Heading", "Docs");
    at_rest::is_still(f.o.cx, "the list of Docs", &[at_rest::SINCE_WHEN]);
    f.at_rules();
    at_rest::is_still(f.o.cx, "a page", &[]);
    f.keys("escape");
    f.makes("Page");
    f.types("Game night");
    at_rest::is_still(f.o.cx, "a page that's written on", &[]);
}
