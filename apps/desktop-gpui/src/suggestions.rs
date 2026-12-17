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
use yapp_client_core::commands::BUILTIN_COMMANDS;
use yapp_client_core::composer::sources::{AppCommands, BuiltinCommands, Emoji, People};
use yapp_client_core::composer::{
    Action, ActionContext, Effect, Empty, ListKey, ListOutcome, Registry, Section, SeenPresence,
    Trigger, Visual,
};

use crate::app_commands::Chosen;
use crate::composer::{ComposeTarget, ComposerState};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::shortcut;

impl Shell {
    /// The sources the composers' lists draw on: who can read the open channel, emoji
    /// (the workspace's own too), the app's own commands, and the channel's apps'.
    pub(crate) fn suggestion_sources(&self) -> Registry<'_> {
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
        registry = registry.with(BuiltinCommands {
            commands: BUILTIN_COMMANDS,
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
            &self.suggestion_sources(),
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
        // A command's form takes Tab, and ↑ ↓ on a pick.
        if self.form_key(target, key, window, cx) {
            return;
        }
        let Some(list) = self
            .composer_mut(target)
            .and_then(ComposerState::suggestions_mut)
        else {
            return;
        };
        // What Tab and Enter do with commands is #163's: they may ask which one.
        if list.session().trigger == Trigger::Command {
            match (key, target) {
                (ListKey::Enter, ComposeTarget::Channel) => return self.submit(window, cx),
                (ListKey::Enter, ComposeTarget::Thread) => {
                    return self.submit_in_thread(window, cx);
                }
                (ListKey::Tab, _) => return self.complete_command(target, cx),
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
                self.suggestion_recents.note(action.key);
            }
            Effect::UseCommand(picked) => {
                let found = Chosen::find(&picked, self.commands_in(target));
                if let Some(command) = found {
                    self.use_command(target, command, cx);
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
        let sections: Vec<Option<Section>> = list
            .suggestions()
            .iter()
            .scan(None, |last, action| {
                let starts = *last != Some(action.section);
                *last = Some(action.section);
                Some(starts.then_some(action.section))
            })
            .collect();
        let headed = trigger == Trigger::Command && !list.choosing();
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
                    .when(trigger == Trigger::Command, |d| {
                        d.child(crate::composer_palette::action_visual(&action.visual, &t))
                    })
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
        // Commands are grouped under their headings: "Built in", then each app's.
        let rows: Vec<AnyElement> = rows
            .zip(sections)
            .flat_map(|(row, starts)| {
                let heading = starts.filter(|_| headed).map(|section| {
                    crate::ui::section_label::section_label(section.title(), &t)
                        .px(Theme::space(2))
                        .pt(px(4.0))
                        .into_any_element()
                });
                heading.into_iter().chain([row.into_any_element()])
            })
            .collect();
        let empty = list.empty().map(|why| self.render_no_commands(why));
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
                .into_any_element(),
        )
    }

    /// The row a `/` list shows when no command matches, so commands never seem broken:
    /// where to look instead, or how to post a slash.
    fn render_no_commands(&self, why: Empty) -> AnyElement {
        let t = self.theme;
        let line = match why {
            Empty::NoCommands => {
                format!(
                    "No commands here yet · {} for actions",
                    shortcut::label("mod-j")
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
