//! The suggestion lists over the composers (#142, #165): `@people`, `:emoji:` and
//! `/commands`, all from the composer's action engine (`yapp_client_core::composer`).
//! This view only builds the engine's sources from what the shell holds, routes the
//! list's keys, and draws the list as it looked before; what's offered, its order and
//! the highlight are the engine's. Commands follow #163's rules (`app_commands.rs`).

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::commands::builtin_commands;
use yapp_client_core::composer::sources::{AppCommands, BuiltinCommands, Emoji, People};
use yapp_client_core::composer::{
    Action, ActionContext, ActionKey, Effect, Empty, ListKey, ListOutcome, Registry, SeenPresence,
    Trigger, Visual, typed_prefix,
};

use crate::app_commands::Chosen;
use crate::command_chip::looking_for;
use crate::composer::{ComposeTarget, ComposerState};
use crate::keys;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::keycap::keycap;
use crate::ui::shortcut;

impl Shell {
    /// The sources the composers' lists draw on: who can read the open channel, emoji
    /// (the workspace's own too), the app's own commands, and the channel's apps'.
    pub(crate) fn suggestion_sources(&self, cx: &App) -> Registry<'_> {
        let mut registry = Registry::new();
        if let Some(people) = self.channel.and_then(|c| self.channel_people.get(&c)) {
            registry = registry.with(People {
                people,
                me: self.client.user_id(),
            });
        }
        let custom = self
            .emoji_here()
            .map(|set| set.by_name.keys().map(String::as_str).collect())
            .unwrap_or_default();
        registry = registry.with(Emoji {
            custom,
            tone: self.client.skin_tone(),
        });
        let here = ComposeTarget::Channel;
        let (events, games) = (
            self.may_make_event_in(here),
            self.may_ask_to_play_in(here, cx),
        );
        registry = registry.with(BuiltinCommands {
            commands: builtin_commands(false, events, games),
        });
        if let Some(commands) = self.commands_here() {
            registry = registry.with(AppCommands::new(commands));
        }
        registry
    }

    /// Where `target`'s composer writes, as the sources see it.
    pub(crate) fn action_context(&self, target: ComposeTarget) -> Option<ActionContext> {
        let mut action_cx = ActionContext::new(self.timeline_of(target)?);
        action_cx.chip = self.composer(target)?.model().chip().cloned();
        action_cx.now = Some(crate::local_time::now());
        action_cx.audience = self.audience_of(action_cx.channel());
        action_cx.only_app = self.composer(target)?.only_app;
        action_cx.writing_command = self.composer(target)?.command().is_some();
        Some(action_cx)
    }

    /// The one other person in a direct conversation, as you already see them (their
    /// name and the status beside it): all a hint may use (#165).
    fn audience_of(&self, channel: yapp_domain::ChannelId) -> Option<SeenPresence> {
        let direct = self.directs.iter().find(|d| d.id == channel)?;
        let [person] = direct.others.as_slice() else {
            return None;
        };
        Some(SeenPresence {
            name: crate::people::conversation_name(&direct.others),
            status: self.client.status_of(person.id),
            back_at: None,
        })
    }

    /// After a change or a caret move in `target`'s composer: the list for what's being
    /// typed at `cursor` in `text`, if any.
    pub(crate) fn suggest(
        &mut self,
        target: ComposeTarget,
        text: &str,
        cursor: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(action_cx) = self.action_context(target) else {
            return;
        };
        let Some(mut model) = self.composer_mut(target).map(ComposerState::take_model) else {
            return;
        };
        let was_open = model.suggesting().is_some();
        model.edit(
            text,
            cursor,
            &self.suggestion_sources(cx),
            &action_cx,
            &self.suggestion_recents,
        );
        let open = model.suggesting().is_some();
        if let Some(composer) = self.composer_mut(target) {
            composer.put_model(model, cx);
        }
        if was_open || open {
            cx.notify();
        }
    }

    /// A key for the list open over `target`'s composer (↑ ↓ Home End Tab Enter).
    pub(crate) fn list_key(
        &mut self,
        target: ComposeTarget,
        key: ListKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A command's form takes Tab, and ↑ ↓ on a pick; its options' pills too.
        if self.form_key(target, key, window, cx) || self.options_key(target, key, window, cx) {
            return;
        }
        // Tab on a misspelt `/name` fixes it to the one it's close to.
        let listing = self.composer(target).is_some_and(ComposerState::suggesting);
        if key == ListKey::Tab && !listing && self.fix_command_typo(target, cx) {
            return;
        }
        let Some(list) = self
            .composer_mut(target)
            .and_then(ComposerState::suggestions_mut)
        else {
            if key == ListKey::Tab {
                self.step_control(true, window, cx);
            }
            return;
        };
        // What Tab and Enter do with commands is #163's: they may ask which one.
        if list.session().trigger == Trigger::Command {
            match (key, target) {
                (ListKey::Enter, ComposeTarget::Channel) => return self.submit(window, cx),
                (ListKey::Enter, ComposeTarget::Thread) => {
                    return self.submit_in(target, false, window, cx);
                }
                (ListKey::Tab, _) => return self.complete_command(target, window, cx),
                _ => {}
            }
        }
        match list.key(key) {
            ListOutcome::Moved => cx.notify(),
            ListOutcome::Pick(at) => self.pick_suggestion(target, at, window, cx),
            ListOutcome::Close => {
                if let Some(composer) = self.composer_mut(target) {
                    composer.stop_suggesting(cx);
                }
                cx.notify();
            }
            ListOutcome::Unhandled if key == ListKey::Enter => match target {
                ComposeTarget::Channel => self.submit(window, cx),
                ComposeTarget::Thread => self.submit_in(target, false, window, cx),
            },
            ListOutcome::Unhandled => {}
        }
    }

    /// Use the item at `index` of `target`'s list: picked with Tab or Enter, or clicked.
    /// A click on a command is the person's pick, even where apps share its name.
    fn pick_suggestion(
        &mut self,
        target: ComposeTarget,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let Some(list) = composer.suggestions().cloned() else {
            return;
        };
        composer.stop_suggesting(cx);
        let Some(action) = list.get(index).cloned() else {
            return;
        };
        match action.effect {
            Effect::Insert(typed) => {
                let range = list.session().range.clone();
                composer
                    .input
                    .update(cx, |c, cx| c.replace(range, &typed, cx));
                self.note_pick(action.key);
            }
            Effect::UseCommand(picked) => {
                let found = Chosen::find(&picked, self.commands_in(target, cx));
                if let Some(command) = found {
                    self.use_command(target, command, window, cx);
                }
            }
            // Nothing these lists offer runs on its own yet (the palette is next).
            Effect::Run => {}
        }
        cx.notify();
    }

    /// `key` was just picked: it ranks higher from now on.
    pub(crate) fn note_pick(&mut self, key: ActionKey) {
        self.suggestion_recents.note(key);
        self.keep_picks();
    }

    /// Keep what you picked lately on this device, for after a restart.
    pub(crate) fn keep_picks(&self) {
        // Recents are a convenience: a failed write only loses this one.
        let _ = self.client.keep_recent_picks(&self.suggestion_recents);
    }

    /// The pointer is over the item at `index` of `target`'s list.
    fn hover_suggestion(&mut self, target: ComposeTarget, index: usize, cx: &mut Context<Self>) {
        let moved = self
            .composer_mut(target)
            .and_then(ComposerState::suggestions_mut)
            .is_some_and(|list| list.hover(index));
        if moved {
            cx.notify();
        }
    }

    /// The list over `target`'s composer, if one is open: click an item (or press Tab or
    /// Enter for the one highlighted) to use it.
    pub(crate) fn render_suggestions(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let list = self.composer(target)?.suggestions()?;
        let t = self.theme;
        let c = t.colors;
        let trigger = list.session().trigger;
        let highlighted = list.highlighted();
        let query = list.session().query.clone();
        let headed = trigger == Trigger::Command && !list.choosing();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut i = 0;
        for group in list.suggestions().groups() {
            // Commands sit under their headings: "Built in", then each app's.
            if headed {
                rows.push(
                    crate::ui::section_label::section_label(group.title().to_owned(), &t)
                        .px(Theme::space(2))
                        .pt(px(4.0))
                        .into_any_element(),
                );
            }
            for action in &group.actions {
                let lit = highlighted == Some(i);
                let row = self.suggestion_row(target, i, lit, cx);
                let row = match trigger {
                    Trigger::Emoji => row
                        .gap(Theme::space(1))
                        .child(div().text_size(px(t.size.body)).child(self.visual(action)))
                        .child(
                            div()
                                .text_size(px(t.size.caption))
                                .text_color(c.muted)
                                .child(action.label.clone()),
                        ),
                    Trigger::Command => command_row(row, action, &query, headed, &t),
                    Trigger::Mention | Trigger::Palette => row
                        .gap(Theme::space(2))
                        .child(div().text_size(px(t.size.body)).child(action.label.clone()))
                        .children(action.detail.clone().map(|detail| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(t.size.caption))
                                .text_color(c.muted)
                                .child(detail)
                        }))
                        .children(action.trailing.clone().map(|trailing| {
                            div()
                                .text_size(px(t.size.caption))
                                .text_color(c.muted)
                                .child(trailing)
                        })),
                };
                rows.push(row.into_any_element());
                i += 1;
            }
        }
        let footer = (trigger == Trigger::Command && !list.suggestions().is_empty())
            .then(|| command_list_footer(&t));
        let empty = (list.empty())
            .map(|why| self.render_no_commands(why, self.looking_for_commands(target)));
        let (name, bg) = match trigger {
            Trigger::Mention => ("Matching people", c.bg),
            Trigger::Emoji => ("Matching emoji", c.bg),
            Trigger::Command if list.choosing() => ("Commands with this name", c.panel),
            Trigger::Command => ("Matching commands", c.panel),
            Trigger::Palette => ("Actions", c.bg),
        };
        Some(
            div()
                .id("suggestions")
                .role(Role::ListBox)
                .aria_label(name)
                .flex()
                .map(|d| match trigger {
                    // Emoji sit side by side, as a row of choices.
                    Trigger::Emoji => d.flex_wrap(),
                    _ => d.flex_col(),
                })
                .gap(px(2.0))
                .mb(Theme::space(1))
                .p(px(2.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(bg)
                .children(rows)
                .children(empty)
                .children(footer)
                .into_any_element(),
        )
    }

    /// One row of `target`'s list, the `index`th: lit when highlighted, used on a
    /// click, highlighted under the pointer.
    fn suggestion_row(
        &self,
        target: ComposeTarget,
        index: usize,
        lit: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        let c = t.colors;
        let spoken = (self.composer(target))
            .and_then(|c| c.suggestions())
            .and_then(|l| l.get(index))
            .map(|a| SharedString::from(a.spoken.clone()))
            .unwrap_or_default();
        div()
            .id(("suggestion", index))
            .role(Role::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(lit)
            .map(reachable)
            .flex()
            .items_center()
            .px(Theme::space(2))
            .py(px(2.0))
            .rounded(px(t.radius.sm))
            .cursor_pointer()
            .when(lit, |d| d.bg(c.hover))
            .focus_visible(|s| s.border_1().border_color(c.focus_ring))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hover_suggestion(target, index, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick_suggestion(target, index, window, cx);
                this.focus_composer_of(target, window, cx);
            }))
    }

    /// The row a `/` list shows when no command matches, so commands never seem broken:
    /// where to look instead, or how to post a slash. While `looking` for the ones there
    /// are now, none is denied.
    fn render_no_commands(&self, why: Empty, looking: bool) -> AnyElement {
        let t = self.theme;
        let line = match why {
            Empty::NoCommands if looking => "Looking for commands…".to_owned(),
            Empty::NoSuchCommand(name) if looking => looking_for(&name),
            Empty::NoCommands => {
                format!(
                    "No commands here yet · {} for actions",
                    shortcut::label(keys::ACTIONS.shown())
                )
            }
            Empty::NoSuchCommand(name) => format!("No command /{name} · // sends a slash"),
        };
        div()
            .id("no-commands")
            .role(Role::Status)
            .aria_label(SharedString::from(line.clone()))
            .px(Theme::space(2))
            .py(px(4.0))
            .text_size(px(t.size.caption))
            .text_color(t.colors.muted)
            .child(line)
            .into_any_element()
    }

    /// The picture for `action`, where the list shows one (emoji).
    fn visual(&self, action: &Action) -> AnyElement {
        let t = self.theme;
        match &action.visual {
            Visual::Emoji(glyph) => crate::flags::word(glyph).into_any_element(),
            Visual::CustomEmoji(name) => match self.emoji_here().and_then(|set| set.image(name)) {
                Some(path) => img(path).size(px(t.size.body * 1.3)).into_any_element(),
                None => div().into_any_element(),
            },
            Visual::Person(_) | Visual::Symbol(_) | Visual::App(_) | Visual::None => {
                div().into_any_element()
            }
        }
    }
}

/// A command's row in the `/` list: its name with what's typed of it lit, what it takes
/// in type, and what it does. Under an app's heading the app needn't be said again;
/// in a choice between apps sharing a name, it's what tells them apart.
fn command_row(
    row: gpui::Stateful<gpui::Div>,
    action: &Action,
    query: &str,
    headed: bool,
    t: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let c = t.colors;
    let name = action.label.strip_prefix('/').unwrap_or(&action.label);
    let typed = typed_prefix(query, name);
    let (lit, rest) = name.split_at(typed);
    row.gap(Theme::space(2))
        .py(px(4.0))
        .child(crate::composer_palette::action_visual(&action.visual, t))
        .child(
            div()
                .flex_none()
                .flex()
                .text_size(px(t.size.body))
                .child(
                    div()
                        .text_color(c.accent_text)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(format!("/{lit}")),
                )
                .child(div().text_color(c.text).child(rest.to_owned())),
        )
        .children(action.usage.clone().map(|usage| {
            div()
                .flex_none()
                .font_family(crate::rich_text::MONO)
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(usage)
        }))
        .children(action.detail.clone().map(|detail| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(t.size.caption))
                .text_color(c.muted)
                .child(detail)
        }))
        .when(!headed, |d| {
            d.children(action.trailing.clone().map(|trailing| {
                div()
                    .flex_none()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(trailing)
            }))
        })
}

/// The keys of the `/` list, one line under it.
fn command_list_footer(t: &Theme) -> AnyElement {
    use crate::command_chip::key_hint;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(Theme::space(3))
        .mt(px(2.0))
        .px(Theme::space(2))
        .pt(px(6.0))
        .pb(px(4.0))
        .border_t_1()
        .border_color(t.colors.line)
        .child(
            key_hint(keys::PALETTE_UP.shown(), "", t)
                .child(keycap(keys::PALETTE_DOWN.shown(), t))
                .child("choose"),
        )
        .child(key_hint(keys::FILL_IN.shown(), "fill in", t))
        .child(key_hint(keys::SEND.shown(), "run", t))
        .child(key_hint(keys::LEAVE_TEXT.shown(), "close", t))
        .into_any_element()
}
