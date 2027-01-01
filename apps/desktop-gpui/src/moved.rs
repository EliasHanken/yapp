//! Someone moved you to another voice room (`voice.host.v1`, T84): a notice says who,
//! from where and to where, with the way back, over everything else on screen. Your
//! microphone waits for it: client-core opens it a moment after [`Shell::tell_of_move`]
//! says you can see it, or hear the move's own sound behind another app, and not at all if
//! you can do neither.

use gpui::{AnyElement, Context, SharedString, StatefulInteractiveElement as _};
use yapp_client_core::MovedYou;
use yapp_domain::{ChannelId, UserId};

use crate::blocking::shown_name;
use crate::errors;
use crate::notice::{self, Stay};
use crate::shell::Shell;

/// The notice, and whether the window can be seen.
#[derive(Default)]
pub(crate) struct MoveNotice {
    showing: Option<Showing>,
    /// The last move that had its sound and notification, once each, and whether the
    /// sound could be heard.
    announced: Option<(MovedYou, bool)>,
    /// The window was closed (hidden, on macOS), or the screen locked or went to sleep:
    /// nobody sees what's drawn until the window is in front again.
    out_of_sight: bool,
}

struct Showing {
    moved: MovedYou,
    /// Why you're still here, if you tried to go back.
    not_back: Option<SharedString>,
    stay: Stay,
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
        let heard = match self.moved.announced {
            Some((last, heard)) if last == moved => heard,
            _ => {
                self.notify_moved(moved.to, self.moved_line(moved), cx);
                let heard = self.sounds.moved(&self.client);
                self.moved.announced = Some((moved, heard));
                heard
            }
        };
        let client = self.client.clone();
        if self.moved.out_of_sight {
            // Said once the window is back; until then you're muted, for all to see.
            self.rt.spawn(async move { client.moved_unseen().await });
            return;
        }
        let before = self.moved.showing.take().filter(|s| s.moved == moved);
        self.show_moved(moved, before.and_then(|s| s.not_back), cx);
        // Without a name to say, opening a microphone is left to you.
        let named = self.client.known_user(moved.by).is_some();
        let told = named && (self.window_active || heard);
        self.rt.spawn(async move {
            if !told {
                client.moved_unseen().await;
            }
            client.moved_said(moved).await;
        });
    }

    /// Show the notice of `moved`, for its whole time from now.
    fn show_moved(
        &mut self,
        moved: MovedYou,
        not_back: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.moved.showing = Some(Showing {
            moved,
            not_back,
            stay: Stay::whole(),
        });
        self.run_moved_notice(cx);
        cx.notify();
    }

    /// The notice's time runs while the window is active, and only then.
    pub(crate) fn run_moved_notice(&mut self, cx: &mut Context<Self>) {
        if let Some(showing) = self.moved.showing.as_mut() {
            (showing.stay).run(self.window_active, Self::moved_notice_goes, cx);
        }
    }

    /// `by` disconnected you from the voice room `from`: say so.
    pub(crate) fn tell_of_disconnect(
        &mut self,
        by: UserId,
        from: ChannelId,
        cx: &mut Context<Self>,
    ) {
        let by = self.client.known_user(by);
        let by = by.as_ref().map_or("Someone", shown_name);
        let line = format!("{by} disconnected you from {}", self.room_name(from));
        self.notify_disconnected(from, line.clone(), cx);
        self.show_toast(line, None, cx);
    }

    /// Whether the notice is there.
    pub(crate) fn says_you_moved(&self) -> bool {
        self.moved.showing.is_some()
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

    /// Join the room you were moved out of. The notice stays until you're there: a join
    /// that fails leaves the way back, and says why there, as it's seen from anywhere in
    /// YAPP.
    fn go_back(&mut self, moved: MovedYou, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.join_voice(moved.from).await });
        cx.spawn(async move |this, cx| {
            let why = match job.await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => errors::user_message(&e, "the server"),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                if this.client.moved_you() == Some(moved) {
                    let mut why = format!("Couldn't go back. {why}");
                    // Failing before your microphone was open leaves you muted.
                    if this.client.voice_choice().self_mute {
                        why.push_str(" You're muted.");
                    }
                    this.show_moved(moved, Some(why.into()), cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn render_moved(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let showing = self.moved.showing.as_ref()?;
        let (moved, not_back) = (showing.moved, showing.not_back.clone());
        let t = &self.theme;
        let actions = [
            notice::action(t, "moved-go-back", "Go back")
                .on_click(cx.listener(move |this, _, _, cx| this.go_back(moved, cx))),
            notice::action(t, "moved-leave", "Leave voice")
                .on_click(cx.listener(|this, _, _, cx| this.leave_call(cx))),
        ];
        let text = self.moved_line(moved).into();
        Some(notice::render(self, "moved", text, not_back, actions))
    }
}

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
