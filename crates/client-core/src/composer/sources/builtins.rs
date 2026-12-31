//! The app's own actions, for the ⌘J palette (#165): attach a file, insert an emoji, a
//! GIF or a sticker, mention someone, edit your last message, reply to the last one (or
//! in a thread under it), open the latest thread, create a poll, send later, send
//! silently and start a voice room. Each is data: a name,
//! what it does, its picture and its shortcut. The desktop app says which it offers
//! where (only what works there), and runs the one picked.

use std::borrow::Cow;

use crate::composer::{
    Action, ActionContext, ActionKey, ActionSource, Effect, Hint, Preview, Query, Section, Symbol,
    Trigger, Visual,
};
use crate::scheduled::when::later_choices;

/// One of the app's own actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Builtin {
    /// Its stable name, in its [`ActionKey`] (`builtin:<id>`).
    pub id: &'static str,
    pub name: &'static str,
    /// The other words people use for it, small.
    pub words: &'static str,
    /// What it does, for the preview pane. A key that's another one on a Mac is written as
    /// GPUI writes it, in braces (`{mod-e}`), for [`KeyNames`].
    pub description: &'static str,
    pub symbol: Symbol,
    /// The shortcut that does the same, as GPUI writes key bindings.
    pub keys: Option<&'static str>,
    /// Whether the preview may carry a hint from how the person it goes to is shown
    /// (their presence), as for sending later.
    pub hints_presence: bool,
    /// Whether the preview lists the quick times to send at (sending later).
    pub shows_times: bool,
}

const SOURCE: &str = "builtin";

impl Builtin {
    /// Its action's key.
    pub fn key(&self) -> ActionKey {
        ActionKey::new(SOURCE, self.id)
    }
}

pub const ATTACH: Builtin = Builtin {
    id: "attach",
    name: "Attach a file",
    words: "upload file image picture photo document",
    description: "Pick files to send with this message.",
    symbol: Symbol::Attach,
    keys: Some("mod-u"),
    hints_presence: false,
    shows_times: false,
};

pub const INSERT_EMOJI: Builtin = Builtin {
    id: "emoji",
    name: "Insert emoji",
    words: "smiley reaction",
    description: "Open the emoji picker. The one you pick goes in at the caret.",
    symbol: Symbol::Emoji,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const GIF: Builtin = Builtin {
    id: "gif",
    name: "Add a GIF",
    words: "giphy animation funny",
    description: "Search GIFs and add one to this message.",
    symbol: Symbol::Gif,
    keys: Some("mod-shift-g"),
    hints_presence: false,
    shows_times: false,
};

pub const STICKER: Builtin = Builtin {
    id: "sticker",
    name: "Send a sticker",
    words: "",
    description: "Pick one of the workspace's stickers. It's sent at once.",
    symbol: Symbol::Sticker,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const MENTION: Builtin = Builtin {
    id: "mention",
    name: "Mention someone",
    words: "ping tag at",
    description: "Start an @mention, then pick who from the list.",
    symbol: Symbol::Mention,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const EDIT_LAST: Builtin = Builtin {
    id: "edit-last",
    name: "Edit your last message",
    words: "fix typo change correct",
    description: "Open your newest message here for editing (↑ in an empty composer too).",
    symbol: Symbol::Edit,
    keys: Some("up"),
    hints_presence: false,
    shows_times: false,
};

pub const REPLY_LAST: Builtin = Builtin {
    id: "reply-last",
    name: "Reply to the last message",
    words: "answer respond",
    description: "Answer the newest message here. It's quoted above yours.",
    symbol: Symbol::Reply,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const THREAD_LAST: Builtin = Builtin {
    id: "thread-last",
    name: "Reply in thread to the last message",
    words: "answer",
    description: "Open a thread under the newest message here, with the caret in its reply.",
    symbol: Symbol::Thread,
    keys: Some("mod-shift-t"),
    hints_presence: false,
    shows_times: false,
};

pub const OPEN_LATEST_THREAD: Builtin = Builtin {
    id: "latest-thread",
    name: "Open the latest thread",
    words: "replies",
    description: "Open the thread here that had a reply most recently.",
    symbol: Symbol::Thread,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const GO_TO_MESSAGES: Builtin = Builtin {
    id: "messages",
    name: "Go to the messages",
    words: "keyboard read list",
    description: "Move through the messages with ↑ ↓ and act on one by key: Enter opens its \
                  thread, E reacts, R replies, T replies in a thread, S saves, P pins, \
                  {mod-e} edits, M shows more, Backspace deletes. Esc comes back here.",
    symbol: Symbol::Reply,
    keys: Some("shift-tab"),
    hints_presence: false,
    shows_times: false,
};

pub const CREATE_POLL: Builtin = Builtin {
    id: "poll",
    name: "Create poll",
    words: "vote question survey ask",
    description: "Ask a question with 2 to 10 answers. Everyone here sees the votes live, \
                  and you can end it when you like. /poll in the composer does the same.",
    symbol: Symbol::Poll,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const CREATE_EVENT: Builtin = Builtin {
    id: "event",
    name: "Create event",
    words: "calendar plan date meet going",
    description: "Plan something in this channel: a name, a day and a time. Everyone here can \
                  say they're going, and is reminded before it starts.",
    symbol: Symbol::Event,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const START_ROOM: Builtin = Builtin {
    id: "start-room",
    name: "Start a voice room",
    words: "call talk temporary",
    description: "Open a voice room for whoever joins, and join it. It ends 3 minutes after \
                  everyone has left, and its messages are deleted then.",
    symbol: Symbol::Voice,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const START_PRIVATE_ROOM: Builtin = Builtin {
    id: "start-private-room",
    name: "Start a private voice room",
    words: "call talk temporary secret",
    description: "The same, but only the people you add see it.",
    symbol: Symbol::PrivateVoice,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const PLAY_GAME: Builtin = Builtin {
    id: "play-game",
    name: "Play a game",
    words: "games fun arcade puzzle",
    description: "Pick one of this server's games. Some you play alone, some with others \
                  in the channel.",
    symbol: Symbol::Game,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

pub const SEND_LATER: Builtin = Builtin {
    id: "send-later",
    name: "Send later",
    words: "schedule timed tomorrow delay",
    description: "Send this message at a time you pick.",
    symbol: Symbol::Clock,
    keys: None,
    hints_presence: true,
    shows_times: true,
};

pub const SEND_SILENTLY: Builtin = Builtin {
    id: "send-silently",
    name: "Send silently",
    words: "quiet mute no notification",
    description: "Send this message without notifying anyone.",
    symbol: Symbol::Silent,
    keys: None,
    hints_presence: false,
    shows_times: false,
};

/// All of them, whatever is offered where.
pub const EVERY_BUILTIN: [Builtin; 17] = [
    ATTACH,
    INSERT_EMOJI,
    GIF,
    STICKER,
    MENTION,
    EDIT_LAST,
    REPLY_LAST,
    THREAD_LAST,
    OPEN_LATEST_THREAD,
    GO_TO_MESSAGES,
    CREATE_POLL,
    CREATE_EVENT,
    START_ROOM,
    START_PRIVATE_ROOM,
    PLAY_GAME,
    SEND_LATER,
    SEND_SILENTLY,
];

/// What the app calls a key on this computer, given as GPUI writes it.
#[derive(Clone, Copy)]
pub struct KeyNames {
    /// To see: "⌘E", "Ctrl+E".
    pub shown: fn(&str) -> String,
    /// For a screen reader: "Command E", "Control E".
    pub spoken: fn(&str) -> String,
}

/// `text` with each key in braces as `name` has it.
fn with_keys(text: &str, name: fn(&str) -> String) -> String {
    let mut parts = text.split('{');
    let mut named = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (key, after) = part.split_once('}').unwrap_or(("", part));
        named += &name(key);
        named += after;
    }
    named
}

/// The built-ins a list offers.
pub struct Builtins<'a> {
    pub offered: Cow<'a, [Builtin]>,
    names: KeyNames,
}

impl<'a> Builtins<'a> {
    pub fn new(offered: impl Into<Cow<'a, [Builtin]>>, names: KeyNames) -> Self {
        Builtins {
            offered: offered.into(),
            names,
        }
    }
}

impl ActionSource for Builtins<'_> {
    fn actions(&self, query: Query<'_>, cx: &ActionContext) -> Vec<Action> {
        if query.trigger != Trigger::Palette {
            return Vec::new();
        }
        self.offered
            .iter()
            .map(|b| action(b, self.names, cx))
            .collect()
    }

    fn preview(&self, action: &Action, cx: &ActionContext) -> Option<Preview> {
        let builtin = self.offered.iter().find(|b| action.key == b.key())?;
        let hint = match (&cx.audience, builtin.hints_presence) {
            (Some(person), true) => Hint::from_presence(person),
            _ => None,
        };
        let facts = match (cx.now, builtin.shows_times) {
            (Some(now), true) => times(now),
            _ => Vec::new(),
        };
        Some(Preview {
            title: builtin.name.to_owned(),
            body: with_keys(builtin.description, self.names.shown),
            facts,
            hint,
        })
    }
}

/// The quick times to send at, then picking one.
fn times(now: time::PrimitiveDateTime) -> Vec<(&'static str, String)> {
    let quick = later_choices(now).into_iter().map(|c| (c.label, c.when));
    quick.chain([("Pick a time…", String::new())]).collect()
}

/// The keys that do something else while a command is being written: its chip takes ⇧Tab,
/// and ↑ edits your last message only from an empty box.
const NOT_WITH_A_COMMAND: [&str; 2] = ["shift-tab", "up"];

fn action(builtin: &Builtin, names: KeyNames, cx: &ActionContext) -> Action {
    let does = with_keys(builtin.description, names.spoken);
    Action {
        key: builtin.key(),
        section: Section::Commands,
        label: builtin.name.to_owned(),
        usage: None,
        detail: None,
        trailing: None,
        visual: Visual::Symbol(builtin.symbol),
        heading: None,
        spoken: format!("{}, {does}", builtin.name),
        keys: builtin
            .keys
            .filter(|k| !(cx.writing_command && NOT_WITH_A_COMMAND.contains(k))),
        terms: vec![builtin.name.to_owned()],
        also: builtin.words,
        effect: Effect::Run,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::sources::testing::{AS_WRITTEN, ask, in_channel, labels};
    use crate::composer::{Registry, SeenPresence};
    use yapp_domain::Status;

    const BOTH: [Builtin; 2] = [SEND_LATER, SEND_SILENTLY];

    #[test]
    fn every_built_in_is_listed() {
        let described = include_str!("builtins.rs")
            .lines()
            .filter(|line| line.starts_with("pub const ") && line.contains(": Builtin = "))
            .count();
        assert_eq!(EVERY_BUILTIN.len(), described);
        let ids: std::collections::HashSet<_> = EVERY_BUILTIN.iter().map(|b| b.id).collect();
        assert_eq!(ids.len(), described, "each once");
    }

    #[test]
    fn a_key_in_what_one_does_is_named_as_the_app_names_it() {
        let names = KeyNames {
            shown: |key| format!("<{key}>"),
            spoken: |key| format!("({key})"),
        };
        let builtins = Builtins::new(&EVERY_BUILTIN[..], names);
        let (query, cx) = (
            Query {
                trigger: Trigger::Palette,
                text: "",
            },
            in_channel(),
        );
        for action in builtins.actions(query, &cx) {
            let shown = builtins.preview(&action, &cx).expect("a preview").body;
            for text in [&action.spoken, &shown] {
                assert!(!text.contains(['{', '}', '⌘']), "{text}");
            }
            if action.key == GO_TO_MESSAGES.key() {
                assert!(action.spoken.contains("P pins, (mod-e) edits, M shows"));
                assert!(shown.contains("P pins, <mod-e> edits, M shows"));
            }
        }
    }

    #[test]
    fn built_ins_are_offered_in_the_palette() {
        let registry = Registry::new().with(Builtins::new(&BOTH[..], AS_WRITTEN));
        assert_eq!(
            labels(&ask(&registry, Trigger::Palette, "send")),
            ["Send later", "Send silently"]
        );
        assert_eq!(
            labels(&ask(&registry, Trigger::Palette, "sil")),
            ["Send silently"]
        );
        assert!(ask(&registry, Trigger::Command, "send").is_empty());
    }

    #[test]
    fn create_poll_is_found_by_poll_and_previews_what_it_does() {
        let registry = Registry::new().with(Builtins::new(vec![ATTACH, CREATE_POLL], AS_WRITTEN));
        let found = ask(&registry, Trigger::Palette, "poll");
        assert_eq!(labels(&found), ["Create poll"]);
        let poll = found.get(0).expect("offered");
        assert_eq!(poll.visual, Visual::Symbol(Symbol::Poll));
        let preview = registry.preview(poll, &in_channel()).expect("a preview");
        assert_eq!(preview.title, "Create poll");
        assert!(preview.body.contains("2 to 10 answers"), "{}", preview.body);
        assert!(preview.body.contains("/poll"), "{}", preview.body);
    }

    #[test]
    fn a_built_in_shows_its_picture_and_shortcut() {
        let registry = Registry::new().with(Builtins::new(vec![ATTACH, INSERT_EMOJI], AS_WRITTEN));
        let found = ask(&registry, Trigger::Palette, "attach");
        let attach = found.get(0).expect("offered");
        assert_eq!(attach.visual, Visual::Symbol(Symbol::Attach));
        assert_eq!(attach.keys, Some("mod-u"));
        assert_eq!(attach.key, ATTACH.key());
        assert_eq!(attach.effect, Effect::Run);
    }

    #[test]
    fn send_later_hints_from_presence_you_can_already_see() {
        let registry = Registry::new().with(Builtins::new(&BOTH[..], AS_WRITTEN));
        let later = ask(&registry, Trigger::Palette, "later")
            .get(0)
            .cloned()
            .expect("offered");
        let mut cx = in_channel();
        cx.audience = Some(SeenPresence {
            name: "Ann".into(),
            status: Status::Idle,
            back_at: Some(time::Time::from_hms(8, 30, 0).unwrap()),
        });
        let preview = registry.preview(&later, &cx).expect("a preview");
        assert_eq!(preview.title, "Send later");
        assert_eq!(preview.body, "Send this message at a time you pick.");
        assert_eq!(
            preview.hint.as_ref().map(Hint::line),
            Some("Ann is away until 08:30")
        );

        // No one in particular, or someone online: no hint, the same action.
        let plain = registry.preview(&later, &in_channel()).expect("a preview");
        assert_eq!(plain.hint, None);
        assert_eq!(
            plain.body, preview.body,
            "a hint never changes what it does"
        );
    }

    #[test]
    fn sending_later_previews_the_quick_times_from_the_clock() {
        let registry = Registry::new().with(Builtins::new(&BOTH[..], AS_WRITTEN));
        let actions = ask(&registry, Trigger::Palette, "send");
        let all: Vec<_> = actions.iter().cloned().collect();
        let (later, silently) = (&all[0], &all[1]);
        let mut cx = in_channel();
        cx.now = Some(time::macros::datetime!(2026-12-16 14:10));
        let facts = registry.preview(later, &cx).expect("a preview").facts;
        assert_eq!(
            facts,
            [
                ("Later today", "17:00".to_owned()),
                ("Tomorrow", "Thu 09:00".to_owned()),
                ("Monday", "09:00".to_owned()),
                ("Pick a time…", String::new()),
            ]
        );
        assert!(
            registry
                .preview(silently, &cx)
                .expect("a preview")
                .facts
                .is_empty()
        );
        let no_clock = registry.preview(later, &in_channel()).expect("a preview");
        assert!(no_clock.facts.is_empty());
    }

    /// Threads by keyboard (on-screen finding): "thread" in ⌘J finds starting one on
    /// the newest message and opening the latest, and the first names its shortcut.
    #[test]
    fn thread_finds_the_thread_actions() {
        let registry = Registry::new().with(Builtins::new(
            vec![REPLY_LAST, THREAD_LAST, OPEN_LATEST_THREAD],
            AS_WRITTEN,
        ));
        assert_eq!(
            labels(&ask(&registry, Trigger::Palette, "thread")),
            [
                "Reply in thread to the last message",
                "Open the latest thread"
            ]
        );
        assert_eq!(THREAD_LAST.keys, Some("mod-shift-t"));
    }

    /// #245 review: while a command is being written its chip takes ⇧Tab, so ⌘J
    /// doesn't offer ⇧Tab as the way to the messages then.
    #[test]
    fn the_messages_key_hides_while_a_command_takes_it() {
        let builtins = Builtins::new(vec![GO_TO_MESSAGES], AS_WRITTEN);
        let query = Query {
            trigger: Trigger::Palette,
            text: "messages",
        };
        let mut cx = in_channel();
        assert_eq!(builtins.actions(query, &cx)[0].keys, Some("shift-tab"));
        cx.writing_command = true;
        assert_eq!(builtins.actions(query, &cx)[0].keys, None);
    }

    /// #238: the message keys are found in ⌘J by what you'd look for.
    #[test]
    fn the_message_keys_are_found_by_name() {
        let registry =
            Registry::new().with(Builtins::new(vec![REPLY_LAST, GO_TO_MESSAGES], AS_WRITTEN));
        for asked in ["messages", "go to"] {
            assert!(
                labels(&ask(&registry, Trigger::Palette, asked)).contains(&"Go to the messages"),
                "{asked}"
            );
        }
    }

    #[test]
    fn only_actions_that_hint_get_a_hint() {
        let registry =
            Registry::new().with(Builtins::new(vec![SEND_SILENTLY, REPLY_LAST], AS_WRITTEN));
        let mut cx = in_channel();
        cx.audience = Some(SeenPresence {
            name: "Ann".into(),
            status: Status::DoNotDisturb,
            back_at: None,
        });
        for action in ask(&registry, Trigger::Palette, "").iter() {
            let preview = registry.preview(action, &cx).expect("a preview");
            assert_eq!(preview.hint, None, "{}", action.label);
        }
    }
}
