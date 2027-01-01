//! Move… on a doc opens a list of the places it can go, filtered as you type: the top of its
//! workspace, and every folder and page you may change that has room for it. Which those are, also
//! for a doc that's dragged, is in [`places`].

mod places;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window,
    div, prelude::FluentBuilder as _, px,
};
use yapp_domain::DocKind;
use yapp_protocol::docs::DocSummaryDto;

use super::page::DocsPage;
use crate::confirm::{Confirmation, asks};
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

use self::places::Seen;
pub(crate) use self::places::Target;
pub(super) use self::places::{Cant, Going, closed_over, opens_and_hides_nothing, targets};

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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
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
        let says = chosen.map_or_else(|| Seen::default().in_words(), Target::who_sees_it);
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

    /// `doc` was let go on `to`, where others see it than now: ask first, with what the list of
    /// places says of it.
    pub(super) fn ask_to_move_doc(
        &mut self,
        doc: DocSummaryDto,
        to: Target,
        page: WeakEntity<DocsPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = asks::move_doc(&doc.title, &to.in_words(), to.who_sees_it());
        let sure = Confirmation::new(ask, cx, move |_, _, cx| {
            let _ = page.update(cx, |p, cx| p.move_to(&doc, &to, cx));
        });
        self.ask(sure, window, cx);
    }
}

/// The list of places, of made-up ones.
#[cfg(test)]
pub(crate) fn pretend_moving(s: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let doc = super::tree::tests::doc(1, None);
    let targets = ["Raids", "Rules"].map(|name| Target::pretend(name, "Gamers"));
    s.move_doc(doc, targets.to_vec(), WeakEntity::new_invalid(), window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_by_its_name_and_by_what_its_in() {
        let places = [("5", "4"), ("6", "4 › 5"), ("7", "4 › 5 › 6"), ("8", "")];
        let places = places.map(|(name, under)| Target::pretend(name, under));
        assert_eq!(matching(&places, "4 6"), [1, 2]);
        assert_eq!(matching(&places, ""), [0, 1, 2, 3]);
    }
}
