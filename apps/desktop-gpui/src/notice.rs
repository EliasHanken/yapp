//! Something happened to the call you're in that you didn't do: a notice over everything
//! else on screen says what, with what you can do about it ([`crate::moved`],
//! [`crate::call_lost`]).

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Task, div, px,
};

use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::say;

/// How long a notice stays, and its buttons with it, not counting while YAPP is behind
/// another app: long enough to read it, decide and get there by keyboard or with a screen
/// reader.
const SHOWN_FOR: Duration = Duration::from_secs(20);

/// How far under the channel's header what floats near the top begins: clear of the bar that
/// says how many messages are new (`catching_up.rs`), and of the buttons of something large.
pub(crate) const UNDER_HEADER: f32 = 48.0;

/// How much longer a notice stays.
pub(crate) struct Stay {
    /// From `running` on.
    left: Duration,
    running: Option<Running>,
}

/// The notice's time runs, as the window is active.
struct Running {
    since: Instant,
    _goes: Task<()>,
}

impl Stay {
    /// Its whole time, not running yet.
    pub(crate) fn whole() -> Stay {
        Stay {
            left: SHOWN_FOR,
            running: None,
        }
    }

    /// The time runs while the window is active, and only then; `goes` once it's over.
    pub(crate) fn run(
        &mut self,
        window_active: bool,
        goes: fn(&mut Shell, &mut Context<Shell>),
        cx: &mut Context<Shell>,
    ) {
        let now = cx.background_executor().now();
        if let Some(running) = self.running.take() {
            let ran = now.saturating_duration_since(running.since);
            self.left = self.left.saturating_sub(ran);
        }
        if !window_active {
            return;
        }
        let left = self.left;
        let over = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            let _ = this.update(cx, goes);
        });
        self.running = Some(Running {
            since: now,
            _goes: over,
        });
    }
}

/// A button in a notice.
pub(crate) fn action(t: &Theme, id: &'static str, label: &'static str) -> Stateful<Div> {
    let button = div()
        .id(id)
        .debug_selector(|| id.into())
        .role(Role::Button)
        .aria_label(label);
    say::quiet(reachable(button))
        .flex_none()
        .px(px(2.0))
        .rounded(px(t.radius.xs))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(t.colors.toast_action)
        .cursor_pointer()
        .hover(|s| s.underline())
        .focus_visible(|s| s.underline())
        .child(label)
}

impl Shell {
    /// Those about your call, over everything: your microphone waits for you to have seen it.
    pub(crate) fn render_call_notices(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notices = [self.render_moved(cx), self.render_lost_call(cx)];
        let notices: Vec<_> = notices.into_iter().flatten().collect();
        (!notices.is_empty()).then(|| self.reached_from_dialogs(notices))
    }

    /// `notices` where Tab gets from a large dialog under them.
    pub(crate) fn reached_from_dialogs(&self, notices: Vec<AnyElement>) -> AnyElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .track_focus(&self.cards.notices)
            .children(notices)
            .into_any_element()
    }
}

/// The notice, under the bars at the top and the channel's header: what happened, `more`
/// about it (such as why what you pressed didn't work), and what you can press.
pub(crate) fn render(
    shell: &Shell,
    id: &'static str,
    text: SharedString,
    more: Option<SharedString>,
    actions: impl IntoIterator<Item = Stateful<Div>>,
) -> AnyElement {
    let t = &shell.theme;
    let c = t.colors;
    let read_out = match &more {
        Some(more) if text.ends_with('?') => format!("{text} {more}").into(),
        Some(more) => format!("{text}. {more}").into(),
        None => text.clone(),
    };
    let notice = div().id(id).debug_selector(|| "notice".into());
    let notice = say::politely(notice.role(Role::Status), read_out)
        .max_w(px(520.0))
        .flex()
        .items_center()
        .gap(Theme::space(3))
        .px(Theme::space(3))
        .py(px(8.0))
        .rounded(px(t.radius.md))
        .bg(c.toast)
        .text_color(c.toast_text)
        .text_size(px(t.size.body))
        .shadow_lg()
        .occlude()
        .child(
            div()
                .min_w_0()
                .child(text)
                .children(more.map(|more| div().text_size(px(t.size.caption)).child(more))),
        )
        .children(actions);
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(shell.bars_end.get() + px(t.layout.header_height + UNDER_HEADER))
        .flex()
        .justify_center()
        .child(notice)
        .into_any_element()
}
