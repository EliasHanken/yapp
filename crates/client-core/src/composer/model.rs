//! The composer's state as one model (#165): its text and caret, the chip over it
//! (replying or editing), the files attached, the open suggestion list, a command's
//! argument form when one is being filled in, and a draft per channel and thread. In memory: the desktop app keeps the text across restarts too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use yapp_domain::ChannelId;

use super::action::{ActionKey, Effect};
use super::args::ArgForm;
use super::context::{ActionContext, Chip};
use super::list::{ListKey, ListOutcome};
use super::recents::Recents;
use super::registry::Registry;
use super::suggesting::Suggesting;
use crate::cache::Timeline;
use crate::commands::PickedCommand;
use crate::hidden_notes::StuckFile;

/// A file attached to the draft, as its card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// Where it is on this device: what's uploaded, and what tells two files apart.
    pub path: PathBuf,
    pub name: String,
    pub bytes: u64,
    /// Whether it's an image (its card shows a thumbnail).
    pub image: bool,
    /// The file as it was when the person said it may go with its hidden notes. Kept until
    /// it's sent or taken off, so they answer once.
    pub approved: Option<StuckFile>,
}

/// What attaching a file did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attached {
    Added,
    /// That file is attached already.
    AlreadyThere,
    /// The draft carries as many files as a message may.
    Full,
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
    /// A command's arguments being filled in (`/poll`): while it's open, the input edits
    /// its fields instead of the text.
    form: Option<ArgForm>,
    /// The command the draft uses, shown as a chip before the text (M3 slice 11): the
    /// text is then its argument. Not kept with a draft: a kept draft's text names it
    /// (`crate::commands::command_text`), and becomes a chip again when it's back.
    command: Option<PickedCommand>,
}

impl Composer {
    pub fn text(&self) -> &str {
        &self.draft.text
    }

    /// The caret, as a byte offset in the text.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn chip(&self) -> Option<&Chip> {
        self.draft.chip.as_ref()
    }

    /// The chip, taken off the draft (it's being sent).
    pub fn take_chip(&mut self) -> Option<Chip> {
        self.draft.chip.take()
    }

    pub fn attachments(&self) -> &[Attachment] {
        &self.draft.attachments
    }

    /// The suggestion list open over it, if any.
    pub fn suggesting(&self) -> Option<&Suggesting> {
        self.list.as_ref()
    }

    pub fn suggesting_mut(&mut self) -> Option<&mut Suggesting> {
        self.list.as_mut()
    }

    /// The command the draft uses, if its name became a chip.
    pub fn command(&self) -> Option<&PickedCommand> {
        self.command.as_ref()
    }

    /// Use `command`, or none: the text is its argument. A list open for a `/name`
    /// closes, the name being done.
    pub fn set_command(&mut self, command: Option<PickedCommand>) {
        if command.is_some() && self.list.as_ref().is_some_and(Suggesting::for_command) {
            self.list = None;
        }
        self.command = command;
    }

    /// The argument form being filled in, if any.
    pub fn form(&self) -> Option<&ArgForm> {
        self.form.as_ref()
    }

    pub fn form_mut(&mut self) -> Option<&mut ArgForm> {
        self.form.as_mut()
    }

    /// Fill in a command's arguments as a form: the list closes, and the text is kept
    /// for when the form closes.
    pub fn open_form(&mut self, form: ArgForm) {
        self.list = None;
        self.form = Some(form);
    }

    /// The form, closed (sent, or Esc back to text).
    pub fn close_form(&mut self) -> Option<ArgForm> {
        self.form.take()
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
        let list = Suggesting::update(self.list.take(), text, cursor, registry, cx, recents);
        // An argument starting with a slash isn't another command.
        self.list = list.filter(|l| self.command.is_none() || !l.for_command());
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

    /// Attach `file`, unless it is already or the draft has `max` files.
    pub fn attach(&mut self, file: Attachment, max: usize) -> Attached {
        attach(&mut self.draft.attachments, file, max)
    }

    /// Take the file at `index` off the draft.
    pub fn detach(&mut self, index: usize) -> Option<Attachment> {
        (index < self.draft.attachments.len()).then(|| self.draft.attachments.remove(index))
    }

    /// `files` may go with their hidden notes, those still in the draft.
    pub fn approve(&mut self, files: Vec<StuckFile>) {
        for file in files {
            let mut here = self.draft.attachments.iter_mut();
            if let Some(attached) = here.find(|a| a.path == file.path) {
                attached.approved = Some(file);
            }
        }
    }

    /// Those of the draft's files that may go with their hidden notes.
    pub fn approved(&self) -> Vec<StuckFile> {
        let files = self.draft.attachments.iter();
        files.filter_map(|f| f.approved.clone()).collect()
    }

    /// The files at `paths` were sent: they're no longer the draft's.
    pub fn forget_files(&mut self, paths: &[PathBuf]) {
        forget_files(&mut self.draft, paths);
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
        // A half-filled form stays behind with the place it was for.
        self.form = None;
        // The text that comes back names its command, if it has one.
        self.command = None;
    }

    /// A composer for `timeline` opening again (a thread's, ADR-0015): with the draft
    /// kept for it, taken out of `drafts`.
    pub fn resumed(drafts: &mut Drafts, timeline: Timeline) -> Composer {
        let draft = drafts.take(timeline);
        Composer {
            cursor: draft.text.len(),
            draft,
            ..Composer::default()
        }
    }

    /// The composer for `timeline` closes (its thread does): its draft is kept in
    /// `drafts` for when it opens again.
    pub fn park(self, drafts: &mut Drafts, timeline: Timeline) {
        drafts.put(timeline, self.draft);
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

    /// Whether one of them has files.
    pub fn any_attached(&self) -> bool {
        (self.by_timeline.values()).any(|draft| !draft.attachments.is_empty())
    }

    /// Every draft in `channel` and its threads, taken out.
    pub fn take_in(&mut self, channel: ChannelId) -> Vec<(Timeline, Draft)> {
        (self.by_timeline)
            .extract_if(|timeline, _| timeline.channel() == channel)
            .collect()
    }

    /// [`Composer::attach`] to `timeline`'s kept draft: a file picked or pasted for it
    /// that arrived after it closed.
    pub fn attach(&mut self, timeline: Timeline, file: Attachment, max: usize) -> Attached {
        let draft = self.by_timeline.entry(timeline).or_default();
        attach(&mut draft.attachments, file, max)
    }

    /// The files at `paths` were sent from `timeline`'s draft while you were elsewhere.
    pub fn forget_files(&mut self, timeline: Timeline, paths: &[PathBuf]) {
        self.change(timeline, |draft| forget_files(draft, paths));
    }

    /// `chip` is `timeline`'s draft's again, unless it has another: what it was sent with
    /// was taken back while you were elsewhere.
    pub fn put_back_chip(&mut self, timeline: Timeline, chip: Chip) {
        let draft = self.by_timeline.entry(timeline).or_default();
        draft.chip.get_or_insert(chip);
    }

    /// The chip of `timeline`'s draft was sent while you were elsewhere.
    pub fn forget_chip(&mut self, timeline: Timeline) {
        self.change(timeline, |draft| draft.chip = None);
    }

    fn change(&mut self, timeline: Timeline, f: impl FnOnce(&mut Draft)) {
        if let Some(draft) = self.by_timeline.get_mut(&timeline) {
            f(draft);
            if draft.is_empty() {
                self.by_timeline.remove(&timeline);
            }
        }
    }
}

fn forget_files(draft: &mut Draft, paths: &[PathBuf]) {
    draft
        .attachments
        .retain(|f| !paths.iter().any(|p| Path::new(p) == f.path));
}

/// Add `file` to `files` unless it's there already or they number `max`.
fn attach(files: &mut Vec<Attachment>, file: Attachment, max: usize) -> Attached {
    if files.iter().any(|f| f.path == file.path) {
        Attached::AlreadyThere
    } else if files.len() >= max {
        Attached::Full
    } else {
        files.push(file);
        Attached::Added
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::sources::People;
    use crate::composer::sources::testing::in_channel;
    use crate::composer::{Action, Answer, ChipMessage, Section, Session, Trigger, Visual};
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
                bot: false,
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
            usage: None,
            detail: None,
            trailing: None,
            visual: Visual::None,
            heading: None,
            spoken: "Send later".into(),
            keys: None,
            terms: vec!["Send later".into()],
            also: "",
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

    fn reply_to(author: &str) -> Chip {
        Chip::Reply(Answer::here(ChipMessage {
            id: MessageId::new(),
            author: author.into(),
            snippet: "flags show in colour now".into(),
        }))
    }

    fn file(name: &str) -> Attachment {
        Attachment {
            path: PathBuf::from("/tmp").join(name),
            name: name.into(),
            bytes: 2048,
            image: name.ends_with(".png"),
            approved: None,
        }
    }

    #[test]
    fn the_chip_and_attachments_are_part_of_the_draft() {
        let mut composer = Composer::default();
        let markus = reply_to("Markus");
        composer.set_chip(Some(markus.clone()));
        assert_eq!(composer.chip(), Some(&markus));
        assert_eq!(composer.attach(file("a.png"), 10), Attached::Added);
        assert_eq!(composer.attach(file("b.pdf"), 10), Attached::Added);
        assert_eq!(composer.detach(0), Some(file("a.png")));
        assert_eq!(composer.attachments(), [file("b.pdf")]);
        assert_eq!(composer.detach(5), None);
        assert_eq!(composer.take_chip(), Some(markus), "sent with the message");
        assert_eq!(composer.chip(), None);
    }

    #[test]
    fn a_file_is_attached_once_and_only_up_to_the_limit() {
        let mut composer = Composer::default();
        assert_eq!(composer.attach(file("a.png"), 2), Attached::Added);
        assert_eq!(composer.attach(file("a.png"), 2), Attached::AlreadyThere);
        assert_eq!(composer.attach(file("b.png"), 2), Attached::Added);
        assert_eq!(composer.attach(file("c.png"), 2), Attached::Full);
        assert_eq!(composer.attachments().len(), 2);
    }

    #[test]
    fn files_sent_are_forgotten_here_or_where_you_left_them() {
        let channel = Timeline::Channel(ChannelId::new());
        let other = Timeline::Channel(ChannelId::new());
        let mut composer = Composer::default();
        composer.attach(file("a.png"), 10);
        composer.attach(file("b.pdf"), 10);
        composer.set_chip(Some(reply_to("Ann")));
        let sent = vec![file("a.png").path];
        composer.forget_files(&sent);
        assert_eq!(composer.attachments(), [file("b.pdf")]);

        // Sent from `channel`, but you had moved on to `other` meanwhile.
        let mut drafts = Drafts::default();
        composer.switch(&mut drafts, channel, other);
        drafts.forget_files(channel, &[file("b.pdf").path]);
        drafts.forget_chip(channel);
        composer.switch(&mut drafts, other, channel);
        assert!(composer.attachments().is_empty());
        assert_eq!(composer.chip(), None);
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
        let reply = reply_to("Markus");
        composer.set_chip(Some(reply.clone()));
        composer.switch(&mut drafts, a, thread);
        assert_eq!(composer.text(), "", "the thread has none yet");
        assert!(composer.suggesting().is_none(), "the list stays behind");
        assert_eq!(composer.chip(), None);

        typed(&mut composer, &people, "in the thread");
        composer.switch(&mut drafts, thread, b);
        composer.switch(&mut drafts, b, a);
        assert_eq!(composer.text(), "half a thought @a");
        assert_eq!(composer.cursor(), composer.text().len(), "caret at the end");
        assert_eq!(composer.chip(), Some(&reply));
        assert_eq!(
            drafts.get(thread).map(|d| d.text.as_str()),
            Some("in the thread")
        );
        assert_eq!(drafts.get(b), None, "an empty draft isn't kept");
    }

    #[test]
    fn a_closed_threads_draft_comes_back_when_it_opens_again() {
        let thread = Timeline::Thread {
            channel: ChannelId::new(),
            root: MessageId::new(),
        };
        let mut drafts = Drafts::default();
        let mut composer = Composer::resumed(&mut drafts, thread);
        assert_eq!(composer.attachments(), [], "nothing kept yet");
        let file = Attachment {
            path: "/tmp/route.gpx".into(),
            name: "route.gpx".into(),
            bytes: 10,
            image: false,
            approved: None,
        };
        composer.attach(file.clone(), 10);
        let reply = reply_to("Markus");
        composer.set_chip(Some(reply.clone()));
        composer.park(&mut drafts, thread);

        let back = Composer::resumed(&mut drafts, thread);
        assert_eq!(back.attachments(), [file]);
        assert_eq!(back.chip(), Some(&reply));
        assert_eq!(drafts.get(thread), None, "taken out, not copied");
        Composer::default().park(&mut drafts, thread);
        assert_eq!(drafts.get(thread), None, "an empty draft isn't kept");
    }

    /// Review of #210: files picked or pasted for a thread that closed before they
    /// arrived wait in its draft, not in whatever is open by then.
    #[test]
    fn files_for_a_closed_thread_wait_in_its_draft() {
        let thread = Timeline::Thread {
            channel: ChannelId::new(),
            root: MessageId::new(),
        };
        let file = |name: &str| Attachment {
            path: format!("/tmp/{name}").into(),
            name: name.into(),
            bytes: 10,
            image: false,
            approved: None,
        };
        let mut drafts = Drafts::default();
        assert_eq!(drafts.attach(thread, file("a.png"), 2), Attached::Added);
        assert_eq!(
            drafts.attach(thread, file("a.png"), 2),
            Attached::AlreadyThere
        );
        assert_eq!(drafts.attach(thread, file("b.png"), 2), Attached::Added);
        assert_eq!(drafts.attach(thread, file("c.png"), 2), Attached::Full);
        let back = Composer::resumed(&mut drafts, thread);
        assert_eq!(back.attachments(), [file("a.png"), file("b.png")]);
    }

    #[test]
    fn with_a_command_chip_the_text_is_its_argument_not_another_command() {
        use crate::composer::sources::AppCommands;
        use crate::composer::sources::testing::command;
        let roll = [command("roll", "Dice")];
        let registry = Registry::new().with(AppCommands::new(&roll[..]));
        let cx = in_channel();
        let recents = Recents::default();
        let mut composer = Composer::default();
        composer.edit("/ro", 3, &registry, &cx, &recents);
        assert!(composer.suggesting().is_some(), "the name's list");
        let picked = PickedCommand::of(&roll[0]);
        composer.set_command(Some(picked.clone()));
        assert!(composer.suggesting().is_none(), "the name is done");
        assert_eq!(composer.command(), Some(&picked));
        composer.edit("/r", 2, &registry, &cx, &recents);
        assert!(
            composer.suggesting().is_none(),
            "an argument, not a command"
        );
        let other = Timeline::Channel(ChannelId::new());
        composer.switch(
            &mut Drafts::default(),
            Timeline::Channel(ChannelId::new()),
            other,
        );
        assert_eq!(composer.command(), None, "its text names it when it's back");
    }

    #[test]
    fn a_form_replaces_the_list_and_stays_with_its_place() {
        use crate::composer::args::{ArgKind, ArgSpec, FormSpec};
        const ONE: FormSpec = FormSpec {
            title: "/one",
            args: &[ArgSpec {
                name: "What",
                placeholder: "",
                kind: ArgKind::Text,
            }],
            submit: "go",
        };
        let people = people();
        let mut composer = Composer::default();
        typed(&mut composer, &people, "@a");
        composer.open_form(ArgForm::new(&ONE));
        assert!(composer.suggesting().is_none());
        composer.form_mut().map(|f| f.type_text("hi"));
        assert_eq!(composer.form().map(|f| f.text(0)), Some("hi"));
        assert_eq!(composer.text(), "@a", "the text waits");
        let (a, b) = (
            Timeline::Channel(ChannelId::new()),
            Timeline::Channel(ChannelId::new()),
        );
        composer.switch(&mut Drafts::default(), a, b);
        assert!(composer.form().is_none());
        composer.open_form(ArgForm::new(&ONE));
        assert!(composer.close_form().is_some());
        assert!(composer.form().is_none());
    }
}
