//! The bin's page: the docs of the community that were deleted and that you may restore, with
//! who deleted them, where they go back to and when they're gone for good. ↑ ↓ Home End move,
//! Enter restores, Escape and the back key lead back to the list.
//!
//! Who manages the community finds all of it there, others what they deleted. Nothing can be
//! deleted from it: the server keeps each its time, whoever asks. The way in is shown only to
//! those who may change something, as only they may have anything in it.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px,
};
use time::{Duration, OffsetDateTime};
use yapp_client_core::ClientError;
use yapp_domain::{DOC_BIN_DAYS, DocId};
use yapp_protocol::docs::{DocInBinDto, DocsResponse};

use super::super::{is_folder, tree};
use super::{DocsAsk, DocsPage, Place};
use crate::blocking::shown_name;
use crate::icons::{Icon, icon};
use crate::keys;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::thread_summary::ago;
use crate::ui::button;
use crate::ui::empty_state::drawn_empty_state;
use crate::ui::icon_button::icon_button;
use crate::ui::in_view::follow;
use crate::ui::list::Room;
use crate::ui::load_failed::{load_failed, retry_button};
use crate::ui::problem::problem;
use crate::ui::scrollbar::Scrolls as _;
use crate::ui::way_back::{self, back_to};

/// In a narrower window than this there's no room for the button beside the words.
const BESIDE_FROM: f32 = 760.0;

const KEYS: &str = "Up and Down move through the list. Enter restores.";

/// The bin, while it's what's shown.
pub(super) struct Bin {
    docs: Remote<Vec<DocInBinDto>>,
    /// Why it couldn't be loaded again: what's there may be old.
    old: Option<String>,
    _load: Option<Task<()>>,
    /// What the keys are on.
    at: Option<DocId>,
    /// What was asked for last, for as long as [`DocsPage::asking`] says that it's on its way.
    restoring: Option<DocId>,
    scroll: ScrollHandle,
}

impl Bin {
    fn new() -> Self {
        Self {
            docs: Remote::Loading,
            old: None,
            _load: None,
            at: None,
            restoring: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn docs(&self) -> &[DocInBinDto] {
        self.docs.loaded().map_or(&[], Vec::as_slice)
    }
}

/// When what was deleted `at` is gone for good: "in 12 days". The server looks once an hour, so
/// it's never sooner than this says.
fn gone_for_good(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let left = at + Duration::days(i64::from(DOC_BIN_DAYS)) - now;
    match left.whole_hours() {
        ..1 => "any time now".to_owned(),
        1 => "in 1 hour".to_owned(),
        hours @ 2..48 => format!("in {hours} hours"),
        // To the nearest, or what was just deleted would have 29.
        hours => format!("in {} days", (hours + 12) / 24),
    }
}

/// "Deleted by Ada, 5 min ago, with 2 others in it".
fn who_deleted(gone: &DocInBinDto, when: &str) -> String {
    let who = gone.deleted_by.as_ref().map_or("someone", shown_name);
    let with = match gone.inside {
        0 => String::new(),
        1 => ", with 1 other in it".to_owned(),
        n => format!(", with {n} others in it"),
    };
    format!("Deleted by {who}, {when}{with}")
}

/// What's said once `was`, of the community `place`, is back, by the list as it is `now`.
fn back_in_words(was: &DocInBinDto, place: &str, now: Option<&DocsResponse>) -> String {
    let title = &was.doc.title;
    let Some(now) = now else {
        return format!("{title} is back.");
    };
    let Some(doc) = now.docs.iter().find(|d| d.id == was.doc.id) else {
        return format!(
            "{title} is back at the top of {place}, for the owner and admins only. You’ll see it \
             once one of them opens it to you."
        );
    };
    if let Some(over) = tree::way_to(&now.docs, doc.id).last() {
        return format!("{title} is back in {}.", over.title);
    }
    // It may have lost its place only after this list was made.
    let lost_its_place = was.place_gone || was.doc.parent.is_some();
    match lost_its_place && doc.closed {
        true => format!(
            "{title} is back at the top of {place}. Only the owner and admins see it until one of \
             them opens it to others."
        ),
        false => format!("{title} is back at the top of {place}."),
    }
}

impl DocsPage {
    /// Whether you may have something in the bin: whoever may change nothing there
    /// may delete nothing either.
    fn may_restore(&self) -> bool {
        self.place.as_ref().is_some_and(|place| {
            place.may_write() || place.docs().iter().any(|d| d.may_change == Some(true))
        })
    }

    /// The way in, over the list.
    pub(super) fn render_way_to_bin(
        &self,
        room: Room,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = self.theme;
        self.may_restore().then(|| {
            let way = match room {
                Room::Wide => button::ghost_button("docs-bin", "Bin", &t),
                Room::Middle | Room::Narrow => icon_button("docs-bin", Icon::Delete, "Bin", &t),
            };
            way.flex_none()
                .aria_description("What was deleted, to restore it")
                .debug_selector(|| "docs-bin".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.open_bin(window, cx)))
                .into_any_element()
        })
    }

    fn open_bin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_list_menus(window, cx);
        self.stop_finding(cx);
        self.bin = Some(Bin::new());
        self.load_bin(cx);
        self.turned(cx);
    }

    /// Ask what's in the bin, if it's what's shown.
    pub(super) fn load_bin(&mut self, cx: &mut Context<Self>) {
        let (Some(bin), Some(place)) = (&mut self.bin, &self.place) else {
            return;
        };
        let (client, id) = (self.client.clone(), place.id);
        let job = (self.rt).spawn(async move { client.docs_in_bin(id).await });
        bin.docs.retry();
        bin._load = Some(cx.spawn(async move |this, cx| {
            let docs = Remote::from_result(job.await);
            let _ = this.update(cx, |this, cx| {
                this.change_bin(|bin| match docs {
                    // What was there stays.
                    Remote::Failed(why) if bin.docs.loaded().is_some() => bin.old = Some(why),
                    docs => (bin.docs, bin.old) = (docs, None),
                });
                cx.notify();
            });
        }));
    }

    /// Everything in the bin that's shown, as it stands there.
    fn all_in_bin(&self) -> &[DocInBinDto] {
        self.bin.as_ref().map_or(&[], Bin::docs)
    }

    /// Change what's known of the bin. The keys stay on what they were on, or go to what's in
    /// its place now.
    fn change_bin(&mut self, change: impl FnOnce(&mut Bin)) {
        let Some(bin) = &mut self.bin else {
            return;
        };
        let before = bin.docs().iter().position(|b| Some(b.doc.id) == bin.at);
        change(bin);
        let now = bin.docs();
        let is_there = bin.at.filter(|at| now.iter().any(|b| b.doc.id == *at));
        bin.at = is_there.or_else(|| {
            let last = now.len().checked_sub(1)?;
            Some(now[before.unwrap_or(0).min(last)].doc.id)
        });
    }

    /// Move the keys in the bin, as in the list. Whether it's what's shown.
    pub(super) fn step_in_bin(&mut self, to: impl FnOnce(usize, usize) -> usize) {
        if let Some(bin) = &mut self.bin
            && let Some(last) = bin.docs().len().checked_sub(1)
        {
            let at = bin.docs().iter().position(|b| Some(b.doc.id) == bin.at);
            bin.at = Some(bin.docs()[to(at.unwrap_or(0), last).min(last)].doc.id);
        }
    }

    pub(super) fn restore_at_keys(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.bin.as_ref().and_then(|bin| bin.at) {
            self.take_from_bin(at, cx);
        }
    }

    /// Restore `doc`, with what was deleted with it.
    fn take_from_bin(&mut self, doc: DocId, cx: &mut Context<Self>) {
        let Some(was) = self.all_in_bin().iter().find(|b| b.doc.id == doc).cloned() else {
            return;
        };
        let Some(place) = self.place.as_ref().map(|place| place.name.clone()) else {
            return;
        };
        let not = format!("{} isn’t restored", was.doc.title);
        if self.is_asking(&not, cx) {
            return;
        }
        if let Some(bin) = &mut self.bin {
            (bin.at, bin.restoring) = (Some(doc), Some(doc));
        }
        let (client, workspace) = (self.client.clone(), was.doc.workspace_id);
        let job = self.rt.spawn(async move {
            let is_back = match client.take_out_of_bin(doc).await {
                Ok(()) => true,
                Err(ClientError::NotFound) => false,
                Err(e) => return Err(e),
            };
            // Where it stands is the server's to say: its place may have gone meanwhile.
            Ok((is_back, client.docs(workspace).await.ok()))
        });
        self.carry_out(not, job, cx, move |this, (is_back, now), cx| {
            this.taken_from_bin(&was, &place, is_back, now, cx);
        });
    }

    /// `was` left the bin of the community `place`, by you if `is_back`, and the list is `now`
    /// as this says. Another community may be shown by now.
    fn taken_from_bin(
        &mut self,
        was: &DocInBinDto,
        place: &str,
        is_back: bool,
        now: Option<DocsResponse>,
        cx: &mut Context<Self>,
    ) {
        let (id, workspace, title) = (was.doc.id, was.doc.workspace_id, &was.doc.title);
        self.change_bin(|bin| {
            if let Remote::Loaded(docs) = &mut bin.docs {
                docs.retain(|b| b.doc.id != id);
            }
        });
        let stands = now.iter().flat_map(|now| &now.docs).any(|d| d.id == id);
        if is_back {
            let says = back_in_words(was, place, now.as_ref());
            cx.emit(DocsAsk::Say(says.into()));
        } else if stands {
            let says = format!("Someone else already restored {title}.");
            cx.emit(DocsAsk::Say(says.into()));
        } else {
            let why = "isn’t in the bin any more, so it can’t be restored.";
            self.say_wrong(format!("{title} {why}"), cx);
        }
        // Back in the list, the keys are on it.
        if let Some(now) = now.filter(|_| stands && self.place(workspace).is_some()) {
            let over = tree::way_to(&now.docs, id);
            self.opened.extend(over.iter().map(|d| d.id));
            self.reveal(id);
        }
        self.reload(workspace, cx);
    }

    /// Try again what couldn't be loaded of the bin, if that's what's shown.
    pub(super) fn retry_bin(&mut self, cx: &mut Context<Self>) {
        let failed = |bin: &Bin| bin.old.is_some() || matches!(bin.docs, Remote::Failed(_));
        if self.bin.as_ref().is_some_and(failed) {
            self.load_bin(cx);
        }
        cx.notify();
    }

    /// Where `gone` would stand if it were restored now.
    fn goes_back_to(&self, gone: &DocInBinDto, place: &Place) -> String {
        if gone.place_gone {
            return format!(
                "It can’t go back to where it was: it comes back at the top of {}, for the owner \
                 and admins only",
                place.name
            );
        }
        let Some(over) = gone.doc.parent else {
            return format!("Goes back to the top of {}", place.name);
        };
        let way = tree::way_to(place.docs(), over).into_iter();
        let way: Vec<&str> = way.chain(self.find(over)).map(|d| &d.title[..]).collect();
        match way.is_empty() {
            true => "Goes back to where it was".to_owned(),
            false => format!("Goes back into {}", way.join(" › ")),
        }
    }

    /// Whether its rows have their buttons beside the words in a window `less` wide.
    pub(super) fn bin_is_as_roomy(less: gpui::Pixels) -> bool {
        less >= px(BESIDE_FROM)
    }

    /// The bin under its header.
    pub(super) fn render_bin(
        &self,
        bin: &Bin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> [AnyElement; 2] {
        let header = self
            .header()
            .child(
                back_to("docs-back", "Docs", Some(keys::BACK.here(cx)), &self.theme)
                    .track_focus(&self.back)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.go_back(window, cx);
                    })),
            )
            .child(way_back::inside(&self.theme))
            .child(self.heading("Bin".into()))
            .into_any_element();
        let body = self.render_in_bin(bin, window, cx);
        let label = format!("Deleted docs. {KEYS}");
        [header, self.walked(Role::List, label, body, window, cx)]
    }

    fn render_in_bin(&self, bin: &Bin, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let retry = |cx: &mut Context<Self>| {
            retry_button("bin-retry", &t)
                .debug_selector(|| "bin-retry".to_owned())
                .on_click(cx.listener(|this, _, _, cx| this.retry_bin(cx)))
        };
        // Where nothing could be in it there's nothing to wait for.
        let may_restore = self.may_restore();
        if let Remote::Failed(why) = &bin.docs
            && may_restore
        {
            return load_failed(why.clone(), retry(cx), &t).into_any_element();
        }
        let is_loading = may_restore && matches!(bin.docs, Remote::Loading);
        let place = self.place.as_ref();
        let Some(place) = place.filter(|_| is_loading || !bin.docs().is_empty()) else {
            let (title, hint) = match may_restore {
                true => ("The bin is empty", self.kept_for()),
                false => (
                    "There’s nothing here you can restore",
                    "Those who may change docs find here what they deleted.".to_owned(),
                ),
            };
            // Words alone are silent to a screen reader.
            return div()
                .id("bin-empty")
                .role(Role::Note)
                .aria_label(SharedString::from(format!("{title}. {hint}")))
                .size_full()
                .flex()
                .child(drawn_empty_state(
                    Icon::Delete,
                    title,
                    Some(hint.into()),
                    &t,
                ))
                .into_any_element();
        };
        let trouble = bin.old.as_ref().map(|why| {
            div()
                .px(Theme::space(3))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(Theme::space(3))
                .child(problem(format!("This may be old. {why}"), &t).id("bin-problem"))
                .child(retry(cx))
        });
        let loading = is_loading.then(|| {
            div()
                .px(Theme::space(3))
                .text_color(c.muted)
                .child("Loading…")
        });
        let now = OffsetDateTime::now_utc();
        let rows: Vec<AnyElement> = (bin.docs().iter().enumerate())
            .map(|(nth, gone)| self.render_gone(nth, place, gone, now, window, cx))
            .collect();
        let kept_for = SharedString::from(self.kept_for());
        div()
            .on_children_prepainted(follow(&bin.scroll))
            .id("bin-scroll")
            .size_full()
            .flex()
            .flex_col()
            .p(Theme::space(2))
            .gap(Theme::space(3))
            .child(
                div()
                    .id("bin-kept-for")
                    .role(Role::Note)
                    .aria_label(kept_for.clone())
                    .px(Theme::space(3))
                    .pt(Theme::space(2))
                    .text_size(px(t.size.small))
                    .text_color(c.muted)
                    .child(kept_for),
            )
            .children(trouble)
            .children(loading)
            .child(div().flex().flex_col().children(rows))
            .scrolls_with(&bin.scroll, &t)
            .into_any_element()
    }

    fn kept_for(&self) -> String {
        // Others find only what they deleted themselves.
        let finds_all = |p: &Place| p.may_write() && p.manages() != Some(false);
        let what = match self.place.as_ref().is_some_and(finds_all) {
            true => "What’s deleted",
            false => "What you delete",
        };
        format!("{what} stays here for {DOC_BIN_DAYS} days. Then it’s gone for good.")
    }

    /// A row of the bin, chosen by the keys or not. `says` is all of it for a screen reader.
    /// It's higher than those of [`crate::ui::list`]: what it says is what one decides by.
    fn row(
        &self,
        id: SharedString,
        role: Role,
        says: String,
        chosen: bool,
        window: &Window,
    ) -> Stateful<Div> {
        let (t, c) = (self.theme, self.theme.colors);
        let chosen = chosen && self.rows.is_focused(window);
        div()
            .id(id)
            .role(role)
            .aria_label(SharedString::from(says))
            .when(chosen, |d| {
                d.aria_selected(true)
                    .aria_active_descendant()
                    .bg(c.selected)
            })
            .w_full()
            .px(Theme::space(3))
            .py(Theme::space(2))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(match chosen && window.last_input_was_keyboard() {
                true => c.focus_ring,
                false => gpui::transparent_black(),
            })
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
    }

    /// A row the keys are on stays in sight.
    fn kept_in_sight(&self, row: Stateful<Div>, chosen: bool, window: &Window) -> AnyElement {
        if !chosen || !self.rows.is_focused(window) || !window.last_input_was_keyboard() {
            return row.into_any_element();
        }
        let asks = gpui::canvas(
            |bounds, window, _| window.request_autoscroll(bounds),
            |_, _, _, _| {},
        );
        row.relative()
            .child(asks.absolute().inset_0())
            .into_any_element()
    }

    /// Something that was deleted, the `nth` row from 0, with the button to have it back.
    fn render_gone(
        &self,
        nth: usize,
        place: &Place,
        gone: &DocInBinDto,
        now: OffsetDateTime,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, c) = (self.theme, self.theme.colors);
        let (id, title) = (gone.doc.id, gone.doc.title.clone());
        let bin = self.bin.as_ref();
        let chosen = bin.is_some_and(|bin| bin.at == Some(id));
        let restoring = bin.is_some_and(|bin| bin.restoring == Some(id)) && self.asking.is_some();
        let ms = |at: OffsetDateTime| at.unix_timestamp().saturating_mul(1000);
        let who = who_deleted(gone, &ago(ms(gone.deleted_at), ms(now), &self.tz));
        let to = self.goes_back_to(gone, place);
        let until = format!("Gone for good {}", gone_for_good(gone.deleted_at, now));
        let (kind, glyph) = match is_folder(&gone.doc) {
            true => ("Folder", Icon::Folder),
            false => ("Page", Icon::File),
        };
        let says = format!("{title}. {kind}. {who}. {to}. {until}");
        let narrow = self.wide(window) < px(BESIDE_FROM);
        let last = match narrow {
            true => vec![to, until],
            false => vec![format!("{to} · {until}")],
        };
        // None of it is cut off: a narrow window has no other place that says it.
        let line = |words: String| -> Div {
            div()
                .text_size(px(t.size.small))
                .text_color(c.muted)
                .child(words)
        };
        let (words, label) = match restoring {
            true => ("Restoring…", format!("Restoring {title}")),
            false => ("Restore", format!("Restore {title}")),
        };
        let restore =
            button::secondary_button(SharedString::from(format!("bin-restore-{id}")), words, &t)
                .aria_label(SharedString::from(label))
                .debug_selector({
                    let title = title.clone();
                    move || format!("bin-restore-{title}")
                })
                .flex_none()
                // Enter does it on the row the keys are on.
                .tab_stop(false)
                .when(restoring, |d| d.opacity(0.6).cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.take_from_bin(id, cx)
                }));
        let (below, beside) = match narrow {
            true => (Some(restore.mt(Theme::space(1)).self_start()), None),
            false => (None, Some(restore)),
        };
        let row = self
            .row(
                format!("bin-{id}").into(),
                Role::ListItem,
                says,
                chosen,
                window,
            )
            .debug_selector(move || format!("bin-row-{nth}"))
            .cursor_default()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(bin) = &mut this.bin {
                    bin.at = Some(id);
                }
                cx.notify();
            }))
            .child(icon(glyph, t.layout.icon, c.muted).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .debug_selector(move || format!("bin-name-{nth}"))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(line(who))
                    .children(last.into_iter().map(line))
                    .children(below),
            )
            .children(beside);
        self.kept_in_sight(row, chosen, window)
    }

    /// Out of the bin, back to the list. Whether it was what's shown.
    pub(super) fn leave_bin(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.bin.take().is_none() {
            return false;
        }
        self.turned(cx);
        self.bring_into_sight();
        // Not said over the bin, which says it of itself.
        self.went_wrong = self.place.as_ref().and_then(|place| place.old.clone());
        window.focus(&self.rows, cx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn how_long_its_kept_is_said_in_days_and_at_the_end_in_hours() {
        let now = OffsetDateTime::UNIX_EPOCH + Duration::days(400);
        let after = |days: i64, minutes: i64| {
            let kept = Duration::days(days) + Duration::minutes(minutes);
            gone_for_good(now - kept, now)
        };
        for (days, minutes, says) in [
            (0, 0, "in 30 days"),
            (0, 60 * 11, "in 30 days"),
            (1, 0, "in 29 days"),
            (28, 0, "in 2 days"),
            (28, 1, "in 47 hours"),
            (29, 60 * 22, "in 2 hours"),
            (29, 60 * 23, "in 1 hour"),
            (29, 60 * 23 + 1, "any time now"),
            // Until the server looks again.
            (30, 30, "any time now"),
        ] {
            assert_eq!(after(days, minutes), says, "{days} days, {minutes} minutes");
        }
    }
}
