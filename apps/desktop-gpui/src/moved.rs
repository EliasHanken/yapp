//! Someone moved you to another voice room (`voice.host.v1`, T84): a notice says who,
//! from where and to where, with the way back, over everything else on screen. Your
//! microphone waits for it: client-core opens it a moment after [`Shell::tell_of_move`]
//! says you can see it, and not at all if you can't.

use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Task, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::MovedYou;
use yapp_domain::ChannelId;

use crate::blocking::shown_name;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::toasting::UNDER_HEADER;
use crate::ui::focus::reachable;

/// How long the notice stays, and Go back with it: long enough to read it, decide and
/// get there by keyboard or with a screen reader.
const SHOWN_FOR: Duration = Duration::from_secs(20);

/// The notice, and whether the window can be seen.
#[derive(Default)]
pub(crate) struct MoveNotice {
    showing: Option<Showing>,
    /// The last move the system was asked to notify of: once each.
    notified: Option<MovedYou>,
    /// The window was closed (hidden, on macOS), or the screen locked or went to sleep:
    /// nobody sees what's drawn until the window is in front again.
    out_of_sight: bool,
}

struct Showing {
    moved: MovedYou,
    _goes: Task<()>,
}

/// "Mira moved you from Lounge to Studio".
fn line(by: Option<&str>, from: &str, to: &str) -> String {
    let by = by.unwrap_or("Someone");
    format!("{by} moved you from {from} to {to}")
}

impl Shell {
    /// Voice changed: if someone moved you, say so, and drop a notice of a move that's
    /// over (you left, or went elsewhere).
    pub(crate) fn tell_of_move(&mut self, cx: &mut Context<Self>) {
        let still = self.client.moved_you();
        let over = |s: &Showing| Some(s.moved) != still;
        if self.moved.showing.as_ref().is_some_and(over) {
            self.moved_notice_goes(cx);
        }
        let Some(moved) = self.client.moved_to_say() else {
            return;
        };
        if self.moved.notified.replace(moved) != Some(moved) {
            self.notify_moved(moved.to, self.moved_line(moved), cx);
        }
        let client = self.client.clone();
        if self.moved.out_of_sight {
            // Said once the window is back; until then you're muted, for all to see.
            self.rt.spawn(async move { client.moved_unseen().await });
            return;
        }
        let goes = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHOWN_FOR).await;
            let _ = this.update(cx, |this, cx| this.moved_notice_goes(cx));
        });
        self.moved.showing = Some(Showing { moved, _goes: goes });
        let named = self.client.known_user(moved.by).is_some();
        self.rt.spawn(async move {
            // Without a name to say, opening a microphone is left to you.
            if !named {
                client.moved_unseen().await;
            }
            client.moved_said(moved).await;
        });
        cx.notify();
    }

    fn moved_notice_goes(&mut self, cx: &mut Context<Self>) {
        if let Some(showing) = self.moved.showing.take() {
            self.notification_of_move_over(showing.moved.to, cx);
            cx.notify();
        }
    }

    /// Who moved you, from where and to where.
    fn moved_line(&self, moved: MovedYou) -> String {
        let by = self.client.known_user(moved.by);
        let by = by.as_ref().map(shown_name);
        line(by, &self.room_name(moved.from), &self.room_name(moved.to))
    }

    /// The window went out of sight ([`crate::lifecycle::PutAway`]) or came back.
    pub(crate) fn sight_changed(&mut self, out_of_sight: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.moved.out_of_sight, out_of_sight) == out_of_sight {
            return;
        }
        if out_of_sight {
            let client = self.client.clone();
            self.rt.spawn(async move { client.moved_unseen().await });
        } else {
            self.tell_of_move(cx);
        }
    }

    /// Join the room you were moved out of, as you'd join any. The notice stays until
    /// you're there: a join that fails leaves the way back.
    fn go_back(&mut self, from: ChannelId, cx: &mut Context<Self>) {
        self.join_voice(from, cx);
    }

    /// The notice, under the channel's header, clear of a toast above it.
    pub(crate) fn render_moved(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let moved = self.moved.showing.as_ref()?.moved;
        let t = self.theme;
        let c = t.colors;
        let text = SharedString::from(self.moved_line(moved));
        let action = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .map(reachable)
                .flex_none()
                .px(px(2.0))
                .rounded(px(t.radius.xs))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.toast_action)
                .cursor_pointer()
                .hover(|s| s.underline())
                .focus_visible(|s| s.underline())
                .child(label)
        };
        let notice = div()
            .id("moved")
            .role(Role::Status)
            .aria_label(text.clone())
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
            .child(div().min_w_0().child(text))
            .child(
                action("moved-go-back", "Go back")
                    .on_click(cx.listener(move |this, _, _, cx| this.go_back(moved.from, cx))),
            )
            .child(
                action("moved-leave", "Leave voice")
                    .on_click(cx.listener(|this, _, _, cx| this.leave_call(cx))),
            );
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(t.layout.header_height + UNDER_HEADER + BELOW_TOAST))
                .flex()
                .justify_center()
                .child(notice)
                .into_any_element(),
        )
    }
}

/// Clear of a toast showing at the same time.
const BELOW_TOAST: f32 = 48.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_names_who_from_where_and_to_where() {
        assert_eq!(
            line(Some("Mira"), "Lounge", "Studio"),
            "Mira moved you from Lounge to Studio"
        );
        assert_eq!(
            line(None, "Lounge", "Studio"),
            "Someone moved you from Lounge to Studio"
        );
    }
}
