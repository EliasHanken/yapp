//! How long you've been in your call, beside its name. The server doesn't say when a call
//! began, so it's yours. The seconds are drawn over the sidebar (`lit_faces.rs`), which is
//! itself drawn again for this once a minute. For a screen reader every change draws all of
//! the sidebar (`sections.rs`), so then the time is in minutes; out of sight it waits.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, Context, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, px,
};
use yapp_domain::ChannelId;

use crate::lit_faces::Face;
use crate::shell::Shell;
use crate::small_moves::time;
use crate::ui::tooltip::{Tips as _, Tooltip};

const SECOND: Duration = Duration::from_secs(1);

/// The call you're in on this device, since you came to it.
pub(super) struct InIt {
    call: ChannelId,
    since: Instant,
    /// The minute the sidebar was last told of.
    minute: u64,
    /// It's told by the minute.
    in_minutes: bool,
    _each_second: Task<()>,
}

impl InIt {
    fn lasted(&self) -> Duration {
        time().saturating_duration_since(self.since)
    }

    fn shown(&self) -> String {
        match self.in_minutes {
            true => format!("{} min", self.lasted().as_secs() / 60),
            false => clock(self.lasted()),
        }
    }
}

/// "4:07", and from an hour on "1:12:40".
pub(super) fn clock(lasted: Duration) -> String {
    let seconds = lasted.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

impl Shell {
    /// Before each draw: whether you came to another call, or left yours.
    pub(super) fn follow_time_in_call(&mut self, cx: &mut Context<Self>) {
        let call = self.client.voice_here();
        if self.call_faces.in_it.as_ref().map(|i| i.call) == call {
            return;
        }
        self.call_faces.in_it = call.map(|call| InIt {
            call,
            since: time(),
            minute: 0,
            in_minutes: false,
            _each_second: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(SECOND).await;
                    let Some(shell) = this.upgrade() else {
                        return;
                    };
                    // The window comes back with a new drawing of everything.
                    let seen = cx.with_window(shell.entity_id(), |window, _| {
                        window.visibility().is_visible()
                    });
                    if seen == Some(true) {
                        crate::wake::rings();
                        shell.update(cx, |shell, cx| shell.a_second_went(cx));
                    }
                }
            }),
        });
    }

    /// By the second, or by the minute for a screen reader.
    pub(super) fn tell_time_by(&mut self, window: &Window) {
        if let Some(in_it) = &mut self.call_faces.in_it {
            in_it.in_minutes = window.is_a11y_active();
        }
    }

    fn a_second_went(&mut self, cx: &mut Context<Self>) {
        let Some(in_it) = &mut self.call_faces.in_it else {
            return;
        };
        let minute = in_it.lasted().as_secs() / 60;
        if in_it.minute != minute {
            in_it.minute = minute;
            self.sections.sidebar.update(cx, |_, cx| cx.notify());
        } else if !in_it.in_minutes && self.lit_faces.has(Face::Lasted) {
            self.lit_faces.light.update(cx, |_, cx| cx.notify());
        }
    }

    /// The time's place in the box: as wide as it is now, but empty.
    pub(crate) fn render_time_in_call(&self) -> Option<AnyElement> {
        let t = self.theme;
        let in_it = self.call_faces.in_it.as_ref()?;
        let minutes = match in_it.lasted().as_secs() / 60 {
            0 => "less than a minute".to_owned(),
            1 => "1 minute".to_owned(),
            n => format!("{n} minutes"),
        };
        let place = div().invisible().child(in_it.shown());
        Some(
            div()
                .id("time-in-call")
                .debug_selector(|| "time-in-call".into())
                .role(Role::Label)
                .aria_value(SharedString::from(format!(
                    "You've been in it for {minutes}"
                )))
                .tip(Tooltip::builder("How long you've been in the call", t))
                .flex_none()
                .pr(px(4.0))
                .text_size(px(t.size.caption))
                .child(self.lit_faces.note(Face::Lasted, place))
                .into_any_element(),
        )
    }

    /// And what's drawn there.
    pub(crate) fn render_lit_time(&self) -> Option<AnyElement> {
        let t = self.theme;
        let shown = self.call_faces.in_it.as_ref()?.shown();
        Some(
            div()
                .debug_selector(|| "lit-time".into())
                .size_full()
                .whitespace_nowrap()
                .text_size(px(t.size.caption))
                .text_color(t.colors.muted)
                .child(shown)
                .into_any_element(),
        )
    }

    /// As if you had come to your call `ago`.
    #[cfg(any(test, feature = "drawing-bench"))]
    pub(crate) fn pretend_in_call_since(&mut self, ago: Duration, cx: &mut Context<Self>) {
        self.follow_time_in_call(cx);
        if let Some((in_it, since)) = (self.call_faces.in_it.as_mut()).zip(time().checked_sub(ago))
        {
            in_it.since = since;
        }
    }
}
