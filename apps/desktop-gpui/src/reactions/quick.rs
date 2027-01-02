//! The quick emoji under a message (React, E), with the full picker behind the last but
//! one. Opened by key they have the keys: ← → move, Enter picks, Escape closes, and the
//! keys go back to the message, also from the picker.

use std::time::Instant;

use gpui::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use yapp_client_core::cache::MessageView;
use yapp_domain::ReactionEmoji;

use crate::composer::ComposeTarget;
use crate::emoji_picker::EmojiTarget;
use crate::icons::Icon;
use crate::list_scroll;
use crate::shell::Shell;
use crate::small_moves::{just_now, time};
use crate::theme::Theme;
use crate::ui::grid::{Grid, GridKey};
use crate::ui::icon_button::icon_button;

/// The quick set offered by React.
pub(crate) const QUICK: [&str; 8] = ["👍", "❤️", "😂", "🎉", "😮", "😢", "🙏", "👀"];

/// After the emoji: the full picker, then closing it.
const MORE: usize = QUICK.len();
const CLOSE: usize = MORE + 1;

/// The quick emoji of the window: under one message at a time.
pub(crate) struct QuickReactions {
    /// The message they're open under: whose list it's in, and its local id.
    under: Option<(ComposeTarget, i64)>,
    /// Where they were until just now, and since when they aren't.
    closed: Option<((ComposeTarget, i64), Instant)>,
    grid: Grid,
}

impl QuickReactions {
    pub(crate) fn new(cx: &mut App) -> Self {
        let mut grid = Grid::new(ScrollHandle::new(), cx);
        grid.holds(CLOSE + 1);
        QuickReactions {
            under: None,
            closed: None,
            grid,
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.under.is_some()
    }

    pub(crate) fn is_under(&self, pane: ComposeTarget, local_id: i64) -> bool {
        self.under == Some((pane, local_id))
    }

    /// Whether their place under this message is closing up.
    pub(super) fn just_closed(&self, pane: ComposeTarget, local_id: i64) -> bool {
        (self.closed).is_some_and(|(at, since)| at == (pane, local_id) && just_now(since))
    }

    fn close(&mut self) -> Option<(ComposeTarget, i64)> {
        let under = self.under.take()?;
        self.closed = Some((under, time()));
        Some(under)
    }

    /// `pane`'s messages are being left.
    pub(crate) fn leave(&mut self, pane: ComposeTarget) {
        self.under = self.under.filter(|(at, _)| *at != pane);
    }
}

impl Shell {
    /// The quick emoji under `row` in `pane`, while they're open there.
    pub(super) fn render_quick_reactions(
        &self,
        pane: ComposeTarget,
        row: &MessageView,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (local_id, quick) = (row.local_id, &self.quick_reactions);
        if !quick.is_under(pane, local_id) {
            return None;
        }
        let t = self.theme;
        let c = t.colors;
        let emoji = QUICK.iter().map(|emoji| {
            div()
                .id(SharedString::from(format!("quick-{local_id}-{emoji}")))
                .role(Role::Button)
                .aria_label(SharedString::from(format!("React with {emoji}")))
                .size(px(30.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(t.radius.sm))
                .text_size(px(t.size.title))
                .cursor_pointer()
                .hover(|s| s.bg(c.hover))
                .child(*emoji)
        });
        // The row is the Tab stop, not each button in it.
        let button = |id: &str, icon, label| {
            icon_button(
                SharedString::from(format!("quick-{id}-{local_id}")),
                icon,
                label,
                &t,
            )
            .tab_stop(false)
        };
        let buttons = [
            button("more", Icon::Emoji, "More emoji"),
            button("close", Icon::Close, "Close"),
        ];
        let cells: Vec<_> = (emoji.chain(buttons).enumerate())
            .map(|(i, el)| {
                let el = el.on_click(
                    cx.listener(move |this, _, window, cx| this.pick_quick(i, window, cx)),
                );
                quick.grid.cell(i, el, window, &t)
            })
            .collect();
        let row = div()
            .id(SharedString::from(format!("quick-reactions-{local_id}")))
            .aria_label("Quick reactions");
        let row = quick.grid.frame(row, window, cx.listener(Self::quick_key));
        Some(
            row.flex()
                .items_center()
                .gap(px(2.0))
                .mt(Theme::space(1))
                .p(px(2.0))
                .rounded(px(t.radius.md))
                .border_1()
                .border_color(c.line)
                .bg(c.bg)
                .children(cells),
        )
    }

    fn quick_key(&mut self, key: &GridKey, window: &mut Window, cx: &mut Context<Self>) {
        match key {
            GridKey::Go(step) => {
                self.quick_reactions.grid.step(*step);
            }
            GridKey::Pick => {
                if let Some(lit) = self.quick_reactions.grid.lit() {
                    self.pick_quick(lit, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Number `i` was pressed or clicked: an emoji, [`MORE`] or [`CLOSE`].
    fn pick_quick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((pane, local_id)) = self.quick_reactions.under else {
            return;
        };
        let row = self.list_of(pane).and_then(|l| l.loaded_row(local_id));
        let message = row.as_ref().and_then(|row| row.id);
        let (Some(row), Some(channel), Some(message)) = (row, self.channel, message) else {
            return self.close_quick_reactions(window, cx);
        };
        if i == MORE {
            let back = (self.quick_reactions.grid.has_keys(window)).then_some(pane);
            self.quick_reactions.close();
            let target = EmojiTarget::Reaction {
                channel,
                message,
                back,
            };
            return self.open_emoji_picker(target, window, cx);
        }
        self.close_quick_reactions(window, cx);
        if let Some(emoji) = QUICK.get(i).and_then(|e| ReactionEmoji::parse(e).ok()) {
            let had = row.reactions.iter().any(|r| r.me && r.emoji == emoji);
            self.react(channel, message, emoji, !had, cx);
        }
    }

    /// Open the quick emoji under `pane`'s row `local_id`, or close them. `keyed`: by key.
    pub(crate) fn toggle_quick_reactions(
        &mut self,
        pane: ComposeTarget,
        local_id: i64,
        keyed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.quick_reactions.is_under(pane, local_id) {
            true => self.close_quick_reactions(window, cx),
            false => self.open_quick_reactions(pane, local_id, keyed, window, cx),
        }
    }

    pub(super) fn open_quick_reactions(
        &mut self,
        pane: ComposeTarget,
        local_id: i64,
        keyed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_reactions.under = Some((pane, local_id));
        self.quick_reactions.grid.begin();
        if keyed {
            let list = self.list_of(pane);
            let at = list.and_then(|l| l.view.position_of(local_id).ok().flatten());
            // The message the keys come back to.
            self.put_cursor(pane, at);
            self.quick_reactions.grid.enter(window, cx);
            if let Some(list) = self.list_of(pane) {
                list_scroll::reveal_end_once_drawn(&list.state, at, window);
            }
        }
        cx.notify();
    }

    /// Close them. The keys go back to the message if they were on them.
    pub(crate) fn close_quick_reactions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_keys = self.quick_reactions.grid.has_keys(window);
        if let Some((pane, _)) = self.quick_reactions.close()
            && had_keys
        {
            self.go_to_rows(pane, window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quick_set_is_all_valid_reactions() {
        for s in QUICK {
            assert!(ReactionEmoji::parse(s).is_ok(), "{s}");
        }
    }
}
