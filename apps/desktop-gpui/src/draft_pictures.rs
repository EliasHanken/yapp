//! Which of the files in a draft show a small picture of themselves on their card: the
//! pictures that can be shown. Any other is a plain file there, and goes as one.

use std::collections::HashSet;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use gpui::Context;
use yapp_client_core::composer::Attachment;
use yapp_picture_size::{MAX_PIXELS, shown};

use crate::shell::Shell;

/// The files looked at that can be shown.
#[derive(Debug, Default)]
pub(crate) struct DraftPictures(HashSet<PathBuf>);

impl DraftPictures {
    /// What `file`'s card shows a small picture of, once it's known that it can.
    pub(crate) fn of(&self, file: &Attachment) -> Option<PathBuf> {
        (file.image && self.0.contains(&file.path)).then(|| file.path.clone())
    }
}

impl Shell {
    /// Look at the picture at `path`, added to a draft, off the UI thread. Its card shows
    /// it when it's found that it can be.
    pub(crate) fn look_at_draft_picture(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let file = path.clone();
        let looking = self.rt.spawn(async move {
            let looking = tokio::task::spawn_blocking(move || can_be_shown(&file));
            looking.await.unwrap_or(false)
        });
        cx.spawn(async move |this, cx| {
            let can_be_shown = looking.await.unwrap_or(false);
            let _ = this.update(cx, |s, cx| {
                let DraftPictures(known) = &mut s.draft_pictures;
                match can_be_shown {
                    true => known.insert(path),
                    false => known.remove(&path),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

fn can_be_shown(path: &Path) -> bool {
    std::fs::File::open(path).is_ok_and(|file| shown(BufReader::new(file), MAX_PIXELS).is_ok())
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use yapp_domain::Role;
    use yapp_picture_notes::Kind;
    use yapp_picture_notes::samples::{cut_off, plain};

    use super::*;
    use crate::composer::ComposeTarget;
    use crate::shell_fixture::{open, workspace};

    #[gpui::test]
    fn a_damaged_picture_in_a_draft_is_a_plain_file(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().expect("a folder");
        let paths: Vec<PathBuf> = [
            ("damaged.gif", cut_off(Kind::Gif)),
            ("damaged.webp", cut_off(Kind::WebP)),
            ("page.png", b"<svg/>".to_vec()),
            ("good.gif", plain(Kind::Gif).to_vec()),
            ("good.webp", plain(Kind::WebP).to_vec()),
        ]
        .into_iter()
        .map(|(name, bytes)| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).expect("written");
            path
        })
        .collect();
        let home = workspace("Home", Role::Member, &["general"]);
        let mut o = open(cx, vec![home], Vec::new());
        let pictures = |s: &Shell| -> Vec<PathBuf> {
            let files = s.composer.model().attachments().iter();
            files.filter_map(|f| s.draft_pictures.of(f)).collect()
        };
        o.shell(|s, _, cx| {
            s.add_files(ComposeTarget::Channel, paths.clone(), cx);
            assert!(pictures(s).is_empty(), "none before it's looked at");
        });
        assert!(o.until(|s| pictures(s).len() == 2));
        o.run_jobs();
        o.shell(|s, _, _| {
            assert_eq!(pictures(s), paths[3..]);
            assert_eq!(s.composer.model().attachments().len(), 5, "all can go");
        });
    }
}
