//! Sending a voice message, with the typed text as its caption. For your Undo Send time
//! it can be taken back, and hasn't left this device: it's held here, not uploaded. If it
//! can't be sent it comes back to the composer, and nothing sends itself later.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, Styled as _, Task, Window, div,
};
use yapp_client_core::cache::Timeline;
use yapp_client_core::composer::ChipMessage;
use yapp_client_core::{ClientError, ConnectionState, SendOptions};
use yapp_domain::MessageBody;
use yapp_media_livekit::clips::Recorded;

use super::{Stage, VoiceMessage};
use crate::composer::{ComposeTarget, notice_line};
use crate::shell::Shell;
use crate::ui::toast::OnUndo;
use crate::undo_send::offered_for;

const OFFLINE: &str = "You're offline. Your voice message stays here: send it when you're back";

/// A voice message on its way, with what it takes to try again.
pub(super) struct Going {
    recorded: Arc<Recorded>,
    caption: String,
    reply: Option<ChipMessage>,
    options: SendOptions,
    /// Under way: the server may have it, so it's too late to take it back.
    upload: Option<Upload>,
    /// Holds it, then uploads and sends it.
    _task: Task<()>,
}

/// The upload and the send after it: stopped when this is dropped, as signing out does.
struct Upload(tokio::task::AbortHandle);

impl Drop for Upload {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Going {
    pub(super) fn is_uploading(&self) -> bool {
        self.upload.is_some()
    }
}

type Sent = Result<Result<(), ClientError>, tokio::task::JoinError>;

impl Shell {
    /// Whether `timeline` has a voice message that Send would send.
    pub(crate) fn voice_message_ready(&self, timeline: Timeline) -> bool {
        matches!(
            self.voice_messages.stage_in(timeline),
            Some(Stage::Ready { .. })
        )
    }

    /// Send the voice message in `target`'s composer with `caption`.
    pub(crate) fn send_voice_message(
        &mut self,
        target: ComposeTarget,
        timeline: Timeline,
        caption: String,
        silent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        if let Some(why) = self.why_not_send(target, timeline, &caption) {
            return self.show_problem_in(target, why);
        }
        let Some(VoiceMessage {
            stage: Stage::Ready { recorded, .. },
            ..
        }) = self.voice_messages.now.take()
        else {
            return;
        };
        self.drop_problem_in(target);
        let also_in_channel = self.also_send_wanted(target);
        let reply = self.composer_mut(target).and_then(|composer| {
            (composer.input).update(cx, |input, cx| input.clear(window, cx));
            composer.take_reply()
        });
        let hold = self.client.undo_send().hold();
        if let Some(hold) = hold {
            let now = Instant::now();
            let undo: OnUndo<Self> = Rc::new(|this, _, cx| this.take_back_voice_message(cx));
            let offered = offered_for(now + hold, now);
            self.show_toast_for("Sending", Some(undo), Some(offered), cx);
        }
        let task = cx.spawn(async move |this, cx| {
            if let Some(hold) = hold {
                cx.background_executor().timer(hold).await;
            }
            let Ok(Some(job)) = this.update(cx, |this, cx| this.upload_voice_message(cx)) else {
                return;
            };
            let sent = job.await;
            let _ = this.update(cx, |this, cx| this.voice_message_went(sent, cx));
        });
        self.voice_messages.now = Some(VoiceMessage {
            timeline,
            stage: Stage::Going(Going {
                recorded,
                caption,
                options: SendOptions {
                    reply_to: reply.as_ref().map(|r| r.id),
                    thread_root: timeline.thread_root(),
                    also_in_channel,
                    silent,
                    // Held here instead, before anything is uploaded.
                    hold: None,
                },
                reply,
                upload: None,
                _task: task,
            }),
        });
        // Listening ends with it.
        self.mind_call_mic(cx);
    }

    /// Why it can't be sent as it is, if it can't: it stays in the composer.
    fn why_not_send(
        &self,
        target: ComposeTarget,
        timeline: Timeline,
        caption: &str,
    ) -> Option<String> {
        if let Some(why) = self.goes_alone(target, timeline) {
            return Some(why.into());
        }
        if let Err(e) = MessageBody::parse_optional(caption) {
            return Some(format!("Can't send: {e}"));
        }
        self.is_offline().then(|| OFFLINE.into())
    }

    fn is_offline(&self) -> bool {
        self.client.connection() != ConnectionState::Online
    }

    /// The hold is over: upload it, and send it as soon as the server has it.
    fn upload_voice_message(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<tokio::task::JoinHandle<Result<(), ClientError>>> {
        if self.is_offline() {
            self.voice_message_back(cx, |this, at, _| this.show_problem_in(at, OFFLINE));
            return None;
        }
        let Some(VoiceMessage {
            timeline,
            stage: Stage::Going(going),
        }) = &mut self.voice_messages.now
        else {
            return None;
        };
        cx.notify();
        let (client, channel) = (self.client.clone(), timeline.channel());
        // A copy goes: the recording stays here until it's sent.
        let (recorded, caption, options) =
            (going.recorded.clone(), going.caption.clone(), going.options);
        let job = self.rt.spawn(async move {
            let (file, waveform) = (recorded.file.clone(), recorded.waveform);
            let uploaded = (client.upload_voice_message(channel, file, waveform)).await?;
            let sent = client.send_with(channel, &caption, vec![uploaded], options);
            sent.await.map(drop)
        });
        going.upload = Some(Upload(job.abort_handle()));
        Some(job)
    }

    fn voice_message_went(&mut self, sent: Sent, cx: &mut Context<Self>) {
        cx.notify();
        match sent {
            Ok(Ok(())) => {
                if let Some(voice) = self.voice_messages.now.take() {
                    self.also_send_done(voice.timeline);
                }
            }
            Ok(Err(e)) => self.voice_message_back(cx, |this, at, cx| {
                this.show_failure_in(at, "Voice message not sent", &e, cx)
            }),
            Err(e) => self.voice_message_back(cx, |this, at, _| {
                this.show_problem_in(at, format!("Voice message not sent: {e}"))
            }),
        }
    }

    /// Undo, while it's held.
    fn take_back_voice_message(&mut self, cx: &mut Context<Self>) {
        let held = self.voice_messages.now.as_ref().is_some_and(
            |voice| matches!(&voice.stage, Stage::Going(going) if !going.is_uploading()),
        );
        if !held {
            return self.show_toast("Already on its way", None, cx);
        }
        self.voice_message_back(cx, |_, _, _| {});
        self.show_toast("Not sent: back in the composer", None, cx);
    }

    /// It wasn't sent: back in the composer it came from, with its caption and what it
    /// answers. `say` says why, given where.
    fn voice_message_back(
        &mut self,
        cx: &mut Context<Self>,
        say: impl FnOnce(&mut Self, ComposeTarget, &mut Context<Self>),
    ) {
        let Some(voice) = self.voice_messages.now.take() else {
            return;
        };
        let timeline = voice.timeline;
        let Stage::Going(going) = voice.stage else {
            self.voice_messages.now = Some(voice);
            return;
        };
        self.voice_messages.now = Some(VoiceMessage {
            timeline,
            stage: Stage::Ready {
                recorded: going.recorded,
                playing: None,
            },
        });
        if !going.caption.is_empty() {
            self.put_back_draft(timeline, &going.caption, cx);
        }
        let showing = self.composer_showing(timeline);
        // Unless another reply was begun meanwhile.
        if let Some(composer) = showing.and_then(|target| self.composer_mut(target)) {
            composer.reply_again(going.reply);
        }
        say(self, notice_line(showing), cx);
        cx.notify();
    }

    /// Under `target`'s composer while its voice message is uploaded.
    pub(super) fn render_voice_message_going(&self, target: ComposeTarget) -> Option<AnyElement> {
        let stage = self.voice_messages.stage_in(self.timeline_of(target)?)?;
        let uploading = matches!(stage, Stage::Going(going) if going.is_uploading());
        uploading.then(|| {
            div()
                .text_color(self.theme.colors.muted)
                .child("Sending your voice message…")
                .into_any_element()
        })
    }
}
