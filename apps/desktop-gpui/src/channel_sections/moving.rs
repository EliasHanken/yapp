//! Moving channels and sections, for those who manage channels: from a channel's menu, a
//! section's menu and the keyboard. Each move asks the server for one thing, "this before
//! that", never for a place by number: it may hold channels you can't see.

use std::future::Future;

use gpui::{AnyElement, Context, Window};
use yapp_client_core::ClientError;
use yapp_client_core::cache::{ChannelSummary, WorkspaceView};
use yapp_domain::{ChannelId, Power, SectionId};

use super::naming::Naming;
use super::{Block, Group};
use crate::confirm::{Confirmation, asks};
use crate::icons::Icon;
use crate::keys;
use crate::shell::Shell;
use crate::ui::menu::{Menu, MenuEvent, MenuItem};

/// Where `moving` goes to be next to `target` in `order` (which may not have it yet):
/// before which one, or last. `None` if it's there already.
pub(super) fn beside<T: Copy + PartialEq>(
    order: &[T],
    moving: T,
    target: T,
    after: bool,
) -> Option<Option<T>> {
    if moving == target {
        return None;
    }
    let others: Vec<T> = order.iter().copied().filter(|x| *x != moving).collect();
    let at = others.iter().position(|x| *x == target)? + usize::from(after);
    let before = others.get(at).copied();
    let is = (order.iter().position(|x| *x == moving)).map(|i| order.get(i + 1).copied());
    (is != Some(before)).then_some(before)
}

/// One step up or down for `moving`, past the next one `shown` that way, wherever that is
/// in `order` (some of it may be under Quiet).
fn step<T: Copy + PartialEq>(order: &[T], shown: &[T], moving: T, up: bool) -> Option<Option<T>> {
    let i = shown.iter().position(|x| *x == moving)?;
    let next = match up {
        true => i.checked_sub(1)?,
        false => i + 1,
    };
    beside(order, moving, *shown.get(next)?, !up)
}

/// Where a channel can go, for its menu; only for someone who may move it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Arrange {
    /// The workspace's sections, in order.
    pub sections: Vec<(SectionId, String)>,
    /// The one it's in.
    pub section: Option<SectionId>,
    /// There's one above it, and below it, to go past.
    pub up: bool,
    pub down: bool,
}

/// Something to do with a section, chosen from its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SectionAction {
    Rename,
    Up,
    Down,
    New,
    /// Delete it (asks first); its channels stay.
    Delete,
}

fn section_menu(name: &str, up: bool, down: bool) -> Menu<SectionAction> {
    use SectionAction::*;
    Menu::new("section-menu", name.to_owned())
        .width(200.0)
        .item(MenuItem::new(Rename, "Rename").icon(Icon::Edit))
        .item(
            MenuItem::new(Up, "Move up")
                .icon(Icon::Fold)
                .shortcut(keys::MOVE_UP.shown())
                .enabled(up),
        )
        .item(
            MenuItem::new(Down, "Move down")
                .icon(Icon::Unfold)
                .shortcut(keys::MOVE_DOWN.shown())
                .enabled(down),
        )
        .item(MenuItem::new(New, "New section").icon(Icon::Add))
        .separator()
        .item(
            MenuItem::new(Delete, "Delete section")
                .icon(Icon::Delete)
                .danger(),
        )
}

impl Shell {
    /// Whether you may arrange `ws`'s channels: the right that covers channels today, on
    /// a server that has sections.
    pub(super) fn may_arrange(&self, ws: &WorkspaceView) -> bool {
        !self.fixture && ws.standing.may(Power::ManageChannels) && self.client.server_has_sections()
    }

    pub(crate) fn may_arrange_here(&self) -> bool {
        (self.workspaces.get(self.ws_ix)).is_some_and(|ws| self.may_arrange(ws))
    }

    /// Where `channel` is: its section, and all of that section's channels in order (or
    /// of those in none), quiet ones too. Nothing for a temporary room.
    fn place_of(&self, channel: ChannelId) -> Option<(Option<SectionId>, Vec<ChannelId>)> {
        let ws = self.workspace_with(channel)?;
        if self.client.room(channel).is_some() {
            return None;
        }
        let sections = self.channel_list.sections(ws.id);
        match sections.iter().find(|s| s.channels.contains(&channel)) {
            Some(section) => Some((Some(section.id), section.channels.clone())),
            None => Some((None, self.loose(ws))),
        }
    }

    /// The section `channel` is in.
    pub(super) fn section_holding(&self, channel: ChannelId) -> Option<SectionId> {
        let ws = self.workspace_with(channel)?;
        let sections = self.channel_list.sections(ws.id);
        let holding = sections.iter().find(|s| s.channels.contains(&channel))?;
        Some(holding.id)
    }

    /// The channels of `ws` in no section, in order.
    fn loose(&self, ws: &WorkspaceView) -> Vec<ChannelId> {
        let sections = self.channel_list.sections(ws.id);
        let loose = |c: &&ChannelSummary| {
            self.client.room(c.id).is_none() && !sections.iter().any(|s| s.channels.contains(&c.id))
        };
        ws.channels.iter().filter(loose).map(|c| c.id).collect()
    }

    /// The channels of `section`, or those in none, in order.
    pub(super) fn channels_of(&self, section: Option<SectionId>) -> Vec<ChannelId> {
        let Some(ws) = self.workspaces.get(self.ws_ix) else {
            return Vec::new();
        };
        let Some(section) = section else {
            return self.loose(ws);
        };
        let sections = self.channel_list.sections(ws.id);
        let held = sections.iter().find(|s| s.id == section);
        held.map(|s| s.channels.clone()).unwrap_or_default()
    }

    /// The sections of the workspace on screen, in order.
    pub(super) fn section_order(&self) -> Vec<SectionId> {
        let Some(ws) = self.workspaces.get(self.ws_ix) else {
            return Vec::new();
        };
        let sections = self.channel_list.sections(ws.id);
        sections.iter().map(|s| s.id).collect()
    }

    fn workspace_with(&self, channel: ChannelId) -> Option<&WorkspaceView> {
        let has = |w: &&WorkspaceView| w.channels.iter().any(|c| c.id == channel);
        self.workspaces.iter().find(has)
    }

    pub(super) fn section_name(&self, section: SectionId) -> Option<String> {
        let ws = self.workspaces.get(self.ws_ix)?;
        let sections = self.channel_list.sections(ws.id);
        let held = sections.iter().find(|s| s.id == section)?;
        Some(held.name.clone())
    }

    /// Where one step up or down takes `channel` within its section.
    fn channel_step(&self, channel: ChannelId, up: bool) -> Option<Option<ChannelId>> {
        let (_, order) = self.place_of(channel)?;
        let blocks = self.channel_blocks();
        let block = blocks
            .iter()
            .find(|b| b.shown.contains(&channel) && b.group != Group::Quiet)?;
        step(&order, &block.shown, channel, up)
    }

    fn section_step(&self, section: SectionId, up: bool) -> Option<Option<SectionId>> {
        let order = self.section_order();
        step(&order, &order, section, up)
    }

    /// Where `channel` can go, for its menu; `None` if you may not move it.
    pub(crate) fn arrange_facts(&self, channel: ChannelId) -> Option<Arrange> {
        let ws = self.workspace_with(channel)?;
        if !self.may_arrange(ws) {
            return None;
        }
        let (section, _) = self.place_of(channel)?;
        let sections = self.channel_list.sections(ws.id);
        Some(Arrange {
            sections: sections.iter().map(|s| (s.id, s.name.clone())).collect(),
            section,
            up: self.channel_step(channel, true).is_some(),
            down: self.channel_step(channel, false).is_some(),
        })
    }

    /// Ask the server for a change to the list, one at a time; then say `said`, if it
    /// can't be seen by looking.
    pub(super) fn change_list(
        &mut self,
        what: &'static str,
        said: Option<String>,
        change: impl Future<Output = Result<(), ClientError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.channel_list.changing = true;
        let job = self.rt.spawn(change);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.channel_list.changing = false;
                match result {
                    Ok(Ok(())) => {
                        this.channels_changed(cx);
                        if let Some(said) = said {
                            this.show_toast(said, None, cx);
                        }
                    }
                    Ok(Err(e)) => this.show_failure(Some(what), &e, cx),
                    Err(e) => this.show_problem(format!("{what}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether a change is still under way, so another can't be asked for; says so. Not
    /// for the keys: one held down asks again and again.
    pub(super) fn still_changing(&mut self, cx: &mut Context<Self>) -> bool {
        if self.channel_list.changing {
            let still = "Still saving the last change. Try again in a moment.";
            self.show_toast(still, None, cx);
        }
        self.channel_list.changing
    }

    /// Move `channel` to `section`, or to none, right before `before` there, or last.
    pub(super) fn place_channel(
        &mut self,
        channel: ChannelId,
        section: Option<SectionId>,
        before: Option<ChannelId>,
        said: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.channel_list.changing {
            return;
        }
        #[cfg(test)]
        (self.channel_list.asked).push(super::Asked::Channel(channel, section, before));
        let client = self.client.clone();
        let change = async move { client.place_channel(channel, section, before).await };
        self.change_list("Not moved", said, change, cx);
    }

    pub(super) fn place_section(
        &mut self,
        section: SectionId,
        before: Option<SectionId>,
        said: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.channel_list.changing {
            return;
        }
        #[cfg(test)]
        (self.channel_list.asked).push(super::Asked::Section(section, before));
        let client = self.client.clone();
        let change = async move { client.place_section(section, before).await };
        self.change_list("Not moved", said, change, cx);
    }

    fn channel_said(&self, channel: ChannelId) -> String {
        let ws = self.workspace_with(channel);
        let mut channels = ws.into_iter().flat_map(|w| &w.channels);
        let found = channels.find(|c| c.id == channel);
        found.map(crate::voice::prose_name).unwrap_or_default()
    }

    /// Move `channel` one up or down within its section. Said aloud too: with the keys on
    /// the row, a screen reader wouldn't tell that it moved.
    pub(crate) fn move_channel(&mut self, channel: ChannelId, up: bool, cx: &mut Context<Self>) {
        let (Some(before), Some((section, _))) =
            (self.channel_step(channel, up), self.place_of(channel))
        else {
            return;
        };
        let said = format!("Moved {} {}", self.channel_said(channel), way(up));
        self.place_channel(channel, section, before, Some(said), cx);
    }

    /// Move `channel` to the end of `section`, or of those in none.
    pub(crate) fn move_channel_to(
        &mut self,
        channel: ChannelId,
        section: Option<SectionId>,
        cx: &mut Context<Self>,
    ) {
        if self.place_of(channel).is_none_or(|(is, _)| is == section) || self.still_changing(cx) {
            return;
        }
        let name = self.channel_said(channel);
        let said = match section.and_then(|s| self.section_name(s)) {
            Some(section) => format!("Moved {name} to {section}"),
            None => format!("Moved {name} out of its section"),
        };
        self.place_channel(channel, section, None, Some(said), cx);
    }

    pub(super) fn move_section(&mut self, section: SectionId, up: bool, cx: &mut Context<Self>) {
        let (Some(before), Some(name)) =
            (self.section_step(section, up), self.section_name(section))
        else {
            return;
        };
        let said = format!("Moved {name} {}", way(up));
        self.place_section(section, before, Some(said), cx);
    }

    /// Name a new section in the workspace on screen, for `with` to go into, if given.
    pub(crate) fn new_section(
        &mut self,
        with: Option<ChannelId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ws) = self.workspaces.get(self.ws_ix) {
            let naming = Naming::New {
                workspace: ws.id,
                workspace_name: ws.name.clone(),
                with,
            };
            self.name_section(naming, window, cx);
        }
    }

    /// The open menu of `section`, drawn in its header.
    pub(super) fn render_section_menu(
        &self,
        section: SectionId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.channel_list.menu.target().filter(|t| **t == section)?;
        let can = |up| self.section_step(section, up).is_some();
        let menu = section_menu(&self.section_name(section)?, can(true), can(false));
        self.channel_list.menu.render(
            menu,
            |this: &mut Self| &mut this.channel_list.menu,
            |this, event, window, cx| this.section_menu_chose(event, window, cx),
            &self.theme,
            cx,
        )
    }

    fn section_menu_chose(
        &mut self,
        event: MenuEvent<SectionAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let section = self.channel_list.menu.close(window, cx);
        let (MenuEvent::Chose(action), Some(section)) = (event, section) else {
            return;
        };
        let Some(name) = self.section_name(section) else {
            return;
        };
        match action {
            SectionAction::Rename => {
                self.name_section(Naming::Rename { section, name }, window, cx)
            }
            SectionAction::Up => self.move_section(section, true, cx),
            SectionAction::Down => self.move_section(section, false, cx),
            SectionAction::New => self.new_section(None, window, cx),
            SectionAction::Delete => self.ask_to_delete_section(section, &name, window, cx),
        }
    }

    fn ask_to_delete_section(
        &mut self,
        section: SectionId,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = asks::delete_section(name);
        let confirmation = Confirmation::new(ask, cx, move |this: &mut Self, _, cx| {
            let client = this.client.clone();
            let change = async move { client.delete_section(section).await };
            this.change_list("Not deleted", None, change, cx);
        });
        self.ask(confirmation, window, cx);
    }

    /// Before each draw: the menu of a section that's gone, or that you may no longer
    /// arrange, closes.
    pub(crate) fn settle_section_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.channel_list.menu.target().copied();
        let there = |s| self.may_arrange_here() && self.section_name(s).is_some();
        if open.is_some_and(|s| !there(s)) {
            self.channel_list.menu.dismiss();
        }
        self.channel_list.menu.settle(window, cx);
    }
}

fn way(up: bool) -> &'static str {
    match up {
        true => "up",
        false => "down",
    }
}

/// The section `block` is, if it is one.
pub(super) fn section_of(block: &Block) -> Option<SectionId> {
    match block.group {
        Group::Section(id) => Some(id),
        Group::Loose | Group::Rooms | Group::Quiet => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn something_goes_beside_another_unless_its_there_already() {
        let order = [1, 2, 3, 4];
        assert_eq!(beside(&order, 4, 2, false), Some(Some(2)));
        assert_eq!(beside(&order, 1, 3, true), Some(Some(4)));
        assert_eq!(beside(&order, 1, 4, true), Some(None), "last");
        for (target, after) in [(2, false), (1, true), (3, true), (2, true)] {
            let there = beside(&order, 2, target, after).is_none();
            assert_eq!(there, target != 3 || !after, "{target} {after}");
        }
        assert_eq!(beside(&order, 9, 4, true), Some(None), "from elsewhere");
        assert_eq!(beside(&order, 9, 1, false), Some(Some(1)));
        assert_eq!(beside(&order, 1, 9, false), None, "beside nothing");
    }

    #[test]
    fn a_step_goes_past_the_next_one_shown() {
        let order = [1, 2, 3, 4];
        assert_eq!(step(&order, &order, 2, true), Some(Some(1)));
        assert_eq!(step(&order, &order, 2, false), Some(Some(4)));
        assert_eq!(step(&order, &order, 1, true), None);
        assert_eq!(step(&order, &order, 4, false), None);
        // 2 and 3 are under Quiet.
        assert_eq!(step(&order, &[1, 4], 4, true), Some(Some(1)));
        assert_eq!(step(&order, &[1, 4], 1, false), Some(None));
    }
}
