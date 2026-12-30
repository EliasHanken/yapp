//! What you hadn't sent in a channel that went ([`crate::channel_gone`]): messages waiting
//! to be sent or that couldn't be, and what you were writing in it and in its threads.
//! Some of it is in the cache ([`yapp_client_core::cache::Unsent`]), the newest and the
//! names of files only here.

use std::collections::{HashMap, HashSet};

use gpui::{App, Context};
use yapp_client_core::cache::{Timeline, Unsent, WorkspaceView};
use yapp_domain::ChannelId;

use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// How much of it a notice shows.
const EXCERPT_CHARS: usize = 80;

/// What you hadn't sent in one channel, as text to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LeftBehind {
    pub(crate) channel: ChannelId,
    /// Empty for a conversation.
    name: String,
    pub(crate) text: String,
}

/// One message, or one draft of it.
#[derive(Debug, Default)]
struct Piece {
    text: String,
    files: Vec<String>,
}

impl Piece {
    fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
    }

    fn words(self) -> String {
        let files = match &self.files[..] {
            [] => return self.text,
            [one] => format!("File: {one}"),
            files => format!("Files: {}", files.join(", ")),
        };
        match self.text.trim().is_empty() {
            true => files,
            false => format!("{}\n{files}", self.text),
        }
    }
}

/// How `text` begins, on one line.
pub(crate) fn excerpt(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut excerpt: String = words.chars().take(EXCERPT_CHARS).collect();
    if excerpt.len() < words.len() {
        excerpt.push('…');
    }
    excerpt
}

/// What a notice says: `why` a channel went, if there's a reason to, and what you hadn't
/// sent in those you weren't looking at. `None` for neither.
pub(crate) fn notice(why: Option<String>, left: &[LeftBehind]) -> Option<String> {
    let went = match (why, left) {
        (Some(why), _) => why,
        (None, []) => return None,
        (None, [one]) if one.name.is_empty() => "A conversation isn't there any more".into(),
        (None, [one]) => format!("{} isn't there any more", one.name),
        (None, many) => format!("{} channels aren't there any more", many.len()),
    };
    let Some(first) = left.first() else {
        return Some(went);
    };
    let mut excerpt = excerpt(&first.text);
    if left.len() > 1 && !excerpt.ends_with('…') {
        excerpt.push('…');
    }
    Some(format!("{went}. You hadn't sent: “{excerpt}”"))
}

/// Why a channel went, where you were in its call.
pub(crate) fn call_ended(channel: &str) -> String {
    format!("Your call ended: {channel} isn't there any more")
}

impl Shell {
    /// Take the open `channel`'s message box and thread away (it's gone, or nothing is on
    /// screen after it), keeping what's written there
    /// as when you switch to another. Returns what an edit had, which is kept nowhere.
    pub(crate) fn put_writing_away(
        &mut self,
        channel: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let edit = self.editing.take();
        let edit = edit.map(|e| e.input.read(cx).text().to_owned());
        self.leave_thread(cx);
        // A half-filled form goes back to text first.
        self.close_form(ComposeTarget::Channel, cx);
        let timeline = Timeline::Channel(channel);
        self.drafts.put(timeline, self.composer.draft_text(cx));
        (self.composer.take_model()).park(&mut self.parked_drafts, timeline);
        self.composer.draft_save = None;
        self.composer.drop_command(cx);
        self.composer.only_app = None;
        self.composer.stop_suggesting(cx);
        (self.composer.input).update(cx, |input, cx| input.set_text(String::new(), cx));
        edit.filter(|text| !text.trim().is_empty())
    }

    /// Take what you hadn't sent in the channels that went: listed in `before`, or in an
    /// earlier run, and not `known` any more. `edit` is what an edit had, and where.
    pub(crate) fn take_left_behind(
        &mut self,
        before: &[WorkspaceView],
        mut edit: Option<(ChannelId, String)>,
        known: impl Fn(ChannelId) -> bool,
        cx: &App,
    ) -> Vec<LeftBehind> {
        let cached = self.client.take_unsent(&known);
        let listed = (before.iter().flat_map(|w| &w.channels)).map(|c| (c.id, c.name.clone()));
        let mut gone: Vec<(ChannelId, String)> = listed.filter(|(c, _)| !known(*c)).collect();
        let named: HashSet<ChannelId> = gone.iter().map(|(c, _)| *c).collect();
        let others = cached.iter().filter(|u| !named.contains(&u.channel));
        gone.extend(others.map(|u| (u.channel, u.name.clone())));
        // A conversation is in no workspace's list, but it may be the one on screen.
        let open = self.channel.filter(|c| !known(*c));
        for channel in open.into_iter().chain(edit.as_ref().map(|(c, _)| *c)) {
            if !gone.iter().any(|(c, _)| *c == channel) {
                gone.push((channel, String::new()));
            }
        }
        let mut cached: HashMap<ChannelId, Unsent> =
            cached.into_iter().map(|u| (u.channel, u)).collect();
        gone.into_iter()
            .map(|(channel, name)| {
                let pieces = self.unsent_in(channel, cached.remove(&channel), cx);
                let words = (pieces.into_iter())
                    .filter(|p| !p.is_empty())
                    .map(Piece::words)
                    .chain(edit.take_if(|(c, _)| *c == channel).map(|(_, text)| text));
                LeftBehind {
                    channel,
                    name,
                    text: words.collect::<Vec<_>>().join("\n\n"),
                }
            })
            .filter(|left| !left.text.is_empty())
            .collect()
    }

    /// Everything unsent in `channel`: `cached`'s messages, then its drafts, the channel's
    /// own first, as this session has them where it does, then the edits left there.
    fn unsent_in(&mut self, channel: ChannelId, cached: Option<Unsent>, cx: &App) -> Vec<Piece> {
        let (messages, drafts) = cached.map_or_default(|u| (u.messages, u.drafts));
        let mut texts: HashMap<Timeline, String> = drafts.into_iter().collect();
        texts.extend(self.drafts.take_in(channel));
        let mut drafts: HashMap<Timeline, Piece> = HashMap::new();
        for (timeline, text) in texts {
            drafts.entry(timeline).or_default().text = text;
        }
        for (timeline, parked) in self.parked_drafts.take_in(channel) {
            let files = parked.attachments.into_iter().map(|f| f.name);
            drafts.entry(timeline).or_default().files.extend(files);
        }
        for timeline in self.draft_gifs.take_in(channel) {
            let piece = drafts.entry(timeline).or_default();
            piece.files.push("GIF".into());
        }
        let mut drafts: Vec<(Timeline, Piece)> = drafts.into_iter().collect();
        drafts.sort_by_key(|(timeline, _)| timeline.thread_root().map(|root| root.as_uuid()));
        let messages = messages.into_iter().map(|m| Piece {
            text: m.text,
            files: m.files,
        });
        let edits = self.edits_left.extract_if(.., |e| e.channel == channel);
        let edits = edits.map(|e| Piece {
            text: e.input.read(cx).text().to_owned(),
            files: Vec::new(),
        });
        messages
            .chain(drafts.into_iter().map(|(_, piece)| piece))
            .chain(edits)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(name: &str, text: &str) -> LeftBehind {
        LeftBehind {
            channel: ChannelId::new(),
            name: name.into(),
            text: text.into(),
        }
    }

    #[test]
    fn a_notice_says_what_went_and_how_what_you_wrote_began() {
        assert_eq!(notice(None, &[]), None);
        assert_eq!(
            notice(Some(call_ended("adas-room")), &[]).unwrap(),
            "Your call ended: adas-room isn't there any more"
        );
        let one = [left("adas-room", "see you\nthere")];
        assert_eq!(
            notice(None, &one).unwrap(),
            "adas-room isn't there any more. You hadn't sent: “see you there”"
        );
        assert!(
            notice(Some(call_ended("adas-room")), &one)
                .unwrap()
                .ends_with("“see you there”")
        );
        let two = [left("adas-room", "see you"), left("den", "later")];
        assert_eq!(
            notice(None, &two).unwrap(),
            "2 channels aren't there any more. You hadn't sent: “see you…”"
        );
        let long = notice(None, &[left("", &"é".repeat(200))]).unwrap();
        assert!(long.starts_with("A conversation"), "{long}");
        assert!(long.ends_with(&format!("{}…”", "é".repeat(EXCERPT_CHARS))));
    }

    #[test]
    fn files_are_named_under_the_text_or_alone() {
        let piece = |text: &str, files: &[&str]| Piece {
            text: text.into(),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
        };
        assert_eq!(piece("look", &[]).words(), "look");
        assert_eq!(piece("look", &["a.png"]).words(), "look\nFile: a.png");
        assert_eq!(
            piece(" ", &["a.png", "b.png"]).words(),
            "Files: a.png, b.png"
        );
        assert!(piece(" ", &[]).is_empty());
    }
}
