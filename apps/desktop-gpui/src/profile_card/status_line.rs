//! Your status on your own card: what it says, or a place to say it. Pressed, it becomes a
//! field with an icon, when it goes, and Set. An end written in the words is taken as one,
//! and said back before it's set. Enter sets it; Escape puts the icons away, then the field,
//! and only then closes the card. The server has it before the field gives way; if it
//! didn't take, the field stays and says why.

#[cfg(test)]
mod tests;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FocusHandle, Focusable as _,
    FontWeight, HighlightStyle, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledText,
    Subscription, Task, Toggled, Window, div, prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use tokio::task::JoinHandle;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::StatusText;
use yapp_protocol::profile::StatusTextDto;

use super::Sentence;
use crate::errors;
use crate::icons::{Icon, icon};
use crate::shell::input_colors;
use crate::status_sentence::{
    self, ICONS, Picked, Plan, Reading, StatusEnd, icon_name, split_icon, with_icon,
};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button};
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::problem::problem;
use crate::ui::tooltip::Tooltip;

/// What the field asks, and the line while you have no status.
const ASKS: &str = "What are you up to?";
/// The counter shows once this much is written: until then there's room enough.
const COUNTED_FROM: usize = 60;
/// How tall the line and the field are, at least.
const HEIGHT: f32 = 36.0;
/// An icon's button, and the icon in it.
const ICON_BUTTON: f32 = 28.0;
const ICON: f32 = 16.0;
/// How many icons stand in a row.
const IN_A_ROW: usize = 7;

pub struct StatusLine {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    input: Entity<TextInput>,
    /// While you're writing one.
    draft: Option<Draft>,
    busy: bool,
    /// Why the last change didn't take.
    problem: Option<String>,
    /// The line itself, which has the keys again after the field.
    line: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

/// A status being written; its words are in the field.
struct Draft {
    icon: Option<String>,
    picked: Picked,
    choosing_icon: bool,
    /// The one you had when you began.
    saved: Option<StatusTextDto>,
}

impl StatusLine {
    pub fn new(
        rt: tokio::runtime::Handle,
        client: ClientHandle,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(ASKS, input_colors(&theme), cx);
            input.set_label("What you're up to", cx);
            input
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, _: &Submit, window, cx| {
                this.set(window, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Cancel, window, cx| {
                this.step_back(window, cx);
            }),
            cx.subscribe(&input, |this, _, _: &Changed, cx| this.typed(cx)),
        ];
        StatusLine {
            theme,
            rt,
            client,
            input,
            draft: None,
            busy: false,
            problem: None,
            line: cx.focus_handle().tab_stop(true),
            _subs: subs,
            _task: None,
        }
    }

    /// Whether there's anything to show: the server has statuses in words, or something
    /// didn't take.
    pub fn shows(&self) -> bool {
        self.client.server_has_profile_extras() || self.problem.is_some()
    }

    /// Begin writing, from the status you have, with the keys in the field.
    pub fn write(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.client.server_has_profile_extras() {
            return;
        }
        if self.draft.is_none() {
            let saved = self.saved();
            let text = saved.as_ref().map(|s| s.text.clone()).unwrap_or_default();
            let (icon, words) = split_icon(&text);
            self.input
                .update(cx, |i, cx| i.set_text(words.to_owned(), cx));
            self.draft = Some(Draft {
                icon: icon.map(str::to_owned),
                picked: Picked::default(),
                choosing_icon: false,
                saved,
            });
            self.problem = None;
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Put away the topmost thing that's open here, the icons or the field; whether there
    /// was one.
    pub fn step_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(draft) = &mut self.draft else {
            return false;
        };
        if draft.choosing_icon {
            draft.choosing_icon = false;
            window.focus(&self.input.focus_handle(cx), cx);
        } else {
            self.leave(window, cx);
        }
        cx.notify();
        true
    }

    /// The field gives way to the line, which takes the keys.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        self.problem = None;
        window.focus(&self.line, cx);
        cx.notify();
    }

    fn saved(&self) -> Option<StatusTextDto> {
        self.client.status_text_of(self.client.user_id())
    }

    /// The whole text as written: the icon, then the words.
    fn written(&self, draft: &Draft, cx: &App) -> String {
        with_icon(draft.icon.as_deref(), self.input.read(cx).text())
    }

    /// The end the words say.
    fn heard(&self, draft: &Draft, cx: &App) -> Option<Reading> {
        let now = OffsetDateTime::now_utc();
        status_sentence::heard(&self.written(draft, cx), draft.saved.as_ref(), now)
    }

    /// What Set would do at `now`.
    fn plan(&self, draft: &Draft, cx: &App, now: OffsetDateTime) -> Plan {
        let (written, saved) = (self.written(draft, cx), draft.saved.as_ref());
        status_sentence::plan(&written, draft.picked.end(), saved, now)
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let heard = (self.draft.as_ref()).and_then(|draft| self.heard(draft, cx));
        if let Some(draft) = &mut self.draft {
            draft.picked.typed(heard.map(|reading| reading.goes));
        }
        self.problem = None;
        cx.notify();
    }

    fn pick_end(&mut self, end: StatusEnd, cx: &mut Context<Self>) {
        let heard = (self.draft.as_ref()).and_then(|draft| self.heard(draft, cx));
        let Some(draft) = &mut self.draft else {
            return;
        };
        draft.picked.pick(end);
        // This end, not the one in the words. With no end they're only words, and stay.
        if let Some(reading) = heard.filter(|_| end != StatusEnd::Never) {
            let (icon, words) = split_icon(&reading.text);
            draft.icon = icon.map(str::to_owned);
            self.input
                .update(cx, |i, cx| i.set_text(words.to_owned(), cx));
        }
        cx.notify();
    }

    fn pick_icon(&mut self, icon: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            draft.icon = icon.map(str::to_owned);
            draft.choosing_icon = false;
            window.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Set what's written; nothing written clears the status you have.
    fn set(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref().filter(|_| !self.busy) else {
            return;
        };
        let Plan { text, clear_at, .. } = self.plan(draft, cx, OffsetDateTime::now_utc());
        let same = match &draft.saved {
            Some(saved) => saved.text == text && saved.clear_at == clear_at,
            None => text.is_empty(),
        };
        if same {
            return self.leave(window, cx);
        }
        if text.is_empty() {
            return self.clear(window, cx);
        }
        if let Err(why) = StatusText::parse(&text) {
            self.problem = Some(errors::sentence(&why.to_string()));
            return cx.notify();
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.set_status_text(&text, clear_at).await.map(|_| ()) });
        self.run(job, "Couldn't set your status", window, cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let client = self.client.clone();
        let job = self
            .rt
            .spawn(async move { client.clear_status_text().await.map(|_| ()) });
        self.run(job, "Couldn't clear your status", window, cx);
    }

    /// Wait for `job`, then show the line again; or say why it `failed`.
    fn run(
        &mut self,
        job: JoinHandle<Result<(), ClientError>>,
        failed: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.problem = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let went = outcome(job, failed).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match went {
                    Ok(()) => this.leave(window, cx),
                    Err(why) => this.problem = Some(why),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Say here why `job`, another change made on the card, `failed`, if it does.
    pub fn watch(
        &mut self,
        job: JoinHandle<Result<(), ClientError>>,
        failed: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.problem = None;
        cx.spawn(async move |this, cx| {
            if let Err(why) = outcome(job, failed).await {
                let _ = this.update(cx, |this, cx| {
                    this.problem = Some(why);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Your status, or the question; pressing it begins writing.
    fn render_line(&self, cx: &mut Context<Self>) -> Div {
        let (t, now) = (self.theme, OffsetDateTime::now_utc());
        let c = t.colors;
        let line = div()
            .id("status-line")
            .debug_selector(|| "status-line".to_owned())
            .role(Role::Button)
            .map(reachable)
            .track_focus(&self.line)
            .flex_1()
            .min_w_0()
            .min_h(px(HEIGHT))
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_dashed()
            .border_color(c.muted.opacity(0.55))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(|this, _, window, cx| this.write(window, cx)));
        let row = div().flex().items_center().gap(px(4.0));
        let Some(StatusTextDto { text, clear_at }) = self.saved() else {
            return row.child(
                line.aria_label(ASKS)
                    .text_color(c.muted)
                    .child(icon(Icon::React, t.layout.icon, c.muted))
                    .child(ASKS),
            );
        };
        let whole = Sentence::new(text, clear_at, false, now);
        let said = format!("{}. Change your status", whole.line());
        let (icon, words) = split_icon(&whole.text);
        let shown = format!("{words}{}", whole.end.as_deref().unwrap_or_default());
        let quiet = HighlightStyle {
            color: Some(c.muted),
            ..HighlightStyle::default()
        };
        let end = whole
            .end
            .is_some()
            .then_some((words.len()..shown.len(), quiet));
        row.child(
            line.items_start()
                .aria_label(SharedString::from(said))
                .children(icon.map(|icon| {
                    div()
                        .flex_none()
                        .text_size(px(ICON - 1.0))
                        .child(icon.to_owned())
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(StyledText::new(shown).with_highlights(end)),
                ),
        )
        .child(
            icon_button("status-clear", Icon::Close, "Clear your status", &t)
                .debug_selector(|| "status-clear".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
        )
    }

    fn render_draft(&self, draft: &Draft, window: &Window, cx: &mut Context<Self>) -> Div {
        let (t, now) = (self.theme, OffsetDateTime::now_utc());
        let plan = self.plan(draft, cx, now);
        let marked = plan.marked(draft.picked.end(), now);
        let too_long = status_sentence::too_long(&plan.text);
        let counted = plan.text.chars().count() > COUNTED_FROM;
        let counter = counted
            .then(|| status_sentence::counter_label("status-counter", &plan.text, &t).flex_none());
        let set: SharedString = if self.busy { "Saving…" } else { "Set" }.into();
        let finish = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                status_sentence::end_note("status-goes", &plan, now, &t)
                    .flex_1()
                    .min_w_0(),
            )
            .children(counter)
            .child(
                ghost_button("status-cancel", "Cancel", &t)
                    .debug_selector(|| "status-cancel".to_owned())
                    .map(|b| small(b, &t))
                    .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
            )
            .child(
                primary_button("status-set", set, !self.busy && !too_long, &t)
                    .debug_selector(|| "status-set".to_owned())
                    .map(|b| small(b, &t))
                    .on_click(cx.listener(|this, _, window, cx| this.set(window, cx))),
            );
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(3))
            .child(self.render_field(draft, window, cx))
            .children(draft.choosing_icon.then(|| self.render_icons(draft, cx)))
            .child(status_sentence::ends(
                "status-end",
                &marked,
                &t,
                cx,
                Self::pick_end,
            ))
            .child(finish)
    }

    /// The icon, which opens the choice of them, and the words.
    fn render_field(&self, draft: &Draft, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let c = t.colors;
        let writing = self.input.focus_handle(cx).is_focused(window);
        let (shown, said) = match draft.icon.as_deref() {
            Some(icon) => (
                icon.to_owned().into_any_element(),
                format!("Choose an icon, now {}", icon_name(icon)),
            ),
            None => (
                icon(Icon::React, t.layout.icon, c.muted).into_any_element(),
                "Choose an icon".to_owned(),
            ),
        };
        let choose = icon_choice("status-icon", shown, said, draft.choosing_icon, &t)
            .aria_expanded(draft.choosing_icon)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(draft) = &mut this.draft {
                    draft.choosing_icon = !draft.choosing_icon;
                    cx.notify();
                }
            }));
        div()
            .debug_selector(|| "status-field".to_owned())
            .flex()
            .items_center()
            .gap(px(4.0))
            .p(px(3.0))
            .pr(px(8.0))
            .min_h(px(HEIGHT))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(if writing { c.focus_ring } else { c.line })
            .bg(c.bg)
            .child(choose.w(px(ICON_BUTTON)).flex_none())
            .child(div().flex_1().min_w_0().child(self.input.clone()))
    }

    /// The icons to choose from, then none.
    fn render_icons(&self, draft: &Draft, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let offered: Vec<Option<&'static str>> =
            ICONS.into_iter().map(Some).chain([None]).collect();
        let rows = offered.chunks(IN_A_ROW).enumerate().map(|(row, icons)| {
            let icons = icons.iter().enumerate().map(|(n, &choice)| {
                let (shown, said) = match choice {
                    Some(icon) => (icon.into_any_element(), icon_name(icon)),
                    None => (
                        icon(Icon::Close, 13.0, c.muted).into_any_element(),
                        "No icon",
                    ),
                };
                let id = format!("status-icon-{}", row * IN_A_ROW + n);
                let chosen = draft.icon.as_deref() == choice;
                icon_choice(id, shown, said.to_owned(), chosen, &t)
                    .aria_toggled(if chosen {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.pick_icon(choice, window, cx)),
                    )
                    .flex_1()
            });
            div()
                .flex()
                .gap(px(2.0))
                .children(icons.collect::<Vec<_>>())
        });
        let rows: Vec<_> = rows.collect();
        div()
            .id("status-icons")
            .role(Role::Group)
            .aria_label("Icon")
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(4.0))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.sidebar)
            .children(rows)
    }
}

/// Whether `job` did what was asked, or why it `failed`, in words.
async fn outcome(
    job: JoinHandle<Result<(), ClientError>>,
    failed: &'static str,
) -> Result<(), String> {
    match job.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(format!(
            "{failed}: {}",
            errors::user_message(&e, "the server")
        )),
        Err(e) => Err(format!("{failed}: {e}")),
    }
}

/// A button as small as those in the card's last row.
fn small(button: Stateful<Div>, t: &Theme) -> Stateful<Div> {
    button
        .flex_none()
        .px(px(10.0))
        .py(px(4.0))
        .text_size(px(t.size.small))
}

/// A button showing an icon, named `said`.
fn icon_choice(
    id: impl Into<SharedString>,
    shown: AnyElement,
    said: String,
    on: bool,
    t: &Theme,
) -> Stateful<Div> {
    let (c, id) = (t.colors, id.into());
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .role(Role::Button)
        .aria_label(SharedString::from(said.clone()))
        .map(reachable)
        .tooltip(Tooltip::builder(said, *t))
        .h(px(ICON_BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(t.radius.sm))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(ICON))
        .when(on, |d| d.bg(c.hover))
        .cursor_pointer()
        .hover(|s| s.bg(c.hover))
        .focus_visible(|s| s.border_color(c.focus_ring))
        .child(shown)
}

impl Render for StatusLine {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let offered = self.client.server_has_profile_extras();
        let shown = match &self.draft {
            Some(draft) => self.render_draft(draft, window, cx),
            None => self.render_line(cx),
        };
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(2))
            .children(offered.then_some(shown))
            .children(self.problem.clone().map(|why| {
                problem(why, &t)
                    .whitespace_normal()
                    .text_size(px(t.size.small))
                    .font_weight(FontWeight::MEDIUM)
            }))
    }
}
