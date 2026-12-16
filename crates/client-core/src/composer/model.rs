//! The composer's state as one model (#165): its text and caret, the chip over it
//! (replying or editing), the files attached, the open suggestion list, and a draft per
//! channel and thread. In memory; keeping drafts across restarts stays with the desktop
//! app's draft store until the composer view moves onto this model.

use std::collections::HashMap;

use super::action::{ActionKey, Effect};
use super::context::{ActionContext, Chip};
use super::list::{ListKey, ListOutcome};
use super::recents::Recents;
use super::registry::Registry;
use super::suggesting::Suggesting;
use crate::cache::Timeline;
use crate::commands::PickedCommand;

/// A file attached to the draft, as the tray shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub bytes: u64,
    /// Whether it's an image (shown as a preview rather than a file card).
    pub image: bool,
}

/// What's being written in one place: kept while you're elsewhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub chip: Option<Chip>,
    pub attachments: Vec<Attachment>,
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.chip.is_none() && self.attachments.is_empty()
    }
}

/// What picking an action did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    /// The text changed: the input shows this, with the caret at `cursor`.
    Text { text: String, cursor: usize },
    /// Use this app's command (#163's rules decide whether it's taken or asked about).
    Command(PickedCommand),
    /// Run the action with this key.
    Run(ActionKey),
}

/// The composer.
#[derive(Debug, Clone, Default)]
pub struct Composer {
    draft: Draft,
    cursor: usize,
    list: Option<Suggesting>,
}

impl Composer {
    pub fn text(&self) -> &str {
        &self.draft.text
    }

    /// The caret, as a byte offset in the text.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn chip(&self) -> Option<Chip> {
        self.draft.chip
    }

    pub fn attachments(&self) -> &[Attachment] {
        &self.draft.attachments
    }

    /// The suggestion list open over it, if any.
    pub fn suggesting(&self) -> Option<&Suggesting> {
        self.list.as_ref()
    }

    /// The text is now `text` with the caret at `cursor`: the list follows what's being
    /// typed there.
    pub fn edit(
        &mut self,
        text: &str,
        cursor: usize,
        registry: &Registry<'_>,
        cx: &ActionContext,
        recents: &Recents,
    ) {
        text.clone_into(&mut self.draft.text);
        self.cursor = cursor;
        self.list = Suggesting::update(self.list.take(), text, cursor, registry, cx, recents);
    }

    /// Open a choice the person must make (see [`Suggesting::choice`]).
    pub fn choose(&mut self, choice: Suggesting) {
        self.list = Some(choice);
    }

    pub fn close_list(&mut self) {
        self.list = None;
    }

    /// Reply to or edit a message, or neither.
    pub fn set_chip(&mut self, chip: Option<Chip>) {
        self.draft.chip = chip;
    }

    pub fn attach(&mut self, file: Attachment) {
        self.draft.attachments.push(file);
    }

    /// Take the file at `index` off the draft.
    pub fn detach(&mut self, index: usize) -> Option<Attachment> {
        (index < self.draft.attachments.len()).then(|| self.draft.attachments.remove(index))
    }

    /// A key for the open list; [`ListOutcome::Unhandled`] when none is open.
    pub fn key(&mut self, key: ListKey) -> ListOutcome {
        let Some(list) = self.list.as_mut() else {
            return ListOutcome::Unhandled;
        };
        let outcome = list.key(key);
        if outcome == ListOutcome::Close {
            self.list = None;
        }
        outcome
    }

    /// The pointer is over the list's item at `index`. Returns whether that moved the
    /// highlight.
    pub fn hover(&mut self, index: usize) -> bool {
        self.list.as_mut().is_some_and(|l| l.hover(index))
    }

    /// Pick the open list's item at `index`: it becomes recent, the list closes, and the
    /// draft changes as the action says.
    pub fn pick(&mut self, index: usize, recents: &mut Recents) -> Option<Picked> {
        let list = self.list.take()?;
        let action = list.get(index)?;
        recents.note(action.key.clone());
        Some(match &action.effect {
            Effect::Insert(typed) => {
                let range = list.session().range.clone();
                let text = &self.draft.text;
                let (Some(before), Some(after)) = (text.get(..range.start), text.get(range.end..))
                else {
                    return None;
                };
                let text = format!("{before}{typed}{after}");
                self.cursor = range.start + typed.len();
                self.draft.text.clone_from(&text);
                Picked::Text {
                    text,
                    cursor: self.cursor,
                }
            }
            Effect::UseCommand(command) => Picked::Command(command.clone()),
            Effect::Run => Picked::Run(action.key.clone()),
        })
    }

    /// You move from writing in `from` to `to`: this draft is kept as `from`'s, and
    /// `to`'s comes back (empty if there's none).
    pub fn switch(&mut self, drafts: &mut Drafts, from: Timeline, to: Timeline) {
        let draft = std::mem::replace(&mut self.draft, drafts.take(to));
        drafts.put(from, draft);
        self.cursor = self.draft.text.len();
        self.list = None;
    }
}

/// The drafts of the places you're not writing in now.
#[derive(Debug, Clone, Default)]
pub struct Drafts {
    by_timeline: HashMap<Timeline, Draft>,
}

impl Drafts {
    /// Keep `draft` as `timeline`'s; an empty one is forgotten.
    pub fn put(&mut self, timeline: Timeline, draft: Draft) {
        if draft.is_empty() {
            self.by_timeline.remove(&timeline);
        } else {
            self.by_timeline.insert(timeline, draft);
        }
    }

    /// `timeline`'s draft, taken out (empty if there's none).
    pub fn take(&mut self, timeline: Timeline) -> Draft {
        self.by_timeline.remove(&timeline).unwrap_or_default()
    }

    pub fn get(&self, timeline: Timeline) -> Option<&Draft> {
        self.by_timeline.get(&timeline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::sources::People;
    use crate::composer::sources::testing::in_channel;
    use crate::composer::{Action, Section, Session, Trigger, Visual};
    use yapp_domain::{ChannelId, MessageId, UserId};
    use yapp_protocol::http::UserDto;

    fn people() -> Vec<UserDto> {
        ["alba", "al"]
            .into_iter()
            .map(|name| UserDto {
                id: UserId::new(),
                username: name.into(),
                display_name: name.into(),
                avatar: None,
            })
            .collect()
    }

    fn typed(composer: &mut Composer, people: &[UserDto], text: &str) {
        let registry = Registry::new().with(People {
            people,
            me: UserId::new(),
        });
        let cx = in_channel();
        composer.edit(text, text.len(), &registry, &cx, &Recents::default());
    }

    #[test]
    fn typing_a_mention_opens_its_list_and_a_pick_completes_it() {
        let people = people();
        let mut composer = Composer::default();
        typed(&mut composer, &people, "hi @a");
        assert_eq!((composer.text(), composer.cursor()), ("hi @a", 5));
        assert_eq!(
            composer.suggesting().map(|l| l.suggestions().len()),
            Some(2)
        );
        assert_eq!(composer.key(ListKey::Down), ListOutcome::Moved);
        let ListOutcome::Pick(at) = composer.key(ListKey::Enter) else {
            panic!("Enter picks");
        };
        let mut recents = Recents::default();
        assert_eq!(
            composer.pick(at, &mut recents),
            Some(Picked::Text {
                text: "hi @al ".into(),
                cursor: 7
            })
        );
        assert_eq!(composer.text(), "hi @al ");
        assert!(composer.suggesting().is_none(), "closed once picked");
        assert_eq!(recents.iter().count(), 1, "remembered");
    }

    #[test]
    fn escape_closes_the_list_and_keys_pass_through_without_one() {
        let people = people();
        let mut composer = Composer::default();
        assert_eq!(
            composer.key(ListKey::Up),
            ListOutcome::Unhandled,
            "↑ edits your last"
        );
        typed(&mut composer, &people, "@a");
        assert_eq!(composer.key(ListKey::Escape), ListOutcome::Close);
        assert!(composer.suggesting().is_none());
        assert_eq!(
            composer.key(ListKey::Enter),
            ListOutcome::Unhandled,
            "Enter sends"
        );
    }

    #[test]
    fn a_pick_that_runs_something_leaves_the_text_alone() {
        let mut composer = Composer::default();
        let later = Action {
            key: ActionKey::new("builtin", "send-later"),
            section: Section::Commands,
            label: "Send later".into(),
            detail: None,
            trailing: None,
            visual: Visual::None,
            spoken: "Send later".into(),
            terms: vec!["Send later".into()],
            effect: Effect::Run,
        };
        let session = Session {
            trigger: Trigger::Palette,
            range: 0..0,
            query: String::new(),
        };
        composer.choose(Suggesting::choice(session, Section::Commands, vec![later]));
        assert_eq!(
            composer.pick(0, &mut Recents::default()),
            Some(Picked::Run(ActionKey::new("builtin", "send-later")))
        );
        assert_eq!(composer.text(), "");
        assert_eq!(composer.pick(0, &mut Recents::default()), None, "closed");
    }

    #[test]
    fn the_chip_and_attachments_are_part_of_the_draft() {
        let mut composer = Composer::default();
        let message = MessageId::new();
        composer.set_chip(Some(Chip::Reply(message)));
        assert_eq!(composer.chip(), Some(Chip::Reply(message)));
        let file = |name: &str| Attachment {
            name: name.into(),
            bytes: 2048,
            image: name.ends_with(".png"),
        };
        composer.attach(file("a.png"));
        composer.attach(file("b.pdf"));
        assert_eq!(composer.detach(0), Some(file("a.png")));
        assert_eq!(composer.attachments(), [file("b.pdf")]);
        assert_eq!(composer.detach(5), None);
    }

    #[test]
    fn each_channel_and_thread_keeps_its_own_draft() {
        let channel = ChannelId::new();
        let a = Timeline::Channel(channel);
        let thread = Timeline::Thread {
            channel,
            root: MessageId::new(),
        };
        let b = Timeline::Channel(ChannelId::new());
        let people = people();
        let mut drafts = Drafts::default();
        let mut composer = Composer::default();

        typed(&mut composer, &people, "half a thought @a");
        let reply = Chip::Reply(MessageId::new());
        composer.set_chip(Some(reply));
        composer.switch(&mut drafts, a, thread);
        assert_eq!(composer.text(), "", "the thread has none yet");
        assert!(composer.suggesting().is_none(), "the list stays behind");
        assert_eq!(composer.chip(), None);

        typed(&mut composer, &people, "in the thread");
        composer.switch(&mut drafts, thread, b);
        composer.switch(&mut drafts, b, a);
        assert_eq!(composer.text(), "half a thought @a");
        assert_eq!(composer.cursor(), composer.text().len(), "caret at the end");
        assert_eq!(composer.chip(), Some(reply));
        assert_eq!(
            drafts.get(thread).map(|d| d.text.as_str()),
            Some("in the thread")
        );
        assert_eq!(drafts.get(b), None, "an empty draft isn't kept");
    }
}
