//! A setting of the workspace that's saved when it's pressed: what the server holds, the
//! choice on its way there, shown meanwhile, and why it didn't get there.

use std::future::Future;

use gpui::{
    Context, Div, ParentElement as _, Stateful, Styled as _, Task, div,
    prelude::FluentBuilder as _, px,
};
use yapp_client_core::ClientError;

use super::card;
use crate::remote::Remote;
use crate::theme::Theme;
use crate::ui::problem::problem;

pub(super) struct SavedOnPress<T> {
    /// What the server holds.
    kept: Remote<T>,
    /// The choice being saved.
    saving: Option<T>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl<T: Copy + PartialEq + Send + 'static> SavedOnPress<T> {
    /// Ask what the server holds. `setting` is where the view keeps it.
    pub(super) fn read<V: 'static>(
        rt: &tokio::runtime::Handle,
        ask: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        setting: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) -> Self {
        let job = rt.spawn(ask);
        let task = cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                setting(view).kept = Remote::from_result(result);
                cx.notify();
            });
        });
        SavedOnPress {
            kept: Remote::Loading,
            saving: None,
            error: None,
            _task: Some(task),
        }
    }

    /// What the server holds, once it's known.
    pub(super) fn kept(&self) -> Option<T> {
        self.kept.loaded().copied()
    }

    /// Save `new` by `ask`, which says what the server then holds. One at a time, as the
    /// next is made from that, and only what's not so already.
    pub(super) fn save<V: 'static>(
        &mut self,
        new: T,
        rt: &tokio::runtime::Handle,
        ask: impl Future<Output = Result<T, ClientError>> + Send + 'static,
        setting: fn(&mut V) -> &mut Self,
        cx: &mut Context<V>,
    ) {
        if self.saving.is_some() || self.kept().is_none_or(|kept| kept == new) {
            return;
        }
        self.saving = Some(new);
        self.error = None;
        let job = rt.spawn(ask);
        self._task = Some(cx.spawn(async move |view, cx| {
            let result = job.await;
            let _ = view.update(cx, |view, cx| {
                let setting = setting(view);
                setting.saving = None;
                match Remote::from_result(result) {
                    Remote::Failed(e) => setting.error = Some(e),
                    kept => setting.kept = kept,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Its part of the page: what's chosen now as `choices`, with `note` under it.
    pub(super) fn render(
        &self,
        title: &'static str,
        note: &'static str,
        t: &Theme,
        choices: impl FnOnce(T) -> Div,
    ) -> Stateful<Div> {
        let c = t.colors;
        let body = match &self.kept {
            Remote::Loading => div().text_color(c.muted).child("Loading…"),
            Remote::Failed(e) => div().child(problem(e.clone(), t)),
            Remote::Loaded(kept) => choices(self.saving.unwrap_or(*kept)),
        };
        card(title, t)
            .child(body)
            .child(
                div()
                    .text_size(px(t.size.caption))
                    .text_color(c.muted)
                    .child(note),
            )
            .when_some(self.error.clone(), |d, e| d.child(problem(e, t)))
    }
}
