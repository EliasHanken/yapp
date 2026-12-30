//! Why something didn't work, in words, and said out loud by a screen reader. A line of
//! text alone is silent: GPUI tells assistive technology only about what has a role and a
//! name. So every error is made here, and a test below finds one that isn't.
//!
//! - [`problem`]: what you asked for failed.
//! - [`outcome`]: how it went, one or the other.
//! - [`not_yet`]: what's still wrong with what you're typing.
//! - [`too_long`]: that it's too long, with how much, which changes at each key.

use std::panic::Location;

use gpui::{
    Div, ElementId, FontWeight, InteractiveElement as _, ParentElement as _, Role, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, div,
};

use crate::theme::Theme;
use crate::ui::say;

/// What announces `why` at once, for the caller to fill. Its id is where it was made, so
/// give it another (`.id`) if one place makes several.
#[track_caller]
pub fn alert(why: impl Into<SharedString>) -> Stateful<Div> {
    say::at_once(made_here(Role::Alert), why)
}

/// Why something failed.
#[track_caller]
pub fn problem(why: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let why = why.into();
    alert(why.clone()).text_color(t.colors.danger).child(why)
}

/// How something you asked for went: that it did, quietly, or why it didn't.
#[track_caller]
pub fn outcome<S: Into<SharedString>>(went: Result<S, S>, t: &Theme) -> Stateful<Div> {
    match went {
        Ok(done) => {
            let done = done.into();
            say::politely(made_here(Role::Status), done.clone())
                .text_color(t.colors.muted)
                .child(done)
        }
        Err(why) => problem(why, t).font_weight(FontWeight::MEDIUM),
    }
}

/// What's wrong with what you're typing. Said when there's time, not over your keys.
#[track_caller]
pub fn not_yet(why: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let why = why.into();
    say::politely(made_here(Role::Status), why.clone())
        .text_color(t.colors.danger)
        .child(why)
}

/// What you're typing is too long, by as much as `how_much` says. Said once, as it begins:
/// the count is there for whoever goes to it, and isn't said again at each key.
#[track_caller]
pub fn too_long(how_much: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let how_much = how_much.into();
    let count = div()
        .id("too-long-by")
        .role(Role::Label)
        .aria_label(how_much.clone());
    say::politely(made_here(Role::Status), "Too long")
        .text_color(t.colors.danger)
        .child(say::quiet(count).child(how_much))
}

#[track_caller]
fn made_here(role: Role) -> Stateful<Div> {
    div()
        .id(ElementId::CodeLocation(*Location::caller()))
        .role(role)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gpui::{Context, IntoElement, Render, TestAppContext, Window};

    use super::*;
    use crate::a11y_tree;

    struct Page;

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let t = Theme::load(false);
            div()
                .child(problem("Can't reach the server.", &t))
                .child(outcome(Ok("Saved."), &t))
                .child(outcome(Err("Not saved."), &t))
                .child(not_yet("Too short.", &t))
                .child(too_long("5 characters too long", &t))
        }
    }

    #[gpui::test]
    fn a_screen_reader_says_each_of_them(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        let tree = a11y_tree::tree(cx);
        assert!(tree.has("Alert", "Can't reach the server."));
        assert!(tree.has("Status", "Saved."));
        assert!(tree.has("Alert", "Not saved."));
        assert!(tree.has("Status", "Too short."));
        let said = [
            ("Assertive", "Can't reach the server."),
            ("Polite", "Saved."),
            ("Assertive", "Not saved."),
            ("Polite", "Too short."),
            ("Polite", "Too long"),
        ];
        assert!(tree.has("Label", "5 characters too long"), "without a word");
        assert_eq!(tree.said().len(), said.len());
        assert!(
            said.iter().all(|s| tree.said().contains(s)),
            "{:?}",
            tree.said()
        );
    }

    /// The names an error goes by in the views: `.child(why.clone())` is one.
    const NAMES: [&str; 6] = ["e", "err", "error", "why", "msg", "problem"];
    /// How many lines after its colour an error's words are looked for.
    const NEAR: usize = 4;

    /// Whether `line` shows what is named as an error, alone.
    fn shows_an_error(line: &str) -> bool {
        NAMES.iter().any(|name| {
            line.contains(&format!(".child({name})"))
                || line.contains(&format!(".child({name}.clone())"))
        })
    }

    /// Errors in `source` made by hand, by line: an alert of their own, or words in the
    /// colour of errors that no role or name makes heard.
    fn by_hand(source: &str) -> Vec<usize> {
        let lines: Vec<&str> = source.lines().collect();
        (0..lines.len())
            .filter(|&i| {
                let alert = lines[i].contains("Role::Alert") && !lines[i].contains("AlertDialog");
                let near = &lines[i..lines.len().min(i + NEAR)];
                let red = lines[i].contains(".text_color(") && lines[i].contains(".danger");
                alert || (red && near.iter().any(|line| shows_an_error(line)))
            })
            .map(|i| i + 1)
            .collect()
    }

    fn look(dir: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("a source folder") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                look(&path, found);
            } else if path.extension().is_some_and(|e| e == "rs")
                && !path.ends_with("ui/problem.rs")
            {
                let source = std::fs::read_to_string(&path).expect("a source file");
                let lines = by_hand(&source).into_iter();
                found.extend(lines.map(|line| format!("{}:{line}", path.display())));
            }
        }
    }

    #[test]
    fn every_error_is_one_a_screen_reader_says() {
        let mut found = Vec::new();
        look(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(
            found.is_empty(),
            "make errors with `ui::problem`, or nobody hears them: {found:#?}"
        );
    }

    #[test]
    fn a_new_silent_error_is_found() {
        let silent = "div()\n.text_color(c.danger)\n.font_weight(MEDIUM)\n.child(why.clone())";
        assert_eq!(by_hand(silent), [2]);
        assert_eq!(by_hand(".role(gpui::Role::Alert)"), [1]);
        assert!(by_hand(".role(Role::AlertDialog)").is_empty());
        assert!(by_hand(".text_color(c.danger)\n.child(\"Delete\")").is_empty());
    }
}
