//! A GIF in the composer: picked from the GIFs tab, it waits above the text like a file,
//! so you can write under it, add files and keep replying, and goes with them as one
//! message when you send. One per message: another pick replaces it. Each composer (a
//! channel's, a thread's) keeps its own while you're elsewhere (this session only, like
//! files picked but not sent).

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::SendOptions;
use yapp_client_core::cache::Timeline;
use yapp_client_core::gifs::GifMessage;
use yapp_domain::{ChannelId, ClientMessageId};
use yapp_protocol::http::{AttachmentDto, GifDto};

use crate::attachments::fit_within;
use crate::composer::ComposeTarget;
use crate::form;
use crate::gif_shelf::gif_face;
use crate::shell::Shell;
use crate::theme::Theme;

/// The largest a draft's GIF is shown, above the composer.
const THUMB_W: f32 = 72.0;
const THUMB_H: f32 = 40.0;

/// A GIF waiting to go with the next message, and the search that found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftGif {
    pub gif: GifDto,
    /// None from trending, favorites or recent GIFs.
    pub query: Option<String>,
    /// The message's key, the same for every try at sending this draft: one whose answer
    /// was lost isn't posted twice. A new pick is a new message.
    key: ClientMessageId,
}

impl DraftGif {
    pub fn new(gif: GifDto, query: Option<String>) -> Self {
        DraftGif {
            gif,
            query,
            key: ClientMessageId::new(),
        }
    }

    /// The message to send: this GIF, with `text` under it and `files`, going as
    /// `options` say (answering a message, in a thread, silently).
    pub fn message(
        &self,
        text: &str,
        files: Vec<AttachmentDto>,
        options: SendOptions,
    ) -> GifMessage {
        GifMessage {
            client_message_id: self.key,
            text: text.to_owned(),
            attachments: files,
            reply_to: options.reply_to,
            thread_root: options.thread_root,
            also_in_channel: options.also_in_channel,
            silent: options.silent,
            ..GifMessage::new(self.gif.clone(), self.query.clone())
        }
    }
}

/// The GIFs waiting in composers, at most one each: a channel's and each thread's.
#[derive(Debug, Default)]
pub struct DraftGifs(HashMap<Timeline, DraftGif>);

impl DraftGifs {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, timeline: Timeline) -> Option<&DraftGif> {
        self.0.get(&timeline)
    }

    /// Put `gif` in `timeline`'s draft, in place of the one there.
    pub fn put(&mut self, timeline: Timeline, gif: DraftGif) {
        self.0.insert(timeline, gif);
    }

    /// The drafts in `channel` and its threads that had a GIF, which is taken out.
    pub fn take_in(&mut self, channel: ChannelId) -> Vec<Timeline> {
        let gone = (self.0).extract_if(|timeline, _| timeline.channel() == channel);
        gone.map(|(timeline, _)| timeline).collect()
    }

    /// Take `timeline`'s GIF out of its draft (removed, or sent).
    pub fn take(&mut self, timeline: Timeline) -> Option<DraftGif> {
        self.0.remove(&timeline)
    }
}

impl Shell {
    /// The GIF waiting in `target`'s draft, if any.
    pub(crate) fn draft_gif(&self, target: ComposeTarget) -> Option<&DraftGif> {
        self.draft_gifs.get(self.timeline_of(target)?)
    }

    /// A GIF picked from `target`'s picker: into its draft, in place of the one there,
    /// to send with what's written.
    pub(crate) fn put_gif_in_draft(
        &mut self,
        target: ComposeTarget,
        gif: GifDto,
        query: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(timeline) = self.timeline_of(target) else {
            return;
        };
        self.draft_gifs.put(timeline, DraftGif::new(gif, query));
        self.drop_problem_in(target);
        cx.notify();
    }

    /// Take the GIF out of `target`'s draft, unless it's being sent (if that fails,
    /// it's still there to try again).
    pub(crate) fn remove_draft_gif(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        if !self.is_sending(target)
            && let Some(timeline) = self.timeline_of(target)
            && self.draft_gifs.take(timeline).is_some()
        {
            cx.notify();
        }
    }

    /// `target`'s draft's GIF above its composer, still, with its title and a way to
    /// remove it (not while it's being sent).
    pub(crate) fn render_draft_gif(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let draft = self.draft_gif(target)?;
        let sending = self.is_sending(target);
        let t = self.theme;
        let c = t.colors;
        let still = &draft.gif.still;
        let (w, h) = fit_within(still.width, still.height, THUMB_W, THUMB_H);
        let image = self
            .gif_images
            .update(cx, |images, cx| images.get(still, cx));
        let title = match draft.gif.title.trim() {
            "" => "GIF".to_owned(),
            title => title.to_owned(),
        };
        Some(
            div()
                .id("draft-gif")
                .role(Role::Group)
                .aria_label(format!("GIF to send: {title}"))
                .flex()
                .pb(Theme::space(2))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(2))
                        .px(Theme::space(2))
                        .py(px(2.0))
                        .rounded(px(t.radius.sm))
                        .bg(c.hover)
                        .text_size(px(t.size.small))
                        .child(
                            div()
                                .w(px(w))
                                .h(px(h))
                                .rounded(px(t.radius.sm))
                                .overflow_hidden()
                                .bg(c.bg)
                                .child(gif_face(image, "draft-gif-img", &t)),
                        )
                        .child(div().text_color(c.muted).child("GIF"))
                        .child(div().max_w(px(220.0)).truncate().child(title))
                        .when(!sending, |d| {
                            d.child(
                                form::link("draft-gif-remove", "×", c.muted, &t)
                                    .aria_label("Remove GIF (Esc)")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_draft_gif(target, cx)
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::{AttachmentId, ChannelId, MessageId};
    use yapp_protocol::http::GifFileDto;

    fn draft(id: &str, query: Option<&str>) -> DraftGif {
        let file = GifFileDto {
            url: format!("https://media.example.test/{id}"),
            width: 10,
            height: 10,
            size: 1,
        };
        DraftGif::new(
            GifDto {
                id: id.into(),
                title: format!("gif {id}"),
                preview: file.clone(),
                full: file.clone(),
                still: file,
            },
            query.map(str::to_owned),
        )
    }

    /// The GIF's id, and the search that found it.
    fn shown(d: Option<&DraftGif>) -> Option<(&str, Option<&str>)> {
        d.map(|d| (d.gif.id.as_str(), d.query.as_deref()))
    }

    fn channel() -> Timeline {
        Timeline::Channel(ChannelId::new())
    }

    #[test]
    fn a_pick_goes_in_the_draft_and_another_replaces_it() {
        let (here, there) = (channel(), channel());
        let mut gifs = DraftGifs::default();
        assert_eq!(shown(gifs.get(here)), None);

        gifs.put(here, draft("wave", None));
        assert_eq!(shown(gifs.get(here)), Some(("wave", None)));
        gifs.put(here, draft("party", Some("party")));
        assert_eq!(
            shown(gifs.get(here)),
            Some(("party", Some("party"))),
            "one GIF per message"
        );
        assert_eq!(
            shown(gifs.get(there)),
            None,
            "each channel has its own draft"
        );
    }

    /// The channel's composer and its open thread's each keep their own GIF (threads
    /// slice 4); a file picked in one isn't in the other either, as each has its own
    /// draft (`Composer`).
    #[test]
    fn each_composer_keeps_its_own_draft_gif_and_files() {
        let id = ChannelId::new();
        let (channel, thread) = (
            Timeline::Channel(id),
            Timeline::Thread {
                channel: id,
                root: MessageId::new(),
            },
        );
        let mut gifs = DraftGifs::default();
        gifs.put(thread, draft("hike", Some("hike")));
        assert_eq!(shown(gifs.get(channel)), None, "not in the channel's");
        gifs.put(channel, draft("wave", None));
        assert_eq!(
            shown(gifs.take(thread).as_ref()),
            Some(("hike", Some("hike")))
        );
        assert_eq!(
            shown(gifs.get(channel)),
            Some(("wave", None)),
            "sent from the thread, kept here"
        );
    }

    #[test]
    fn removing_the_gif_leaves_the_rest_of_the_draft() {
        let (here, there) = (channel(), channel());
        let mut gifs = DraftGifs::default();
        gifs.put(here, draft("wave", None));
        gifs.put(there, draft("cat", None));

        assert_eq!(shown(gifs.take(here).as_ref()), Some(("wave", None)));
        assert_eq!(shown(gifs.get(here)), None);
        assert!(gifs.take(here).is_none(), "already gone");
        assert_eq!(
            shown(gifs.get(there)),
            Some(("cat", None)),
            "kept elsewhere"
        );
    }

    #[test]
    fn sending_makes_one_message_of_the_gif_text_files_and_reply() {
        let file = AttachmentDto {
            id: AttachmentId::new(),
            name: "plan.txt".into(),
            size: 9,
            content_type: "text/plain".into(),
            image: None,
            sticker: false,
            voice: None,
            video: None,
        };
        let to = MessageId::new();
        let options = SendOptions {
            reply_to: Some(to),
            ..SendOptions::default()
        };
        let sent = draft("party", Some("party")).message(
            "@bob this, all week",
            vec![file.clone()],
            options,
        );
        assert_eq!(
            (
                sent.gif,
                sent.query,
                sent.text,
                sent.attachments,
                sent.reply_to
            ),
            (
                draft("party", None).gif,
                Some("party".into()),
                "@bob this, all week".into(),
                vec![file],
                Some(to)
            )
        );
        let alone = draft("wave", None).message("", Vec::new(), SendOptions::default());
        assert_eq!(
            (alone.gif, alone.text, alone.attachments, alone.reply_to),
            (draft("wave", None).gif, String::new(), Vec::new(), None)
        );
        assert_eq!(alone.thread_root, None, "in the channel");
    }

    /// The #66 test, in a thread: one message of the GIF, the text, the files and the
    /// quote, posted in the thread.
    #[test]
    fn sending_in_a_thread_makes_one_message_of_gif_text_files_and_quote() {
        let (root, quoted) = (MessageId::new(), MessageId::new());
        let options = SendOptions {
            reply_to: Some(quoted),
            thread_root: Some(root),
            also_in_channel: true,
            silent: false,
            hold: None,
        };
        let sent = draft("hike", Some("hike")).message("this", Vec::new(), options);
        assert_eq!(
            (sent.text.as_str(), sent.reply_to, sent.thread_root),
            ("this", Some(quoted), Some(root))
        );
        assert!(
            sent.also_in_channel,
            "Also send to the channel goes with it"
        );
        assert_eq!(sent.gif, draft("hike", None).gif);
    }

    #[test]
    fn sending_a_draft_again_is_the_same_message_and_a_new_pick_another() {
        let picked = draft("wave", None);
        let key =
            |d: &DraftGif| (d.message("hi", Vec::new(), SendOptions::default())).client_message_id;
        assert_eq!(
            key(&picked),
            key(&picked),
            "a retry after a lost answer isn't posted twice"
        );
        assert_ne!(key(&picked), key(&draft("wave", None)));
    }
}
