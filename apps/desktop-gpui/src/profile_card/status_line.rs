//! Your status on your own card: what it says, or a place to say it. Pressed, it becomes a
//! field with an icon, when it goes, and Set. An end written in the words is taken as one,
//! and said back before it's set. Enter sets it; Escape puts the icons away, then the field,
//! and only then closes the card. The server has it before the field gives way; if it
//! didn't take, the field stays and says why, or the shell does once the card is closed
//! ([`StatusFailed`]).
//!
//! It outlives the card: closed with a press outside while you were writing, your words are
//! there when you open it again.

#[cfg(test)]
mod tests;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle,
    Focusable as _, FontWeight, HighlightStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use time::OffsetDateTime;
use tokio::task::JoinHandle;
use yapp_client_core::{ClientError, ClientHandle};
use yapp_domain::StatusText;
use yapp_protocol::profile::StatusTextDto;

use crate::errors;
use crate::icons::{Icon, icon};
use crate::shell::input_colors;
use crate::status_sentence::{
    self, EndTimer, Ending, ICONS, Plan, Sentence, StatusEnd, icon_name, split_icon, with_icon,
};
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button::{ghost_button, primary_button};
use crate::ui::focus::reachable;
use crate::ui::grid::{Grid, GridKey, Went};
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

/// A change to your status didn't take: for the shell, which knows whether the card is
/// still open to [say](StatusLine::say) it.
pub struct StatusFailed {
    /// What didn't happen, before the reason.
    pub what: &'static str,
    pub why: ClientError,
}

impl EventEmitter<StatusFailed> for StatusLine {}

pub struct StatusLine {
    theme: Theme,
    rt: tokio::runtime::Handle,
    client: ClientHandle,
    input: Entity<TextInput>,
    /// While you're writing one.
    draft: Option<Draft>,
    /// The icons to choose from.
    icons: Grid,
    busy: bool,
    /// Why the last change didn't take.
    problem: Option<String>,
    /// The line itself, which has the keys again after the field.
    line: FocusHandle,
    /// All of it, to tell whether the keys are in here.
    within: FocusHandle,
    /// Redraws what's said of the end when that changes.
    end_changes: EndTimer,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

/// A status being written; its words are in the field.
struct Draft {
    icon: Option<String>,
    ending: Ending,
    choosing_icon: bool,
    /// The one you had when you began.
    saved: Option<StatusTextDto>,
}

/// What was sent: the text as written and when it goes.
type Sent = (String, Ending);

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
        let mut icons = Grid::new(ScrollHandle::new(), cx);
        icons.holds(offered_icons().count());
        StatusLine {
            theme,
            rt,
            client,
            input,
            draft: None,
            icons,
            busy: false,
            problem: None,
            line: cx.focus_handle().tab_stop(true),
            within: cx.focus_handle(),
            end_changes: EndTimer::default(),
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
            self.begin(cx);
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// The field with the status you have in it.
    fn begin(&mut self, cx: &mut Context<Self>) {
        let saved = self.saved();
        let text = saved.as_ref().map(|s| s.text.clone()).unwrap_or_default();
        let (icon, words) = split_icon(&text);
        self.input
            .update(cx, |i, cx| i.set_text(words.to_owned(), cx));
        self.draft = Some(Draft {
            icon: icon.map(str::to_owned),
            ending: Ending::default(),
            choosing_icon: false,
            saved,
        });
        self.problem = None;
    }

    /// Your card opens again: what you'd written and not set is still there. A field you
    /// wrote nothing in isn't, nor what was said before.
    pub fn shown_again(&mut self, cx: &mut Context<Self>) {
        let untouched = (self.draft.as_ref()).is_some_and(|draft| self.is_untouched(draft, cx));
        self.draft = self.draft.take().filter(|_| !untouched);
        if let Some(draft) = &mut self.draft {
            draft.choosing_icon = false;
        }
        self.problem = None;
        cx.notify();
    }

    /// Draw in `theme` from now on.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        self.input
            .update(cx, |i, cx| i.set_colors(input_colors(&theme), cx));
        cx.notify();
    }

    /// Say that a change made on the card didn't take: `what`, and `why`.
    pub fn say(&mut self, what: &str, why: &ClientError, cx: &mut Context<Self>) {
        let why = errors::user_message(why, "the server");
        self.problem = Some(format!("{what}: {why}"));
        cx.notify();
    }

    /// Something else was asked for: what didn't take before is no longer news.
    pub fn drop_problem(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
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

    /// Whether nothing was written or picked since it was begun.
    fn is_untouched(&self, draft: &Draft, cx: &App) -> bool {
        let had = draft.saved.as_ref().map_or("", |saved| saved.text.as_str());
        self.written(draft, cx) == had && draft.ending.is_kept()
    }

    /// What Set would do.
    fn plan(&self, draft: &Draft, cx: &App) -> Plan {
        let (written, saved) = (self.written(draft, cx), draft.saved.as_ref());
        status_sentence::plan(&written, &draft.ending, saved)
    }

    /// Look for an end in what's written now.
    fn follow_words(&mut self, cx: &App) {
        let written = self.draft.as_ref().map(|draft| self.written(draft, cx));
        if let Some((draft, written)) = self.draft.as_mut().zip(written) {
            let now = OffsetDateTime::now_utc();
            draft.ending.follow(&written, draft.saved.as_ref(), now);
        }
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        self.follow_words(cx);
        self.problem = None;
        cx.notify();
    }

    fn pick_end(&mut self, end: StatusEnd, cx: &mut Context<Self>) {
        let written = self.draft.as_ref().map(|draft| self.written(draft, cx));
        let Some((draft, written)) = self.draft.as_mut().zip(written) else {
            return;
        };
        let (saved, now) = (draft.saved.as_ref(), OffsetDateTime::now_utc());
        if let Some(instead) = draft.ending.pick(end, &written, saved, now) {
            let (icon, words) = split_icon(&instead);
            draft.icon = icon.map(str::to_owned);
            self.input
                .update(cx, |i, cx| i.set_text(words.to_owned(), cx));
        }
        self.problem = None;
        cx.notify();
    }

    fn pick_icon(&mut self, icon: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            draft.icon = icon.map(str::to_owned);
            draft.choosing_icon = false;
            // "🍜 until 17:00" says an end; "until 17:00" alone doesn't.
            self.follow_words(cx);
            window.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }

    /// Show the icons, on the one you have, or put them away. Opened by keyboard they take
    /// the keys; a press leaves those in the field.
    fn toggle_icons(&mut self, by_keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else {
            return;
        };
        draft.choosing_icon = !draft.choosing_icon;
        if draft.choosing_icon {
            let has = offered_icons().position(|icon| icon == draft.icon.as_deref());
            self.icons.light(has.unwrap_or_default());
            if by_keyboard {
                self.icons.enter(window, cx);
            }
        }
        cx.notify();
    }

    /// A key on the icons.
    fn icon_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Pick => {
                let lit = self.icons.lit().and_then(|i| offered_icons().nth(i));
                if let Some(choice) = lit {
                    self.pick_icon(choice, window, cx);
                }
            }
            GridKey::Go(step) => {
                if self.icons.step(*step) == Went::Above {
                    window.focus(&self.input.focus_handle(cx), cx);
                }
            }
        }
        cx.notify();
    }

    /// Set what's written; nothing written clears the status you have.
    fn set(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref().filter(|_| !self.busy) else {
            return;
        };
        let plan = self.plan(draft, cx);
        let ended = plan.has_ended(OffsetDateTime::now_utc()) && !plan.text.is_empty();
        let Plan { text, clear_at, .. } = plan;
        let same = match &draft.saved {
            Some(saved) => saved.text == text && saved.clear_at == clear_at,
            None => text.is_empty(),
        };
        if same && !ended {
            return self.leave(window, cx);
        }
        if text.is_empty() {
            return self.clear(window, cx);
        }
        if ended {
            // The line under the choices says when, and what to do.
            self.problem = Some("Not set: its end has passed.".to_owned());
            return cx.notify();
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
        let sent = self.draft.as_ref().map(|draft| self.sent(draft, cx));
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = (job.await).unwrap_or_else(|e| Err(ClientError::Network(e.to_string())));
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match answer {
                    Ok(()) => this.went(sent, window, cx),
                    Err(why) => cx.emit(StatusFailed { what: failed, why }),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn sent(&self, draft: &Draft, cx: &App) -> Sent {
        (self.written(draft, cx), draft.ending.clone())
    }

    /// The server has what was `sent`. That gives way to the line, which takes the keys if
    /// they're still in here; anything you've written since stays.
    fn went(&mut self, sent: Option<Sent>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else {
            return;
        };
        if sent == Some(self.sent(draft, cx)) {
            match self.within.contains_focused(window, cx) {
                true => self.leave(window, cx),
                false => self.draft = None,
            }
        } else if self.is_untouched(draft, cx) {
            self.begin(cx);
        } else {
            let saved = self.saved();
            if let Some(draft) = &mut self.draft {
                draft.saved = saved;
            }
        }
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
        let plan = self.plan(draft, cx);
        let marked = plan.marked(now);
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
            .children(
                draft
                    .choosing_icon
                    .then(|| self.render_icons(draft, window, cx)),
            )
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
            .map(reachable)
            .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                this.toggle_icons(click.is_keyboard(), window, cx)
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
    fn render_icons(
        &self,
        draft: &Draft,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = self.theme;
        let c = t.colors;
        let offered: Vec<_> = offered_icons().collect();
        let rows = offered.chunks(IN_A_ROW).enumerate().map(|(row, icons)| {
            let icons = icons.iter().enumerate().map(|(n, &choice)| {
                let (shown, said) = match choice {
                    Some(icon) => (icon.into_any_element(), icon_name(icon)),
                    None => (
                        icon(Icon::Close, 13.0, c.muted).into_any_element(),
                        "No icon",
                    ),
                };
                let place = row * IN_A_ROW + n;
                let id = format!("status-icon-{place}");
                let chosen = draft.icon.as_deref() == choice;
                let cell = icon_choice(id, shown, said.to_owned(), chosen, &t)
                    .relative()
                    .flex_1()
                    .aria_toggled(chosen.into())
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.pick_icon(choice, window, cx)),
                    );
                self.icons.cell(place, cell, window, &t)
            });
            div()
                .flex()
                .gap(px(2.0))
                .children(icons.collect::<Vec<_>>())
        });
        let rows: Vec<_> = rows.collect();
        let frame = div().id("status-icons").aria_label("Icon");
        (self.icons)
            .frame(frame, window, cx.listener(Self::icon_key))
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

/// The icons to choose from, then none.
fn offered_icons() -> impl Iterator<Item = Option<&'static str>> {
    ICONS.into_iter().map(Some).chain([None])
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
        let plan = self.draft.as_ref().map(|draft| self.plan(draft, cx));
        let changes = plan.and_then(|plan| plan.says_until(OffsetDateTime::now_utc()));
        self.end_changes.follow(changes, cx);
        let shown = match &self.draft {
            Some(draft) => self.render_draft(draft, window, cx),
            None => self.render_line(cx),
        };
        div()
            .track_focus(&self.within)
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
