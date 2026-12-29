//! The history of a page: its versions by day in a list, and the one the keys are on beside it,
//! with what changed in it since the version before ([`super::super::changes`]) or as the page it
//! was. In a narrow window the list comes first, and then the version that's pressed.
//!
//! What's shown and what's kept of it is only of versions the server just gave: it does so for
//! those who may change the page. When you no longer may, all of it goes ([`DocsPage::leave_history`]).

mod list;
mod row;
mod view;
mod when;

use std::sync::Arc;

use gpui::{AppContext as _, Context, ScrollHandle, Task};
use yapp_domain::DocId;
use yapp_protocol::docs::{DocDto, DocSummaryDto, DocVersionsResponse};

use self::list::Drawn;
use super::super::changes::{self, Compared};
use super::super::nameable;
use super::super::reader::Reader;
use super::super::said;
use super::{DocsAsk, DocsPage, Part};
use crate::remote::Remote;

/// So many texts are kept while a history is open, the last ones that were shown.
const KEPT: usize = 12;

/// What a row of the history is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Which {
    /// The page as somebody writes it, newer than any version.
    BeingWritten,
    Version(u32),
}

/// The open history of a page.
#[derive(Default)]
pub(super) struct History {
    versions: Option<Remote<DocVersionsResponse>>,
    /// The page as it was when the versions were asked for, if it said more than they do.
    now: Option<DocSummaryDto>,
    /// The row the keys are on.
    at: usize,
    /// The version was opened from its row. Where there's no room for both, it's what is shown.
    is_open: bool,
    /// Show the page as it was, without what changed.
    is_plain: bool,
    texts: Vec<(Which, Arc<DocDto>)>,
    shown: Option<Shown>,
    /// What couldn't be had, and why.
    failed: Option<(Which, String)>,
    /// The window has no room for the list and the version.
    is_narrow: bool,
    list_scroll: ScrollHandle,
    /// How the row the keys are on was drawn last; `None` to bring it into sight.
    drawn: Option<Drawn>,
    /// The list was asked for, and there's no answer yet.
    is_asked: bool,
    _list: Option<Task<()>>,
    load: Option<Task<()>>,
}

/// A version that's read.
struct Shown {
    which: Which,
    doc: Arc<DocDto>,
    page: Reader,
    changes: Result<Changes, WithoutChanges>,
}

/// What changed in it since the one before it in the list.
struct Changes {
    since: DocSummaryDto,
    reader: Reader,
    /// Some of it was too different to compare word by word.
    is_rough: bool,
}

enum WithoutChanges {
    /// It's the first one there is.
    First,
    NotNow(String),
}

/// A version as it's put together away from the window.
type Read = (Vec<said::Said>, Option<Compared>);

impl Shown {
    fn reader(&self, is_plain: bool) -> &Reader {
        match &self.changes {
            Ok(changes) if !is_plain => &changes.reader,
            _ => &self.page,
        }
    }

    fn reader_mut(&mut self, is_plain: bool) -> &mut Reader {
        match &mut self.changes {
            Ok(changes) if !is_plain => &mut changes.reader,
            _ => &mut self.page,
        }
    }
}

impl History {
    fn listed(&self) -> Option<&DocVersionsResponse> {
        self.versions.as_ref()?.loaded()
    }

    /// Whether there's a list for the keys to be in.
    pub(super) fn is_listed(&self) -> bool {
        self.listed().is_some()
    }

    fn versions(&self) -> &[DocSummaryDto] {
        self.listed().map_or(&[], |all| &all.versions)
    }

    /// The newest version, if it isn't what the page says any more.
    fn is_being_written(&self) -> bool {
        self.listed().is_some_and(|all| all.changed_since)
    }

    /// The rows, the newest first.
    fn rows(&self) -> impl Iterator<Item = Which> {
        let now = self.is_being_written().then_some(Which::BeingWritten);
        let versions = self.versions().iter().map(|v| Which::Version(v.version));
        now.into_iter().chain(versions)
    }

    /// The row the keys are on.
    pub(super) fn at(&self) -> usize {
        self.at
    }

    fn count(&self) -> usize {
        self.rows().count()
    }

    fn chosen(&self) -> Option<Which> {
        self.rows().nth(self.at)
    }

    /// The one that's to be shown. None in a narrow window's list.
    fn wanted(&self) -> Option<Which> {
        self.chosen().filter(|_| self.is_open || !self.is_narrow)
    }

    /// Whose list is all there is to see.
    fn shows_only_list(&self) -> bool {
        self.is_narrow && !self.is_open
    }

    /// The version before `which`, as far as they're kept.
    fn before(&self, which: Which) -> Option<&DocSummaryDto> {
        let versions = self.versions();
        match which {
            Which::BeingWritten => versions.first(),
            Which::Version(n) => {
                let at = versions.iter().position(|v| v.version == n)?;
                versions.get(at + 1)
            }
        }
    }

    fn summary(&self, which: Which) -> Option<&DocSummaryDto> {
        match which {
            Which::BeingWritten => self.now.as_ref(),
            Which::Version(n) => self.versions().iter().find(|v| v.version == n),
        }
    }

    /// The version that's chosen, once it's here.
    fn shown(&self) -> Option<&Shown> {
        let shown = self.shown.as_ref()?;
        (Some(shown.which) == self.wanted()).then_some(shown)
    }

    pub(super) fn reader(&self) -> Option<&Reader> {
        Some(self.shown()?.reader(self.is_plain))
    }

    pub(super) fn reader_mut(&mut self) -> Option<&mut Reader> {
        self.shown()?;
        Some(self.shown.as_mut()?.reader_mut(self.is_plain))
    }

    /// The Markdown of what's shown.
    pub(super) fn text(&self) -> Option<&str> {
        Some(&self.shown()?.doc.text)
    }

    /// Whether the version that's chosen says something else than the page does now.
    fn is_older(&self) -> bool {
        match self.wanted() {
            Some(Which::Version(n)) => self.newest() != Some(n) || self.is_being_written(),
            _ => false,
        }
    }

    /// The older version that's shown and can be put back.
    pub(super) fn to_restore(&self) -> Option<&DocDto> {
        self.shown()
            .filter(|_| self.is_older())
            .map(|shown| &*shown.doc)
    }

    pub(super) fn newest(&self) -> Option<u32> {
        Some(self.versions().first()?.version)
    }

    /// Whether the keys belong in the version, not in the list.
    pub(super) fn has_keys_in_page(&self) -> bool {
        self.is_open && self.shown().is_some()
    }

    /// The keys go to row `at`.
    fn go_to(&mut self, at: usize) {
        self.at = at;
        self.drawn = None;
        if self.chosen() == Some(Which::BeingWritten) {
            // More may be written since it was here.
            self.texts.retain(|(of, _)| *of != Which::BeingWritten);
            self.shown = None;
        }
    }

    fn kept(&self, which: Which) -> Option<Arc<DocDto>> {
        let mut texts = self.texts.iter();
        texts
            .find(|(of, _)| *of == which)
            .map(|(_, doc)| doc.clone())
    }

    fn keep(&mut self, which: Which, doc: Arc<DocDto>) {
        self.texts.retain(|(of, _)| *of != which);
        self.texts.push((which, doc));
        let over = self.texts.len().saturating_sub(KEPT);
        self.texts.drain(..over);
    }

    /// The list is `versions` now. The keys stay on the version they were on.
    fn list_is(&mut self, versions: Remote<DocVersionsResponse>, now: Option<DocDto>) {
        let on = self.chosen();
        self.texts.retain(|(of, _)| *of != Which::BeingWritten);
        if matches!(versions, Remote::Failed(_)) {
            // It may be that they aren't yours to read any more.
            (self.texts, self.shown, self.failed) = (Vec::new(), None, None);
        }
        self.versions = Some(versions);
        self.now = now.as_ref().map(|now| now.summary.clone());
        if let Some(now) = now {
            self.keep(Which::BeingWritten, Arc::new(now));
        }
        let stays = self.rows().position(|which| Some(which) == on);
        if stays.is_none() {
            self.shown = None;
        }
        self.at = stays.unwrap_or(0);
        // What came before it may be another now.
        let since = self
            .shown
            .as_ref()
            .and_then(|s| Some(s.changes.as_ref().ok()?.since.version));
        let before = on.and_then(|on| self.before(on)).map(|v| v.version);
        if since != before || on == Some(Which::BeingWritten) {
            self.shown = None;
        }
    }
}

/// What's asked for one version: it, and the one before it.
type Got = (Remote<Arc<DocDto>>, Option<Remote<Arc<DocDto>>>);

impl DocsPage {
    pub(super) fn history(&self) -> Option<&History> {
        match &self.inside.as_ref()?.part {
            Part::History(history) => Some(history),
            Part::Newest => None,
        }
    }

    pub(super) fn history_mut(&mut self) -> Option<&mut History> {
        match &mut self.inside.as_mut()?.part {
            Part::History(history) => Some(history),
            Part::Newest => None,
        }
    }

    pub(super) fn open_history(&mut self, cx: &mut Context<Self>) {
        self.cover_live(cx);
        let Some(inside) = &mut self.inside else {
            return;
        };
        inside.part = Part::History(Box::default());
        nameable::ask(inside.about.workspace_id, &self.client, &self.rt, cx);
        self.load_versions(cx);
        self.turned(cx);
    }

    /// Ask which versions there are. Those that are listed stay until the answer.
    pub(super) fn load_versions(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.inside.as_ref().map(|inside| inside.about.id) else {
            return;
        };
        let client = self.client.clone();
        let job = self.rt.spawn(async move {
            let versions = client.doc_versions(id).await?;
            let now = match versions.changed_since {
                true => client.doc(id).await.ok(),
                false => None,
            };
            Ok((versions, now))
        });
        let Some(history) = self.history_mut() else {
            return;
        };
        history.failed = None;
        history.is_asked = true;
        if history.listed().is_none() {
            history.versions = Some(Remote::Loading);
        }
        history._list = Some(cx.spawn(async move |this, cx| {
            let (versions, now) = match Remote::from_result(job.await) {
                Remote::Loaded((versions, now)) => (Remote::Loaded(versions), now),
                Remote::Failed(why) => (Remote::Failed(why), None),
                Remote::Loading => (Remote::Loading, None),
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(history) = this.history_mut() {
                    let had_list = history.is_listed();
                    history.is_asked = false;
                    history.list_is(versions, now);
                    // From then on they stay where they are.
                    this.refocus |= !had_list;
                    cx.notify();
                }
            });
        }));
    }

    /// The connection is back: what couldn't be had before is asked for again, and what was asked
    /// for just then, as that may still fail.
    pub(super) fn ask_again_for_versions(&mut self, cx: &mut Context<Self>) {
        let asks = |h: &History| !h.is_listed() || h.is_asked || h.failed.is_some();
        if self.history().is_some_and(asks) {
            self.load_versions(cx);
            cx.notify();
        }
    }

    /// Back to the page as it is now. Nothing of its older versions is kept.
    pub(super) fn close_history(&mut self, cx: &mut Context<Self>) {
        if let Some(inside) = self.inside.as_mut() {
            inside.part = Part::Newest;
            self.load_text(cx);
        }
    }

    /// You may not read the old versions any more: the page as it is now is what's left.
    pub(super) fn leave_history(&mut self, cx: &mut Context<Self>) {
        self.close_history(cx);
        self.turned(cx);
    }

    /// The list of pages came anew, with the open one as `listed` if it's still there.
    pub(super) fn history_is_listed(
        &mut self,
        listed: Option<DocSummaryDto>,
        cx: &mut Context<Self>,
    ) {
        let Some(newest) = self.history().map(History::newest) else {
            return;
        };
        match listed.filter(|doc| self.may_change(doc)) {
            None => self.leave_history(cx),
            Some(doc) if newest.is_some_and(|newest| newest < doc.version) => {
                self.load_versions(cx)
            }
            Some(_) => {}
        }
    }

    /// Somebody writes in the page: the newest version isn't what it says any more.
    pub(super) fn history_goes_on(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(history) = self.history_mut().filter(|h| !h.is_being_written()) else {
            return;
        };
        let newest = history
            .newest()
            .and_then(|n| history.kept(Which::Version(n)));
        if newest.is_some_and(|newest| newest.text != text)
            && let Some(Remote::Loaded(all)) = &mut history.versions
        {
            all.changed_since = true;
            history.at += 1;
            cx.notify();
        }
    }

    /// The keys go to row `at`, which is shown where there's room.
    pub(super) fn step_in_history(&mut self, to: impl FnOnce(usize, usize) -> usize) {
        if let Some(history) = self.history_mut()
            && let Some(last) = history.count().checked_sub(1)
        {
            let at = to(history.at, last).min(last);
            if at != history.at {
                history.go_to(at);
            }
            // Also if it was that one before: it may have been scrolled away from.
            history.drawn = None;
            // The keys are in the list, and stay there as the version comes.
            history.is_open = false;
        }
    }

    /// Open the version at row `at`. The keys go into it with `with_keys`, and where only one of
    /// the two is shown.
    pub(super) fn open_version(&mut self, at: usize, with_keys: bool, cx: &mut Context<Self>) {
        let Some(history) = self.history_mut() else {
            return;
        };
        history.go_to(at);
        history.failed = None;
        history.is_open = history.is_narrow || with_keys;
        self.refocus |= history.is_open;
        cx.notify();
    }

    /// From a version to the list, where that isn't beside it. Whether that was a step.
    pub(super) fn back_to_versions(&mut self) -> bool {
        self.history_mut()
            .is_some_and(|h| h.is_narrow && std::mem::take(&mut h.is_open))
    }

    /// As the history is drawn: get what it's to show, unless that's here or on its way. One at
    /// a time, so whoever holds an arrow key down asks only for some of what they pass.
    fn mind_history(&mut self, is_narrow: bool, cx: &mut Context<Self>) {
        let Some(history) = self.history_mut() else {
            return;
        };
        history.is_narrow = is_narrow;
        let Some(wanted) = history.wanted().filter(|_| history.load.is_none()) else {
            return;
        };
        let failed = history.failed.as_ref().is_some_and(|(of, _)| *of == wanted);
        if failed || history.shown().is_some() {
            return;
        }
        history.failed = None;
        let before = history.before(wanted).cloned();
        let kept = (
            history.kept(wanted),
            before
                .as_ref()
                .map(|v| history.kept(Which::Version(v.version))),
        );
        let (client, doc) = (
            self.client.clone(),
            self.inside.as_ref().map(|i| i.about.id),
        );
        let Some(doc) = doc else { return };
        let old = before.as_ref().map(|v| Which::Version(v.version));
        let job = self.rt.spawn(async move {
            let get = async |which: Which, kept: Option<Arc<DocDto>>| match (kept, which) {
                (Some(kept), _) => Ok(kept),
                (None, Which::BeingWritten) => client.doc(doc).await.map(Arc::new),
                (None, Which::Version(n)) => client.doc_version(doc, n).await.map(Arc::new),
            };
            let (kept, kept_before) = kept;
            let new = Remote::from_result(Ok(get(wanted, kept).await));
            let old = match old {
                Some(old) => Some(Remote::from_result(Ok(
                    get(old, kept_before.flatten()).await
                ))),
                None => None,
            };
            Ok((new, old))
        });
        let load = cx.spawn(async move |this, cx| {
            let (new, old): Got = match Remote::from_result(job.await) {
                Remote::Loaded(got) => got,
                Remote::Failed(why) => (Remote::Failed(why), None),
                Remote::Loading => (Remote::Loading, None),
            };
            let read = {
                let new = new.loaded().cloned();
                let old = old.as_ref().and_then(Remote::loaded).cloned();
                cx.background_spawn(async move { new.map(|new| read(&new, old.as_deref())) })
            };
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.version_came(doc, wanted, (new, old), (read, before), cx)
            });
        });
        if let Some(history) = self.history_mut() {
            history.load = Some(load);
        }
    }

    /// Version `which` of `doc` is here, `read`, or isn't.
    fn version_came(
        &mut self,
        doc: DocId,
        which: Which,
        (new, old): Got,
        (read, before): (Option<Read>, Option<DocSummaryDto>),
        cx: &mut Context<Self>,
    ) {
        let scroll = self.text_scroll.clone();
        let Some(history) = self.history_mut() else {
            return;
        };
        history.load = None;
        cx.notify();
        if let (Some(before), Some(Remote::Loaded(old))) = (&before, &old) {
            history.keep(Which::Version(before.version), old.clone());
        }
        let new = match new {
            Remote::Loaded(new) => new,
            Remote::Failed(why) => {
                history.failed = Some((which, why));
                return;
            }
            Remote::Loading => return,
        };
        history.keep(which, new.clone());
        // Another one is wanted by now: that's asked for as this is drawn.
        let (Some((page, compared)), true) = (read, history.wanted() == Some(which)) else {
            return;
        };
        if which == Which::BeingWritten {
            history.now = Some(new.summary.clone());
        }
        let in_page = |blocks| Reader::of(blocks).scrolls_with(scroll.clone());
        let changes = match (compared, before, old) {
            (Some(compared), Some(since), _) => Ok(Changes {
                since,
                reader: in_page(compared.blocks),
                is_rough: compared.is_rough,
            }),
            (_, Some(_), Some(Remote::Failed(why))) => Err(WithoutChanges::NotNow(why)),
            _ => Err(WithoutChanges::First),
        };
        let mut shown = Shown {
            which,
            doc: new,
            page: in_page(page),
            changes,
        };
        if let Ok(changes) = &mut shown.changes {
            changes.reader.go_to_change(0);
        }
        let mut pictures: Vec<_> = shown.page.pictures().collect();
        if let Ok(changes) = &shown.changes {
            pictures.extend(changes.reader.pictures());
        }
        // The keys were to go into it once it's here.
        let has_keys = history.is_open;
        history.shown = Some(shown);
        self.refocus |= has_keys;
        self.text_scroll.set_offset(gpui::Point::default());
        self.pictures
            .update(cx, |all, cx| all.show(doc, pictures, cx));
    }

    /// Show what changed, or the page as it was.
    fn show_plain(&mut self, is_plain: bool, cx: &mut Context<Self>) {
        let Some(history) = self.history_mut() else {
            return;
        };
        history.is_plain = is_plain;
        if let Some(reader) = history.reader_mut()
            && let (_, Some(at)) = reader.changes()
        {
            reader.go_to_change(at);
        }
        cx.notify();
    }

    /// Go to the next change, or the one before. After the last comes the first.
    fn step_to_change(&mut self, is_next: bool, cx: &mut Context<Self>) {
        let reader = self.history_mut().and_then(History::reader_mut);
        if let Some(reader) = reader
            && let (all @ 1.., at) = reader.changes()
        {
            let to = match (at, is_next) {
                (None, _) => 0,
                (Some(at), true) => (at + 1) % all,
                (Some(at), false) => (at + all - 1) % all,
            };
            reader.go_to_change(to);
            cx.notify();
        }
    }

    /// The workspaces whose lists the server tells of.
    #[cfg(test)]
    pub(in super::super) fn watched(&self) -> Vec<yapp_domain::WorkspaceId> {
        let watched = self.places.iter().filter(|p| p.watching.is_some());
        watched.map(|p| p.id).collect()
    }

    /// Whether the keys are in the list, and in the version.
    #[cfg(test)]
    pub(in super::super) fn has_keys(&self, window: &gpui::Window) -> (bool, bool) {
        (
            self.rows.is_focused(window),
            self.reading.is_focused(window),
        )
    }

    pub(super) fn copy_version(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.history().and_then(History::text) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_owned()));
            cx.emit(DocsAsk::Say("Copied as Markdown.".into()));
        }
    }
}

/// `new` as it reads, and with what changed in it since `old`.
fn read(new: &DocDto, old: Option<&DocDto>) -> Read {
    let name = said::title(&new.summary.title);
    let page = std::iter::once(name).chain(said::read(&new.text)).collect();
    let of = |doc: &'_ DocDto| (doc.summary.title.clone(), doc.text.clone());
    let compared = old.map(|old| {
        let ((was, old), (name, new)) = (of(old), of(new));
        changes::compare((&was, &old), (&name, &new))
    });
    (page, compared)
}
