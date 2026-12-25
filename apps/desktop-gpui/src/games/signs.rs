//! That somebody plays, said quietly where the row isn't: at the channel in the sidebar, at
//! the person in a voice room, and over you in your own bar.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_domain::{ChannelId, UserId};

use crate::icons::{Icon, icon};
use crate::room_row::all_of;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::focus::reachable;

/// The small sign: never bold and never a count, as nobody waits for you there.
pub(crate) fn sign(size: f32, t: &Theme) -> AnyElement {
    icon(Icon::Game, size, t.colors.muted).into_any_element()
}

impl Shell {
    /// "playing Lantern and 2048": what goes on in `channel`.
    pub(crate) fn played_in(&self, channel: ChannelId) -> Option<String> {
        let games = self.client.games_played_in(channel);
        let names: Vec<String> = games.iter().map(|g| g.game.name.to_string()).collect();
        (!names.is_empty()).then(|| format!("playing {}", all_of(&names)))
    }

    /// "playing Lantern": what `user` plays, in a channel you read.
    pub(crate) fn played_by(&self, user: UserId) -> Option<String> {
        let seat = self.client.game_of(user)?;
        Some(format!("playing {}", seat.game.name))
    }

    /// Over you in your bar, while others see you play: a press goes to that channel.
    pub(crate) fn render_playing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let seat = self.client.game_of(self.client.user_id())?;
        let channel = seat.channel_id;
        let place = self.spot(channel)?.place();
        let t = self.theme;
        let c = t.colors;
        let words = format!("Playing {}", seat.game.name);
        let whole = SharedString::from(format!("{words} {place}. Go there"));
        Some(
            div()
                .id("you-play")
                .role(Role::Button)
                .aria_label(whole)
                .debug_selector(|| "you-play".to_owned())
                .map(reachable)
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(2))
                .py(px(4.0))
                .rounded(px(t.radius.sm))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(t.size.caption))
                .text_color(c.soft)
                .cursor_pointer()
                .hover(|s| s.bg(c.hover).text_color(c.text))
                .focus_visible(|s| s.border_color(c.focus_ring))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_channel(channel, cx);
                    this.focus_composer(window, cx);
                }))
                .child(sign(14.0, &t))
                .child(div().min_w_0().truncate().child(words))
                .into_any_element(),
        )
    }
}
