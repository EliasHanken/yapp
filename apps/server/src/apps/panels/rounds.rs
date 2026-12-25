//! Telling each channel's people which panels it has: one round at a time, and to a crowd in
//! turns ([`crate::hub::Hub::publish_in_turns`]), as each app that hears asks the server.
//! What changes while a round goes on waits for one more, so nobody hears of an older change
//! last, and many at once cost everybody one question.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

use yapp_domain::{ChannelId, InstallationId};
use yapp_protocol::panels::{PanelGone, PanelWent};

use super::Placed;

/// Those of a channel's panels that changed: why each went, or that it's there.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct News(BTreeMap<(InstallationId, String), Option<PanelGone>>);

impl News {
    pub(super) fn add(&mut self, panel: &Placed) {
        let place = (panel.to.installation, panel.panel_id.clone());
        self.0.insert(place, panel.why);
    }

    pub(super) fn went(self) -> Vec<PanelWent> {
        let went = self
            .0
            .into_iter()
            .filter_map(|((installation_id, id), why)| {
                Some(PanelWent {
                    installation_id,
                    panel_id: id,
                    why: why?,
                })
            });
        went.collect()
    }
}

/// The channels a round goes on in, each with what the next one tells.
#[derive(Default)]
pub struct Rounds {
    going: Mutex<HashMap<ChannelId, Option<News>>>,
    /// Held from reading how panels are until that's told or waits for its round: of two who
    /// read, the later one is told last.
    pub(super) reading: tokio::sync::Mutex<()>,
}

impl Rounds {
    fn going(&self) -> MutexGuard<'_, HashMap<ChannelId, Option<News>>> {
        self.going.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `news` of `channel` is to be told. Whether to begin, with [`Self::next`]: else a round
    /// goes on, and whoever tells it goes on with this.
    pub(super) fn begin(&self, channel: ChannelId, news: News) -> bool {
        let mut going = self.going();
        let under_way = going.contains_key(&channel);
        let next = going.entry(channel).or_default();
        next.get_or_insert_default().0.extend(news.0);
        !under_way
    }

    /// What to tell in `channel` now; none when all was told.
    pub(super) fn next(&self, channel: ChannelId) -> Option<News> {
        let mut going = self.going();
        let news = going.get_mut(&channel)?.take();
        if news.is_none() {
            going.remove(&channel);
        }
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn news(id: InstallationId, why: Option<PanelGone>) -> News {
        News(BTreeMap::from([((id, "scores".to_owned()), why)]))
    }

    #[test]
    fn what_changes_during_a_round_is_one_more_with_the_newest_of_each() {
        let (rounds, here, id) = (Rounds::default(), ChannelId::new(), InstallationId::new());
        let stopped = || news(id, Some(PanelGone::Stopped));
        assert!(rounds.begin(here, stopped()));
        assert_eq!(rounds.next(here), Some(stopped()));
        assert!(!rounds.begin(here, stopped()), "a round goes on");
        assert!(!rounds.begin(here, news(id, None)));
        assert!(rounds.begin(ChannelId::new(), stopped()), "elsewhere");
        let next = rounds.next(here);
        assert_eq!(next, Some(news(id, None)));
        assert_eq!(next.unwrap_or_default().went(), [], "it's back");
        assert_eq!(rounds.next(here), None);
        assert!(rounds.begin(here, stopped()), "the last one is over");
    }
}
