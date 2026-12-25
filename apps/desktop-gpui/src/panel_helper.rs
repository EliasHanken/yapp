//! The helper that keeps people's panels going (docs/plans/2026-12-23-app-panels.md, section 7).
//! It comes beside the app; the line that people paste names a copy of it in the app's data
//! folder, which stays where it is.

use std::path::PathBuf;

use gpui::{App, Global};
use yapp_helper_program::copy::{self, NoHelper};

/// Where the copy comes from and goes. Where it isn't set, as in a test that doesn't ask for
/// it, there's no helper.
#[derive(Debug, Clone)]
pub(crate) struct PanelHelper {
    /// This program: the helper is looked for beside it and nowhere else.
    pub app: PathBuf,
    pub data_dir: PathBuf,
}

impl Global for PanelHelper {}

/// Offer it from now on, and bring a copy from an older app up to date.
pub(crate) fn install(data_dir: PathBuf, cx: &mut App) {
    let app = match std::env::current_exe() {
        Ok(app) => app,
        Err(e) => return log::warn!("there's no helper for panels: {e}"),
    };
    let helper = PanelHelper::of(app, data_dir);
    let copied = helper.clone();
    cx.background_executor()
        .spawn(async move {
            if let Err(e) = copy::refresh(&copied.app, &copied.data_dir) {
                log::warn!("the helper for panels isn't up to date: {e}");
            }
        })
        .detach();
    cx.set_global(helper);
}

impl PanelHelper {
    /// `data_dir` in full: people paste the line in a folder of their own.
    fn of(app: PathBuf, data_dir: PathBuf) -> PanelHelper {
        let data_dir = std::path::absolute(&data_dir).unwrap_or(data_dir);
        PanelHelper { app, data_dir }
    }

    /// The copy, there and up to date. It reads and may write some megabytes.
    pub(crate) fn ready(&self) -> Result<PathBuf, NoHelper> {
        copy::ready(&self.app, &self.data_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_folder_named_from_here_is_named_in_full() {
        let helper = PanelHelper::of("YAPP".into(), "target/data".into());
        let here = std::env::current_dir().unwrap();
        assert_eq!(helper.data_dir, here.join("target/data"));
    }
}
