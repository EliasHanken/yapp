//! Drawing the channel list: each part's name, its rows, and what's said of a folded one.

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Role, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    div, prelude::FluentBuilder as _, px,
};
use yapp_client_core::cache::ChannelSummary;
use yapp_domain::{ChannelId, SectionId};

use super::carrying::{Cargo, ListDrag, Over};
use super::moving::section_of;
use super::{ARRANGED, Block, Group, MoveDown, MoveUp, ROOMS};
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::{InView, in_view};
use crate::ui::menu::ShowMenu;
use crate::ui::note::note;
use crate::ui::pill;
use crate::ui::section_label::section_label;
use crate::unread;

/// Around a section's name, so its ⋯ shows with the pointer anywhere on it.
const HEADER: &str = "section-header";

/// The name of a part as shown, and what a screen reader says of it.
fn said(block: &Block) -> (String, String) {
    let count = block.shown.len() + block.hidden.len();
    let shown = match (block.group, count) {
        (Group::Quiet, 1) => "Quiet, 1 channel".to_owned(),
        (Group::Quiet, n) => format!("Quiet, {n} channels"),
        _ => block.name.clone(),
    };
    let mut aria = match block.group {
        Group::Section(_) => format!("Section {shown}"),
        _ => shown.clone(),
    };
    if let Some(n) = unread::badge(block.unread) {
        aria = format!("{aria}, {n} unread");
    }
    if let Some(n) = unread::badge(block.mentions) {
        aria = format!("{aria}, {n} for you");
    }
    (shown, aria)
}

impl Shell {
    /// The parts of the list, one under another, with the channels' `rows` in them.
    /// `start_room` follows the temporary rooms.
    pub(crate) fn render_channel_blocks(
        &self,
        blocks: Vec<Block>,
        mut rows: HashMap<ChannelId, AnyElement>,
        start_room: Option<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sections = blocks.iter().any(|b| section_of(b).is_some());
        let is_quiet = |b: &Block| b.group == Group::Quiet;
        let (quiet, listed): (Vec<_>, Vec<_>) = blocks.into_iter().partition(is_quiet);
        let mut draw = |block: Block, cx: &mut Context<Self>| {
            let rows = (block.shown.iter())
                .filter_map(|channel| rows.remove(channel))
                .collect();
            self.render_block(block, rows, sections, cx)
        };
        // Among sections it's a part of its own, or it would look like the last one's.
        let own_part = sections && !listed.iter().any(|b| b.group == Group::Rooms);
        let start_room = start_room.map(|row| match own_part {
            true => self.name_rooms(div()).child(row),
            false => row,
        });
        let listed: Vec<_> = listed.into_iter().map(|b| draw(b, cx)).collect();
        let quiet: Vec<_> = quiet.into_iter().map(|b| draw(b, cx)).collect();
        let list = div()
            .flex()
            .flex_col()
            .gap(px(1.0))
            .children(listed)
            .children(start_room)
            .children(quiet);
        match self.may_arrange_here() {
            true => self.takes_carried(list, cx).into_any_element(),
            false => list.into_any_element(),
        }
    }

    /// The name of the temporary rooms' part on top of `part`, apart from what's above it.
    fn name_rooms(&self, part: Div) -> Div {
        let label = section_label(ROOMS, &self.theme);
        part.mt(Theme::space(2))
            .child(label.px(Theme::space(2)).py(px(4.0)))
    }

    /// One part: its name, if it has one here, and its rows. It has no element id, so a
    /// row that moves to another part keeps the keys.
    fn render_block(
        &self,
        block: Block,
        rows: Vec<AnyElement>,
        among_sections: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;
        let part = div().relative().flex().flex_col().gap(px(1.0));
        let empty = block.is_empty();
        match block.group {
            Group::Loose => part
                .when(empty && among_sections && self.carries_channel(), |d| {
                    d.child(self.render_no_section(cx))
                })
                .children(rows),
            // Without sections, rooms follow the other channels as they always did.
            Group::Rooms => part
                .when(among_sections, |d| self.name_rooms(d))
                .children(rows),
            Group::Quiet => part
                .mt(Theme::space(2))
                .child(self.header_in_view(&block, cx))
                .children(rows),
            Group::Section(section) => {
                let part = part
                    .mt(Theme::space(2))
                    .child(self.header_in_view(&block, cx))
                    .children(rows)
                    .when(empty, |d| {
                        // Not "empty": it may hold channels you can't see.
                        let id = SharedString::from(format!("empty-section-{section}"));
                        d.child(hint("Drag channels here, or use a channel's menu", &t).id(id))
                    });
                if !self.may_arrange_here() {
                    return part;
                }
                let line = match self.carried_over() {
                    Some(Over::Section { section: s, after }) if s == section => Some(after),
                    _ => None,
                };
                self.is_carried_over(
                    part,
                    |cargo| matches!(cargo, Cargo::Section(_)),
                    move |after| Over::Section { section, after },
                    cx,
                )
                .children(line.map(|after| self.drop_line(after)))
            }
        }
    }

    /// Where to let a channel go that's to be in no section, when none is.
    fn render_no_section(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let t = self.theme;
        let place = hint("In no section", &t)
            .rounded(px(t.radius.sm))
            .when(self.carried_over() == Some(Over::Into(None)), |d| {
                d.bg(t.colors.selected)
            });
        let is_channel = |cargo| matches!(cargo, Cargo::Channel(_));
        self.is_carried_over(place, is_channel, |_| Over::Into(None), cx)
    }

    /// [`Self::render_block_header`], scrolled to when it gets the keys.
    fn header_in_view(&self, block: &Block, cx: &mut Context<Self>) -> InView {
        let id = section_of(block).map_or("quiet".to_owned(), |s| s.to_string());
        let id = SharedString::from(format!("section-in-view-{id}"));
        in_view(id, self.render_block_header(block, cx))
    }

    /// A section's name, or Quiet's: a button that folds it.
    fn render_block_header(&self, block: &Block, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let section = section_of(block);
        let id = section.map_or("section-quiet".to_owned(), |s| format!("section-{s}"));
        let (shown, aria) = said(block);
        // Mentions of you show instead of the plain count, as on a channel's row.
        let badge = match unread::row_badge(block.unread, block.mentions, false) {
            Some(unread::RowBadge::Mentions(m)) => Some(pill::count(m, pill::Count::ForYou, &t)),
            Some(unread::RowBadge::Unread(n)) => Some(pill::count(n, pill::Count::Unread, &t)),
            None => None,
        };
        let chevron = match block.folded {
            true => Icon::Disclose,
            false => Icon::Unfold,
        };
        let header = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(|| id)
            .role(Role::Button)
            .aria_label(SharedString::from(aria))
            .aria_expanded(!block.folded)
            .map(reachable)
            .when_some(self.channel_list.keys.names.get(&section), |d, keys| {
                d.track_focus(keys)
            })
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            // The chevron stands out to the left of the names it folds.
            .pl(px(3.0))
            .pr(Theme::space(2))
            .py(px(3.0))
            .rounded(px(t.radius.sm))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_size(px(t.size.caption))
            .font_weight(FontWeight::MEDIUM)
            .text_color(if badge.is_some() { c.text } else { c.muted })
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .child(icon(chevron, 12.0, c.muted).flex_none())
            .child(div().flex_1().min_w_0().truncate().child(shown))
            .children(badge)
            .on_click(cx.listener(move |this, _, _, cx| match section {
                Some(section) => this.toggle_fold(section, cx),
                None => this.toggle_quiet_fold(cx),
            }));
        let Some(section) = section.filter(|_| self.may_arrange_here()) else {
            return header.into_any_element();
        };
        let drag = ListDrag {
            cargo: Cargo::Section(section),
            name: block.name.clone(),
        };
        let header = self.picks_up(header, drag, cx);
        self.render_arranged_header(section, &block.name, header, cx)
    }

    /// A section's `header` for someone who may arrange: with its menu, and channels to
    /// let go on it.
    fn render_arranged_header(
        &self,
        section: SectionId,
        name: &str,
        header: gpui::Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let more = icon_button(
            SharedString::from(format!("section-menu-{section}")),
            Icon::More,
            "Section menu",
            &t,
        )
        .aria_label(SharedString::from(format!("Menu for {name}")))
        .size(px(20.0))
        .opacity(0.0)
        .group_hover(HEADER, |s| s.opacity(1.0))
        .focus_visible(|s| s.opacity(1.0).border_color(t.colors.focus_ring))
        .on_click(cx.listener(move |this, click, window, cx| {
            this.channel_list
                .menu
                .button_clicked(section, click, window, cx);
            cx.notify();
        }));
        let row = div()
            .group(HEADER)
            .key_context(ARRANGED)
            .relative()
            .flex()
            .items_center()
            .rounded(px(t.radius.sm))
            .when(
                self.carried_over() == Some(Over::Into(Some(section))),
                |d| d.bg(t.colors.selected),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, press, window, cx| {
                    this.channel_list
                        .menu
                        .right_clicked(section, press, window, cx);
                    cx.notify();
                }),
            )
            .on_action(cx.listener(move |this, _: &ShowMenu, window, cx| {
                this.channel_list.menu.keyed(section, window, cx);
                cx.notify();
            }))
            .on_action(
                cx.listener(move |this, _: &MoveUp, _, cx| this.move_section(section, true, cx)),
            )
            .on_action(
                cx.listener(move |this, _: &MoveDown, _, cx| this.move_section(section, false, cx)),
            )
            .child(header)
            .child(more)
            .children(self.render_section_menu(section, cx));
        self.is_carried_over(
            row,
            |cargo| matches!(cargo, Cargo::Channel(_)),
            move |_| Over::Into(Some(section)),
            cx,
        )
        .into_any_element()
    }

    /// Whether you may move `channel`; a temporary room keeps its place.
    fn may_move(&self, channel: ChannelId) -> bool {
        self.may_arrange_here() && self.client.room(channel).is_none()
    }

    /// `row`, the row of `ch` itself, for someone who may move it: to pick up. Without
    /// the people in a voice room under it: dragging one of them never moves the room.
    pub(crate) fn row_to_pick_up(
        &self,
        row: gpui::Stateful<Div>,
        ch: &ChannelSummary,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        if !self.may_move(ch.id) {
            return row;
        }
        let drag = ListDrag {
            cargo: Cargo::Channel(ch.id),
            name: ch.name.clone(),
        };
        self.picks_up(row, drag, cx)
    }

    /// `row`, all that's drawn of `ch`, for someone who may move it: to let others go
    /// beside, and to move with the keys. A temporary room, or anyone else's row, as it is.
    pub(crate) fn arranged_row(
        &self,
        row: gpui::Stateful<Div>,
        ch: &ChannelSummary,
        blocks: &[Block],
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let channel = ch.id;
        let row = row.relative();
        if !self.may_move(channel) {
            return row;
        }
        let line = match self.carried_over() {
            Some(Over::Channel {
                channel: over,
                after,
                ..
            }) if over == channel => Some(after),
            _ => None,
        };
        let section = self.section_holding(channel);
        // Not from Quiet's own rows: what's beside them there isn't where they are.
        let mut under_quiet = blocks.iter().filter(|b| b.group == Group::Quiet);
        let quiet = under_quiet.any(|b| b.shown.contains(&channel));
        row.key_context(ARRANGED)
            .on_action(
                cx.listener(move |this, _: &MoveUp, _, cx| this.move_channel(channel, true, cx)),
            )
            .on_action(
                cx.listener(move |this, _: &MoveDown, _, cx| this.move_channel(channel, false, cx)),
            )
            .when(!quiet, |d| {
                self.is_carried_over(
                    d,
                    |cargo| matches!(cargo, Cargo::Channel(_)),
                    move |after| Over::Channel {
                        channel,
                        section,
                        after,
                    },
                    cx,
                )
            })
            .children(line.map(|after| self.drop_line(after)))
    }
}

/// A line of small print among the rows.
fn hint(text: &'static str, t: &Theme) -> Stateful<Div> {
    note(text, t)
        .px(Theme::space(2))
        .py(px(4.0))
        .text_size(px(t.size.caption))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_says_its_name_and_what_it_hides() {
        let mut block = Block::new(Group::Section(SectionId::new()), "Work", true);
        assert_eq!(said(&block), ("Work".into(), "Section Work".into()));
        (block.unread, block.mentions) = (120, 1);
        assert_eq!(said(&block).1, "Section Work, 99+ unread, 1 for you");
        let mut quiet = Block::new(Group::Quiet, "Quiet", true);
        quiet.hidden = vec![ChannelId::new()];
        assert_eq!(said(&quiet).0, "Quiet, 1 channel");
        quiet.shown = vec![ChannelId::new()];
        assert_eq!(said(&quiet).1, "Quiet, 2 channels");
    }
}
