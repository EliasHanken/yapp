//! The ⇧⌘J palette over the composer (#165 step b): everything the composer can do and,
//! after it, everything the rest of the app can (`palette`), searched by name. What's
//! offered, the order, the scopes and the preview are the engine's
//! (`yapp_client_core::composer::Palette`); this view builds its sources from what the
//! shell holds, routes keys, runs the action picked and draws the card above the
//! composer. Esc or a press outside closes it and the caret goes back.

use gpui::{
    AnyElement, App, AppContext as _, BoxShadow, ClickEvent, Context, Div, Entity, Focusable as _,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _,
    Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, actions, deferred, div, point, prelude::FluentBuilder as _, px, relative,
};
use yapp_client_core::commands::args_of;
use yapp_client_core::composer::sources::{
    ATTACH, AppCommands, Builtin, Builtins, CREATE_EVENT, CREATE_POLL, EDIT_LAST, GIF,
    GO_TO_MESSAGES, INSERT_EMOJI, KeyNames, MENTION, OPEN_LATEST_THREAD, PLAY_GAME, REPLY_LAST,
    SEND_LATER, SEND_SILENTLY, START_PRIVATE_ROOM, START_ROOM, STICKER, THREAD_LAST,
};
use yapp_client_core::composer::{
    Action, Effect, ListKey, Palette, PaletteOutcome, Preview, Registry, Symbol, Visual,
    context_label,
};

use crate::app_commands::Chosen;
use crate::composer::ComposeTarget;
use crate::emoji_picker::EmojiTarget;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::message_actions::last_editable;
use crate::palette::{AppWide, Command, Here};
use crate::popover::{may_click, pressed_at};
use crate::shell::{Shell, input_colors};
use crate::text_input::{Cancel, Changed, Navigate, TextInput};
use crate::theme::Theme;
use crate::ui::above::above;
use crate::ui::gliding::{Look, here, pill, words};
use crate::ui::keycap::keycap;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::section_label::section_label;
use crate::ui::shortcut;

actions!(composer_palette, [PaletteUp, PaletteDown, PaletteTab]);

/// ⌘1–3 in the palette: the scope on that tab.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = composer_palette, no_json)]
pub struct PaletteScope {
    pub digit: u8,
}

/// The key context the palette's keys are bound in.
pub(crate) const CONTEXT: &str = "ComposerPalette";

/// How far back "Edit your last message" looks, as ↑ does.
const LOOKBACK: usize = 50;

/// The most it lists: room for all of the app's own actions and a workspace's apps'.
const MOST: usize = 120;

/// The open palette.
pub(crate) struct ActionsPalette {
    model: Palette,
    input: Entity<TextInput>,
    /// The composer it acts on.
    pub(crate) target: ComposeTarget,
    /// The app's own actions that work here, decided when it opened.
    offered: Vec<Builtin>,
    /// What decides which of the rest of the app's actions work, as it opened.
    here: Here,
    /// The list's scroll, so the highlighted action stays in view.
    scroll: gpui::ScrollHandle,
    _subs: Vec<Subscription>,
}

impl Shell {
    /// ⇧⌘J: open the palette for the composer you're writing in, or close it. Where that
    /// composer isn't, nothing: what's in its place stays.
    pub(crate) fn toggle_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.actions.is_some() {
            self.close_actions(window, cx);
        } else {
            self.open_actions(window, cx);
        }
    }

    fn open_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.writing_in();
        if !self.box_takes_keys(target) {
            return;
        }
        self.bring_writing_back(window, cx);
        let offered = self.builtins_here(target, cx);
        let here = self.here(&[], cx);
        let theme = self.theme;
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Search actions and commands", input_colors(&theme), cx);
            // Enter, Home and End are the list's.
            input.set_list_open(true);
            input
        });
        let subs = vec![
            cx.subscribe(&input, |this, input, _: &Changed, cx| {
                let text = input.read(cx).text().to_owned();
                this.actions_changed(|palette, registry, action_cx, recents| {
                    palette.set_query(&text, registry, action_cx, recents)
                });
                cx.notify();
            }),
            cx.subscribe_in(&input, window, |this, _, key: &Navigate, window, cx| {
                this.actions_key(key.0, window, cx)
            }),
            cx.subscribe_in(&input, window, |this, _, _: &Cancel, window, cx| {
                this.close_actions(window, cx)
            }),
        ];
        let model = {
            let registry = self.actions_registry(&offered, &here);
            let Some(action_cx) = self.action_context(target) else {
                return;
            };
            Palette::open(&registry, &action_cx, &self.suggestion_recents)
        };
        window.focus(&input.focus_handle(cx), cx);
        self.actions = Some(ActionsPalette {
            model,
            input,
            target,
            offered,
            here,
            scroll: gpui::ScrollHandle::new(),
            _subs: subs,
        });
        cx.notify();
    }

    /// Before drawing: it goes with the composer it's over, or it would have the keys though
    /// nobody sees it.
    pub(crate) fn settle_actions(&mut self) {
        let Some(target) = self.actions.as_ref().map(|open| open.target) else {
            return;
        };
        if self.behind_your_call(target) || !self.has_composer(target) {
            self.actions = None;
        }
    }

    /// Whether `target`'s composer has no room, as your call or a thread has it.
    pub(crate) fn behind_your_call(&self, target: ComposeTarget) -> bool {
        match target {
            ComposeTarget::Channel => !self.chat_in_sight(),
            ComposeTarget::Thread => self.chat_unseen(),
        }
    }

    /// Whether a key may do something in `target`'s composer (⌘J, ⇧⌘J, ⌘U, ⇧⌘T): it's in sight,
    /// or behind nothing but your call, which makes room for it then. Else the key would
    /// change what nobody sees.
    pub(crate) fn box_takes_keys(&self, target: ComposeTarget) -> bool {
        self.has_composer(target) && !self.window_covered()
    }

    /// ⌘U: pick files for where you're writing.
    pub(crate) fn attach_by_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.writing_in();
        if self.box_takes_keys(target) {
            self.bring_writing_back(window, cx);
            self.pick_files(target, cx);
        }
    }

    /// Whether `target` has its composer, if only behind your call: no page, panel or error
    /// is in its place, nor a note that says why you can't write.
    fn has_composer(&self, target: ComposeTarget) -> bool {
        let panel = target == ComposeTarget::Channel && self.open_panel().is_some();
        let replaced = panel || self.page_open() || self.gone.is_some();
        self.timeline_of(target).is_some()
            && !replaced
            && self.load_error.is_none()
            && self.may_write_here()
    }

    /// Close it; the caret goes back to its composer.
    pub(crate) fn close_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(palette) = self.actions.take() {
            self.focus_composer_of(palette.target, window, cx);
            cx.notify();
        }
    }

    /// The app's own actions that work in `target`'s composer now. Sending later and
    /// silently are the channel composer's, as its Send ▾ menu is; so are stickers.
    pub(crate) fn builtins_here(&mut self, target: ComposeTarget, cx: &App) -> Vec<Builtin> {
        let mut offered = vec![CREATE_POLL, ATTACH, INSERT_EMOJI, GIF];
        if self.may_make_event_in(target) {
            offered.insert(1, CREATE_EVENT);
        }
        if target == ComposeTarget::Channel {
            offered.push(STICKER);
        }
        offered.push(MENTION);
        if self.list_of(target).is_some_and(|l| l.len() > 0) {
            offered.push(GO_TO_MESSAGES);
        }
        if target == ComposeTarget::Channel {
            // An agent takes an order as it's sent, and not one that waited.
            if self.asks_agent().is_none() {
                offered.push(SEND_LATER);
            }
            offered.push(SEND_SILENTLY);
        }
        let (me, may_post) = (self.client.user_id(), self.may_change_words());
        if (self.newest_rows(target))
            .is_some_and(|rows| last_editable(&rows, me, may_post).is_some())
        {
            offered.push(EDIT_LAST);
        }
        if self.newest_answerable(target).is_some() {
            offered.push(REPLY_LAST);
        }
        // Threads start and open from the channel, not inside one.
        if target == ComposeTarget::Channel {
            if self.newest_threadable().is_some() {
                offered.push(THREAD_LAST);
            }
            if self.latest_thread().is_some() {
                offered.push(OPEN_LATEST_THREAD);
            }
        }
        if self.offers_rooms() {
            offered.extend([START_ROOM, START_PRIVATE_ROOM]);
        }
        let community = self.channel.and_then(|channel| self.workspace_of(channel));
        if crate::games::offered(&self.client, community, cx) {
            offered.push(PLAY_GAME);
        }
        offered
    }

    /// The newest message in the channel, if it can start a thread.
    fn newest_threadable(&mut self) -> Option<yapp_client_core::cache::MessageView> {
        let threads = self.client.server_has_threads();
        let rows = self.newest_rows(ComposeTarget::Channel)?;
        crate::thread_summary::thread_target(&rows, threads).cloned()
    }

    /// The thread in this channel replied to last, as held here.
    fn latest_thread(&self) -> Option<yapp_client_core::cache::MessageView> {
        self.client.latest_thread(self.channel?).ok().flatten()
    }

    /// Whether ⇧⌘T does something now: only from the channel's composer with nothing
    /// over it.
    pub(crate) fn may_use_thread_key(&self) -> bool {
        let over_it = !self.box_takes_keys(ComposeTarget::Channel)
            || self.actions.is_some()
            || self.editing.is_some();
        let from_channel = self.writing_in == ComposeTarget::Channel;
        crate::thread_summary::thread_key_allowed(from_channel, over_it)
    }

    /// A thread under the newest message here, with the caret in its reply.
    pub(crate) fn thread_on_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_use_thread_key() {
            return;
        }
        if let Some(row) = self.newest_threadable() {
            self.open_thread(&row, window, cx);
        }
    }

    /// `target`'s newest rows, as far back as "edit your last message" looks.
    fn newest_rows(
        &mut self,
        target: ComposeTarget,
    ) -> Option<Vec<yapp_client_core::cache::MessageView>> {
        let list = self.list_of(target)?;
        let len = list.len();
        Some(
            (len.saturating_sub(LOOKBACK)..len)
                .filter_map(|i| list.row(i))
                .collect(),
        )
    }

    /// The newest message in `target` that a reply can answer (one the server has).
    pub(crate) fn newest_answerable(
        &mut self,
        target: ComposeTarget,
    ) -> Option<yapp_client_core::cache::MessageView> {
        self.newest_rows(target)?
            .into_iter()
            .rev()
            .find(|r| r.id.is_some())
    }

    /// The palette's sources: `offered`, in a channel its apps' commands, and the rest of
    /// the app.
    fn actions_registry<'a>(&'a self, offered: &'a [Builtin], here: &'a Here) -> Registry<'a> {
        let names = KeyNames {
            shown: shortcut::label,
            spoken: shortcut::spoken,
        };
        let mut registry = (Registry::new().limit(MOST))
            .with(Builtins::new(offered, names))
            .with(AppWide { here });
        if let Some(commands) = self.commands_here() {
            registry = registry.with(AppCommands::new(commands));
        }
        registry
    }

    /// Change the open palette with `f`, given its sources.
    fn actions_changed(
        &mut self,
        f: impl FnOnce(
            &mut Palette,
            &Registry<'_>,
            &yapp_client_core::composer::ActionContext,
            &yapp_client_core::composer::Recents,
        ),
    ) {
        let Some(mut open) = self.actions.take() else {
            return;
        };
        if let Some(action_cx) = self.action_context(open.target) {
            let registry = self.actions_registry(&open.offered, &open.here);
            f(
                &mut open.model,
                &registry,
                &action_cx,
                &self.suggestion_recents,
            );
        }
        self.actions = Some(open);
    }

    /// The channel's commands arrived or changed: the open palette shows them.
    pub(crate) fn refresh_actions(&mut self) {
        self.actions_changed(|palette, registry, action_cx, recents| {
            palette.refresh(registry, action_cx, recents)
        });
    }

    fn actions_key(&mut self, key: ListKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.actions.as_mut() else {
            return;
        };
        let outcome = open.model.key(key, &mut self.suggestion_recents);
        if outcome == PaletteOutcome::Moved {
            reveal_highlighted(open);
        }
        self.actions_outcome(outcome, window, cx);
    }

    fn actions_scope(&mut self, digit: u8, cx: &mut Context<Self>) {
        self.actions_changed(|palette, registry, action_cx, recents| {
            palette.scope_tab(digit, registry, action_cx, recents);
        });
        cx.notify();
    }

    fn actions_outcome(
        &mut self,
        outcome: PaletteOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            PaletteOutcome::Moved => cx.notify(),
            PaletteOutcome::Unhandled => {}
            PaletteOutcome::Close => self.close_actions(window, cx),
            PaletteOutcome::Run(action) | PaletteOutcome::Fill(action) => {
                // The model noted the pick.
                self.keep_picks();
                let Some(open) = self.actions.as_ref() else {
                    return;
                };
                let (target, offered) = (open.target, open.offered.clone());
                self.close_actions(window, cx);
                self.run_action(target, &offered, action, window, cx);
            }
        }
    }

    /// Do what `action`, picked in the palette over `target`'s composer, says.
    fn run_action(
        &mut self,
        target: ComposeTarget,
        offered: &[Builtin],
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action.effect {
            Effect::UseCommand(picked) => {
                if let Some(command) = Chosen::find(&picked, self.commands_in(target, cx)) {
                    self.use_command(target, command, window, cx);
                }
            }
            Effect::Insert(text) => self.insert_in_composer(target, &text, cx),
            Effect::Run => {
                if let Some(builtin) = offered.iter().find(|b| b.key() == action.key) {
                    self.run_builtin(target, *builtin, window, cx);
                } else if let Some(command) = Command::of(&action.key) {
                    self.run_command(command, window, cx);
                }
            }
        }
    }

    pub(crate) fn run_builtin(
        &mut self,
        target: ComposeTarget,
        builtin: Builtin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match builtin {
            b if b == ATTACH => self.pick_files(target, cx),
            b if b == INSERT_EMOJI => {
                // Into the message being edited while that's where you were typing.
                let into = match target {
                    ComposeTarget::Channel => self.writing_target(),
                    ComposeTarget::Thread => EmojiTarget::Composer(target),
                };
                self.open_emoji_picker(into, window, cx)
            }
            b if b == GIF => self.open_gif_picker_for(EmojiTarget::Composer(target), window, cx),
            b if b == STICKER => self.open_sticker_picker(window, cx),
            b if b == MENTION => self.start_mention(target, cx),
            b if b == EDIT_LAST => self.edit_last(target, window, cx),
            b if b == REPLY_LAST => {
                if let Some(row) = self.newest_answerable(target) {
                    self.start_reply(target, &row, window, cx);
                }
            }
            b if b == THREAD_LAST => self.thread_on_last(window, cx),
            // After the palette's close has put the caret back in the composer.
            b if b == GO_TO_MESSAGES => cx.defer_in(window, move |this, window, cx| {
                this.go_to_rows(target, window, cx);
            }),
            b if b == OPEN_LATEST_THREAD => {
                if let Some(root) = self.latest_thread() {
                    self.open_thread(&root, window, cx);
                }
            }
            b if b == CREATE_POLL => {
                // What's typed becomes the question.
                let typed = self
                    .composer(target)
                    .map(|c| args_of(c.input.read(cx).text()).to_owned())
                    .unwrap_or_default();
                self.open_command_form(target, yapp_client_core::commands::POLL, &typed, cx);
            }
            // After the palette's close has put the caret back in the composer.
            b if b == CREATE_EVENT => cx.defer_in(window, move |this, window, cx| {
                this.new_event(target, window, cx)
            }),
            b if b == START_ROOM => self.start_room(false, window, cx),
            b if b == START_PRIVATE_ROOM => self.start_room(true, window, cx),
            b if b == PLAY_GAME => self.open_games(window, cx),
            b if b == SEND_SILENTLY => self.submit_as(true, window, cx),
            b if b == SEND_LATER => {
                let page = crate::send_menu::SendPage::Later;
                self.toggle_send_menu(page, None, window, cx);
            }
            _ => {}
        }
    }

    /// "@" at the caret, so the list of people opens.
    pub(crate) fn start_mention(&mut self, target: ComposeTarget, cx: &mut Context<Self>) {
        let Some(composer) = self.composer(target) else {
            return;
        };
        let input = composer.input.read(cx);
        let before = input.text().get(..input.cursor()).unwrap_or_default();
        let at = if before.is_empty() || before.ends_with(char::is_whitespace) {
            "@"
        } else {
            " @"
        };
        self.insert_in_composer(target, at, cx);
    }

    fn insert_in_composer(&mut self, target: ComposeTarget, text: &str, cx: &mut Context<Self>) {
        if let Some(composer) = self.composer(target) {
            composer
                .input
                .update(cx, |input, cx| input.insert(text, cx));
        }
    }

    /// A press outside the palette: close it. The ⇧⌘J button that opened it would open it
    /// again on the same press, so the press is remembered for it.
    fn actions_press_out(
        &mut self,
        press: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(palette) = &self.actions {
            (self.actions_closed_by).closed(may_click(press), palette.target);
        }
        self.close_actions(window, cx);
    }

    /// The ⇧⌘J button: toggle the palette, unless this press already closed it.
    pub(crate) fn actions_button(
        &mut self,
        click: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.writing_in();
        let closed_by_this = (self.actions_closed_by).closed_it(pressed_at(click), &target);
        if !closed_by_this {
            self.toggle_actions(window, cx);
        }
    }

    /// The palette's card above `target`'s composer, if it's open there. Its parent is
    /// the composer's frame wrapper (positioned relative).
    pub(crate) fn render_actions(
        &self,
        target: ComposeTarget,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.actions.as_ref().filter(|p| p.target == target)?;
        let t = self.theme;
        let c = t.colors;
        let place = self.place_label();
        let chip = self.composer(target).and_then(|c| c.model().chip());
        let context = context_label(&place, chip, target == ComposeTarget::Thread);
        let preview = (self.action_context(target)).and_then(|action_cx| {
            open.model.preview(
                &self.actions_registry(&open.offered, &open.here),
                &action_cx,
            )
        });
        let card = div()
            .id("actions-palette")
            .debug_selector(|| "actions-palette".to_owned())
            .key_context(CONTEXT)
            .role(Role::Dialog)
            .aria_label("Actions")
            .on_action(cx.listener(|this, _: &PaletteUp, window, cx| {
                this.actions_key(ListKey::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PaletteDown, window, cx| {
                this.actions_key(ListKey::Down, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PaletteTab, window, cx| {
                this.actions_key(ListKey::Tab, window, cx)
            }))
            .on_action(cx.listener(|this, a: &PaletteScope, _, cx| this.actions_scope(a.digit, cx)))
            .on_mouse_down_out(cx.listener(|this, press: &MouseDownEvent, window, cx| {
                this.actions_press_out(press, window, cx)
            }))
            .flex()
            .flex_col()
            .rounded(px(t.radius.lg + 2.0))
            .border_1()
            .border_color(c.line)
            .bg(c.panel)
            .shadow(vec![BoxShadow {
                color: Hsla::black().opacity(0.26),
                offset: point(px(0.0), px(16.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .overflow_hidden()
            .text_size(px(t.size.body))
            .child(self.render_actions_header(open, context, &t).flex_none())
            .child(self.render_actions_tabs(open, &t, cx).flex_none())
            .child(
                // What gives way in a low window: the list scrolls.
                div()
                    .flex()
                    .flex_initial()
                    .min_h_0()
                    .h(px(300.0))
                    .child(self.render_actions_list(open, &t, cx))
                    .child(render_preview(preview, &t)),
            )
            .child(render_actions_footer(&t).flex_none());
        Some(deferred(above(card)).with_priority(1).into_any_element())
    }

    /// Where you write, as the palette's chip and the composer's placeholder say it:
    /// `# general`, or a conversation's people.
    pub(crate) fn place_label(&self) -> String {
        match self.current_channel() {
            Some(channel) => format!("# {}", channel.name),
            None => self.current_title(),
        }
    }

    /// The composer's placeholder: `Message #general`, or `Message Ann` in a
    /// conversation.
    pub(crate) fn composer_placeholder(&self) -> String {
        if let Some(asks) = self.ai_placeholder() {
            return asks;
        }
        match self.current_channel() {
            Some(channel) if channel.medium == yapp_domain::ChannelMedium::Forum => {
                format!("Write a new post in {}", channel.name)
            }
            Some(channel) if self.client.room(channel.id).is_some() => {
                crate::rooms::placeholder(&channel.name)
            }
            Some(channel) => format!("Message #{}", channel.name),
            None => format!("Message {}", self.current_title()),
        }
    }

    fn render_actions_header(&self, open: &ActionsPalette, context: String, t: &Theme) -> Div {
        let c = t.colors;
        div()
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .px(px(14.0))
            .py(Theme::space(3))
            .border_b_1()
            .border_color(c.line)
            .child(icon(Icon::Actions, 15.0, c.soft))
            .child(div().flex_1().min_w_0().child(open.input.clone()))
            .child(
                div()
                    .flex_none()
                    .max_w(px(260.0))
                    .truncate()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .px(Theme::space(2))
                    .rounded(px(11.0))
                    .bg(c.hover)
                    .text_size(px(t.size.caption))
                    .text_color(c.soft)
                    .child(context),
            )
    }

    fn render_actions_tabs(
        &self,
        open: &ActionsPalette,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let c = t.colors;
        let current = open.model.scope();
        div()
            .id("actions-scopes")
            .role(Role::TabList)
            .aria_label("Show")
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .px(px(10.0))
            .py(Theme::space(2))
            .border_b_1()
            .border_color(c.line)
            .text_size(px(t.size.small))
            .child(pill(Look::new(c.selected, t.radius.sm)))
            .children(Palette::TABS.iter().enumerate().map(|(i, scope)| {
                let on = *scope == current;
                let digit = i as u8 + 1;
                div()
                    .id(("actions-scope", i))
                    .role(Role::Tab)
                    .aria_selected(on)
                    .aria_label(SharedString::from(scope.title()))
                    .px(px(9.0))
                    .py(px(3.0))
                    .rounded(px(t.radius.sm))
                    .cursor_pointer()
                    .map(|d| match on {
                        true => d.font_weight(FontWeight::MEDIUM).child(here()),
                        false => d.text_color(c.soft).hover(|s| s.bg(c.hover)),
                    })
                    .child(words(scope.title(), on, [c.soft, c.text]))
                    .on_click(cx.listener(move |this, _, _, cx| this.actions_scope(digit, cx)))
            }))
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(t.size.caption - 0.5))
                    .text_color(c.muted)
                    .child(format!(
                        "{}–3",
                        shortcut::label(keys::PALETTE_FIRST_TAB.shown())
                    )),
            )
    }

    fn render_actions_list(
        &self,
        open: &ActionsPalette,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = t.colors;
        let highlighted = open.model.highlighted();
        let mut at = 0;
        let mut rows: Vec<AnyElement> = Vec::new();
        for group in open.model.suggestions().groups() {
            rows.push(
                section_label(group.section.title(), t)
                    .px(Theme::space(2))
                    .pt(px(6.0))
                    .pb(Theme::space(1))
                    .into_any_element(),
            );
            for action in &group.actions {
                let i = at;
                at += 1;
                rows.push(self.render_action_row(action, i, highlighted == Some(i), t, cx));
            }
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .p(Theme::space(3))
                    .text_color(c.muted)
                    .child("Nothing matches")
                    .into_any_element(),
            );
        }
        div()
            .id("actions-list")
            .role(Role::ListBox)
            .aria_label("Actions")
            .flex_1()
            .min_w_0()
            .h_full()
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .border_r_1()
            .border_color(c.line)
            .children(rows)
            .scrolls_with(&open.scroll, t)
    }

    fn render_action_row(
        &self,
        action: &Action,
        i: usize,
        lit: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = t.colors;
        div()
            .id(("action", i))
            .role(Role::ListBoxOption)
            .aria_label(SharedString::from(action.spoken.clone()))
            .aria_selected(lit)
            .flex()
            .items_center()
            .gap(px(10.0))
            .p(Theme::space(2))
            .rounded(px(7.0))
            .cursor_pointer()
            .when(lit, |d| d.bg(c.selected))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if let Some(open) = this.actions.as_mut().filter(|_| *over) {
                    open.model.hover(i);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(open) = this.actions.as_mut() else {
                    return;
                };
                let outcome = open.model.pick(i, &mut this.suggestion_recents);
                this.actions_outcome(outcome, window, cx);
            }))
            .child(match Command::of(&action.key) {
                Some(command) => icon(command.icon(), 14.0, c.soft)
                    .flex_none()
                    .into_any_element(),
                None => action_visual(&action.visual, t),
            })
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.6))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(action.label.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .children(action.detail.clone()),
            )
            .children(action.keys.map(|keys| keycap(keys, t)))
            .children(match &action.visual {
                Visual::App(_) => Some(
                    div()
                        .flex_none()
                        .px(px(5.0))
                        .rounded(px(t.radius.xs))
                        .border_1()
                        .border_color(c.line)
                        .text_size(px(t.size.caption - 0.5))
                        .text_color(c.muted)
                        .child("App"),
                ),
                _ => None,
            })
            .into_any_element()
    }
}

/// An action's picture in the palette and the `/` list: a built-in's icon, an app's
/// initial.
pub(crate) fn action_visual(visual: &Visual, t: &Theme) -> AnyElement {
    let c = t.colors;
    let glyph = match visual {
        Visual::Symbol(symbol) => symbol_icon(*symbol),
        Visual::App(name) => {
            let initial = name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            return div()
                .flex_none()
                .size(px(16.0))
                .rounded(px(t.radius.xs))
                .bg(c.accent_pill)
                .text_color(c.accent_text)
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .flex()
                .items_center()
                .justify_center()
                .child(initial)
                .into_any_element();
        }
        _ => Icon::Actions,
    };
    icon(glyph, 14.0, c.soft).flex_none().into_any_element()
}

pub(crate) fn symbol_icon(symbol: Symbol) -> Icon {
    match symbol {
        Symbol::Attach => Icon::Attach,
        Symbol::Emoji => Icon::Emoji,
        Symbol::Gif => Icon::Gif,
        Symbol::Sticker => Icon::Sticker,
        Symbol::Mention => Icon::AtSign,
        Symbol::Edit => Icon::Edit,
        Symbol::Reply => Icon::Reply,
        Symbol::Thread => Icon::Thread,
        Symbol::Clock => Icon::Pending,
        Symbol::Silent => Icon::BellOff,
        Symbol::Poll => Icon::Poll,
        Symbol::Event => Icon::Calendar,
        Symbol::Voice => Icon::Voice,
        Symbol::PrivateVoice => Icon::PrivateChannel,
        Symbol::Game => Icon::Play,
    }
}

/// What the highlighted action would do: its name, a sentence, its facts (a command's
/// usage and app), and a hint from what you can already see, when one applies.
fn render_preview(preview: Option<Preview>, t: &Theme) -> impl IntoElement + use<> {
    let c = t.colors;
    div()
        .id("actions-preview")
        .role(Role::Region)
        .aria_label("What it does")
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .h_full()
        .p(px(14.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .bg(c.bg)
        .when_some(preview, |d, preview| {
            d.child(div().font_weight(FontWeight::SEMIBOLD).child(preview.title))
                .child(
                    div()
                        .text_size(px(t.size.small))
                        .line_height(relative(1.5))
                        .text_color(c.muted)
                        .child(preview.body),
                )
                .children(preview.facts.into_iter().map(|(name, value)| {
                    div()
                        .flex()
                        .gap(Theme::space(2))
                        .text_size(px(t.size.small))
                        .child(
                            div()
                                .w(px(48.0))
                                .flex_none()
                                .text_color(c.muted)
                                .child(name),
                        )
                        .child(div().min_w_0().text_color(c.soft).child(value))
                }))
                .child(div().flex_1())
                .children(preview.hint.map(|hint| {
                    div()
                        .flex()
                        .items_center()
                        .gap(Theme::space(1))
                        .text_size(px(t.size.caption))
                        .text_color(c.muted)
                        .child(icon(Icon::Info, 13.0, c.muted))
                        .child(hint.line().to_owned())
                }))
        })
}

fn render_actions_footer(t: &Theme) -> Div {
    let c = t.colors;
    let hint = |keys: String, what: &'static str| {
        div()
            .flex()
            .gap(Theme::space(1))
            .child(div().text_color(c.soft).child(keys))
            .child(what)
    };
    div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .px(px(14.0))
        .py(px(9.0))
        .border_t_1()
        .border_color(c.line)
        .text_size(px(t.size.caption - 0.5))
        .text_color(c.muted)
        .child(hint(
            format!(
                "{}{}",
                shortcut::label(keys::PALETTE_UP.shown()),
                shortcut::label(keys::PALETTE_DOWN.shown())
            ),
            "move",
        ))
        .child(hint(shortcut::label(keys::SEND.shown()), "run"))
        .child(hint(
            shortcut::label(keys::PALETTE_FILL_IN.shown()),
            "fill arguments",
        ))
        .child(div().flex_1())
        .child(hint(shortcut::label(keys::LEAVE_TEXT.shown()), "close"))
}

/// Scroll the palette's list so its highlighted action is in view.
fn reveal_highlighted(open: &ActionsPalette) {
    if let Some(i) = open.model.highlighted() {
        let groups = open
            .model
            .suggestions()
            .groups()
            .iter()
            .map(|g| g.actions.len());
        open.scroll.scroll_to_item(row_of(groups, i));
    }
}

/// The list row of action `i`, where each group's label comes before its actions.
fn row_of(groups: impl IntoIterator<Item = usize>, i: usize) -> usize {
    let mut before = 0;
    for (labels, len) in (1..).zip(groups) {
        if i < before + len {
            return i + labels;
        }
        before += len;
    }
    i
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{FocusHandle, Render, TestAppContext};

    use yapp_domain::Role;

    use super::*;
    use crate::shell::SwitchWorkspace;
    use crate::shell_fixture::{self, Opened};

    /// The shell's keys around the palette's, focus inside the palette.
    struct Nested {
        focus: FocusHandle,
        heard: Rc<RefCell<Vec<String>>>,
    }

    impl Render for Nested {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let heard = self.heard.clone();
            let heard_too = self.heard.clone();
            let heard_up = self.heard.clone();
            div()
                .key_context("Shell")
                .on_action(move |a: &SwitchWorkspace, _, _| {
                    heard.borrow_mut().push(format!("workspace {}", a.index))
                })
                .child(
                    div()
                        .key_context(CONTEXT)
                        .track_focus(&self.focus)
                        .on_action(move |a: &PaletteScope, _, _| {
                            heard_too.borrow_mut().push(format!("scope {}", a.digit))
                        })
                        .on_action(move |_: &PaletteUp, _, _| {
                            heard_up.borrow_mut().push("up".into())
                        })
                        .child(div().size(px(10.0))),
                )
                .size_full()
        }
    }

    #[gpui::test]
    fn cmd_1_to_3_pick_a_scope_in_the_palette_not_a_workspace(cx: &mut TestAppContext) {
        let heard = Rc::new(RefCell::new(Vec::new()));
        let shared = heard.clone();
        let (view, cx) = cx.add_window_view(|_, cx| Nested {
            focus: cx.focus_handle(),
            heard: shared,
        });
        cx.update(|_, cx| crate::keys::bind_keys(cx));
        cx.update(|window, cx| window.focus(&view.read(cx).focus.clone(), cx));
        cx.simulate_keystrokes("cmd-2 cmd-4 up");
        assert_eq!(*heard.borrow(), ["scope 2", "workspace 3", "up"]);
    }

    /// Its list is drawn over the message box: where that isn't, ⇧⌘J does nothing, or the
    /// list would have the keys though nobody sees it.
    #[gpui::test]
    fn cmd_j_does_nothing_where_the_message_box_isnt(cx: &mut TestAppContext) {
        for (what, hide) in HIDES {
            let mut o = without_the_box(cx, hide);
            let had = o.cx.update(|window, cx| window.focused(cx));
            o.cx.simulate_keystrokes("cmd-shift-j");
            assert!(o.shell(|s, _, _| s.actions.is_none()), "{what}");
            let has = o.cx.update(|window, cx| window.focused(cx));
            assert_eq!(had, has, "{what}: the keys stay");
        }
    }

    /// Nor do the other keys of the message box: no file goes into a draft, and no answer
    /// goes elsewhere, where nobody sees it.
    #[gpui::test]
    fn no_key_does_anything_to_a_message_box_that_isnt_there(cx: &mut TestAppContext) {
        for (what, hide) in HIDES {
            let mut o = without_the_box(cx, hide);
            let had = o.cx.update(|window, cx| window.focused(cx));
            let dialog = o.shell(|s, _, _| s.has_modal());
            for key in ["cmd-shift-t", "cmd-u", "cmd-shift-g", "cmd-shift-r"] {
                o.cx.simulate_keystrokes(key);
                o.cx.run_until_parked();
                assert!(!o.cx.did_prompt_for_paths(), "{what}, {key}: files");
                o.shell(|s, _, _| {
                    let answer = s.composer.replying_to().expect("answering");
                    assert!(answer.thread_root().is_none(), "{what}, {key}: elsewhere");
                    assert!(s.thread.is_none(), "{what}, {key}: a thread");
                    assert_eq!(s.has_modal(), dialog, "{what}, {key}: a dialog");
                    assert!(!s.is_recording(), "{what}, {key}: a voice message");
                });
                let has = o.cx.update(|window, cx| window.focused(cx));
                assert_eq!(had, has, "{what}, {key}: the keys stay");
            }
        }
    }

    /// #868: "⌘E edits" is no help on a keyboard without ⌘. A screen reader gets the key in
    /// words.
    #[gpui::test]
    fn going_to_the_messages_names_this_systems_key_for_editing(cx: &mut TestAppContext) {
        let home = shell_fixture::workspace("Home", Role::Member, &["general"]);
        let ann = shell_fixture::person("Ann");
        let said = shell_fixture::message(home.channels[0].id, 1, &ann, "Lunch?");
        let mut o = shell_fixture::open(cx, vec![home], vec![said]);
        o.bring_to_front();
        let found = RefCell::new(Vec::new());
        shortcut::testing::with_both_names(&mut o, |o| {
            o.cx.simulate_keystrokes("cmd-shift-j");
            o.cx.simulate_input("go to the messages");
            let tree = crate::a11y_tree::tree(o.cx);
            let row = tree.with_role("ListBoxOption")[0].label.clone();
            let shown = o.shell(|s, _, _| {
                let open = s.actions.as_ref().expect("open");
                let registry = s.actions_registry(&open.offered, &open.here);
                let here = s.action_context(open.target).expect("a message box");
                open.model.preview(&registry, &here).expect("one is lit")
            });
            for text in [row.expect("a name"), shown.body] {
                let edits = text.split(", ").find(|part| part.ends_with(" edits"));
                found.borrow_mut().push(edits.map(str::to_owned));
            }
            o.shell(|s, window, cx| s.close_actions(window, cx));
        });
        let found = found.into_inner();
        let found: Vec<_> = found.iter().flatten().collect();
        let mac = ["Command E edits", "⌘E edits"];
        let others = ["Control E edits", "Ctrl+E edits"];
        assert_eq!(found, [mac, others].concat());
    }

    type Hide = fn(&mut Shell, &mut Window, &mut Context<Shell>);

    /// What takes the message box out of sight.
    const HIDES: [(&str, Hide); 5] = [
        ("a page", |s, window, cx| {
            s.open_requests(window, cx);
            assert!(s.page_open());
        }),
        ("a time-out", |s, _, _| {
            let (home, channel) = (s.workspaces[0].id, s.channel.expect("open"));
            s.client.pretend_timed_out(home, channel)
        }),
        ("rules", |s, _, _| {
            s.client.pretend_rules_pending(s.workspaces[0].id)
        }),
        ("an error in the window's place", |s, _, _| {
            s.load_error = Some("No channels".into())
        }),
        ("a dialog", |s, window, cx| {
            s.toggle_settings(window, cx);
            assert!(s.has_modal());
        }),
    ];

    /// You answer Ann with the caret in the message box, as `hide` takes that away.
    fn without_the_box(cx: &mut TestAppContext, hide: Hide) -> Opened<'_> {
        let home = shell_fixture::workspace("Home", Role::Member, &["general"]);
        let ann = shell_fixture::person("Ann");
        let said = shell_fixture::message(home.channels[0].id, 1, &ann, "Lunch?");
        let mut o = shell_fixture::open(cx, vec![home], vec![said]);
        o.bring_to_front();
        o.shell(|s, window, cx| {
            s.client.pretend_server_has(true, true);
            s.client.pretend_server_has_threads(true);
            let lunch = s.list.as_mut().and_then(|l| l.row(0)).expect("said");
            s.start_reply(ComposeTarget::Channel, &lunch, window, cx);
        });
        o.shell(|s, window, cx| {
            hide(s, window, cx);
            cx.notify();
        });
        o.cx.run_until_parked();
        o
    }

    /// The list is open as a time-out or the rules take the message box away: it goes too,
    /// and the keys go to nothing that takes letters.
    #[gpui::test]
    fn the_list_goes_with_the_message_box_under_it(cx: &mut TestAppContext) {
        type Comes = fn(&mut Shell);
        let comes: [(&str, Comes); 2] = [
            ("a time-out", |s| {
                let (home, channel) = (s.workspaces[0].id, s.channel.expect("open"));
                s.client.pretend_timed_out(home, channel)
            }),
            ("rules", |s| {
                s.client.pretend_rules_pending(s.workspaces[0].id)
            }),
        ];
        for (what, come) in comes {
            let home = shell_fixture::workspace("Home", Role::Member, &["general"]);
            let mut o = shell_fixture::open(cx, vec![home], vec![]);
            o.shell(|s, window, cx| {
                s.client.pretend_server_has(true, true);
                s.focus_composer(window, cx);
            });
            o.cx.simulate_keystrokes("cmd-shift-j");
            assert!(o.shell(|s, _, _| s.actions.is_some()), "{what}");
            o.shell(|s, _, cx| {
                come(s);
                cx.notify();
            });
            o.cx.run_until_parked();
            assert!(o.shell(|s, _, _| s.actions.is_none()), "{what}");
            let on_the_window = o.shell(|s, window, _| s.focus.is_focused(window));
            assert!(on_the_window, "{what}: where the keys are");
        }
    }

    /// Nor does ⇧⌘T open a thread under a page.
    #[gpui::test]
    fn a_page_keeps_the_thread_key_from_opening_one_unseen(cx: &mut TestAppContext) {
        let home = shell_fixture::workspace("Home", Role::Member, &["general"]);
        let ann = shell_fixture::person("Ann");
        let said = shell_fixture::message(home.channels[0].id, 1, &ann, "Lunch?");
        let mut o = shell_fixture::open(cx, vec![home], vec![said]);
        o.shell(|s, window, cx| {
            s.client.pretend_server_has(true, true);
            s.client.pretend_server_has_threads(true);
            s.focus_composer(window, cx);
        });
        o.shell(|s, window, cx| s.open_requests(window, cx));
        assert!(o.shell(|s, _, _| s.page_open()));
        o.cx.simulate_keystrokes("cmd-shift-t");
        assert!(o.shell(|s, _, _| s.thread.is_none() && s.page_open()));
    }

    /// The keys of `recents`, newest first.
    fn keys(recents: &yapp_client_core::composer::Recents) -> Vec<String> {
        recents.iter().map(|k| k.as_str().to_owned()).collect()
    }

    /// Picks something with `pick`, then opens the shell anew, as a restart does: the pick,
    /// whose key ends in `picked`, is the newest there.
    fn is_newest_after_a_restart(
        cx: &mut TestAppContext,
        picked: &str,
        pick: impl FnOnce(&mut Opened<'_>),
    ) {
        let club = shell_fixture::workspace("Club", Role::Member, &["general"]);
        let mut o = shell_fixture::open(cx, vec![club], Vec::new());
        let client = o.shell(|s, _, _| s.client.clone());
        pick(&mut o);
        let newest = o.shell(|s, _, _| keys(&s.suggestion_recents).first().cloned());
        let newest = newest.expect("something was picked");
        assert!(newest.ends_with(picked), "{newest}");

        let written = o.until(|_| keys(&client.recent_picks()).first() == Some(&newest));
        assert!(written, "{newest} is kept");
        let jobs = crate::job::Jobs::on(o.rt.handle());
        let next = o.cx.update(|window, cx| {
            cx.new(|cx| Shell::new(jobs, client, false, None, Rc::default(), window, cx))
        });
        let after = next.read_with(o.cx, |s, _| keys(&s.suggestion_recents));
        assert_eq!(after.first(), Some(&newest));
    }

    #[gpui::test]
    fn a_pick_in_the_palette_is_remembered_after_a_restart(cx: &mut TestAppContext) {
        is_newest_after_a_restart(cx, ":mention", |o| {
            o.shell(|s, window, cx| s.toggle_actions(window, cx));
            o.cx.simulate_input("mention");
            o.cx.simulate_keystrokes("enter");
        });
    }

    #[gpui::test]
    fn an_emoji_picked_while_writing_is_remembered_after_a_restart(cx: &mut TestAppContext) {
        is_newest_after_a_restart(cx, ":🍕", |o| {
            o.cx.simulate_input(":pizza");
            o.cx.simulate_keystrokes("tab");
        });
    }

    #[gpui::test]
    fn a_command_picked_while_writing_is_remembered_after_a_restart(cx: &mut TestAppContext) {
        is_newest_after_a_restart(cx, ":poll", |o| {
            o.cx.simulate_input("/pol");
            o.cx.simulate_keystrokes("tab");
        });
    }

    /// The palette in a window this big: where it is, and the message box under it.
    fn open_in_a_window(
        cx: &mut TestAppContext,
        width: f32,
        height: f32,
    ) -> [gpui::Bounds<gpui::Pixels>; 2] {
        let club = shell_fixture::workspace("Club", Role::Member, &["general"]);
        let mut o = shell_fixture::open(cx, vec![club], Vec::new());
        o.cx.simulate_resize(gpui::size(px(width), px(height)));
        o.shell(|s, window, cx| s.toggle_actions(window, cx));
        o.cx.run_until_parked();
        ["actions-palette", "composer-box"].map(|part| o.cx.debug_bounds(part).expect("drawn"))
    }

    /// Seen on Windows 2026-12-30: in the smallest window the field to search in was over the
    /// window's top.
    #[gpui::test]
    fn in_a_low_window_all_of_the_palette_is_in_sight(cx: &mut TestAppContext) {
        let [palette, composer] = open_in_a_window(cx, 560.0, 400.0);
        assert!(palette.top() > px(0.0), "{palette:?}");
        assert!(
            palette.bottom() <= composer.top(),
            "{palette:?} {composer:?}"
        );
        assert!(
            palette.size.height > px(200.0),
            "with room to choose: {palette:?}"
        );
    }

    #[gpui::test]
    fn with_room_enough_the_palette_is_as_high_as_it_wants(cx: &mut TestAppContext) {
        let [palette, composer] = open_in_a_window(cx, 1200.0, 800.0);
        assert!(palette.size.height > px(400.0), "{palette:?}");
        assert_eq!(palette.bottom() + Theme::space(2), composer.top());
        assert_eq!(palette.size.width, composer.size.width);
    }

    /// The list's children are each group's label, then its actions: arrowing to an
    /// action scrolls to its row, past the labels above it (seen 2026-12-17: the
    /// highlight went off the bottom and the list didn't follow).
    #[test]
    fn the_highlighted_action_maps_to_its_row_past_the_labels() {
        let groups = [7, 3];
        assert_eq!(row_of(groups, 0), 1, "under the first label");
        assert_eq!(row_of(groups, 6), 7, "the first group's last");
        assert_eq!(row_of(groups, 7), 9, "under the second label");
        assert_eq!(row_of(groups, 9), 11);
    }
}
