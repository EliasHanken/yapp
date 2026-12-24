//! The icon a new workspace starts with: a made-up one, or an emoji its name brings to mind.

use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, px,
};
use yapp_client_core::emoji::{self, Emoji};
use yapp_domain::{ProfileColour, WorkspaceId, made_up_look, spread};
use yapp_protocol::look::{IconDto, LookDto};

use super::NewItemDialog;
use crate::avatar::colour_name;
use crate::role_look::COLOURS;
use crate::settings::helper_text;
use crate::theme::Theme;
use crate::ui::button::secondary_button;
use crate::ui::choice::choice;
use crate::workspace_icon::{Mark, WorkspaceIcon, corner};

/// How many made-up ones there are to choose from, and emoji at most.
const MADE_UP: usize = 3;
const EMOJI: usize = 3;

/// Each to choose from, and the one beside the name.
const SMALL: f32 = 36.0;
const LARGE: f32 = 56.0;

/// What there is to choose from, and what was chosen.
pub(super) struct Icons {
    /// What the made-up ones come from, each of another colour.
    seeds: [WorkspaceId; MADE_UP],
    /// What the name brings to mind.
    fitting: Vec<&'static Emoji>,
    /// Chosen with a click or a key. Until then it's the first.
    picked: Option<LookDto>,
}

impl Icons {
    pub(super) fn new(name: &str) -> Icons {
        Icons {
            seeds: seeds(),
            fitting: emoji::fitting(name, EMOJI),
            picked: None,
        }
    }

    /// The workspace is to be called `name`.
    pub(super) fn named(&mut self, name: &str) {
        self.fitting = emoji::fitting(name, EMOJI);
    }

    /// The looks to choose from. The chosen one stays among them when the name no longer
    /// brings it to mind.
    fn offered(&self) -> Vec<LookDto> {
        let made_up = self.seeds.map(|seed| {
            let (colour, shape) = made_up_look(seed);
            LookDto {
                colour: Some(colour),
                shape: Some(shape),
                ..LookDto::default()
            }
        });
        let emoji = self.fitting.iter();
        let mut all: Vec<LookDto> = made_up
            .into_iter()
            .chain(emoji.map(|e| self.with(e.as_str())))
            .collect();
        if let Some(picked) = self.picked.as_ref().filter(|picked| !all.contains(picked)) {
            all.push(picked.clone());
        }
        all
    }

    /// `emoji` on a colour that stays its own while the name is typed.
    fn with(&self, emoji: &str) -> LookDto {
        let turn = emoji
            .bytes()
            .fold(spread(self.seeds[0].as_uuid()), |sum, byte| {
                sum.wrapping_add(byte.into())
            });
        LookDto {
            colour: Some(COLOURS[turn as usize % COLOURS.len()]),
            icon: IconDto::Emoji {
                emoji: emoji.to_owned(),
            },
            ..LookDto::default()
        }
    }

    /// The look the workspace gets.
    pub(super) fn chosen(&self) -> LookDto {
        let first = || self.offered().swap_remove(0);
        self.picked.clone().unwrap_or_else(first)
    }

    fn pick(&mut self, look: LookDto) {
        self.picked = Some(look);
    }

    /// Other made-up ones and other colours. A chosen emoji stays, on its new colour, and of
    /// the made-up ones the same place stays chosen.
    fn shuffle(&mut self) {
        let place = (self.offered().iter()).position(|look| Some(look) == self.picked.as_ref());
        self.seeds = seeds();
        self.picked = match self.picked.take().map(|picked| picked.icon) {
            Some(IconDto::Emoji { emoji }) => Some(self.with(&emoji)),
            Some(_) => place.and_then(|place| self.offered().get(place).cloned()),
            None => None,
        };
    }
}

/// What three made-up icons come from, no two of one colour.
fn seeds() -> [WorkspaceId; MADE_UP] {
    let mut seeds = [WorkspaceId::new(); MADE_UP];
    for at in 1..MADE_UP {
        let taken: Vec<ProfileColour> = seeds[..at]
            .iter()
            .map(|seed| made_up_look(*seed).0)
            .collect();
        while taken.contains(&made_up_look(seeds[at]).0) {
            seeds[at] = WorkspaceId::new();
        }
    }
    seeds
}

/// `icon` in words.
fn in_words(icon: &WorkspaceIcon) -> String {
    let colour = colour_name(icon.colour);
    match &icon.mark {
        Mark::Emoji(emoji) => {
            let name = emoji::get(emoji).map_or(emoji.as_str(), |e| e.name());
            format!("{name} on {}", colour.to_lowercase())
        }
        Mark::Letters(_) | Mark::Picture(_) => format!("{colour}, {}", icon.shape.as_str()),
    }
}

impl NewItemDialog {
    /// The name its icon is drawn for: until one is typed, the example in the field.
    pub(super) fn icon_name(&self, cx: &gpui::App) -> String {
        match self.name.read(cx).text().trim() {
            "" => super::EXAMPLE.to_owned(),
            name => name.to_owned(),
        }
    }

    fn drawn(&self, look: &LookDto, name: &str) -> WorkspaceIcon {
        WorkspaceIcon::of(self.icons.seeds[0], name, look, None)
    }

    /// The chosen icon, beside the name.
    pub(super) fn render_chosen_icon(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let icon = self.drawn(&self.icons.chosen(), &self.icon_name(cx));
        div()
            .id("new-item-icon")
            .role(Role::Image)
            .aria_label(format!("Its icon: {}", in_words(&icon)))
            .child(icon.render(LARGE))
    }

    /// The icons to choose from, and Shuffle.
    pub(super) fn render_icons(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let name = self.icon_name(cx);
        let chosen = self.icons.chosen();
        let icons = (self.icons.offered().into_iter().enumerate()).map(|(at, look)| {
            let icon = self.drawn(&look, &name);
            choice(
                format!("new-icon-{at}"),
                in_words(&icon),
                look == chosen,
                corner(SMALL) + 4.0,
                &t,
            )
            .on_click(cx.listener(move |this: &mut Self, _, _, cx| {
                this.icons.pick(look.clone());
                cx.notify();
            }))
            .child(icon.render(SMALL))
        });
        let icons = div()
            .id("new-icons")
            .role(Role::RadioGroup)
            .aria_label("Its icon")
            .flex()
            .flex_wrap()
            .gap(px(4.0))
            .children(icons);
        div()
            .flex()
            .flex_col()
            .gap(Theme::space(1))
            .child(
                div()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child("Its icon"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(Theme::space(2))
                    .child(icons)
                    .child(
                        secondary_button("new-icon-shuffle", "Shuffle", &t).on_click(cx.listener(
                            |this: &mut Self, _, _, cx| {
                                this.icons.shuffle();
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(helper_text(
                "Made from the name. You can change it any time.",
                &t,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emoji_in(looks: &[LookDto]) -> Vec<&str> {
        let emoji = looks.iter().filter_map(|look| match &look.icon {
            IconDto::Emoji { emoji } => Some(emoji.as_str()),
            _ => None,
        });
        emoji.collect()
    }

    #[test]
    fn three_are_made_up_and_the_name_brings_emoji() {
        let mut icons = Icons::new("");
        let made_up = icons.offered();
        assert_eq!(made_up.len(), MADE_UP);
        icons.named("Vlaggenmast");
        assert_eq!(icons.offered().len(), MADE_UP, "none fits");
        icons.named("Night Owls");
        let some = icons.offered();
        assert!(emoji_in(&some).contains(&"🦉"), "{some:?}");
        assert!(some.len() <= MADE_UP + EMOJI);
        assert_eq!(some[..MADE_UP], made_up[..]);
        let colours: std::collections::HashSet<_> =
            some[..MADE_UP].iter().map(|look| look.colour).collect();
        assert_eq!(colours.len(), MADE_UP, "each another colour");
        assert_eq!(icons.chosen(), some[0], "without choosing, the first");
    }

    #[test]
    fn typing_on_keeps_what_was_chosen() {
        let mut icons = Icons::new("Owls");
        let owl = icons.with("🦉");
        assert!(icons.offered().contains(&owl));
        icons.pick(owl.clone());
        icons.named("Ow");
        let later = icons.offered();
        assert_eq!(later.last(), Some(&owl), "still there to see");
        assert_eq!(icons.chosen(), owl);
        icons.named("Owls");
        assert_eq!(emoji_in(&icons.offered()), ["🦉"], "and only once");
    }

    #[test]
    fn shuffling_keeps_the_place_or_the_emoji() {
        let mut icons = Icons::new("");
        icons.shuffle();
        assert_eq!(icons.picked, None);
        let second = icons.offered().swap_remove(1);
        icons.pick(second);
        icons.shuffle();
        assert_eq!(icons.chosen(), icons.offered().swap_remove(1));
        let owl = icons.with("🦉");
        icons.pick(owl);
        icons.shuffle();
        assert_eq!(emoji_in(&[icons.chosen()]), ["🦉"]);
    }
}
