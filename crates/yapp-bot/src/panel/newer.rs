//! Blocks that are newer than panels. A server from before one refuses the whole page, so a
//! bot leaves it out there, and people see the rest.

use yapp_protocol::version::PANEL_CHARTS;
use yapp_protocol::widgets::WidgetNode;

use super::PanelPage;

/// What a server knows of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Newer {
    charts: bool,
}

const NO_CHARTS: &str = "This YAPP server is too old to show charts, so they're left out of this \
    bot's panels. The rest is shown. They come once the server is updated.";

impl Newer {
    /// By what the server says it can do.
    pub(crate) fn of(features: &[String]) -> Newer {
        Newer {
            charts: features.iter().any(|f| f == PANEL_CHARTS),
        }
    }

    /// `page` without what the server doesn't know, and what the log should say then.
    pub(crate) fn without(&self, mut page: PanelPage) -> (PanelPage, Option<&'static str>) {
        let before = page.content.len();
        let charts = self.charts;
        (page.content).retain(|block| charts || !matches!(block, WidgetNode::Chart(_)));
        let less = page.content.len() < before;
        (page, less.then_some(NO_CHARTS))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use time::OffsetDateTime;
    use yapp_protocol::version::PANELS;

    use super::super::Chart;
    use super::*;

    #[test]
    fn an_older_server_gets_the_page_without_its_charts() {
        let from = OffsetDateTime::UNIX_EPOCH;
        let chart = Chart::line("Memory", from, Duration::from_secs(60)).series("All", [1, 2]);
        let page = PanelPage::new().heading("Server").chart(chart).text("Up");
        let old = Newer::of(&[PANELS.to_owned()]);
        let (less, said) = old.without(page.clone());
        assert_eq!(less, PanelPage::new().heading("Server").text("Up"));
        assert!(said.is_some_and(|said| said.contains("charts")));
        assert_eq!(old.without(less.clone()), (less, None));
        let new = Newer::of(&[PANELS.to_owned(), PANEL_CHARTS.to_owned()]);
        assert_eq!(new.without(page.clone()), (page, None));
    }
}
