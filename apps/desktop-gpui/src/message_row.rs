//! A message row in the channel or the open thread (#166, Workbench): groups of one
//! author's messages set apart by room, the name and time quiet, a continuation's
//! time in its gutter under the pointer, a message that mentions you tinted with a mark
//! at its edge, the day as quiet words in the middle and "New" as a label on a line. Pressing the
//! author's picture or name opens their profile card. The hover bar and More are
//! `toolbar` (a right-click on the row opens More's menu at the pointer); what a row
//! offers is decided in `model`.

mod cursor;
#[cfg(test)]
pub(crate) mod file_tests;
mod keyboard;
mod model;
#[cfg(test)]
mod shell_tests;
mod toolbar;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px, relative,
};
use yapp_client_core::cache::{DeliveryState, MessageView};
use yapp_client_core::format;
use yapp_domain::MessageId;
use yapp_protocol::forward::ForwardedDto;
use yapp_protocol::interactions::ComponentDto;

pub(crate) use cursor::RowCursor;
pub(crate) use keyboard::{
    COMPOSER_KIND, EditRow, FirstRow, FocusRows, LastRow, LeaveRows, OpenRow, PlayRow, ReactAgain,
    RowAuthor, RowDown, RowMore, RowUp, keys_hint,
};
pub(crate) use model::{MoreAction, RowActions};
pub(crate) use toolbar::{
    DeleteMessage, LIST_CONTEXT, PinMessage, ReactToMessage, ReplyToMessage, RowMenu, SaveMessage,
    ThreadOnMessage,
};
use yapp_protocol::http::AttachmentDto;

use crate::ahead::opens_card;
use crate::composer::ComposeTarget;
use crate::files_said::files_said;
use crate::form;
use crate::icons::{Icon, icon};
use crate::landing::aloft;
use crate::mention_pills::{Named, PillColors};
use crate::message_actions::{can_edit, can_report};
use crate::message_body::{OnSelect, Selecting};
use crate::message_list::{MessageList, layout_for, row_before, time_label};
use crate::motion::mix;
use crate::person_menu::MenuPlace;
use crate::profile_card::Opener;
use crate::shell::Shell;
use crate::still_sending::Look;
use crate::theme::Theme;
use crate::theme::contrast::over;
use crate::ui::focus::reachable;
use crate::ui::pill;
use crate::ui::tooltip::{Tips as _, Tooltip};
use crate::unread;

/// The hover group a row's gutter time follows.
const ROW_GROUP: &str = "message-row";
/// How high the line "Sending…" is, in its letters' size.
const SENDING_LINE: f32 = 1.6;

impl Shell {
    /// Row `ix` of the channel's list or the open thread's (`pane`): both offer what a
    /// message does, except that only the channel's start threads (ADR-0015).
    pub(crate) fn render_row(
        &mut self,
        pane: ComposeTarget,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let in_channel = pane == ComposeTarget::Channel;
        let head = match pane {
            ComposeTarget::Channel => None,
            ComposeTarget::Thread => self.thread.as_ref().and_then(|t| t.root_row.clone()),
        };
        let Some(list) = self.list_of(pane) else {
            return div().into_any_element();
        };
        let Some(row) = list.row(ix) else {
            return div().h(px(t.size.body * 1.45)).into_any_element();
        };
        if let Some(call) = row.call {
            let time = time_label(row.created_at_ms, &self.tz);
            return self.render_call_record(&row, &call, time.into());
        }
        let prev = row_before(ix, head.as_ref(), |p| list.row(p));
        let mut layout = layout_for(prev.as_ref(), &row, &self.tz);
        let me = self.client.user_id();
        let new_line = in_channel
            && self
                .new_after
                .is_some_and(|after| unread::starts_new(prev.as_ref(), &row, after, me));
        // Only a root with replies is shown deleted (ADR-0015): its thread still opens.
        if row.deleted {
            let t = self.theme;
            return div()
                .flex()
                .flex_col()
                .when(new_line, |d| d.child(new_divider(&t)))
                .when_some(layout.day_separator, |d, day| d.child(day_divider(day, &t)))
                .child(self.render_deleted_root(&row, pane, cx))
                .into_any_element();
        }
        let mentions_me = row.author.id != me && row.mentions(self.client.username());
        let time = time_label(row.created_at_ms, &self.tz);
        let name: SharedString = if row.author.display_name.is_empty() {
            row.author.username.clone().into()
        } else {
            row.author.display_name.clone().into()
        };
        let collapsed = self.is_collapsed(&row);
        let official = self.is_official(&row.author, cx);
        let agent = row.author.bot && self.is_known_agent(row.author.id);
        let being_edited = self.editing.as_ref().is_some_and(|e| e.is(row.id));
        let work = (in_channel && !collapsed)
            .then(|| self.work_in_row(ix, &row, cx))
            .flatten();
        let read = self.as_read_out(&row);
        let sending = self.still_sending(&row, window, cx);
        let mut label = row_label(&read, &name, &time, collapsed, (official, agent));
        if sending.says {
            label.push_str(", sending");
        }
        let taken_up = match in_channel && !row.author.bot {
            true => self.render_taken_up(ix, &row, cx),
            false => Vec::new(),
        };
        // An agent at work has its ball and its name, whoever wrote before.
        layout.header |= work.is_some();
        let says_it_all = work.as_ref().is_some_and(|work| work.says_it_all);
        // What it answers stands right above it.
        let is_under = |to: MessageId| prev.as_ref().is_some_and(|prev| prev.id == Some(to));
        let quote =
            (row.reply_to.as_ref()).filter(|to| !collapsed && !(work.is_some() && is_under(to.id)));
        let (working_ball, work) = work.map(|here| (here.ball, here.work)).unzip();
        let attachments = match (row.attachments.is_empty() || collapsed, being_edited) {
            (true, _) => None,
            (false, true) => Some(self.render_attachments_editing(&row.attachments, pane, cx)),
            (false, false) => Some(self.render_attachments(&row, pane, cx).into_any_element()),
        };
        let edit_around = (self.editing.as_ref())
            .filter(|_| being_edited)
            .map(|e| e.around[pane as usize].clone());
        let edit_box = being_edited.then(|| self.render_edit_box(pane, cx));
        let gif = match (being_edited, &row.gif, collapsed) {
            (true, _, _) => Some(self.render_edit_gif(row.local_id, cx)),
            (false, Some(g), false) => Some(self.render_gif(g, row.local_id, cx)),
            _ => None,
        };
        let reactions = self.render_reactions(pane, &row, collapsed, window, cx);
        let components = (!collapsed && !being_edited)
            .then(|| self.render_components(pane, &row, window, cx))
            .flatten();
        let job_tab = (!collapsed && in_channel && !being_edited && work.is_none())
            .then(|| self.render_job_tab(&row, cx))
            .flatten();
        let build_it = (!collapsed && in_channel && !being_edited)
            .then(|| self.render_build_it(&row, cx))
            .flatten();
        let answers = (!collapsed && in_channel)
            .then(|| row.id.and_then(|m| self.render_answers_under(m, cx)))
            .flatten();
        let poll = (!collapsed && !being_edited)
            .then(|| self.render_poll(&row, pane, cx))
            .flatten();
        let link_cards = (!collapsed && !being_edited)
            .then(|| self.render_link_cards(&row, cx))
            .flatten();
        let event = (!collapsed && !being_edited)
            .then(|| self.render_event(&row, cx))
            .flatten();
        let play = (!collapsed && !being_edited)
            .then(|| self.render_play_card(pane, &row, cx))
            .flatten();
        // A poll's question is its card's heading, and an event's or a game's name its.
        let has_card = poll.is_some() || event.is_some() || play.is_some();
        // A root's summary line, or under a reply also sent here, the way to its thread.
        let thread_summary = (in_channel && !collapsed)
            .then(|| {
                self.render_thread_summary(&row, pane, cx)
                    .or_else(|| self.render_replied_in_thread(&row, cx))
            })
            .flatten();
        let can = self.row_actions_for(pane, &row);
        let body_color = match row.state {
            DeliveryState::Sent | DeliveryState::Pending => mix(c.text, c.muted, sending.grey),
            DeliveryState::Held => c.muted,
            DeliveryState::Failed { .. } => c.danger,
        };
        let local_id = row.local_id;
        // Selecting across rows is the channel's list's.
        let selection = self.text_selection.as_ref().filter(|_| in_channel);
        // The text as shown, its formatting markup taken out: what selections are in.
        let shown = format::rendered(&row.body);
        let highlight = selection.and_then(|sel| sel.range_in_row(ix, shown.text.len()));
        let drag_active = selection.is_some_and(|sel| sel.dragging);
        let edited = edited_mark(row.edited, row.author.bot);
        let gutter = match (working_ball, layout.header) {
            (Some(ball), _) => {
                let id = ("msg-author-picture", local_id as u64 as usize);
                self.opens_profile(id.into(), &row.author, ball, cx)
            }
            (None, true) => self.render_author_picture(&row, cx),
            (None, false) => gutter_time(&time, local_id, edited, &t),
        };
        let delivery = self.render_delivery(&row.state, sending, local_id, cx);
        let text = div()
            .debug_selector(move || format!("text-{ix}"))
            .text_size(px(t.size.body))
            .line_height(relative(1.45))
            .when(
                row.body.is_empty() || being_edited || collapsed || has_card || says_it_all,
                |d| d.hidden(),
            )
            .map(|d| {
                let shell = cx.entity().downgrade();
                let on_select: OnSelect = std::rc::Rc::new(move |event, _, cx| {
                    if !in_channel {
                        return;
                    }
                    let _ = shell.update(cx, |s, cx| s.on_select(ix, event, cx));
                });
                let selecting = Selecting {
                    on_select,
                    highlight,
                    drag_active,
                };
                let menu = RowMenu::of_message(local_id, pane);
                let numbers = self.numbers_in(&row);
                d.child(self.render_message_text(
                    shown,
                    body_color,
                    menu,
                    numbers,
                    Some(selecting),
                    cx,
                ))
            })
            .when(
                edited_mark(row.edited, row.author.bot) == Some(Edited::Inline),
                |d| {
                    d.child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child("(edited)"),
                    )
                },
            );
        // Words that were just sent are on their way here from where they were written.
        let landing = self.landing(pane, &row, cx);
        let text = match landing.filter(|_| !row.body.is_empty()) {
            Some(landing) => {
                let now = cx.background_executor().now();
                aloft(
                    text.into_any_element(),
                    landing,
                    (
                        over(c.fill, c.raised).into(),
                        PillColors::of(Named::Someone, &t),
                    ),
                    now,
                )
            }
            None => text.into_any_element(),
        };
        // The keyboard's row (#238): its bar out and lit as if hovered, and the item a
        // screen reader is on.
        let author = MenuPlace::Author(pane, local_id);
        let keyboard_on = self.keyboard_row(pane) == Some(local_id);
        let bar_shown = !being_edited
            && (can.any()
                && crate::message_actions::toolbar_shown(
                    local_id,
                    self.hovered_row,
                    self.over_toolbar,
                    self.keyboard_row(pane),
                )
                || self.row_menu_open_on(pane, local_id));
        let lit = being_edited
            || keyboard_on
            || self.over_toolbar == Some(local_id)
            || self.quick_reactions.is_under(pane, local_id)
            || self.row_menu_open_on(pane, local_id)
            || self.person_menu.target().is_some_and(|m| m.place == author);
        div()
            .id(("msg", local_id as u64 as usize))
            .w_full()
            .flex()
            .flex_col()
            .when(new_line, |d| d.child(new_divider(&t)))
            .when_some(layout.day_separator, |d, day| d.child(day_divider(day, &t)))
            .child(
                div()
                    .id(("msg-body", local_id as u64 as usize))
                    .group(ROW_GROUP)
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        let now = if *over {
                            Some(local_id)
                        } else {
                            this.hovered_row.filter(|&r| r != local_id)
                        };
                        if now != this.hovered_row {
                            this.hovered_row = now;
                            cx.notify();
                        }
                    }))
                    .role(Role::ListItem)
                    .aria_label(SharedString::from(label))
                    .when(keyboard_on, |d| {
                        d.aria_selected(true).aria_active_descendant()
                    })
                    .flex()
                    .gap(Theme::space(3))
                    .mx(Theme::space(2))
                    .px(Theme::space(2))
                    .rounded(px(t.radius.md))
                    // Half of the room over a group is the row's own, so it's lit with it.
                    .when(layout.header, |d| {
                        let half = px(t.layout.message_group_gap / 2.0);
                        d.mt(half).pt(half)
                    })
                    .when(!layout.header, |d| d.pt(px(1.0)))
                    .pb(px(2.0))
                    .relative()
                    // Lit while the pointer is on it, on its toolbar (which blocks the
                    // row's own hover beneath it), or while its More menu is open.
                    .when(lit, |d| d.bg(c.hover))
                    // A message mentioning you: tinted, with a mark at its edge.
                    .when(mentions_me && !collapsed, |d| {
                        d.bg(c.mention_me).child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(6.0))
                                .bottom(px(6.0))
                                .w(px(3.0))
                                .rounded_full()
                                .bg(c.accent),
                        )
                    })
                    .hover(|s| s.bg(c.hover))
                    .children(self.render_found_mark(local_id, cx))
                    // The list takes the keys itself when the row is pressed, but not when
                    // a button in it is: pressing In while you write leaves the caret be.
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.clicked_row(pane);
                        cx.notify();
                    }))
                    .child(gutter)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(layout.header, |d| {
                                d.child(self.render_row_header(
                                    pane,
                                    &row,
                                    name.clone(),
                                    &time,
                                    (official, agent),
                                    cx,
                                ))
                            })
                            // Without the name, its menu opens where it would be.
                            .when(!layout.header, |d| {
                                d.children(
                                    self.render_person_menu(author, cx)
                                        .map(|menu| div().relative().child(menu)),
                                )
                            })
                            .when(collapsed, |d| d.child(self.render_collapsed(local_id, cx)))
                            .when_some(quote, |d, quote| {
                                d.child(self.render_quote(local_id, quote, cx))
                            })
                            .when_some(row.forwarded.as_ref().filter(|_| !collapsed), |d, f| {
                                d.child(forwarded_line(f, &t))
                            })
                            .children(work)
                            .child(text)
                            .map(|d| match edit_around {
                                // What's round the edit takes no press: its parts keep
                                // those.
                                Some(around) => d.child(
                                    div()
                                        .track_focus(&around)
                                        .flex()
                                        .flex_col()
                                        .children(edit_box)
                                        .children(gif)
                                        .children(attachments),
                                ),
                                None => d.children(gif).children(attachments),
                            })
                            .children(components)
                            .children(job_tab)
                            .children(build_it)
                            .children(answers)
                            .children(poll)
                            .children(event)
                            .children(play)
                            .children(link_cards)
                            .children(reactions)
                            .children(thread_summary)
                            .children(delivery),
                    )
                    // A right-click opens More's menu at the pointer (right-click menus,
                    // slice 2); not on the row being edited, which has its own controls.
                    .when(!being_edited && !model::more(&can).is_empty(), |d| {
                        d.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, press, window, cx| {
                                this.row_right_clicked(local_id, pane, press, window, cx)
                            }),
                        )
                    })
                    // The row being edited has its own controls; the bar would cover its box.
                    .when(bar_shown, |d| {
                        d.child(self.row_actions(pane, &row, can, cx))
                    }),
            )
            .children(taken_up)
            .into_any_element()
    }

    /// What a screen reader calls `row`, and says as it comes (`news_said.rs`).
    pub(crate) fn row_says(&mut self, row: &MessageView, cx: &mut Context<Self>) -> String {
        let time = time_label(row.created_at_ms, &self.tz);
        let official = self.is_official(&row.author, cx);
        let collapsed = self.is_collapsed(row);
        let agent = row.author.bot && self.is_known_agent(row.author.id);
        let name = shown_name(&row.author);
        let read = self.as_read_out(row);
        row_label(&read, name, &time, collapsed, (official, agent))
    }

    /// The list of messages above `pane`'s composer, if it's open.
    pub(crate) fn list_of(&mut self, pane: ComposeTarget) -> Option<&mut MessageList> {
        match pane {
            ComposeTarget::Channel => self.list.as_mut(),
            ComposeTarget::Thread => self.thread.as_mut().map(|t| &mut t.list),
        }
    }

    /// Someone you blocked: their message stays folded until you ask to see it. An event
    /// you answered is yours too, and isn't.
    pub(crate) fn is_collapsed(&self, row: &MessageView) -> bool {
        let hidden = match &row.event {
            Some(held) => self.client.event_is_hidden(held),
            None => self.client.is_blocked(row.author.id),
        };
        hidden && !self.shown_anyway.contains(&row.local_id)
    }

    /// What `row` offers in `pane` (the hover bar, More and the keys alike).
    pub(crate) fn row_actions_for(&self, pane: ComposeTarget, row: &MessageView) -> RowActions {
        let in_channel = pane == ComposeTarget::Channel;
        let collapsed = self.is_collapsed(row);
        let reactable = Self::can_react(row) && !collapsed && !self.fixture;
        let me = self.client.user_id();
        RowActions {
            react: reactable,
            reply: reactable,
            save: reactable,
            pin: reactable && self.may_pin(),
            // No threads in threads (ADR-0015).
            thread: in_channel
                && !collapsed
                && !self.fixture
                && crate::thread_summary::can_start_thread(row, self.client.server_has_threads()),
            edit: can_edit(row, me, self.may_change_words()),
            delete: self.may_delete(row),
            // Yours or one you may delete, as the server has it.
            only_links: !collapsed
                && !self.shown_link_cards(row).is_empty()
                && self.may_delete(row),
            copy: !collapsed && !row.body.trim().is_empty(),
            forward: !collapsed
                && !self.fixture
                && crate::message_actions::can_forward(row, self.client.server_has_forward()),
            report: !self.fixture && self.client.server_has_moderation() && can_report(row, me),
            remind: !collapsed
                && self.offers_reminders()
                && crate::message_actions::can_remind(row),
            // From the channel's own list (a thread's replies have their own marks).
            mark_unread: in_channel
                && !self.fixture
                && row.seq.is_some()
                && self.client.server_has_mark_unread(),
            link: !self.fixture
                && (self.channel.zip(row.id))
                    .is_some_and(|(c, m)| self.client.message_link(c, m).is_some()),
        }
    }

    /// The author's picture at the head of a group: it opens their profile card, and a
    /// right-click their menu (#144).
    fn render_author_picture(&mut self, row: &MessageView, cx: &mut Context<Self>) -> AnyElement {
        let size = self.theme.layout.avatar_size;
        let picture = self.render_avatar(&row.author, size, cx);
        let id = ("msg-author-picture", row.local_id as u64 as usize);
        self.opens_profile(id.into(), &row.author, picture, cx)
    }

    /// `picture` of `author`: pressed it opens their card, and right-clicked their menu.
    pub(crate) fn opens_profile(
        &self,
        id: gpui::ElementId,
        author: &yapp_protocol::http::UserDto,
        picture: impl gpui::IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let size = self.theme.layout.avatar_size;
        let (author, menu_for) = (author.clone(), author.clone());
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(SharedString::from(format!(
                "{}'s profile",
                shown_name(&author)
            )))
            .flex_none()
            .h(px(size))
            .cursor_pointer()
            .map(|d| opens_card(d, &author, cx))
            .on_click(cx.listener(move |this, click, window, cx| {
                cx.stop_propagation();
                this.toggle_profile_card(author.clone(), Opener::Author, click, window, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    cx.stop_propagation();
                    this.author_right_clicked(menu_for.clone(), press, window, cx)
                }),
            )
            .child(picture)
            .into_any_element()
    }

    /// The group's head: the author's name (it opens their profile card, and a
    /// right-click their menu), a Bot badge
    /// for an app's bot, and the time, quiet.
    fn render_row_header(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        name: SharedString,
        time: &str,
        (official, agent): (bool, bool),
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let c = t.colors;
        let author = row.author.clone();
        let menu_for = row.author.clone();
        let local_id = row.local_id;
        let place = MenuPlace::Author(pane, local_id);
        // Its app card needs no profile.
        let app_card = official && self.workspace_apps.of_bot(author.id).is_some();
        let colour = author_colour(self.chosen_paint(row.author.id), &t);
        div()
            .flex()
            .items_baseline()
            .gap(Theme::space(2))
            .child(
                div()
                    .id(("msg-author", local_id as u64 as usize))
                    .debug_selector(move || format!("author-{local_id}"))
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("{name}'s profile")))
                    .map(reachable)
                    .focus_visible(|s| s.underline())
                    .text_size(px(t.size.body))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when_some(colour, |d, colour| d.text_color(colour))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .when(!app_card, |d| opens_card(d, &row.author, cx))
                    .on_click(cx.listener(move |this, click, window, cx| {
                        cx.stop_propagation();
                        // What the badge means, and what the bot can do, is on its app card.
                        let app = this.workspace_apps.of_bot(author.id).cloned();
                        match app.filter(|_| official) {
                            Some(app) => {
                                this.toggle_app_card(app, Opener::Author, click, window, cx)
                            }
                            None => this.toggle_profile_card(
                                author.clone(),
                                Opener::Author,
                                click,
                                window,
                                cx,
                            ),
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, press, window, cx| {
                            cx.stop_propagation();
                            this.author_right_clicked(menu_for.clone(), press, window, cx)
                        }),
                    )
                    .child(name)
                    .map(|name| self.author_with_menu(name, &row.author, place, cx)),
            )
            .when(row.author.bot, |head| {
                head.child(match agent {
                    true => pill::agent_tag(official, &t),
                    false => pill::bot_tag(official, &t),
                })
            })
            .child(
                div()
                    .id(("msg-time", row.local_id as u64 as usize))
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .when(
                        edited_mark(row.edited, row.author.bot) == Some(Edited::InTime),
                        |d| d.tip(Tooltip::builder("Edited", t)),
                    )
                    .child(time.to_owned()),
            )
    }

    /// The fold over a blocked person's message, with Show.
    fn render_collapsed(&self, local_id: i64, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let c = t.colors;
        div()
            .flex()
            .gap(Theme::space(2))
            .text_size(px(t.size.small))
            .text_color(c.muted)
            .child("Message from someone you blocked.")
            .child(
                form::link(
                    ("show-blocked", local_id as u64 as usize),
                    "Show",
                    c.accent_text,
                    &t,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.shown_anyway.insert(local_id);
                    cx.notify();
                })),
            )
    }

    /// "Sending…" while the row is `sending`, or why it failed with Retry.
    fn render_delivery(
        &self,
        state: &DeliveryState,
        sending: Look,
        local_id: i64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let line = |color| {
            div()
                .flex()
                .items_center()
                .gap(Theme::space(1))
                .text_size(px(t.size.caption))
                .text_color(color)
        };
        match state {
            DeliveryState::Sent | DeliveryState::Pending => (sending.line > 0.0).then(|| {
                let high = px(t.size.caption * SENDING_LINE);
                let line = line(c.muted)
                    .h(high)
                    .line_height(high)
                    .child(icon(Icon::Pending, 12.0, c.muted))
                    .child("Sending…");
                div()
                    .debug_selector(move || format!("sending-{local_id}"))
                    .h(high * sending.line)
                    .overflow_hidden()
                    .opacity(sending.line)
                    .child(line)
                    .into_any_element()
            }),
            // The word filter held it (beta slice 5b): only its author sees it, until a
            // moderator releases it.
            DeliveryState::Held => Some(
                line(c.muted)
                    .child(icon(Icon::Pending, 12.0, c.muted))
                    .child("Held for a moderator to review")
                    .into_any_element(),
            ),
            DeliveryState::Failed { reason } => Some(
                line(c.danger)
                    .child(icon(Icon::Failed, 12.0, c.danger))
                    // `min_w_0` lets a long reason wrap within the column, Retry beside it.
                    .child(div().min_w_0().child(format!("Not sent: {reason}")))
                    .child(
                        div()
                            .id(("retry", local_id as u64 as usize))
                            .role(Role::Button)
                            .aria_label("Retry sending")
                            .map(reachable)
                            .underline()
                            .cursor_pointer()
                            .focus_visible(|s| s.border_1().border_color(c.focus_ring))
                            .on_click(cx.listener(move |this, _, _, cx| this.retry(local_id, cx)))
                            .flex()
                            .items_center()
                            .gap(Theme::space(1))
                            .child(icon(Icon::Retry, 12.0, c.danger))
                            .child("Retry"),
                    )
                    .into_any_element(),
            ),
        }
    }
}

/// The name a person goes by here.
pub(crate) fn shown_name(user: &yapp_protocol::http::UserDto) -> &str {
    match user.display_name.is_empty() {
        true => &user.username,
        false => &user.display_name,
    }
}

/// What a screen reader says for a row: who (and that it's a bot: "Poll (bot), 14:02:
/// …"), when, what (and its files or GIF).
fn row_label(
    row: &MessageView,
    name: &str,
    time: &str,
    collapsed: bool,
    (official, agent): (bool, bool),
) -> String {
    let name = match (row.author.bot, agent) {
        (true, true) => format!("{name} {}", pill::spoken_agent(official)),
        (true, false) => format!("{name} {}", pill::spoken(official)),
        (false, _) => name.to_owned(),
    };
    // Said for a bot's edits too, where "(edited)" isn't drawn.
    let time = match row.edited {
        true => format!("{time}, edited"),
        false => time.to_owned(),
    };
    if collapsed {
        return format!("{name}, {time}: message from someone you blocked");
    }
    let files = match row.attachments.as_slice() {
        // Its length in words, which "0:12" isn't when read out.
        [
            AttachmentDto {
                voice: Some(voice), ..
            },
        ] => Some(crate::voice_message::spoken(*voice)),
        [
            AttachmentDto {
                video: Some(video), ..
            },
        ] => Some(crate::video_message::spoken(*video)),
        files => files_said(files),
    };
    let files = files.map_or_else(String::new, |said| format!(" ({said})"));
    let gif = match &row.gif {
        Some(g) if g.title.trim().is_empty() => " (GIF)".to_owned(),
        Some(g) => format!(" (GIF: {})", g.title.trim()),
        None => String::new(),
    };
    // What it says is its own group, under the text.
    let has_card = (row.components.iter()).any(|c| matches!(c, ComponentDto::Card(_)));
    let card = if has_card { " (card)" } else { "" };
    let forwarded = match &row.forwarded {
        Some(f) => format!("{}: ", forwarded_label(f)),
        None => String::new(),
    };
    // As it shows: a screen reader reads no markup or code block fences.
    let text = format::rendered(&row.body).text;
    format!(
        "{name}, {time}: {forwarded}{}{files}{gif}{card}",
        text.chars().take(280).collect::<String>()
    )
}

/// What a forwarded copy says above its text.
pub(crate) fn forwarded_label(forwarded: &ForwardedDto) -> String {
    match &forwarded.from {
        Some(name) => format!("Forwarded from #{name}"),
        None => "Forwarded".to_owned(),
    }
}

/// The quiet line over a forwarded copy: an arrow and where it came from, if it says.
fn forwarded_line(forwarded: &ForwardedDto, t: &Theme) -> gpui::Div {
    let c = t.colors;
    div()
        .flex()
        .items_center()
        .gap(Theme::space(1))
        .text_size(px(t.size.caption))
        .text_color(c.muted)
        .child(icon(Icon::Forward, 12.0, c.muted).flex_none())
        .child(forwarded_label(forwarded))
}

/// How a row says it was edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edited {
    /// "(edited)" under a person's text.
    Inline,
    /// "Edited" in its time's tooltip: a bot updating its own message in place (a new
    /// roll, a count) is what it's for, so it isn't flagged in the text.
    InTime,
}

/// How a row that's `edited`, by a person or a `bot`, says so (if it was).
fn edited_mark(edited: bool, bot: bool) -> Option<Edited> {
    match (edited, bot) {
        (false, _) => None,
        (true, false) => Some(Edited::Inline),
        (true, true) => Some(Edited::InTime),
    }
}

/// A continuation's gutter: its time, shown only while the pointer is on the row (with
/// "Edited" in its tooltip for a bot's updated message).
fn gutter_time(time: &str, local_id: i64, edited: Option<Edited>, t: &Theme) -> AnyElement {
    div()
        .id(("gutter-time", local_id as u64 as usize))
        .when(edited == Some(Edited::InTime), |d| {
            d.tip(Tooltip::builder("Edited", *t))
        })
        .flex_none()
        .w(px(t.layout.avatar_size))
        // "23:30" is a little wider than the avatar column: kept on one line and set
        // against the text, it spills into the row's padding, never onto the message.
        .flex()
        .justify_end()
        .whitespace_nowrap()
        .pt(px(3.0))
        .text_size(px(t.size.caption))
        .text_color(gpui::transparent_black())
        .group_hover(ROW_GROUP, |s| s.text_color(t.colors.muted))
        .child(time.to_owned())
        .into_any_element()
}

/// The day a group of messages was sent.
fn day_divider(day: String, t: &Theme) -> Div {
    div()
        .flex()
        .justify_center()
        .pt(Theme::space(4))
        .pb(Theme::space(1))
        .text_size(px(t.size.caption))
        .text_color(t.colors.muted)
        .child(day)
}

/// Where the messages since you last read begin: a label on a line across the list.
fn new_divider(t: &Theme) -> Div {
    let line = t.colors.accent;
    div()
        .pt(Theme::space(2))
        .flex()
        .items_center()
        .gap(Theme::space(2))
        .px(Theme::space(4))
        .child(div().flex_1().h(px(1.0)).bg(line))
        .child(
            div()
                .px(Theme::space(2))
                .py(px(1.0))
                .rounded_full()
                .bg(t.colors.accent_strong)
                .text_size(px(t.size.caption))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.colors.on_strong)
                .child("New messages"),
        )
        .child(div().flex_1().h(px(1.0)).bg(line))
}

/// The colour of an author's name at the head of their messages: their own colour
/// (`paint`), made readable, or `None` to keep the text colour when they chose none.
fn author_colour(paint: Option<crate::avatar::Paint>, t: &Theme) -> Option<gpui::Hsla> {
    paint.map(|p| p.name(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_author_without_a_colour_keeps_the_text_colour_and_one_with_it_shows_theirs() {
        use yapp_domain::ProfileColour;

        use crate::avatar::Paint;
        for dark in [false, true] {
            let t = Theme::load(dark);
            assert_eq!(author_colour(None, &t), None, "as today");
            let rose = Paint::chosen(Some(ProfileColour::Rose));
            assert_eq!(author_colour(rose, &t), rose.map(|p| p.name(&t)));
        }
    }

    #[test]
    fn a_forwarded_copy_says_from_where_only_if_it_may() {
        let named = ForwardedDto {
            from: Some("general".into()),
        };
        assert_eq!(forwarded_label(&named), "Forwarded from #general");
        assert_eq!(forwarded_label(&ForwardedDto { from: None }), "Forwarded");
    }

    #[test]
    fn a_bots_edit_is_in_its_time_tooltip_and_a_persons_under_the_text() {
        assert_eq!(edited_mark(false, false), None);
        assert_eq!(edited_mark(false, true), None);
        assert_eq!(edited_mark(true, false), Some(Edited::Inline));
        assert_eq!(edited_mark(true, true), Some(Edited::InTime));
    }
}
