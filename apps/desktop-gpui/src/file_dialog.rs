//! Asking for files with the system's own dialog, and where to save one. Everything in the
//! app that needs a file asks here (clippy holds it to that), so a dev build can be walked
//! without the system's panel (`dev_files.rs`).

use std::future::Future;
use std::path::{Path, PathBuf};

use gpui::{App, PathPromptOptions};

/// One file, or none if the dialog was closed. `prompt` is on its button.
pub(crate) fn one(prompt: &'static str, cx: &App) -> impl Future<Output = Option<PathBuf>> + use<> {
    let picked = ask(prompt, Asks::File, cx);
    async move { picked.await.into_iter().next() }
}

/// A folder, or none if the dialog was closed.
pub(crate) fn folder(
    prompt: &'static str,
    cx: &App,
) -> impl Future<Output = Option<PathBuf>> + use<> {
    let picked = ask(prompt, Asks::Folder, cx);
    async move { picked.await.into_iter().next() }
}

/// As many files as you like.
pub(crate) fn several(
    prompt: &'static str,
    cx: &App,
) -> impl Future<Output = Vec<PathBuf>> + use<> {
    ask(prompt, Asks::Files, cx)
}

/// Where to save something, beginning in `dir` with `name`.
#[expect(clippy::disallowed_methods, reason = "the one place that may")]
pub(crate) fn save_as(
    dir: &Path,
    name: &str,
    cx: &App,
) -> impl Future<Output = Option<PathBuf>> + use<> {
    let place = made_up_place(name).ok_or_else(|| cx.prompt_for_new_path(dir, Some(name)));
    async move {
        match place {
            Ok(made_up) => Some(made_up),
            Err(asked) => asked.await.ok()?.ok()?,
        }
    }
}

/// What's to be picked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asks {
    File,
    Files,
    Folder,
}

#[expect(clippy::disallowed_methods, reason = "the one place that may")]
fn ask(prompt: &'static str, what: Asks, cx: &App) -> impl Future<Output = Vec<PathBuf>> + use<> {
    let multiple = what == Asks::Files;
    let picked = made_up(multiple).ok_or_else(|| {
        cx.prompt_for_paths(PathPromptOptions {
            files: what != Asks::Folder,
            directories: what == Asks::Folder,
            multiple,
            prompt: Some(prompt.into()),
        })
    });
    async move {
        match picked {
            Ok(made_up) => made_up,
            Err(asked) => match asked.await {
                Ok(Ok(Some(paths))) => paths,
                _ => Vec::new(),
            },
        }
    }
}

/// What a dev build was told to answer instead of asking.
#[cfg(debug_assertions)]
fn made_up(multiple: bool) -> Option<Vec<PathBuf>> {
    crate::dev_files::picked(multiple)
}

#[cfg(not(debug_assertions))]
fn made_up(_: bool) -> Option<Vec<PathBuf>> {
    None
}

#[cfg(debug_assertions)]
fn made_up_place(name: &str) -> Option<PathBuf> {
    crate::dev_files::saved_as(name)
}

#[cfg(not(debug_assertions))]
fn made_up_place(_: &str) -> Option<PathBuf> {
    None
}
