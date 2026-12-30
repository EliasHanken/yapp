//! The channels in the sidebar, in their sections
//! (docs/plans/2026-12-22-channel-sections.md): those in no section first, then each
//! section under its name, then temporary rooms, then Quiet. A press on a section's name
//! folds it, for you on this device; folded it still says how much is unread in it, and
//! still shows the channel on screen and the voice room you're in. Without sections and
//! with Quiet off it's the flat list it always was.
//!
//! What goes where is plain data ([`arrange`]), so the tests check it without drawing.
//! `drawing` draws it, `carrying` drags channels and sections, `moving` moves them from
//! menus and the keyboard, and `naming` is the dialog for a section's name.

mod carrying;
mod drawing;
mod moving;
mod naming;
#[cfg(test)]
mod shell_tests;

use std::collections::{HashMap, HashSet};

use gpui::{App, Context, FocusHandle, Pixels, Point, Window, actions};
use yapp_client_core::cache::{ChannelSummary, SectionView, WorkspaceView};
use yapp_client_core::{ChannelListPrefs, ClientHandle};
use yapp_domain::{ChannelId, SectionId, WorkspaceId};

use crate::shell::Shell;
use crate::ui::menu::ContextMenu;
pub(crate) use moving::Arrange;

actions!(
    yapp,
    [
        /// ⇧⌘↑ and ⇧⌘↓ on a channel's row or a section's name: move it (those who manage
        /// channels).
        MoveUp,
        MoveDown
    ]
);

/// Around a row or a section's name that you may move.
pub(crate) const ARRANGED: &str = "Arranged";

/// What the shell keeps for its channel list.
pub(crate) struct ChannelList {
    held: HashMap<WorkspaceId, Held>,
    prefs: ChannelListPrefs,
    /// What you folded or opened since the start: said here before it's written.
    folds: HashMap<SectionId, bool>,
    menu: ContextMenu<SectionId>,
    keys: Keys,
    carrying: Option<carrying::Carrying>,
    /// Where something to pick up was pressed last.
    pressed: Point<Pixels>,
    /// A change waits for the server; another isn't asked for meanwhile, so a held key
    /// doesn't send a row flying.
    changing: bool,
    /// The moves asked of the server, for tests.
    #[cfg(test)]
    asked: Vec<Asked>,
}

/// What takes the keys in the list, to know which row has them and to give them to a name.
#[derive(Default)]
struct Keys {
    rows: HashMap<ChannelId, FocusHandle>,
    /// Each section's name, and Quiet's as `None`.
    names: HashMap<Option<SectionId>, FocusHandle>,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asked {
    Channel(ChannelId, Option<SectionId>, Option<ChannelId>),
    Section(SectionId, Option<SectionId>),
}

/// What this device holds for one workspace's list.
#[derive(Default)]
struct Held {
    sections: Vec<SectionView>,
    /// The channels you haven't opened for a while; none looked for with Quiet off.
    unopened: HashSet<ChannelId>,
}

impl ChannelList {
    /// The menu of a section closes.
    pub(crate) fn dismiss_menu(&mut self) {
        self.menu.dismiss();
    }

    pub(crate) fn new(client: &ClientHandle, cx: &mut App) -> Self {
        ChannelList {
            held: HashMap::new(),
            prefs: client.channel_list_prefs(),
            folds: HashMap::new(),
            menu: ContextMenu::new(cx),
            keys: Keys::default(),
            carrying: None,
            pressed: Point::default(),
            changing: false,
            #[cfg(test)]
            asked: Vec::new(),
        }
    }

    /// Read the sections of `workspaces` again, and what's quiet by now.
    pub(crate) fn reload(&mut self, client: &ClientHandle, workspaces: &[WorkspaceView]) {
        let quiet = self.prefs.quiet;
        let read = |ws: WorkspaceId| -> Result<Held, yapp_client_core::ClientError> {
            Ok(Held {
                sections: client.sections(ws)?,
                unopened: match quiet {
                    true => client.quiet_channels(ws)?.into_iter().collect(),
                    false => HashSet::new(),
                },
            })
        };
        self.held = workspaces
            .iter()
            .map(|w| {
                // Without them it's the flat list, which has every channel.
                let held = read(w.id).unwrap_or_else(|e| {
                    log::warn!("reading a workspace's sections: {e}");
                    Held::default()
                });
                (w.id, held)
            })
            .collect();
    }

    fn sections(&self, ws: WorkspaceId) -> &[SectionView] {
        self.held.get(&ws).map_or(&[], |h| &h.sections)
    }

    fn folded(&self, section: &SectionView) -> bool {
        *self.folds.get(&section.id).unwrap_or(&section.folded)
    }

    pub(crate) fn quiet(&self) -> bool {
        self.prefs.quiet
    }

    pub(crate) fn menu_open(&self) -> bool {
        self.menu.target().is_some()
    }

    /// What takes the keys in `channel`'s row.
    pub(crate) fn row_keys(&self, channel: ChannelId) -> Option<&FocusHandle> {
        self.keys.rows.get(&channel)
    }
}

/// What the temporary rooms are called among sections.
const ROOMS: &str = "Temporary rooms";

/// One part of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    /// In no section.
    Loose,
    Section(SectionId),
    /// Temporary voice rooms: always after the channels that stay.
    Rooms,
    /// Those you haven't opened for a while, wherever they belong.
    Quiet,
}

/// A part of the list as drawn: its rows, and what's folded away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    group: Group,
    name: String,
    folded: bool,
    shown: Vec<ChannelId>,
    hidden: Vec<ChannelId>,
    /// Unread in the hidden ones, those you muted left out.
    unread: u32,
    /// Of that, what mentions you, in muted ones too.
    mentions: u32,
}

impl Block {
    fn new(group: Group, name: &str, folded: bool) -> Self {
        Block {
            group,
            name: name.to_owned(),
            folded,
            shown: Vec::new(),
            hidden: Vec::new(),
            unread: 0,
            mentions: 0,
        }
    }

    /// Put `channel` in; `stays`: shown even if this is folded.
    fn take(&mut self, channel: &ChannelSummary, stays: bool) {
        if !self.folded || stays {
            self.shown.push(channel.id);
            return;
        }
        self.hidden.push(channel.id);
        self.mentions += channel.mentions;
        if !channel.muted {
            self.unread += channel.unread;
        }
    }

    fn is_empty(&self) -> bool {
        self.shown.is_empty() && self.hidden.is_empty()
    }
}

/// What the list is made from.
struct Listing<'a> {
    channels: &'a [ChannelSummary],
    /// Each with whether you folded it.
    sections: Vec<(&'a SectionView, bool)>,
    rooms: HashSet<ChannelId>,
    /// The channels you haven't opened for a while, with Quiet on.
    unopened: Option<&'a HashSet<ChannelId>>,
    quiet_open: bool,
    /// Where you are: the channel on screen, and the voice room you're in.
    here: Vec<ChannelId>,
    /// You may move channels, so a section with none is there to be filled.
    arranges: bool,
}

/// The parts of the list, in order; the channels in none of the sections are first, even
/// if there are none.
fn arrange(l: &Listing<'_>) -> Vec<Block> {
    let mut loose = Block::new(Group::Loose, "", false);
    let mut rooms = Block::new(Group::Rooms, ROOMS, false);
    let mut quiet = Block::new(Group::Quiet, "Quiet", !l.quiet_open);
    let mut sections: Vec<Block> = (l.sections.iter())
        .map(|(s, folded)| Block::new(Group::Section(s.id), &s.name, *folded))
        .collect();
    let place: HashMap<ChannelId, usize> = (l.sections.iter().enumerate())
        .flat_map(|(i, (s, _))| s.channels.iter().map(move |c| (*c, i)))
        .collect();
    for channel in l.channels {
        let id = channel.id;
        let here = l.here.contains(&id);
        // Someone needs you there, or you're there: not quiet.
        let is_quiet =
            l.unopened.is_some_and(|u| u.contains(&id)) && channel.mentions == 0 && !here;
        let block = match place.get(&id) {
            _ if l.rooms.contains(&id) => &mut rooms,
            _ if is_quiet => &mut quiet,
            Some(i) => &mut sections[*i],
            None => &mut loose,
        };
        block.take(channel, here);
    }
    sections.retain(|s| l.arranges || !s.is_empty());
    let mut blocks = vec![loose];
    blocks.append(&mut sections);
    blocks.extend([rooms, quiet].into_iter().filter(|b| !b.is_empty()));
    blocks
}

/// The channels whose rows are drawn, in order.
pub(crate) fn shown(blocks: &[Block]) -> Vec<ChannelId> {
    blocks
        .iter()
        .flat_map(|b| b.shown.iter().copied())
        .collect()
}

/// Every channel, in the order of the list, also what's folded away.
fn all(blocks: &[Block]) -> Vec<ChannelId> {
    let both = |b: &Block| [b.shown.clone(), b.hidden.clone()].concat();
    blocks.iter().flat_map(both).collect()
}

impl Shell {
    /// The list of the workspace on screen.
    pub(crate) fn channel_blocks(&self) -> Vec<Block> {
        let Some(ws) = self.workspaces.get(self.ws_ix) else {
            return Vec::new();
        };
        let list = &self.channel_list;
        let sections = list.sections(ws.id);
        let is_room = |c: &&ChannelSummary| self.client.room(c.id).is_some();
        arrange(&Listing {
            channels: &ws.channels,
            sections: sections.iter().map(|s| (s, list.folded(s))).collect(),
            rooms: ws.channels.iter().filter(is_room).map(|c| c.id).collect(),
            unopened: (list.held.get(&ws.id))
                .filter(|_| list.prefs.quiet)
                .map(|h| &h.unopened),
            quiet_open: list.prefs.quiet_open,
            here: (self.channel.into_iter())
                .chain(self.client.my_voice_channel())
                .collect(),
            arranges: self.may_arrange(ws),
        })
    }

    /// The rows ⌥↑ and ⌥↓ walk: those drawn, top to bottom.
    pub(crate) fn channel_rows(&self) -> Vec<ChannelId> {
        shown(&self.channel_blocks())
    }

    /// Every channel of the workspace on screen as listed, folded away or not: where
    /// ⇧⌥↑ and ⇧⌥↓ look for something unread.
    pub(crate) fn channels_as_listed(&self) -> Vec<&ChannelSummary> {
        let channels = self.channels_in_workspace();
        let find = |id: ChannelId| channels.iter().find(|c| c.id == id);
        (all(&self.channel_blocks()).into_iter())
            .filter_map(find)
            .collect()
    }

    /// `channel` opens, and the one open until now is left: neither is quiet.
    pub(crate) fn note_opened(&mut self, channel: ChannelId) {
        for opened in [self.channel, Some(channel)].into_iter().flatten() {
            if let Err(e) = self.client.note_opened(opened) {
                log::warn!("noting that a channel was opened: {e}");
            }
            for held in self.channel_list.held.values_mut() {
                held.unopened.remove(&opened);
            }
        }
    }

    /// Before each draw: if the row with the keys is folded away by now (moved into a
    /// folded section, say), they go to the name it's under.
    pub(crate) fn settle_list_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspaces.get(self.ws_ix) else {
            return;
        };
        let list = &mut self.channel_list;
        let sections = list.held.get(&ws.id).map_or(&[][..], |h| &h.sections);
        let names = sections.iter().map(|s| Some(s.id)).chain([None]);
        let new = || cx.focus_handle().tab_stop(true);
        for channel in &ws.channels {
            list.keys.rows.entry(channel.id).or_insert_with(new);
        }
        for name in names {
            list.keys.names.entry(name).or_insert_with(new);
        }

        let mut rows = list.keys.rows.iter();
        let on = rows.find(|(_, keys)| keys.is_focused(window));
        let on = on.map(|(channel, _)| *channel);
        self.keys_are_on(on, cx);
        let Some(on) = on else {
            return;
        };
        let blocks = self.channel_blocks();
        let away = blocks.iter().find(|b| b.hidden.contains(&on));
        let name = away.and_then(|b| self.channel_list.keys.names.get(&moving::section_of(b)));
        if let Some(name) = name.cloned() {
            window.focus(&name, cx);
        }
    }

    /// Fold `section`, or open it, on this device.
    fn toggle_fold(&mut self, section: SectionId, cx: &mut Context<Self>) {
        let ws = self.workspaces.get(self.ws_ix).map(|w| w.id);
        let sections = ws.map_or(&[][..], |ws| self.channel_list.sections(ws));
        let Some(held) = sections.iter().find(|s| s.id == section) else {
            return;
        };
        let folded = !self.channel_list.folded(held);
        self.channel_list.folds.insert(section, folded);
        if let Err(e) = self.client.fold_section(section, folded) {
            log::warn!("keeping a section folded: {e}");
        }
        cx.notify();
    }

    fn set_list_prefs(&mut self, prefs: ChannelListPrefs, cx: &mut Context<Self>) {
        self.channel_list.prefs = prefs;
        if let Err(e) = self.client.set_channel_list_prefs(prefs) {
            log::warn!("keeping how the channel list looks: {e}");
        }
        cx.notify();
    }

    fn toggle_quiet_fold(&mut self, cx: &mut Context<Self>) {
        let mut prefs = self.channel_list.prefs;
        prefs.quiet_open = !prefs.quiet_open;
        self.set_list_prefs(prefs, cx);
    }

    /// Turn Quiet on or off, for you on this device.
    pub(crate) fn toggle_quiet(&mut self, cx: &mut Context<Self>) {
        let mut prefs = self.channel_list.prefs;
        prefs.quiet = !prefs.quiet;
        self.set_list_prefs(prefs, cx);
        self.channel_list.reload(&self.client, &self.workspaces);
        let said = match prefs.quiet {
            // There may be none yet, and then nothing else would show it's on.
            true => "Channels you don't open for two weeks now go under Quiet",
            false => "Every channel is back in its place",
        };
        self.show_toast(said, None, cx);
    }
}

#[cfg(test)]
mod tests {
    use yapp_domain::{ChannelKind, ChannelMedium, Seq};

    use super::*;

    fn channel(name: &str, unread: u32, mentions: u32) -> ChannelSummary {
        ChannelSummary {
            id: ChannelId::new(),
            workspace_id: WorkspaceId::new(),
            name: name.into(),
            kind: ChannelKind::Public,
            medium: ChannelMedium::Text,
            latest_seq: Seq::ZERO,
            contiguous_seq: Seq::ZERO,
            unread,
            mentions,
            topic: String::new(),
            muted: false,
            muted_until: None,
        }
    }

    fn section(name: &str, channels: &[&ChannelSummary]) -> SectionView {
        SectionView {
            id: SectionId::new(),
            name: name.into(),
            folded: false,
            channels: channels.iter().map(|c| c.id).collect(),
        }
    }

    /// The list, as each part's name with the names of its rows, and "…n" for what's
    /// folded away.
    fn said(l: &Listing<'_>) -> Vec<String> {
        let name = |id: &ChannelId| {
            let channel = l.channels.iter().find(|c| c.id == *id);
            channel.unwrap().name.clone()
        };
        let line = |b: Block| {
            let mut parts = vec![format!("{}:", b.name)];
            parts.extend(b.shown.iter().map(name));
            if !b.hidden.is_empty() {
                parts.push(format!("…{}", b.hidden.len()));
            }
            parts.join(" ")
        };
        arrange(l).into_iter().map(line).collect()
    }

    fn listing<'a>(channels: &'a [ChannelSummary], sections: &'a [SectionView]) -> Listing<'a> {
        Listing {
            channels,
            sections: sections.iter().map(|s| (s, false)).collect(),
            rooms: HashSet::new(),
            unopened: None,
            quiet_open: false,
            here: Vec::new(),
            arranges: false,
        }
    }

    #[test]
    fn without_sections_its_the_flat_list_in_its_order() {
        let channels = ["b", "a", "c"].map(|n| channel(n, 0, 0));
        assert_eq!(said(&listing(&channels, &[])), [": b a c"]);
    }

    #[test]
    fn sections_follow_what_is_in_none_and_rooms_stay_last() {
        let channels = ["general", "design", "build", "adas-room"].map(|n| channel(n, 0, 0));
        let [_, design, build, room] = &channels;
        let sections = [section("Work", &[design, build]), section("Empty", &[])];
        let mut l = listing(&channels, &sections);
        l.rooms.insert(room.id);
        let work = "Work: design build";
        let rooms = "Temporary rooms: adas-room";
        assert_eq!(said(&l), [": general", work, rooms]);
        l.arranges = true;
        assert_eq!(said(&l), [": general", work, "Empty:", rooms]);
    }

    #[test]
    fn a_folded_section_counts_what_it_hides_and_shows_where_you_are() {
        let mut channels = [
            channel("design", 4, 0),
            channel("build", 3, 1),
            channel("focus", 5, 0),
            channel("noise", 9, 2),
        ];
        channels[3].muted = true;
        let sections = [section("Work", &channels.each_ref())];
        let mut l = listing(&channels, &sections);
        l.sections[0].1 = true;
        l.here = vec![channels[2].id];
        assert_eq!(said(&l), [":", "Work: focus …3"]);
        let work = &arrange(&l)[1];
        assert_eq!(
            (work.unread, work.mentions),
            (7, 3),
            "not the open one's, whose row says so; muted, only what mentions you"
        );
        let blocks = arrange(&l);
        assert_eq!(shown(&blocks), [channels[2].id]);
        assert_eq!(all(&blocks).len(), 4, "the hidden ones are still reached");
    }

    #[test]
    fn quiet_gathers_what_you_havent_opened_unless_someone_needs_you_or_youre_there() {
        let channels = [
            channel("general", 0, 0),
            channel("old", 2, 0),
            channel("asked", 3, 1),
            channel("here", 0, 0),
        ];
        let sections = [section("Work", &[&channels[1], &channels[2]])];
        let unopened = channels[1..].iter().map(|c| c.id).collect();
        let mut l = listing(&channels, &sections);
        assert_eq!(said(&l).len(), 2, "off until you turn it on");
        l.unopened = Some(&unopened);
        l.here = vec![channels[3].id];
        assert_eq!(said(&l), [": general here", "Work: asked", "Quiet: …1"]);
        let quiet = arrange(&l).pop().unwrap();
        assert_eq!((quiet.folded, quiet.unread), (true, 2));
        l.quiet_open = true;
        assert_eq!(said(&l)[2], "Quiet: old");
    }
}
