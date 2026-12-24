//! The server restarted and your call didn't get through it (`voice.reclaim.v1`,
//! ADR-0013): a notice says so, with a way to join again. That takes your press: the
//! microphone never opens by itself.

use gpui::{AnyElement, Context, SharedString, StatefulInteractiveElement as _};
use yapp_domain::ChannelId;

use crate::errors;
use crate::notice::{self, Stay};
use crate::shell::Shell;

const LINE: &str = "The call ended because the server restarted";

/// The notice of a call that's over.
pub(crate) struct CallLost {
    channel: ChannelId,
    /// Why you're still not in it, if you tried.
    not_joined: Option<SharedString>,
    stay: Stay,
}

impl Shell {
    /// Your call in `channel` is over: say so.
    pub(crate) fn tell_of_lost_call(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.notify_disconnected(channel, LINE.into(), cx);
        self.show_lost_call(channel, None, cx);
    }

    fn show_lost_call(
        &mut self,
        channel: ChannelId,
        not_joined: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.call_lost = Some(CallLost {
            channel,
            not_joined,
            stay: Stay::whole(),
        });
        self.run_lost_call_notice(cx);
        cx.notify();
    }

    pub(crate) fn run_lost_call_notice(&mut self, cx: &mut Context<Self>) {
        if let Some(lost) = self.call_lost.as_mut() {
            lost.stay
                .run(self.window_active, Self::lost_call_notice_goes, cx);
        }
    }

    fn lost_call_notice_goes(&mut self, cx: &mut Context<Self>) {
        if self.call_lost.take().is_some() {
            cx.notify();
        }
    }

    /// Voice changed: once you're in a call again, the one before is no news.
    pub(crate) fn lost_call_follows_voice(&mut self, cx: &mut Context<Self>) {
        if self.client.my_voice_channel().is_some() {
            self.lost_call_notice_goes(cx);
        }
    }

    /// The notice stays until you're there: a join that fails says why in it, as it's
    /// seen from anywhere in YAPP.
    fn join_lost_call_again(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let job = (self.rt).spawn(async move { client.join_voice(channel).await });
        cx.spawn(async move |this, cx| {
            let why = match job.await {
                Ok(Ok(())) => return,
                Ok(Err(e)) => errors::user_message(&e, "the server"),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                if this
                    .call_lost
                    .as_ref()
                    .is_some_and(|l| l.channel == channel)
                {
                    let why = format!("Couldn't join. {why}");
                    this.show_lost_call(channel, Some(why.into()), cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn render_lost_call(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lost = self.call_lost.as_ref()?;
        let channel = lost.channel;
        // Not into a room that's gone, or isn't yours to enter any more.
        let again = (!self.call_name(channel).is_empty()).then(|| {
            notice::action(&self.theme, "call-lost-join", "Join again")
                .on_click(cx.listener(move |this, _, _, cx| this.join_lost_call_again(channel, cx)))
        });
        let why = lost.not_joined.clone();
        Some(notice::render(
            &self.theme,
            "call-lost",
            LINE.into(),
            why,
            again,
        ))
    }
}
