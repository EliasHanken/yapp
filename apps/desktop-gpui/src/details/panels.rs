//! "Panels" in Details, for whoever manages the channel: which there are, those only some
//! see and those that stopped too, each with a way to take it out, and Add a panel.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::cards;
use yapp_client_core::panels::PanelKey;
use yapp_domain::ChannelId;
use yapp_protocol::panels::PanelDto;

use crate::icons::Icon;
use crate::settings::{drawn_helper_text, helper_text};
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::button::ghost_button;
use crate::ui::focus::reachable;
use crate::ui::icon_button::IconButton;
use crate::ui::section_label::section_label;

const A_PANEL: &str = "Pages that apps keep beside the chat.";

impl Shell {
    /// Nothing for those who can't manage `channel`: they have its tabs.
    pub(super) fn render_panels_kept(
        &self,
        channel: ChannelId,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.manages_panels(channel) {
            return None;
        }
        let t = self.theme;
        let panels = self.panels_here();
        let rows: Vec<AnyElement> = (panels.iter().enumerate())
            .map(|(i, panel)| self.render_panel_kept(i, panel, cx))
            .collect();
        // Drawn at once, but said only when it's known that there are none.
        let none = panels
            .is_empty()
            .then(|| match self.knows_panels_of(channel) {
                true => helper_text(A_PANEL, &t).into_any_element(),
                false => drawn_helper_text(A_PANEL, &t).into_any_element(),
            });
        let add = ghost_button("details-add-panel", "Add a panel", &t)
            .debug_selector(|| "details-add-panel".into())
            // Its words stand under the list's.
            .ml(-Theme::space(3))
            .on_click(cx.listener(|this, _, window, cx| this.add_panel_here(window, cx)));
        Some(
            div()
                .id("details-panels")
                .debug_selector(|| "details-panels".into())
                .role(Role::List)
                .aria_label("Panels")
                .flex()
                .flex_col()
                .items_start()
                .gap(px(6.0))
                .child(section_label("Panels", &t))
                .children(none)
                .children(rows)
                .child(add)
                .into_any_element(),
        )
    }

    fn render_panel_kept(&self, i: usize, panel: &PanelDto, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let (open, remove) = (PanelKey::from(panel), PanelKey::from(panel));
        let bot = cards::name(&panel.bot);
        let about = match self.seen_by(panel) {
            Some(who) => who,
            None => (self.about_the_job(panel)).unwrap_or_else(|| format!("From {bot}")),
        };
        let said = SharedString::from(format!("{}. {about}. Open it", panel.title));
        div()
            .id(("details-panel-row", i))
            .role(Role::ListItem)
            .w_full()
            .flex()
            .items_center()
            .gap(Theme::space(1))
            .child(
                div()
                    .id(("details-panel", i))
                    .role(Role::Button)
                    .aria_label(said)
                    .map(reachable)
                    .flex_1()
                    .min_w_0()
                    .py(px(2.0))
                    .px(Theme::space(1))
                    .ml(-Theme::space(1))
                    .rounded(px(t.radius.sm))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .text_color(c.soft)
                    .cursor_pointer()
                    .hover(|s| s.bg(c.hover).text_color(c.text))
                    .focus_visible(|s| s.border_color(c.focus_ring))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.go_to_panel(open.clone(), window, cx)
                    }))
                    .child(div().truncate().child(panel.title.clone()))
                    .child(
                        div()
                            .text_size(px(t.size.caption))
                            .text_color(c.muted)
                            .child(about),
                    ),
            )
            .child(
                IconButton::new(
                    ("details-panel-remove", i),
                    Icon::Delete,
                    format!("Remove {}", panel.title),
                )
                .danger()
                .build(&t)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.ask_to_remove_panel(remove.clone(), window, cx)
                })),
            )
            .into_any_element()
    }
}
