//! The "Edit channel" dialog: a workspace channel's name and its topic (one line under
//! the name, '' for none), changed by its owners and admins, and its slow mode (beta
//! slice 5b), which moderators may set too. Everyone in the channel sees the change
//! live.

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Window, div,
    prelude::FluentBuilder, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{ChannelId, ChannelName};

use crate::channel_access::{AccessEvent, AccessPage, AccessTarget, words::summary_now};
use crate::errors;
use crate::form;
use crate::icons::{Icon, icon};
use crate::segmented::{segment, segmented};
use crate::settings::choice_card;
use crate::shell::input_colors;
use crate::text_input::{Cancel, Changed, Submit, TextInput};
use crate::theme::Theme;
use crate::ui::button;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::note::note;
use crate::ui::problem::{not_yet, problem};

/// The longest topic, in characters (the server's limit).
pub const MAX_TOPIC_CHARS: usize = 250;

/// Under the topic: how much room is left, once it gets short, or why it's too long.
pub fn topic_hint(text: &str) -> Option<(String, bool)> {
    let used = text.trim().chars().count();
    match MAX_TOPIC_CHARS.checked_sub(used) {
        None => Some((
            format!("{} characters too long", used - MAX_TOPIC_CHARS),
            true,
        )),
        Some(left) if left <= 40 => Some((format!("{left} characters left"), false)),
        Some(_) => None,
    }
}

/// What saving does with the name field: nothing if it comes out as the `current`
/// name, a rename to the name as it will be saved, or why it can't.
pub fn name_change(text: &str, current: &str) -> Result<Option<String>, String> {
    let name = ChannelName::parse(text).map_err(|e| errors::sentence(&e.to_string()))?;
    Ok((name.as_str() != current).then(|| name.as_str().to_owned()))
}

/// The slow modes offered, in seconds (0: off), with their labels.
pub const SLOW_MODES: [(u32, &str); 9] = [
    (0, "Off"),
    (5, "5 s"),
    (10, "10 s"),
    (30, "30 s"),
    (60, "1 min"),
    (300, "5 min"),
    (900, "15 min"),
    (3600, "1 h"),
    (21600, "6 h"),
];

/// How many slow modes are side by side: all of them, and one set elsewhere, in two rows.
const SLOW_MODES_ACROSS: u16 = 5;

/// The slow modes to offer when the channel's is `current`: [`SLOW_MODES`], plus
/// `current` in its place if another app set one not among them.
pub fn slow_mode_choices(current: u32) -> Vec<(u32, String)> {
    let mut choices: Vec<(u32, String)> = SLOW_MODES
        .iter()
        .map(|(s, label)| (*s, (*label).to_owned()))
        .collect();
    if !SLOW_MODES.iter().any(|(s, _)| *s == current) {
        let at = choices.partition_point(|(s, _)| *s < current);
        choices.insert(at, (current, slow_mode_label(current)));
    }
    choices
}

/// `seconds` of slow mode as a short label: "Off", "45 s", "2 min", "1 h".
pub fn slow_mode_label(seconds: u32) -> String {
    match seconds {
        0 => "Off".into(),
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// The channel being edited.
pub struct ChannelTarget {
    pub channel: ChannelId,
    pub name: String,
    pub topic: String,
    /// Whether you may rename it and set its topic (owners and admins); a moderator
    /// gets only the slow mode.
    pub renames: bool,
    /// A temporary room: its maker may rename it too, and its topic isn't changed, as it
    /// says what becomes of its messages.
    pub room: bool,
    /// Its slow mode in seconds, when you may set it (and the server has it).
    pub slow_mode: Option<u32>,
    /// Who can see and use it, when you may change that (and the server has it).
    pub access: Option<EditableAccess>,
    /// Start in the topic field (opened from the topic) rather than the name.
    pub focus_topic: bool,
}

/// Who can see and use the channel, as the card shows it and its page opens.
pub struct EditableAccess {
    pub(crate) target: AccessTarget,
    pub summary: String,
}

pub enum ChannelEditorEvent {
    Dismiss,
    Saved,
}

pub struct ChannelEditor {
    theme: Theme,
    rt: crate::job::Jobs,
    client: ClientHandle,
    channel: ChannelId,
    current_name: String,
    current_topic: String,
    renames: bool,
    room: bool,
    /// The slow mode it has, and the one picked, when you may set it.
    slow_mode: Option<(u32, u32)>,
    access: Option<EditableAccess>,
    /// The page about that is shown instead, with what's typed here kept.
    access_page: Option<(Entity<AccessPage>, Subscription)>,
    name: Entity<TextInput>,
    topic: Entity<TextInput>,
    error: Option<String>,
    busy: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _task: Option<Task<()>>,
}

impl EventEmitter<ChannelEditorEvent> for ChannelEditor {}

impl ChannelEditor {
    pub fn new(
        rt: crate::job::Jobs,
        client: ClientHandle,
        theme: Theme,
        target: ChannelTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ChannelTarget {
            channel,
            name: current_name,
            topic: current_topic,
            renames,
            room,
            slow_mode,
            access,
            focus_topic,
        } = target;
        let colors = input_colors(&theme);
        let name =
            cx.new(|cx| TextInput::new("channel-name", colors, cx).with_text(current_name.clone()));
        let topic = cx.new(|cx| {
            TextInput::new("What this channel is for", colors, cx).with_text(current_topic.clone())
        });
        let mut subs = Vec::new();
        for input in [&name, &topic] {
            subs.push(
                cx.subscribe_in(input, window, |this, _, _: &Submit, window, cx| {
                    this.submit(window, cx)
                }),
            );
            subs.push(cx.subscribe(input, |_, _, _: &Cancel, cx| {
                cx.emit(ChannelEditorEvent::Dismiss)
            }));
            subs.push(cx.subscribe(input, |this, _, _: &Changed, cx| {
                this.error = None;
                cx.notify();
            }));
        }
        let focus = cx.focus_handle();
        match (renames, focus_topic && !room) {
            (false, _) => window.focus(&focus, cx),
            (true, true) => window.focus(&topic.focus_handle(cx), cx),
            (true, false) => window.focus(&name.focus_handle(cx), cx),
        }
        ChannelEditor {
            theme,
            rt,
            client,
            channel,
            current_name,
            current_topic,
            renames,
            room,
            slow_mode: slow_mode.map(|s| (s, s)),
            access,
            access_page: None,
            name,
            topic,
            error: None,
            busy: false,
            focus,
            _subs: subs,
            _task: None,
        }
    }

    /// Show who can see and use the channel, on a page of its own.
    fn open_access(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(access) = &self.access else {
            return;
        };
        let (rt, client, theme) = (self.rt.clone(), self.client.clone(), self.theme);
        let target = access.target.clone();
        let page = cx.new(|cx| AccessPage::new(rt, client, theme, target, cx));
        page.update(cx, |p, cx| p.reload(cx));
        let sub = cx.subscribe_in(&page, window, |this, _, event, window, cx| match event {
            AccessEvent::Close => cx.emit(ChannelEditorEvent::Dismiss),
            AccessEvent::Back => {
                this.access_page = None;
                if let Some(access) = &mut this.access {
                    access.summary = summary_now(&this.client, access.target.channel);
                }
                window.focus(&this.focus, cx);
                cx.notify();
            }
        });
        window.focus(&page.focus_handle(cx), cx);
        self.access_page = Some((page, sub));
        cx.notify();
    }

    /// "Who can see and use it", with how it is now: opens its page.
    fn render_access(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let access = self.access.as_ref()?;
        let t = self.theme;
        let c = t.colors;
        let title = "Who can see and use it";
        let said = SharedString::from(format!("{title}. {}", access.summary));
        let words = div()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .child(div().text_color(c.muted).child(access.summary.clone()));
        Some(
            choice_card(&t)
                .id("channel-editor-access")
                .role(Role::Button)
                .aria_label(said)
                .map(reachable)
                .flex_row()
                .items_center()
                .gap(Theme::space(3))
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(|this, _, window, cx| this.open_access(window, cx)))
                .child(icon(Icon::PrivateChannel, 16.0, c.muted))
                .child(words)
                .child(icon(Icon::Disclose, 14.0, c.muted))
                .into_any_element(),
        )
    }

    fn edits_topic(&self) -> bool {
        self.renames && !self.room
    }

    /// The new topic, if it changed.
    fn topic_change(&self, cx: &App) -> Option<String> {
        if !self.edits_topic() {
            return None;
        }
        let topic = self.topic.read(cx).text().trim();
        (topic != self.current_topic).then(|| topic.to_owned())
    }

    /// The rename, if you may and it changed.
    fn name_change(&self, cx: &App) -> Result<Option<String>, String> {
        match self.renames {
            true => name_change(self.name.read(cx).text(), &self.current_name),
            false => Ok(None),
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let rename = match self.name_change(cx) {
            Ok(rename) => rename,
            Err(why) => {
                self.error = Some(why);
                return cx.notify();
            }
        };
        let topic = self.topic_change(cx);
        let slow_mode = self
            .slow_mode
            .and_then(|(had, picked)| (had != picked).then_some(picked));
        if rename.is_none() && topic.is_none() && slow_mode.is_none() {
            return cx.emit(ChannelEditorEvent::Dismiss);
        }
        let (client, channel, room) = (self.client.clone(), self.channel, self.room);
        let job = self.rt.spawn(async move {
            if let Some(name) = rename {
                match room {
                    true => client.rename_room(channel, &name).await?,
                    false => client.rename_channel(channel, &name).await?,
                }
            }
            if let Some(topic) = topic {
                client.set_topic(channel, &topic).await?;
            }
            if let Some(seconds) = slow_mode {
                client.set_slow_mode(channel, seconds).await?;
            }
            Ok::<_, yapp_client_core::ClientError>(())
        });
        self.busy = true;
        self.error = None;
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = match job.await {
                Ok(r) => r.map_err(|e| errors::user_message(&e, "the server")),
                Err(e) => Err(e.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(ChannelEditorEvent::Saved),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl ChannelEditor {
    /// The slow-mode picker, for those who may set it.
    fn render_slow_mode(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (had, picked) = self.slow_mode?;
        let t = self.theme;
        let strip = segmented("slow-mode", "Slow mode", &t)
            .grid()
            .grid_cols(SLOW_MODES_ACROSS)
            .children(slow_mode_choices(had).into_iter().enumerate().map(
                |(i, (seconds, label))| {
                    segment(("slow-mode", i), label, seconds == picked, &t)
                        .debug_selector(move || format!("slow-mode-{i}"))
                        .px(Theme::space(1))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some((_, picked)) = this.slow_mode.as_mut() {
                                *picked = seconds;
                            }
                            this.error = None;
                            cx.notify();
                        }))
                },
            ));
        Some(
            div()
                .flex()
                .flex_col()
                .gap(Theme::space(2))
                .child(div().font_weight(FontWeight::MEDIUM).child("Slow mode"))
                .child(strip)
                .child(note(
                    "How long each person waits between messages here. Moderators, admins and \
                     the owner don't wait.",
                    &t,
                ))
                .into_any_element(),
        )
    }
}

impl Focusable for ChannelEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.renames {
            true => self.name.focus_handle(cx),
            false => self.focus.clone(),
        }
    }
}

impl Render for ChannelEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        if let Some((page, _)) = &self.access_page {
            return page.clone().into_any_element();
        }
        let t = self.theme;
        let c = t.colors;
        let title: SharedString = format!("Edit #{}", self.current_name).into();
        let name_problem = self.name_change(cx).err();
        let hint = self
            .edits_topic()
            .then(|| topic_hint(self.topic.read(cx).text()))
            .flatten();
        let too_long = hint.as_ref().is_some_and(|(_, over)| *over);
        let button: SharedString = if self.busy { "Saving…" } else { "Save" }.into();
        let ready = !too_long && name_problem.is_none();
        form::trap_focus(div().id("channel-editor"), &self.focus)
            .role(Role::Dialog)
            .aria_label(title.clone())
            .w(px(440.0))
            .p(Theme::space(5))
            .flex()
            .flex_col()
            .gap(Theme::space(4))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(c.line)
            .bg(c.bg)
            .text_color(c.text)
            .text_size(px(t.size.small))
            .child(form::dialog_header(
                title,
                Some("Everyone in the channel sees the change.".into()),
                icon_button("channel-editor-close", Icon::Close, "Close (Esc)", &t)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChannelEditorEvent::Dismiss))),
                &t,
            ))
            .when(self.renames, |d| {
                d.child(form::field("Name", &self.name, &t, window, cx))
            })
            .when_some(name_problem, |d, why| d.child(not_yet(why, &t)))
            .when(self.edits_topic(), |d| {
                d.child(form::field("Topic", &self.topic, &t, window, cx))
            })
            .when_some(hint, |d, (text, over)| {
                d.child(
                    div()
                        .text_color(if over { c.danger } else { c.muted })
                        .child(text),
                )
            })
            .children(self.render_slow_mode(cx))
            .children(self.render_access(cx))
            .when_some(self.error.clone(), |d, e| {
                d.child(problem(e, &t).font_weight(FontWeight::MEDIUM))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(Theme::space(2))
                    .child(
                        button::secondary_button("channel-editor-cancel", "Cancel", &t).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(ChannelEditorEvent::Dismiss)),
                        ),
                    )
                    .child(
                        button::answering_button(
                            "channel-editor-save",
                            button,
                            ready,
                            self.busy,
                            &t,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::a11y_tree;
    use crate::form::testing::{distinct, offline_client, press, tab_stops};

    /// The dialog for #general.
    fn open(
        cx: &mut TestAppContext,
    ) -> (
        Entity<ChannelEditor>,
        &mut VisualTestContext,
        (tokio::runtime::Runtime, tempfile::TempDir),
    ) {
        open_with(cx, None)
    }

    /// The dialog for #general, whose slow mode you may set if it's given.
    fn open_with(
        cx: &mut TestAppContext,
        slow_mode: Option<u32>,
    ) -> (
        Entity<ChannelEditor>,
        &mut VisualTestContext,
        (tokio::runtime::Runtime, tempfile::TempDir),
    ) {
        cx.update(crate::keys::bind_keys);
        let (rt, client, dir) = offline_client();
        let target = ChannelTarget {
            channel: ChannelId::new(),
            name: "general".into(),
            topic: String::new(),
            renames: true,
            room: false,
            slow_mode,
            access: None,
            focus_topic: false,
        };
        let handle = crate::job::Jobs::on(rt.handle());
        let (view, cx) = cx.add_window_view(|window, cx| {
            ChannelEditor::new(handle, client, Theme::load(true), target, window, cx)
        });
        cx.run_until_parked();
        (view, cx, (rt, dir))
    }

    #[gpui::test]
    fn what_slow_mode_does_is_there_for_a_screen_reader(cx: &mut TestAppContext) {
        let (_view, cx, _kept) = open_with(cx, Some(0));
        a11y_tree::tree(cx).explains(&[
            "How long each person waits between messages here. Moderators, admins and the owner \
             don't wait.",
        ]);
    }

    #[gpui::test]
    fn save_with_a_name_that_wont_do_isnt_disabled_and_says_why(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx);
        view.update(cx, |d, cx| {
            d.name.update(cx, |name, cx| name.set_text("no!", cx))
        });
        cx.run_until_parked();
        let why = name_change("no!", "general").unwrap_err();
        assert!(!a11y_tree::tree(cx).labelled("Save").disabled);
        press(cx, "channel-editor-save");
        assert!(a11y_tree::tree(cx).has("Alert", &why), "{why}");
    }

    #[gpui::test]
    fn tab_walks_both_fields_and_the_buttons_and_wraps_inside_the_dialog(cx: &mut TestAppContext) {
        let (view, cx, _kept) = open(cx);
        let (dialog, name, topic) = view.read_with(cx, |d, cx| {
            (
                d.focus.clone(),
                d.name.focus_handle(cx),
                d.topic.focus_handle(cx),
            )
        });
        // Topic, Cancel, Save, Close, then the name again.
        let stops = tab_stops(cx, &dialog, 5);
        assert_eq!(stops[0], topic, "Tab goes from the name to the topic");
        assert_eq!(stops[4], name, "and wraps back to the name");
        assert_eq!(distinct(&stops), 5);
    }

    #[gpui::test]
    fn the_slow_modes_are_as_wide_as_each_other_and_line_up(cx: &mut TestAppContext) {
        // 45 s is one more than we offer, set by another app.
        for current in [0, 45] {
            let (_view, cx, _kept) = open_with(cx, Some(current));
            let at: Vec<_> = (0..slow_mode_choices(current).len())
                .map(|i| {
                    let name: &'static str = format!("slow-mode-{i}").leak();
                    cx.debug_bounds(name).expect(name)
                })
                .collect();
            let across = at.iter().filter(|b| b.top() == at[0].top()).count();
            assert_eq!(at.len().div_ceil(across), 2, "two rows");
            for (i, b) in at.iter().enumerate() {
                let above = at[i % across];
                // Edges are drawn on whole pixels, so a width can be half a point off.
                let wider = (b.size.width - at[0].size.width).abs();
                assert!(
                    wider < px(1.0),
                    "choice {i} is {wider} off the first's width"
                );
                assert_eq!(b.left(), above.left(), "choice {i} is right under another");
            }
        }
    }

    #[test]
    fn slow_mode_offers_its_steps_and_keeps_one_set_elsewhere() {
        let labels = |c: Vec<(u32, String)>| c.into_iter().map(|(_, l)| l).collect::<Vec<_>>();
        assert_eq!(
            labels(slow_mode_choices(30)),
            [
                "Off", "5 s", "10 s", "30 s", "1 min", "5 min", "15 min", "1 h", "6 h"
            ]
        );
        let odd = slow_mode_choices(45);
        assert_eq!(odd.len(), 10);
        assert_eq!(odd[4], (45, "45 s".into()), "in order, after 30 s");
        assert_eq!(slow_mode_label(7200), "2 h");
        assert_eq!(slow_mode_label(120), "2 min");
    }

    #[test]
    fn the_topic_hint_shows_once_room_is_short_and_counts_characters() {
        assert_eq!(topic_hint("short"), None);
        assert_eq!(
            topic_hint(&"é".repeat(220)),
            Some(("30 characters left".into(), false))
        );
        assert_eq!(
            topic_hint(&"x".repeat(252)),
            Some(("2 characters too long".into(), true))
        );
        assert_eq!(
            topic_hint(&format!("  {}  ", "x".repeat(250))),
            Some(("0 characters left".into(), false)),
            "trimmed"
        );
    }

    #[test]
    fn a_rename_only_when_the_saved_name_differs() {
        assert_eq!(name_change("general", "general"), Ok(None));
        assert_eq!(
            name_change(" #General ", "general"),
            Ok(None),
            "same once saved"
        );
        assert_eq!(
            name_change("Town Square", "general"),
            Ok(Some("town-square".into()))
        );
        assert!(name_change("", "general").is_err());
        assert!(name_change("no!", "general").is_err());
    }
}
