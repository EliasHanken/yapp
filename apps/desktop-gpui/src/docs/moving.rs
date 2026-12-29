//! Move… on a doc opens a list of the places it can go, filtered as you type: the top of its
//! workspace, and every folder and page you may change that has room for it.

use std::collections::HashSet;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_domain::{DocId, DocKind, MAX_DOC_DEPTH};
use yapp_protocol::docs::DocSummaryDto;

use super::page::DocsPage;
use super::tree;
use crate::form;
use crate::icons::{Icon, icon};
use crate::search::{SelectNext, SelectPrev};
use crate::shell::{ModalKind, Shell, input_colors};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::row::Row;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;

pub(crate) const KEY_CONTEXT: &str = "MoveDoc";

/// Somewhere a doc can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// `None` is the top of the workspace.
    pub(super) into: Option<DocId>,
    pub(super) name: String,
    /// What it stands in itself: "Raids › Bosses".
    under: String,
    kind: DocKind,
    /// The workspace, if this is its top and everyone there writes at it.
    everyones: Option<String>,
}

/// Where `doc` can go among `docs`, its workspace's, called `workspace`. `may_change` says
/// whether you may put something into a doc, or at the top. Where it is already isn't among
/// them.
pub(super) fn targets(
    docs: &[DocSummaryDto],
    doc: &DocSummaryDto,
    (workspace, is_everyones): (&str, bool),
    may_change: impl Fn(Option<&DocSummaryDto>) -> bool,
) -> Vec<Target> {
    let all = tree::lines(docs, &docs.iter().map(|d| d.id).collect());
    let level_of = |id: DocId| all.iter().find(|l| l.doc.id == id).map_or(1, |l| l.level);
    let inside = tree::inside(docs, doc.id);
    let deepest = inside.iter().map(|d| level_of(d.id)).max();
    let here = level_of(doc.id);
    let high = deepest.unwrap_or(here).saturating_sub(here) + 1;
    let top = Target {
        into: None,
        name: format!("The top of {workspace}"),
        under: String::new(),
        kind: DocKind::Folder,
        everyones: is_everyones.then(|| workspace.to_owned()),
    };
    let is_there = |into: Option<DocId>| doc.parent == into;
    let fits = |level: usize| level + high <= MAX_DOC_DEPTH;
    let into = all.iter().filter(|line| {
        let to = line.doc;
        let itself = to.id == doc.id || inside.iter().any(|d| d.id == to.id);
        !itself && !is_there(Some(to.id)) && fits(line.level) && may_change(Some(to))
    });
    let into = into.map(|line| {
        let over = tree::way_to(docs, line.doc.id);
        let over: Vec<&str> = over.iter().map(|d| d.title.as_str()).collect();
        Target {
            into: Some(line.doc.id),
            name: line.doc.title.clone(),
            under: over.join(" › "),
            kind: line.doc.kind,
            everyones: None,
        }
    });
    let top = (!is_there(None) && may_change(None)).then_some(top);
    top.into_iter().chain(into).collect()
}

/// Nobody who doesn't see `doc` where it is would in `to` (`None`: the top), and nobody loses what
/// somebody else made. That's how far those go who don't manage the workspace. Whom a closed place
/// is for isn't told here, so one for just the same people isn't known as such.
pub(super) fn opens_and_hides_nothing(
    docs: &[DocSummaryDto],
    doc: &DocSummaryDto,
    to: Option<&DocSummaryDto>,
) -> bool {
    let closed = |way: Vec<&DocSummaryDto>| -> HashSet<DocId> {
        let closed = way.into_iter().filter(|d| d.closed);
        closed.map(|d| d.id).collect()
    };
    let from = closed(tree::way_to(docs, doc.id));
    let into = to.map(|to| tree::way_to(docs, to.id).into_iter().chain([to]));
    let into = closed(into.into_iter().flatten().collect());
    let going = std::iter::once(doc).chain(tree::inside(docs, doc.id));
    let mut theirs = going.map(|d| d.may_delete == Some(true));
    from.is_subset(&into) && (into.is_subset(&from) || theirs.all(|is| is))
}

/// Those of `targets` with every word of `query` in their name or place, case ignored.
fn matching(targets: &[Target], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let has = |target: &Target| {
        let all = format!("{} {}", target.under, target.name).to_lowercase();
        words.iter().all(|word| all.contains(word.as_str()))
    };
    let found = targets.iter().enumerate().filter(|(_, t)| has(t));
    found.map(|(ix, _)| ix).collect()
}

enum MoveEvent {
    To(Target),
    Dismiss,
}

impl EventEmitter<MoveEvent> for MovePicker {}

struct MovePicker {
    theme: Theme,
    /// What's moved.
    title: String,
    targets: Vec<Target>,
    input: Entity<TextInput>,
    shown: Vec<usize>,
    selected: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl MovePicker {
    fn new(title: String, targets: Vec<Target>, theme: Theme, cx: &mut Context<Self>) -> Self {
        let colors = input_colors(&theme);
        let input = cx.new(|cx| TextInput::new("Find a folder or page", colors, cx));
        let subs = vec![
            cx.subscribe(&input, |this, _, _: &Changed, cx| {
                this.shown = matching(&this.targets, this.input.read(cx).text());
                this.select(0, cx);
            }),
            cx.subscribe(&input, |this, _, _: &Submit, cx| {
                this.choose(this.selected, cx)
            }),
            cx.subscribe(&input, |_, _, _: &Cancel, cx| cx.emit(MoveEvent::Dismiss)),
        ];
        MovePicker {
            theme,
            title,
            shown: (0..targets.len()).collect(),
            targets,
            input,
            selected: 0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix;
        self.scroll.scroll_to_item(ix);
        cx.notify();
    }

    fn step(&mut self, by: usize, cx: &mut Context<Self>) {
        if !self.shown.is_empty() {
            self.select((self.selected + by) % self.shown.len(), cx);
        }
    }

    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(target) = self.shown.get(ix).and_then(|&i| self.targets.get(i)) {
            cx.emit(MoveEvent::To(target.clone()));
        }
    }
}

impl Focusable for MovePicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for MovePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, c) = (self.theme, self.theme.colors);
        let title = SharedString::from(format!("Move {} to", self.title));
        let quiet = |words: SharedString| {
            div()
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(words)
        };
        let rows = self.shown.iter().enumerate().map(|(ix, &i)| {
            let target = &self.targets[i];
            let says = match target.under.is_empty() {
                true => target.name.clone(),
                false => format!("{}, in {}", target.name, target.under),
            };
            let glyph = match target.kind {
                DocKind::Folder => Icon::Folder,
                DocKind::Page | DocKind::Unknown => Icon::File,
            };
            Row::new(("move-doc-to", ix), target.name.clone())
                .lead(icon(glyph, t.layout.icon, c.muted).flex_none())
                .end(
                    quiet(target.under.clone().into())
                        .max_w(px(180.0))
                        .truncate(),
                )
                .selected(ix == self.selected)
                .build(&t)
                // The field keeps the focus; ↑ and ↓ move the choice.
                .tab_stop(false)
                .role(Role::ListItem)
                .aria_selected(ix == self.selected)
                .aria_label(SharedString::from(says))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(ix, cx)))
        });
        let nowhere = match (self.targets.is_empty(), self.shown.is_empty()) {
            (true, _) => Some("There’s nowhere else it can go."),
            (_, true) => Some("No folder or page matches."),
            _ => None,
        };
        let chosen = self.shown.get(self.selected).map(|&i| &self.targets[i]);
        let there = match chosen.and_then(|target| target.everyones.as_ref()) {
            Some(workspace) => format!("Everyone in {workspace} sees it there and can change it"),
            None => "Whoever sees the new place sees it there, and whoever changes that can \
                     change it"
                .to_owned(),
        };
        let says =
            format!("What’s inside goes along. {there}, unless its own access says otherwise.");
        let says = SharedString::from(says);
        let line = || div().px(Theme::space(4)).flex_none();
        form::trap_focus(div().id("move-doc"), &self.focus)
            .key_context(format!("{} {KEY_CONTEXT}", form::KEY_CONTEXT).as_str())
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| {
                this.step(this.shown.len().saturating_sub(1), cx)
            }))
            .role(Role::Dialog)
            .aria_label(title.clone())
            .aria_description(says.clone())
            .w(px(440.0))
            .max_h(px(440.0))
            .flex()
            .flex_col()
            .bg(c.panel)
            .border_1()
            .border_color(c.line)
            .rounded(px(t.radius.md))
            .shadow_lg()
            .overflow_hidden()
            .child(line().pt(Theme::space(3)).child(section_label(title, &t)))
            .child(
                line()
                    .py(Theme::space(2))
                    .border_b_1()
                    .border_color(c.line)
                    .text_size(px(t.size.body))
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .id("move-doc-targets")
                    .role(Role::List)
                    .aria_label("Where it can go")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .p(Theme::space(2))
                    .children(rows)
                    .when_some(nowhere, |d, why| {
                        d.child(quiet(why.into()).px(Theme::space(3)).py(Theme::space(2)))
                    })
                    .scrolls_with(&self.scroll, &t),
            )
            .child(
                line()
                    .py(Theme::space(2))
                    .border_t_1()
                    .border_color(c.line)
                    .child(quiet(says)),
            )
    }
}

impl Shell {
    /// Ask where `doc` goes, for `page`, which moves it.
    pub(super) fn move_doc(
        &mut self,
        doc: DocSummaryDto,
        targets: Vec<Target>,
        page: WeakEntity<DocsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (theme, title) = (self.theme, doc.title.clone());
        let picker = cx.new(|cx| MovePicker::new(title, targets, theme, cx));
        let sub = cx.subscribe_in(&picker, window, move |this, _, event, window, cx| {
            this.close_modal(window, cx);
            if let MoveEvent::To(target) = event {
                let _ = page.update(cx, |p, cx| p.move_to(&doc, target, cx));
            }
            cx.notify();
        });
        self.open_modal(ModalKind::MoveDoc, picker, sub, window, cx);
    }
}

/// The list of places, of made-up ones.
#[cfg(test)]
pub(crate) fn pretend_moving(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let doc = tree::tests::doc(1, None);
    let targets = ["Raids", "Rules"].map(|name| Target {
        into: Some(DocId::new()),
        name: name.into(),
        under: "Gamers".into(),
        kind: DocKind::Folder,
        everyones: None,
    });
    s.move_doc(doc, targets.to_vec(), WeakEntity::new_invalid(), window, cx);
}

#[cfg(test)]
mod tests {
    use super::super::tree::tests::{doc, id};
    use super::*;

    fn named(targets: &[Target]) -> Vec<&str> {
        targets.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn a_closed_place_is_left_by_nobody_and_entered_with_ones_own() {
        // 1 is closed and holds 2; 3 in it is closed as well. 4 holds 5; 6 is closed.
        let mut docs = [
            doc(1, None),
            doc(2, Some(1)),
            doc(3, Some(1)),
            doc(4, None),
            doc(5, Some(4)),
            doc(6, None),
        ];
        for ix in [0, 2, 5] {
            docs[ix].closed = true;
        }
        for ix in [1, 3] {
            docs[ix].may_delete = Some(true);
        }
        let may = |docs: &[DocSummaryDto], ix: usize, to: Option<u128>| {
            let to = to.map(|to| docs.iter().find(|d| d.id == id(to)).unwrap());
            opens_and_hides_nothing(docs, &docs[ix], to)
        };
        // Out of it nothing goes, also what's one's own; further in, what's one's own.
        assert!(!may(&docs, 1, None) && !may(&docs, 1, Some(4)) && !may(&docs, 1, Some(6)));
        assert!(may(&docs, 1, Some(1)) && may(&docs, 1, Some(3)));
        assert!(!may(&docs, 2, None), "its own setting isn't all there is");
        // With somebody else's in it, it isn't one's own.
        assert!(!may(&docs, 3, Some(1)) && !may(&docs, 4, Some(1)));
        assert!(may(&docs, 4, None) && may(&docs, 5, Some(4)));
        docs[4].may_delete = Some(true);
        assert!(may(&docs, 3, Some(1)));
    }

    #[test]
    fn a_doc_goes_anywhere_but_into_itself_where_it_is_or_too_deep() {
        // 1 holds 2, which holds 3; 4 to 8 stand in each other.
        let docs = [
            doc(1, None),
            doc(2, Some(1)),
            doc(3, Some(2)),
            doc(4, None),
            doc(5, Some(4)),
            doc(6, Some(5)),
            doc(7, Some(6)),
            doc(8, Some(7)),
        ];
        let anywhere = |_: Option<&DocSummaryDto>| true;
        // 2 and what's in it are two high: under 7, at four deep, it just fits.
        let for_2 = targets(&docs, &docs[1], ("Home", true), anywhere);
        assert_eq!(named(&for_2), ["The top of Home", "4", "5", "6", "7"]);
        let for_1 = targets(&docs, &docs[0], ("Home", true), anywhere);
        assert_eq!(named(&for_1), ["4", "5", "6"], "it's at the top");
        let mine = |to: Option<&DocSummaryDto>| to.is_some_and(|d| d.id == id(5));
        let mine = targets(&docs, &docs[1], ("Home", true), mine);
        assert_eq!((named(&mine), &mine[0].under[..]), (vec!["5"], "4"));
        let found = targets(&docs, &docs[1], ("Home", true), anywhere);
        let found = matching(&found, "4 6")
            .into_iter()
            .map(|i| &found[i].name[..]);
        assert_eq!(
            found.collect::<Vec<_>>(),
            ["6", "7"],
            "by what it's in, too"
        );
    }
}
