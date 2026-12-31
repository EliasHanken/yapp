//! The ⌘J palette (#165 step b): one list of everything the composer can do, searched
//! by name. Scope tabs narrow it (All, Commands, Apps on ⌘1–3; AI waits for AI), recent
//! picks come first, and the highlighted action shows its preview beside the list.
//! What running an action does is the caller's: this says which one, and how.

use super::action::{Action, ActionKey, Effect};
use super::context::{ActionContext, Chip};
use super::list::{ListKey, ListNav, ListOutcome, Start};
use super::preview::Preview;
use super::recents::Recents;
use super::registry::{Registry, Suggestions};
use super::scope::Scope;
use super::source::{Query, Trigger};

/// What a key did in the palette.
#[derive(Debug, Clone, PartialEq)]
pub enum PaletteOutcome {
    /// The highlight moved.
    Moved,
    /// Run this action (the palette closes).
    Run(Action),
    /// Put this command in the composer to fill in its arguments (the palette closes).
    Fill(Action),
    Close,
    /// Not the palette's key.
    Unhandled,
}

/// The open palette.
#[derive(Debug, Clone)]
pub struct Palette {
    query: String,
    scope: Scope,
    found: Suggestions,
    nav: ListNav<ActionKey>,
}

impl Palette {
    /// The scope tabs, in order (⌘1 is the first). AI joins when there is AI.
    pub const TABS: [Scope; 3] = [Scope::All, Scope::Commands, Scope::Apps];

    /// Open on everything, nothing typed, the first action highlighted.
    pub fn open(registry: &Registry<'_>, cx: &ActionContext, recents: &Recents) -> Palette {
        let found = search("", Scope::All, registry, cx, recents);
        Palette {
            query: String::new(),
            scope: Scope::All,
            nav: ListNav::new(found.keys(), Start::First),
            found,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn scope(&self) -> Scope {
        self.scope
    }

    pub fn suggestions(&self) -> &Suggestions {
        &self.found
    }

    /// The index of the highlighted action.
    pub fn highlighted(&self) -> Option<usize> {
        self.nav.highlighted()
    }

    pub fn highlighted_action(&self) -> Option<&Action> {
        self.found.get(self.nav.highlighted()?)
    }

    /// The query is now `text`: search again, highlighting the first match.
    pub fn set_query(
        &mut self,
        text: &str,
        registry: &Registry<'_>,
        cx: &ActionContext,
        recents: &Recents,
    ) {
        text.clone_into(&mut self.query);
        self.search_anew(registry, cx, recents);
    }

    /// Show `scope`'s actions only.
    pub fn set_scope(
        &mut self,
        scope: Scope,
        registry: &Registry<'_>,
        cx: &ActionContext,
        recents: &Recents,
    ) {
        self.scope = scope;
        self.search_anew(registry, cx, recents);
    }

    /// ⌘`digit`: the scope on that tab, if there is one. Returns whether it switched.
    pub fn scope_tab(
        &mut self,
        digit: u8,
        registry: &Registry<'_>,
        cx: &ActionContext,
        recents: &Recents,
    ) -> bool {
        let tab = usize::from(digit)
            .checked_sub(1)
            .and_then(|i| Palette::TABS.get(i));
        match tab {
            Some(&scope) => {
                self.set_scope(scope, registry, cx, recents);
                true
            }
            None => false,
        }
    }

    /// What the sources offer changed (commands arrived): search again, keeping the
    /// highlight on the same action if it's still there.
    pub fn refresh(&mut self, registry: &Registry<'_>, cx: &ActionContext, recents: &Recents) {
        self.found = search(&self.query, self.scope, registry, cx, recents);
        self.nav.refresh(self.found.keys());
    }

    fn search_anew(&mut self, registry: &Registry<'_>, cx: &ActionContext, recents: &Recents) {
        self.found = search(&self.query, self.scope, registry, cx, recents);
        self.nav.reset(self.found.keys());
    }

    /// A key while the palette is open. Running or filling notes the action as recent.
    pub fn key(&mut self, key: ListKey, recents: &mut Recents) -> PaletteOutcome {
        match key {
            ListKey::Escape => PaletteOutcome::Close,
            ListKey::Enter => self.run(self.nav.highlighted(), recents),
            ListKey::Tab => match self.highlighted_action() {
                Some(action) if fills(action) => self.run(self.nav.highlighted(), recents),
                _ => PaletteOutcome::Unhandled,
            },
            _ => match self.nav.key(key) {
                ListOutcome::Moved => PaletteOutcome::Moved,
                _ => PaletteOutcome::Unhandled,
            },
        }
    }

    /// The pointer is over the action at `index`.
    pub fn hover(&mut self, index: usize) {
        self.nav.hover(index);
    }

    /// The action at `index` was clicked: run it.
    pub fn pick(&mut self, index: usize, recents: &mut Recents) -> PaletteOutcome {
        self.run(Some(index), recents)
    }

    fn run(&self, index: Option<usize>, recents: &mut Recents) -> PaletteOutcome {
        let Some(action) = index.and_then(|i| self.found.get(i)) else {
            return PaletteOutcome::Unhandled;
        };
        recents.note(action.key.clone());
        if fills(action) {
            PaletteOutcome::Fill(action.clone())
        } else {
            PaletteOutcome::Run(action.clone())
        }
    }

    /// What the highlighted action would do.
    pub fn preview(&self, registry: &Registry<'_>, cx: &ActionContext) -> Option<Preview> {
        registry.preview(self.highlighted_action()?, cx)
    }
}

/// Whether picking `action` puts something in the composer to finish, rather than
/// doing it.
fn fills(action: &Action) -> bool {
    matches!(action.effect, Effect::UseCommand(_) | Effect::Insert(_))
}

fn search(
    text: &str,
    scope: Scope,
    registry: &Registry<'_>,
    cx: &ActionContext,
    recents: &Recents,
) -> Suggestions {
    let query = Query {
        trigger: Trigger::Palette,
        text,
    };
    registry.suggest(query, cx, recents, scope)
}

/// The chip in the palette's header: where the action applies, and what the draft is
/// (`# general · replying to Markus`).
pub fn context_label(place: &str, chip: Option<&Chip>, in_thread: bool) -> String {
    let what = match chip {
        Some(Chip::Reply(answer)) => {
            let who = &answer.message.author;
            Some(match answer.thread_root() {
                Some(_) => format!("replying to {who} in a thread"),
                None => format!("replying to {who}"),
            })
        }
        Some(Chip::Edit(_)) => Some("editing".to_owned()),
        None => in_thread.then(|| "thread".to_owned()),
    };
    match what {
        Some(what) => format!("{place} · {what}"),
        None => place.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::sources::testing::{AS_WRITTEN, command, in_channel, labels};
    use crate::composer::sources::{
        ATTACH, AppCommands, Builtins, EDIT_LAST, INSERT_EMOJI, REPLY_LAST, SEND_LATER,
    };
    use crate::composer::{Answer, ChipMessage, Section};
    use yapp_domain::MessageId;
    use yapp_protocol::interactions::CommandDto;

    fn registry(commands: &[CommandDto]) -> Registry<'_> {
        Registry::new()
            .with(Builtins::new(
                vec![ATTACH, INSERT_EMOJI, EDIT_LAST, REPLY_LAST],
                AS_WRITTEN,
            ))
            .with(AppCommands::new(commands))
            .limit(20)
    }

    fn open(registry: &Registry<'_>, recents: &Recents) -> Palette {
        Palette::open(registry, &in_channel(), recents)
    }

    #[test]
    fn it_opens_on_everything_with_the_first_highlighted() {
        let commands = [command("poll", "Poll")];
        let registry = registry(&commands);
        let palette = open(&registry, &Recents::default());
        assert_eq!(palette.query(), "");
        assert_eq!(palette.scope(), Scope::All);
        assert_eq!(
            labels(palette.suggestions()),
            [
                "Attach a file",
                "Insert emoji",
                "Edit your last message",
                "Reply to the last message",
                "/poll"
            ]
        );
        assert_eq!(palette.highlighted(), Some(0));
        assert_eq!(
            palette.highlighted_action().map(|a| a.label.as_str()),
            Some("Attach a file")
        );
    }

    #[test]
    fn typing_searches_and_highlights_the_best_match() {
        let commands = [command("poll", "Poll")];
        let registry = registry(&commands);
        let recents = Recents::default();
        let mut palette = open(&registry, &recents);
        palette.key(ListKey::Down, &mut Recents::default());
        palette.set_query("re", &registry, &in_channel(), &recents);
        assert_eq!(palette.query(), "re");
        // Its name says it; the others only through other words people use.
        assert_eq!(
            labels(palette.suggestions()),
            ["Reply to the last message", "Insert emoji"]
        );
        assert_eq!(palette.highlighted(), Some(0));
        palette.set_query("zzz", &registry, &in_channel(), &recents);
        assert!(palette.suggestions().is_empty());
        assert_eq!(palette.highlighted_action(), None);
    }

    #[test]
    fn cmd_1_to_3_switch_scope_and_there_is_no_ai_tab_yet() {
        let commands = [command("poll", "Poll")];
        let registry = registry(&commands);
        let recents = Recents::default();
        let cx = in_channel();
        let mut palette = open(&registry, &recents);
        assert!(palette.scope_tab(3, &registry, &cx, &recents));
        assert_eq!(palette.scope(), Scope::Apps);
        assert_eq!(labels(palette.suggestions()), ["/poll"]);
        assert!(palette.scope_tab(2, &registry, &cx, &recents));
        assert_eq!(palette.scope(), Scope::Commands);
        assert!(
            palette
                .suggestions()
                .iter()
                .all(|a| a.section == Section::Commands)
        );
        assert!(!palette.scope_tab(4, &registry, &cx, &recents), "no AI tab");
        assert_eq!(palette.scope(), Scope::Commands);
        assert!(palette.scope_tab(1, &registry, &cx, &recents));
        assert_eq!(palette.suggestions().len(), 5);
        assert_eq!(Palette::TABS.len(), 3);
    }

    #[test]
    fn enter_runs_the_highlighted_action_and_remembers_it() {
        let registry = registry(&[]);
        let mut recents = Recents::default();
        let mut palette = open(&registry, &recents);
        assert_eq!(
            palette.key(ListKey::Down, &mut recents),
            PaletteOutcome::Moved
        );
        let PaletteOutcome::Run(action) = palette.key(ListKey::Enter, &mut recents) else {
            panic!("runs")
        };
        assert_eq!(action.key, INSERT_EMOJI.key());

        // Next time it's first, under Recent.
        let palette = open(&registry, &recents);
        assert_eq!(palette.suggestions().groups()[0].section, Section::Recent);
        assert_eq!(
            palette.highlighted_action().map(|a| a.key.clone()),
            Some(INSERT_EMOJI.key())
        );
    }

    #[test]
    fn a_command_is_filled_in_by_enter_or_tab_and_tab_does_nothing_to_the_rest() {
        let commands = [command("poll", "Poll")];
        let registry = registry(&commands);
        let mut recents = Recents::default();
        let cx = in_channel();
        let mut palette = open(&registry, &recents);
        assert_eq!(
            palette.key(ListKey::Tab, &mut recents),
            PaletteOutcome::Unhandled
        );
        palette.set_query("poll", &registry, &cx, &recents);
        for key in [ListKey::Enter, ListKey::Tab] {
            let PaletteOutcome::Fill(action) = palette.key(key, &mut recents) else {
                panic!("fills")
            };
            assert!(matches!(action.effect, Effect::UseCommand(_)));
        }
    }

    #[test]
    fn esc_closes_and_enter_on_nothing_does_nothing() {
        let registry = registry(&[]);
        let mut recents = Recents::default();
        let mut palette = open(&registry, &recents);
        palette.set_query("zzz", &registry, &in_channel(), &recents);
        assert_eq!(
            palette.key(ListKey::Enter, &mut recents),
            PaletteOutcome::Unhandled
        );
        assert_eq!(
            palette.key(ListKey::Escape, &mut recents),
            PaletteOutcome::Close
        );
    }

    #[test]
    fn clicking_runs_that_action() {
        let registry = registry(&[]);
        let mut recents = Recents::default();
        let mut palette = open(&registry, &recents);
        palette.hover(3);
        assert_eq!(
            palette.highlighted_action().map(|a| a.key.clone()),
            Some(REPLY_LAST.key())
        );
        let PaletteOutcome::Run(action) = palette.pick(2, &mut recents) else {
            panic!("runs")
        };
        assert_eq!(action.key, EDIT_LAST.key());
        assert_eq!(palette.pick(99, &mut recents), PaletteOutcome::Unhandled);
    }

    #[test]
    fn new_commands_keep_the_highlight_where_it_was() {
        let recents = Recents::default();
        let cx = in_channel();
        let mut palette = open(&registry(&[]), &recents);
        palette.hover(2);
        let commands = [command("poll", "Poll")];
        palette.refresh(&registry(&commands), &cx, &recents);
        assert_eq!(palette.suggestions().len(), 5);
        assert_eq!(
            palette.highlighted_action().map(|a| a.key.clone()),
            Some(EDIT_LAST.key())
        );
    }

    #[test]
    fn the_preview_is_the_highlighted_actions() {
        let registry = Registry::new().with(Builtins::new(vec![ATTACH, SEND_LATER], AS_WRITTEN));
        let recents = Recents::default();
        let cx = in_channel();
        let mut palette = Palette::open(&registry, &cx, &recents);
        let preview = palette.preview(&registry, &cx).expect("a preview");
        assert_eq!(preview.title, "Attach a file");
        palette.hover(1);
        let preview = palette.preview(&registry, &cx).expect("a preview");
        assert_eq!(preview.title, "Send later");
        palette.set_query("zzz", &registry, &cx, &recents);
        assert_eq!(palette.preview(&registry, &cx), None);
    }

    #[test]
    fn the_context_chip_says_where_and_what() {
        let markus = ChipMessage {
            id: MessageId::new(),
            author: "Markus".into(),
            snippet: "hi".into(),
        };
        assert_eq!(context_label("# general", None, false), "# general");
        assert_eq!(
            context_label(
                "# general",
                Some(&Chip::Reply(Answer::here(markus.clone()))),
                false
            ),
            "# general · replying to Markus"
        );
        let in_thread = Answer::with_thread(markus.clone(), markus.id, true);
        assert_eq!(
            context_label("# general", Some(&Chip::Reply(in_thread)), false),
            "# general · replying to Markus in a thread"
        );
        assert_eq!(
            context_label("# general", Some(&Chip::Edit(markus)), false),
            "# general · editing"
        );
        assert_eq!(context_label("# general", None, true), "# general · thread");
    }
}
