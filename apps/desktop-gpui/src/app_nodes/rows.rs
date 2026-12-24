//! Rows on a panel (`WidgetNode::Rows`): what each is about, how it's going and its button,
//! one under another. Drawn plainly for now.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::interactions::WidgetButton;
use yapp_domain::ChannelId;
use yapp_protocol::panels::{PanelDto, PanelRow, RowIcon, RowTone};

use super::bar;
use crate::app_widgets::BotButton;
use crate::icons::{Icon, icon};
use crate::shell::Shell;
use crate::theme::ThemeColors;
use crate::ui::in_view::in_view;

/// A person's picture on a row.
const PICTURE: f32 = 24.0;
/// The least what a row is about keeps; with less, what's after it goes on a line below.
const ABOUT_WIDTH: f32 = 120.0;

impl Shell {
    /// `rows` of `panel`, whose buttons work unless `off`.
    pub(super) fn render_rows(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        off: bool,
        rows: &[PanelRow],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let people: Vec<_> = rows.iter().filter_map(|row| row.person).collect();
        self.ask_who_they_are(channel, &people, cx);
        let drawn: Vec<AnyElement> = rows
            .iter()
            .map(|row| {
                let id = SharedString::from(format!("panel-row-seen-{}", row.id));
                let row = self.render_panel_row(channel, panel, off, row, cx);
                in_view(id, row).into_any_element()
            })
            .collect();
        div()
            .id("panel-rows")
            .role(Role::List)
            .flex()
            .flex_col()
            .children(drawn)
            .into_any_element()
    }

    fn render_panel_row(
        &mut self,
        channel: ChannelId,
        panel: &PanelDto,
        off: bool,
        row: &PanelRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let c = t.colors;
        let reader = self.node_reader(channel);
        let (said, name) = (reader.say_row(row), reader.row_name(row).to_owned());
        let person = row.person.and_then(|id| reader.person(id)).cloned();
        let moment = row.at.map(|at| reader.moment(at));
        if moment.is_some() {
            self.keep_times_fresh(cx);
        }
        // A moment is the value when there's none, else it's under it.
        let (value, under) = match (&row.value, moment) {
            (Some(value), at) => (Some(value.clone()), at),
            (None, at) => (at, None),
        };
        let under: Vec<String> = row.value_note.clone().into_iter().chain(under).collect();
        let picture = match (person, row.icon.and_then(glyph)) {
            (Some(person), _) => Some(self.render_avatar(&person, PICTURE, cx)),
            (None, Some(shown)) => Some(icon(shown, 16.0, c.muted).into_any_element()),
            (None, None) => None,
        };
        let shape = row.tone.and_then(|tone| shape(tone, &c));
        let button = row.button.as_ref().map(|button| {
            let me = self.client.user_id();
            self.render_bot_button(
                BotButton {
                    id: SharedString::from(format!("panel-row-{}-button", row.id)),
                    at: WidgetButton {
                        channel,
                        installation: panel.installation_id,
                        widget: panel.panel_id.clone(),
                        custom_id: button.custom_id.clone(),
                        row: Some(row.id.clone()),
                    },
                    bot: &panel.bot,
                    label: &button.label,
                    style: button.style,
                    on: button.on.contains(&me),
                    off,
                },
                cx,
            )
        });
        div()
            .id(SharedString::from(format!("panel-row-{}", row.id)))
            .role(Role::ListItem)
            .aria_label(said)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.0))
            .py(px(7.0))
            .border_t_1()
            .border_color(c.line)
            .children(row.lead.clone().map(|lead| {
                let lead = div().text_color(c.muted).child(lead);
                lead.flex_none().min_w(px(20.0))
            }))
            .children(picture)
            .child(
                div()
                    .flex_1()
                    .min_w(px(ABOUT_WIDTH))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(div().line_clamp(2).child(name))
                    .children(row.note.clone().map(|note| {
                        let note = div().line_clamp(2).child(note);
                        note.text_size(px(t.size.small)).text_color(c.muted)
                    }))
                    .children(
                        row.bar
                            .map(|full| bar(f32::from(full.min(100)) / 100.0, &t)),
                    ),
            )
            .when(
                value.is_some() || shape.is_some() || !under.is_empty(),
                |d| {
                    d.child(
                        div()
                            .flex_none()
                            .max_w(gpui::relative(0.5))
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .children(
                                        shape.map(|(glyph, colour)| icon(glyph, 14.0, colour)),
                                    )
                                    .children(value),
                            )
                            .children(under.into_iter().map(|line| {
                                let line = div().child(line);
                                line.text_size(px(t.size.caption)).text_color(c.muted)
                            })),
                    )
                },
            )
            .children(button)
            .into_any_element()
    }
}

/// A tone's shape and colour: never only a colour.
fn shape(tone: RowTone, c: &ThemeColors) -> Option<(Icon, gpui::Hsla)> {
    Some(match tone {
        RowTone::Good => (Icon::Check, c.success),
        RowTone::Busy => (Icon::Retry, c.accent_text),
        RowTone::Warning => (Icon::Report, c.warning),
        RowTone::Bad => (Icon::Close, c.danger),
        RowTone::Off => (Icon::Stop, c.muted),
        RowTone::Unsure => (Icon::Pending, c.muted),
        RowTone::Unknown => return None,
    })
}

/// The pictures we have; the rest have none yet.
fn glyph(icon: RowIcon) -> Option<Icon> {
    Some(match icon {
        RowIcon::Person => Icon::Profile,
        RowIcon::People => Icon::Members,
        RowIcon::Clock => Icon::Pending,
        RowIcon::Calendar => Icon::Calendar,
        RowIcon::Music => Icon::Sounds,
        RowIcon::Computer => Icon::Screen,
        RowIcon::Tool => Icon::Settings,
        RowIcon::Place
        | RowIcon::Home
        | RowIcon::Car
        | RowIcon::Food
        | RowIcon::Game
        | RowIcon::Trophy
        | RowIcon::Book
        | RowIcon::Money
        | RowIcon::Star
        | RowIcon::Unknown => return None,
    })
}
