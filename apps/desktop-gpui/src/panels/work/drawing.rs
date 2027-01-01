//! An agent's job on its own page: the same work as in the chat, and under it what only the page has:
//! the steps that are still to come, and the files that changed.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AnimationExt as _, AnyElement, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cards;

use super::super::in_chat::{Place, WorkHere};
use super::super::rows::ListOn;
use super::{StepIs, Work};
use crate::at_work;
use crate::icons::{Icon, icon};
use crate::motion::SMALL;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::in_view::in_view;

/// How high a line is.
const ROW: f32 = 36.0;
/// The most that's unfolded as it grows; then it's as high as it is.
const GROWS: f32 = 420.0;

/// What's kept of the open job.
#[derive(Default)]
pub(in super::super) struct Kept {
    /// What's drawn of it.
    pub drawn: Option<Rc<RefCell<at_work::Work>>>,
    pub later_open: bool,
    pub files_open: bool,
}

/// A line that shows more, or less again.
struct Fold {
    id: &'static str,
    glyph: Icon,
    words: String,
    open: bool,
}

impl Shell {
    /// The job that `work` says, the page of a tab, whose files are the page's `n`th list.
    pub(in super::super) fn render_work(
        &mut self,
        on: ListOn<'_>,
        work: &Work,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let agent = on.panel.bot.clone();
        let job = (on.panel.job.as_ref()?.order, agent.id);
        let WorkHere {
            ball, work: drawn, ..
        } = self.render_work_here(job, &agent, Place::Page, cx)?;
        let name = div()
            .h(px(22.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(cards::name(&agent).to_owned());
        let promise = work.sentence.as_ref().filter(|_| !work.stands.is_over());
        let promise = promise.map(|words| {
            div()
                .id("job-sentence")
                .role(Role::Note)
                .aria_label(SharedString::from(words.clone()))
                .max_w(px(640.0))
                .text_color(t.colors.soft)
                .child(words.clone())
        });
        let later = self.render_later(work, cx);
        let files = self.render_files(on, work, window, cx);
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(name)
            .child(drawn)
            .children(promise)
            .children(later)
            .children(files);
        let page = div().flex().gap(Theme::space(3)).child(ball).child(words);
        let page = page.debug_selector(|| "job-work".into());
        Some(page.into_any_element())
    }

    /// The steps that weren't begun.
    fn render_later(&self, work: &Work, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let later = || work.steps.iter().filter(|step| step.is == StepIs::Open);
        let many = later().count();
        if many == 0 {
            return None;
        }
        let words = match (many, work.stands.is_over()) {
            (1, false) => "1 step to come".to_owned(),
            (_, false) => format!("{many} steps to come"),
            (1, true) => "1 step not begun".to_owned(),
            (_, true) => format!("{many} steps not begun"),
        };
        let open = self.panels.open.as_ref()?.work.later_open;
        let fold = Fold {
            id: "job-steps-later",
            glyph: Icon::Pending,
            words,
            open,
        };
        let line = self.render_job_fold(fold, cx, |kept| kept.later_open = !kept.later_open);
        let steps = later().map(|step| {
            let row = div()
                .id(SharedString::from(format!("job-{}", step.key)))
                .role(Role::ListItem)
                .aria_label(SharedString::from(format!("{}, to come", step.title)));
            let row = row.min_h(px(28.0)).pl(px(24.0));
            row.text_color(t.colors.muted).child(step.title.clone())
        });
        let list = open.then(|| {
            let list = div().id("job-later").role(Role::List);
            grows("job-later-open", list.children(steps))
        });
        let part = div().child(line).children(list);
        Some(in_view("job-later-seen", part).into_any_element())
    }

    /// The files that changed: how many, and behind that which and why.
    fn render_files(
        &mut self,
        on: ListOn<'_>,
        work: &Work,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let of_files = |words: &String| {
            let words = div().child(words.clone());
            words.text_size(px(t.size.small)).text_color(t.colors.muted)
        };
        let of_files = || work.of_files.iter().map(of_files);
        let Some(words) = work.files_said() else {
            return (!work.of_files.is_empty()).then(|| {
                let words = div()
                    .id("job-of-files")
                    .role(Role::Note)
                    .aria_label(SharedString::from(work.of_files.join(" ")));
                words.py(px(7.0)).children(of_files()).into_any_element()
            });
        };
        let open = self.panels.open.as_ref()?.work.files_open;
        let fold = Fold {
            id: "job-files",
            glyph: Icon::File,
            words,
            open,
        };
        let line = self.render_job_fold(fold, cx, |kept| kept.files_open = !kept.files_open);
        let list = open.then(|| {
            let list = div().child(self.render_rows(on, &work.files, window, cx));
            grows("job-files-open", list.children(of_files()))
        });
        let part = div().child(line).children(list);
        Some(in_view("job-files-seen", part).into_any_element())
    }

    fn render_job_fold(
        &self,
        fold: Fold,
        cx: &Context<Self>,
        turn: impl Fn(&mut Kept) + 'static,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let id = fold.id;
        let glyph = if fold.open { Icon::Fold } else { Icon::Unfold };
        div()
            .id(id)
            .debug_selector(move || id.into())
            .role(Role::Button)
            .aria_label(SharedString::from(fold.words.clone()))
            .aria_expanded(fold.open)
            .map(reachable)
            .min_h(px(ROW))
            .flex()
            .items_center()
            .gap(px(8.0))
            .ml(px(-8.0))
            .px(px(8.0))
            .rounded(px(t.radius.sm))
            .text_color(c.soft)
            .cursor_pointer()
            .hover(|s| s.bg(c.hover).text_color(c.text))
            .focus_visible(|s| s.bg(c.hover).text_color(c.text))
            .child(icon(fold.glyph, 16.0, c.muted))
            .child(fold.words)
            .child(icon(glyph, 14.0, c.muted))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(open) = &mut this.panels.open {
                    turn(&mut open.work);
                }
                cx.notify();
            }))
    }
}

/// `list` grows out of the line that was pressed.
fn grows(id: &'static str, list: impl gpui::IntoElement + gpui::Styled + 'static) -> AnyElement {
    let list = list.with_spring(id, SMALL.once(), |list, at| {
        let there = at.0.clamp(0.0, 1.0);
        list.opacity(there).when(there < 1.0, |d| {
            d.max_h(px(GROWS * there)).overflow_hidden()
        })
    });
    list.into_any_element()
}
