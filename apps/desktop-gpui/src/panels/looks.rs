//! A panel you're trying, looked at as it will be one day: its program stopped, nothing on
//! it, long names, a small window. The app changes the page it has; nothing is sent, and
//! nobody else sees any of it.

use gpui::{Context, Window};
use yapp_client_core::cards::Reader;
use yapp_client_core::panels::PanelPage;
use yapp_protocol::panels::PanelRow;
use yapp_protocol::widgets::WidgetNode;

use crate::NARROWEST_WINDOW;
use crate::shell::Shell;
use crate::theme::Theme;
use crate::ui::menu::{Menu, MenuItem};

/// The longest a row's title or a key may be (`SHORT_CHARS` in `crates/app-content`).
const LONGEST_NAME: usize = 80;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Look {
    #[default]
    AsItIs,
    Quiet,
    Empty,
    LongNames,
    Narrow,
}

impl Look {
    const ALL: [Look; 5] = [
        Look::AsItIs,
        Look::Quiet,
        Look::Empty,
        Look::LongNames,
        Look::Narrow,
    ];

    fn name(self) -> &'static str {
        match self {
            Look::AsItIs => "As it is now",
            Look::Quiet => "When its program stops",
            Look::Empty => "With nothing on it",
            Look::LongNames => "With long names",
            Look::Narrow => "In a small window",
        }
    }

    /// What to say over the page meanwhile.
    pub(super) fn line(self) -> Option<&'static str> {
        Some(match self {
            Look::AsItIs => return None,
            Look::Quiet => "This is how it looks when its program stops.",
            Look::Empty => "This is how it looks with nothing on it.",
            Look::LongNames => "This is how it looks with long names.",
            Look::Narrow => "This is how it looks in a small window.",
        })
    }

    /// `page` looked at like this.
    pub(super) fn of(self, page: PanelPage, reader: &Reader<'_>) -> PanelPage {
        match self {
            Look::AsItIs | Look::Narrow => page,
            Look::Quiet => PanelPage {
                quiet_since: page.quiet_since.or(Some(page.changed_at)),
                ..page
            },
            Look::Empty => PanelPage {
                content: Vec::new(),
                ..page
            },
            Look::LongNames => PanelPage {
                content: (page.content.into_iter())
                    .map(|node| with_long_names(node, reader))
                    .collect(),
                ..page
            },
        }
    }
}

/// How narrow a page's column can be: what the smallest window leaves it with the sidebar
/// beside it, as in apps that can't put that away.
pub(super) fn narrowest_page(t: &Theme) -> f32 {
    NARROWEST_WINDOW - t.layout.rail_width - t.layout.sidebar_width
}

/// `node` with what its rows are about as long as that may be.
fn with_long_names(node: WidgetNode, reader: &Reader<'_>) -> WidgetNode {
    match node {
        WidgetNode::Rows { rows } => WidgetNode::Rows {
            rows: (rows.into_iter())
                .map(|row| PanelRow {
                    title: Some(long(reader.row_name(&row))),
                    ..row
                })
                .collect(),
        },
        WidgetNode::KeyValue { mut rows } => {
            for row in &mut rows {
                row.key = long(&row.key);
            }
            WidgetNode::KeyValue { rows }
        }
        WidgetNode::Chart(mut chart) => {
            chart.label = long(&chart.label);
            for series in &mut chart.series {
                series.name = long(&series.name);
            }
            WidgetNode::Chart(chart)
        }
        other => other,
    }
}

/// `name` over and over, for as long as a name may be.
fn long(name: &str) -> String {
    let again = std::iter::repeat_n([name, " "], LONGEST_NAME).flatten();
    let all: String = again.flat_map(str::chars).take(LONGEST_NAME).collect();
    all.trim().to_owned()
}

impl Shell {
    /// How the open panel is looked at. Only one you're trying is looked at any other way
    /// than it is.
    pub(super) fn look(&self) -> Look {
        let tries = self.open_panel().is_some_and(|panel| self.tries(panel));
        let open = self.panels.open.as_ref().filter(|_| tries);
        open.map_or(Look::AsItIs, |open| open.look)
    }

    /// Look at the open panel like this.
    pub(super) fn look_at_it(&mut self, look: Look, cx: &mut Context<Self>) {
        if let Some(open) = &mut self.panels.open {
            open.look = look;
            open.scroll.set_offset(Default::default());
            cx.notify();
        }
    }

    /// Back to the page as it is, from the button that goes with it.
    pub(super) fn look_no_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look_at_it(Look::AsItIs, cx);
        self.focus_panel(window, cx);
    }

    /// The ways to look at the open panel, each doing what `action` makes of it.
    pub(super) fn looks_menu<A: Clone + PartialEq + 'static>(
        &self,
        action: impl Fn(Look) -> A,
    ) -> Menu<A> {
        let now = self.look();
        let menu = Menu::new("panel-looks", "See how it looks");
        Look::ALL.into_iter().fold(menu, |menu, look| {
            menu.item(MenuItem::new(action(look), look.name()).checked(look == now))
        })
    }
}
