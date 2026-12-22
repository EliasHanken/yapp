//! Focus, Mixed or Play (idea 20): what each changes, and choosing one. The layout and the
//! colours are the same in all three. Whether pictures play is `gif_play.rs`'s.

use gpui::{Div, ParentElement as _, Stateful, Styled as _, div, px};
use yapp_domain::{PollOptionId, Tone};
use yapp_protocol::polls::PollDto;

use crate::segmented::segment;
use crate::theme::Theme;

/// What each is called, and what it does.
pub(crate) fn words(tone: Tone) -> (&'static str, &'static str) {
    match tone {
        Tone::Focus => (
            "Focus",
            "Nothing moves by itself: GIFs wait for you to press Play, and a lone emoji stays \
             small.",
        ),
        Tone::Mixed | Tone::Unknown => (
            "Mixed",
            "GIFs play once, then rest. Stickers and GIFs are in the + menu.",
        ),
        Tone::Play => (
            "Play",
            "GIFs keep playing, stickers and GIFs are beside the message box, a lone emoji is \
             big, and a poll's winner gets a cheer.",
        ),
    }
}

/// How big emoji are in a message of nothing else.
pub(crate) fn lone_emoji(tone: Tone) -> f32 {
    match tone {
        Tone::Focus => 24.0,
        Tone::Mixed | Tone::Unknown => 40.0,
        Tone::Play => 64.0,
    }
}

/// The three as segments of one strip, `chosen` raised.
pub(crate) fn segments(
    id: &'static str,
    chosen: Option<Tone>,
    t: &Theme,
) -> [(Tone, Stateful<Div>); 3] {
    Tone::ALL.map(|tone| {
        let is = chosen == Some(tone);
        (tone, segment((id, tone as usize), words(tone).0, is, t))
    })
}

/// Under a strip of them: what the one chosen does.
pub(crate) fn what_it_does(tone: Tone, t: &Theme) -> Div {
    div()
        .text_size(px(t.size.caption))
        .text_color(t.colors.muted)
        .child(words(tone).1)
}

/// The options of a closed poll with the most votes; none if nobody voted.
pub(crate) fn winners(poll: &PollDto) -> Vec<PollOptionId> {
    let most = poll.options.iter().map(|o| o.votes).max().unwrap_or(0);
    let won = poll.options.iter().filter(|o| most > 0 && o.votes == most);
    won.map(|o| o.id).collect()
}

/// What Play says under a poll that ended.
pub(crate) fn cheer(poll: &PollDto) -> Option<String> {
    let won = winners(poll);
    let name = |id| poll.options.iter().find(|o| o.id == id).map(|o| &o.text);
    match won[..] {
        [] => None,
        [one] => name(one).map(|text| format!("🎉 {text} wins!")),
        _ => Some("🤝 It's a tie!".to_owned()),
    }
}

#[cfg(test)]
mod shell_tests;
