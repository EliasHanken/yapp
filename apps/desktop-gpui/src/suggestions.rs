//! The suggestion lists over the composers (#142, #165): `@people`, `:emoji:` and
//! `/commands`, all from the composer's action engine (`yapp_client_core::composer`).
//! This view only builds the engine's sources from what the shell holds, routes the
//! list's keys, and draws the list as it looked before; what's offered, its order and
//! the highlight are the engine's. Commands follow #163's rules (`app_commands.rs`).

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, img,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::composer::sources::{AppCommands, Emoji, People};
use yapp_client_core::composer::{
    Action, ActionContext, Chip, Effect, ListKey, ListOutcome, Registry, Suggesting, Trigger,
    Visual,
};

use crate::composer::{ComposeTarget, ComposerState};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

impl Shell {
    /// The sources the composers' lists draw on: who can read the open channel, emoji
    /// (the workspace's own too), and the channel's apps' commands.
    fn suggestion_sources(&self) -> Registry<'_> {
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
        if let Some(commands) = self.commands_here() {
            registry = registry.with(AppCommands { commands });
        }
        registry
    }

    /// Where `target`'s composer writes, as the sources see it.
    fn action_context(&self, target: ComposeTarget) -> Option<ActionContext> {
        let mut action_cx = ActionContext::new(self.timeline_of(target)?);
        action_cx.chip = self
            .composer(target)?
            .replying_to
            .as_ref()
            .map(|r| Chip::Reply(r.id));
        Some(action_cx)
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
        let Some(before) = self
            .composer_mut(target)
            .map(ComposerState::take_suggestions)
        else {
            return;
        };
        let was_open = before.is_some();
        let list = Suggesting::update(
            before,
            text,
            cursor,
            &self.suggestion_sources(),
            &action_cx,
            &self.suggestion_recents,
        );
        let open = list.is_some();
        if let Some(composer) = self.composer_mut(target) {
            composer.show(list, cx);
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
        let Some(list) = self
            .composer_mut(target)
            .and_then(ComposerState::suggestions_mut)
        else {
            return;
        };
        // What Tab and Enter do with commands is #163's: they may ask which app.
        if list.session().trigger == Trigger::Command {
            match key {
                ListKey::Enter => return self.submit(window, cx),
                ListKey::Tab => return self.complete_command(cx),
                _ => {}
            }
        }
        match list.key(key) {
            ListOutcome::Moved => cx.notify(),
            ListOutcome::Pick(at) => self.pick_suggestion(target, at, cx),
            ListOutcome::Close => {
                if let Some(composer) = self.composer_mut(target) {
                    composer.stop_suggesting(cx);
                }
                cx.notify();
            }
            ListOutcome::Unhandled if key == ListKey::Enter => match target {
                ComposeTarget::Channel => self.submit(window, cx),
                ComposeTarget::Thread => self.submit_in_thread(window, cx),
            },
            ListOutcome::Unhandled => {}
        }
    }

    /// Use the item at `index` of `target`'s list: picked with Tab or Enter, or clicked.
    /// A click on a command is the person's pick, even where apps share its name.
    fn pick_suggestion(&mut self, target: ComposeTarget, index: usize, cx: &mut Context<Self>) {
        let Some(composer) = self.composer_mut(target) else {
            return;
        };
        let Some(list) = composer.take_suggestions() else {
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
                self.suggestion_recents.note(action.key);
            }
            Effect::UseCommand(picked) => {
                let commands = self.commands_here().unwrap_or_default();
                if let Some(command) = picked.find_in(commands).cloned() {
                    self.use_command_match(&command, cx);
                }
            }
            // Nothing these lists offer runs on its own yet (the palette is next).
            Effect::Run => {}
        }
        cx.notify();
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
        let rows = list.suggestions().iter().enumerate().map(|(i, action)| {
            let lit = highlighted == Some(i);
            let row = div()
                .id(("suggestion", i))
                .role(Role::ListBoxOption)
                .aria_label(SharedString::from(action.spoken.clone()))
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
                        this.hover_suggestion(target, i, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_suggestion(target, i, cx);
                    this.focus_composer_of(target, window, cx);
                }));
            match trigger {
                Trigger::Emoji => row
                    .gap(Theme::space(1))
                    .child(div().text_size(px(t.size.body)).child(self.visual(action)))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(action.label.clone()),
                    ),
                Trigger::Mention | Trigger::Command | Trigger::Palette => row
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
            }
        });
        let (name, bg) = match trigger {
            Trigger::Mention => ("Matching people", c.bg),
            Trigger::Emoji => ("Matching emoji", c.bg),
            Trigger::Command if list.choosing() => ("Apps with this command", c.panel),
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
                .into_any_element(),
        )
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
            Visual::Person(_) | Visual::None => div().into_any_element(),
        }
    }
}
