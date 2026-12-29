//! What the checkmark over a page people type in says: when it was saved last, by whom, and which
//! version it is.

use gpui::Context;
use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_client_core::live_docs::LastWrote;

use super::super::here::name_of;
use super::super::who_changed;
use super::{Together, TogetherEvent};

/// How long ago something was, in words: `(when, now)` in milliseconds.
type Ago = fn(i64, i64, &TimeZone) -> String;

/// The newest version, as the server said.
pub(super) struct Version {
    number: u32,
    /// The page said something else than it by then.
    changed_since: bool,
    /// Who had written last when that was asked.
    wrote: Option<LastWrote>,
}

impl Together {
    /// "Saved 2 min ago by Alice. Version 7.", if that's how it goes with it. `ago` says how long
    /// ago it was.
    pub(in crate::docs) fn saved(&self, ago: Ago, tz: &TimeZone) -> Option<String> {
        let (doc, wrote) = (self.about()?, self.now.wrote);
        let known = self.version.as_ref().filter(|v| v.number >= doc.version);
        let version = known.map_or(doc.version, |v| v.number);
        let is_new = wrote.is_some() && known.is_none_or(|v| v.wrote != wrote);
        let since = match is_new || known.is_some_and(|v| v.changed_since) {
            true => ", with changes since",
            false => "",
        };
        let me = self.client.user().id;
        let by = match wrote {
            Some(LastWrote { by: Some(by), .. }) if by == me => "you".to_owned(),
            Some(wrote) => name_of(wrote.by.and_then(|by| self.known.get(by))).to_string(),
            None if doc.authors.is_empty()
                && doc.changed_by.as_ref().is_some_and(|by| by.id == me) =>
            {
                "you".to_owned()
            }
            None => who_changed(doc),
        };
        let at = wrote.map_or(doc.changed_at, |wrote| wrote.at);
        let ms = |at: OffsetDateTime| at.unix_timestamp().saturating_mul(1000);
        let when = ago(ms(at), ms(OffsetDateTime::now_utc()), tz);
        Some(format!("Saved {when} by {by}. Version {version}{since}."))
    }

    /// Ask which version it is by now, as the page opens and when it's pointed at: the server makes one once writing pauses, and doesn't tell.
    pub(in crate::docs) fn ask_version(&mut self, cx: &mut Context<Self>) {
        let (client, doc, wrote) = (self.client.clone(), self.id(), self.now.wrote);
        let asked = self.rt.spawn(async move { client.doc_versions(doc).await });
        self._asking = Some(cx.spawn(async move |this, cx| {
            // Without an answer it goes on saying what's known.
            let Ok(Ok(all)) = asked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.version = all.versions.first().map(|newest| Version {
                    number: newest.version,
                    changed_since: all.changed_since,
                    wrote,
                });
                cx.emit(TogetherEvent::Changed);
            });
        }));
    }
}
