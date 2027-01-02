//! A message's text as it shows (#252): its words, and each code block in a box of its
//! own, monospace and as written, its language as a small label and a Copy button on
//! hover. The parts are pieces of one text (`client_core::format::Rendered`): a
//! selection runs through them as through one, in that text's byte offsets. The channel's own
//! emoji are pictures among the words, and large where there's nothing else
//! (`custom_emoji/in_text.rs`).

use std::ops::Range;

use gpui::{
    AnyElement, ClipboardItem, Context, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, relative,
};
use yapp_client_core::cache::MessageView;
use yapp_client_core::format::{self, PartKind, Rendered};
use yapp_domain::Tone;

use crate::custom_emoji::in_text::{self, Words};
use crate::icons::Icon;
use crate::mention_pills;
use crate::message_row::RowMenu;
use crate::number_link::Numbers;
use crate::rich_text::RichColors;
use crate::selectable_text::{SelectEvent, SelectableText};
use crate::shell::{Shell, input_colors};
use crate::text_layout::BLOCK_RADIUS;
use crate::theme::Theme;
use crate::tone;
use crate::ui::icon_button::IconButton;

/// The group a code block's box is, so its Copy button shows while it's hovered.
const CODE_GROUP: &str = "code-block";

/// Selecting in a message's text: what the owner hears, in the text's offsets.
pub(crate) type OnSelect = std::rc::Rc<dyn Fn(SelectEvent, &mut gpui::Window, &mut gpui::App)>;

/// How a message's text takes part in selecting.
pub(crate) struct Selecting {
    /// Where its pointer events go.
    pub on_select: OnSelect,
    /// What's selected of it, in its offsets.
    pub highlight: Option<Range<usize>>,
    pub drag_active: bool,
}

/// What of `highlight` falls in `part`, in the part's own offsets.
pub(crate) fn part_highlight(
    highlight: Option<&Range<usize>>,
    part: &Range<usize>,
) -> Option<Range<usize>> {
    let h = highlight?;
    let (start, end) = (h.start.max(part.start), h.end.min(part.end));
    (start < end).then(|| start - part.start..end - part.start)
}

/// `event`, from a part starting at `base`, in the whole text's offsets.
pub(crate) fn from_part(event: SelectEvent, base: usize) -> SelectEvent {
    event.moved(|at| base + at)
}

impl Shell {
    /// The code of each block in `row`, in order, as its Copy button copies it.
    pub(crate) fn code_of(&self, row: &MessageView) -> Vec<SharedString> {
        if self.is_collapsed(row) {
            return Vec::new();
        }
        let shown = format::rendered(&row.body);
        let parts = shown.parts().into_iter();
        let blocks = parts.filter(|part| matches!(part.kind, PartKind::Code { .. }));
        blocks
            .map(|part| shown.text[part.range].to_owned().into())
            .collect()
    }

    /// `shown` drawn in `color`, a code block in a box; `menu` is its message's, which a
    /// right-click on a link opens with the link's rows too. Its `numbers`, if they mean
    /// something here, are links. With `selecting`, it can be selected.
    pub(crate) fn render_message_text(
        &self,
        mut shown: Rendered,
        color: Hsla,
        menu: RowMenu,
        numbers: Option<Numbers>,
        selecting: Option<Selecting>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let rich = RichColors::of(&t, color);
        // Tells this message's Copy buttons from others'.
        let key = menu.key();
        if let Some(numbers) = &numbers {
            shown.link_numbers(&numbers.repository);
        }
        let parts = shown.parts();
        let is_one = parts.len() == 1;
        let own = self.emoji_here();
        let tone = self.tone_here();
        let mut out = Vec::with_capacity(parts.len());
        for (i, part) in parts.into_iter().enumerate() {
            let code = match &part.kind {
                PartKind::Prose => None,
                PartKind::Code { language } => Some(language.clone()),
            };
            let laid_out = Words::new(
                &shown.text[part.range.clone()],
                shown.segments_in(part.range.clone()),
                |name| own.and_then(|set| set.image(name)),
            );
            let only_emoji = is_one && laid_out.is_only_emoji();
            let highlight = selecting
                .as_ref()
                .and_then(|s| part_highlight(s.highlight.as_ref(), &part.range))
                .map(|range| laid_out.laid_out(range));
            let Words {
                text: words,
                segments,
                emoji,
            } = laid_out;
            let pills = mention_pills::pills(&words, self.client.username());
            let pills = mention_pills::outside_links(pills, &segments);
            let mut text = match &selecting {
                Some(s) => {
                    let (on, base) = (s.on_select.clone(), part.range.start);
                    let emoji = emoji.clone();
                    SelectableText::new(words.clone(), color, move |e, w, cx| {
                        let e = e.moved(|at| in_text::reads(&emoji, at));
                        on(from_part(e, base), w, cx)
                    })
                    .highlight(highlight, input_colors(&t).selection)
                    .drag_active(s.drag_active)
                }
                None => SelectableText::read_only(words.clone(), color),
            }
            .formatted(segments, rich);
            if let Some(tell) = self.toast_room.words_of(key) {
                text = text.telling_where(tell);
            }
            let Some(language) = code else {
                text = text
                    .mentions(pills, &t)
                    .on_mention(self.mention_opens_card(cx))
                    .on_link(self.link_opener(cx))
                    .on_link_menu(self.link_menu_opener(&menu, cx));
                if let Some(numbers) = &numbers {
                    text =
                        text.number_hints(format!("number-{key}-{i}"), self.number_hint(numbers));
                }
                // While you focus nothing moves.
                text = text.emoji(emoji, format!("emoji-{key}-{i}"), tone != Tone::Focus);
                out.push(match only_emoji {
                    true => div()
                        .text_size(px(tone::lone_emoji(tone) / in_text::SIZE))
                        .line_height(relative(1.45))
                        .child(text)
                        .into_any_element(),
                    false => text.into_any_element(),
                });
                continue;
            };
            out.push(code_box(text, words, language, (key, i), &t));
        }
        match out.len() {
            1 => out.remove(0),
            _ => div()
                .flex()
                .flex_col()
                .gap(Theme::space(1))
                .children(out)
                .into_any_element(),
        }
    }
}

/// A code block's box: `text` (its code, `code` as words) on a quiet fill, its
/// `language` above it, and a Copy button for its code while the box is hovered.
pub(crate) fn code_box(
    text: SelectableText,
    code: String,
    language: Option<String>,
    (key, i): (usize, usize),
    t: &Theme,
) -> AnyElement {
    let c = t.colors;
    let copy = IconButton::new(
        SharedString::from(format!("copy-code-{key}-{i}")),
        Icon::Copy,
        "Copy code",
    )
    .over(c.panel)
    .build(t)
    .debug_selector(|| "Copy code".into())
    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(code.clone())));
    div()
        .debug_selector(|| CODE_GROUP.into())
        .group(CODE_GROUP)
        .relative()
        .my(px(2.0))
        .px(Theme::space(3))
        .py(Theme::space(2))
        .rounded(px(BLOCK_RADIUS))
        .bg(c.hover)
        .border_1()
        .border_color(c.line)
        .when_some(language, |d, language| {
            d.child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(language),
            )
        })
        .child(text)
        .child(
            div()
                .absolute()
                .top(px(4.0))
                .right(px(4.0))
                .invisible()
                .group_hover(CODE_GROUP, |s| s.visible())
                .child(copy),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Context, Modifiers, Render, TestAppContext, Window};
    use yapp_client_core::format::rendered;
    use yapp_domain::Role;

    use super::*;
    use crate::a11y_tree;
    use crate::composer::ComposeTarget;
    use crate::shell_fixture::{message, open, person, workspace};

    /// One message's code block, drawn as a message draws it.
    struct Host {
        body: &'static str,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            let t = Theme::load(false);
            let shown = rendered(self.body);
            let part = shown.parts().remove(0);
            let PartKind::Code { language } = part.kind else {
                panic!("a block");
            };
            let code = shown.text[part.range.clone()].to_owned();
            let text = SelectableText::read_only(code.clone(), t.colors.text).formatted(
                shown.segments_in(part.range),
                RichColors::of(&t, t.colors.text),
            );
            div()
                .size_full()
                .child(code_box(text, code, language, (1, 0), &t))
        }
    }

    #[gpui::test]
    fn copy_on_a_code_block_gives_its_code_without_the_fences(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Host {
            body: "```rust\nfn main() {\n    go();\n}\n```",
        });
        cx.run_until_parked();
        let block = cx.debug_bounds("code-block").expect("drawn");
        cx.simulate_mouse_move(block.center(), None, Modifiers::none());
        cx.run_until_parked();
        let copy = cx.debug_bounds("Copy code").expect("shown while hovered");
        cx.simulate_click(copy.center(), Modifiers::none());
        let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(copied.as_deref(), Some("fn main() {\n    go();\n}"));
    }

    /// The button is there only under the pointer: by key it's in the message's menu.
    #[gpui::test]
    fn by_key_each_code_block_of_a_message_can_be_copied(cx: &mut TestAppContext) {
        let home = workspace("Home", Role::Member, &["general"]);
        let said = [
            "```rust\nfn main() {}\n```",
            "one\n```\n\n  cd yapp\nls\n```\nand `this`\n```\ncargo run\n```",
        ];
        let mira = person("Mira");
        let said = (said.iter().enumerate())
            .map(|(n, body)| message(home.channels[0].id, n as i64 + 1, &mira, body));
        let said = said.collect();
        let mut o = open(cx, vec![home], said);
        o.shell(|s, window, cx| s.go_to_rows(ComposeTarget::Channel, window, cx));
        let mut pressed = |keys: &str| {
            o.cx.simulate_keystrokes(keys);
            o.cx.run_until_parked();
            let tree = a11y_tree::tree(o.cx);
            let rows = tree.with_role("MenuItem").into_iter();
            let rows: Vec<_> = rows.filter_map(|n| n.label.clone()).collect();
            let copied = o.cx.read_from_clipboard().and_then(|c| c.text());
            (rows, copied.unwrap_or_default())
        };
        let listed = ["Copy text", "Copy code", "cd yapp", "cargo run"];
        assert_eq!(pressed("m down down right").0, listed);
        assert_eq!(pressed("enter").1, "\n  cd yapp\nls");
        assert_eq!(pressed("m down down right down enter").1, "cargo run");
        // The only one in a message is copied at once.
        assert_eq!(pressed("up m").0, listed[..2]);
        assert_eq!(pressed("down down enter").1, "fn main() {}");
    }

    #[test]
    fn a_selection_shows_in_each_part_it_covers() {
        let sel = 3..12;
        assert_eq!(part_highlight(Some(&sel), &(0..5)), Some(3..5));
        assert_eq!(part_highlight(Some(&sel), &(6..10)), Some(0..4));
        assert_eq!(part_highlight(Some(&sel), &(11..20)), Some(0..1));
        assert_eq!(part_highlight(Some(&sel), &(12..20)), None);
        assert_eq!(part_highlight(None, &(0..5)), None);
    }

    #[test]
    fn a_parts_pointer_offsets_are_the_whole_texts() {
        assert!(matches!(
            from_part(SelectEvent::Start(2), 10),
            SelectEvent::Start(12)
        ));
        assert!(matches!(
            from_part(SelectEvent::Select(0..4), 10),
            SelectEvent::Select(r) if r == (10..14)
        ));
        assert!(matches!(
            from_part(SelectEvent::Extend(1), 7),
            SelectEvent::Extend(8)
        ));
    }
}
