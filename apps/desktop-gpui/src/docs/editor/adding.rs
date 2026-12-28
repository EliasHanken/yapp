//! Putting pictures into a doc: from a file, or pasted. Each is sent at once, and stands in the
//! text on a line of its own, with the caret where it's written what it shows.

use std::ops::Range;
use std::path::Path;
use std::time::Duration;

use gpui::Context;
use yapp_protocol::docs::picture_address;

use super::super::markdown;
use super::{DocEditor, Subject};
use crate::attachments::PendingFile;
use crate::remote::Remote;
use crate::text_input::PastedFile;
use crate::text_model::normalize_pasted;

/// How long until it's tried again to put a picture in a text whose next letters are still
/// being composed.
const COMPOSING: Duration = Duration::from_millis(200);

/// A picture that was sent: what it's said to show, and its address.
type Sent = (String, String);

impl DocEditor {
    /// Ask for files and add them.
    pub(super) fn pick_pictures(&mut self, cx: &mut Context<Self>) {
        if !self.may_add(cx) {
            return;
        }
        let picked = crate::file_dialog::several("Add", cx);
        cx.spawn(async move |this, cx| {
            let files: Vec<_> = (picked.await.into_iter()).map(PastedFile::Path).collect();
            if !files.is_empty() {
                let _ = this.update(cx, |this, cx| this.add_pictures(files, cx));
            }
        })
        .detach();
    }

    /// Files or a picture were pasted. Some programs copy words together with a picture of
    /// them, a spreadsheet for one: then the words are what's meant.
    pub(super) fn pasted(&mut self, files: Vec<PastedFile>, cx: &mut Context<Self>) {
        let is_image = |file: &PastedFile| matches!(file, PastedFile::Image(_));
        let words = (files.iter().all(is_image))
            .then(|| cx.read_from_clipboard()?.text())
            .flatten()
            .filter(|words| !words.trim().is_empty());
        match words {
            Some(words) => {
                let words = normalize_pasted(&words, true);
                self.text.update(cx, |input, cx| input.insert(&words, cx));
            }
            None => self.add_pictures(files, cx),
        }
    }

    /// Whether pictures can be added now; says why not.
    fn may_add(&mut self, cx: &mut Context<Self>) -> bool {
        let why = match &self.subject {
            _ if !self.client.server_has_doc_pictures() => {
                "This server can’t keep pictures in docs yet."
            }
            Subject::New(..) => "Save it once first. Then it can have pictures.",
            Subject::Change(_) if self.adding.is_some() => {
                "A picture is still being added. Try again when it’s there."
            }
            Subject::Change(_) => return true,
        };
        self.went_wrong = Some(why.into());
        cx.notify();
        false
    }

    /// Send `files`, one after the other, and name them in the text once they're there. If one
    /// can't be sent, those before it are named all the same.
    fn add_pictures(&mut self, files: Vec<PastedFile>, cx: &mut Context<Self>) {
        if !self.may_add(cx) {
            return;
        }
        let Subject::Change(doc) = &self.subject else {
            return;
        };
        let (rt, client, doc) = (self.rt.clone(), self.client.clone(), doc.summary.id);
        self.went_wrong = None;
        self.adding = Some(cx.spawn(async move |this, cx| {
            let mut all: Vec<Sent> = Vec::new();
            let mut wrong = None;
            for file in files {
                let client = client.clone();
                let at = jiff::Zoned::now().datetime();
                let sending = rt.spawn(async move {
                    let shows = match &file {
                        PastedFile::Path(path) => what_it_shows(path),
                        // It has no name that says anything.
                        PastedFile::Image(_) => String::new(),
                    };
                    let file = PendingFile::of_pasted(file, &at)?;
                    let sent = client.add_doc_picture(doc, &file.path).await?;
                    Ok((shows, picture_address(sent.id)))
                });
                match Remote::from_result(sending.await) {
                    Remote::Loaded(sent) => all.push(sent),
                    Remote::Failed(why) => {
                        wrong = Some(why);
                        break;
                    }
                    Remote::Loading => {}
                }
            }
            while let Ok(false) = this.update(cx, |this, cx| this.name_in_text(&all, cx)) {
                cx.background_executor().timer(COMPOSING).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.adding = None;
                if wrong.is_some() {
                    this.went_wrong = wrong;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Put `pictures` where the caret is. Says whether that's done: not while a letter is being
    /// composed there.
    fn name_in_text(&mut self, pictures: &[Sent], cx: &mut Context<Self>) -> bool {
        self.text.update(cx, |input, cx| {
            let Some((at, open, close)) = lines_for(&input.text(), input.selection(), pictures)
            else {
                return true;
            };
            let before = input.text().len();
            input.replace(at.clone(), &open, cx);
            if input.text().len() != before - at.len() + open.len() {
                return false;
            }
            input.insert_pair("", &close, cx);
            true
        })
    }
}

/// What to put where in `text`, for `pictures` to stand on lines of their own instead of
/// what's selected `at`: what goes before the caret, and what after it. That's in the last
/// one's brackets.
fn lines_for(
    text: &str,
    at: Range<usize>,
    pictures: &[Sent],
) -> Option<(Range<usize>, String, String)> {
    let ((shows, address), earlier) = pictures.split_last()?;
    let line_start = text.get(..at.start)?.rfind('\n').map_or(0, |i| i + 1);
    let rest = text.get(at.end..)?;
    let line_end = rest.find('\n').map_or(text.len(), |i| at.end + i);
    // The caret is still in the brackets of the one before: this one comes after it.
    let at = match at.is_empty() && markdown::is_picture(text.get(line_start..line_end)?) {
        true => line_end..line_end,
        false => at,
    };
    let (before, after) = (text.get(..at.start)?, text.get(at.end..)?);
    let mut open = String::new();
    if !(before.is_empty() || before.ends_with('\n')) {
        open.push('\n');
    }
    for (shows, address) in earlier {
        open.push_str(&format!("![{shows}]({address})\n"));
    }
    open.push_str(&format!("![{shows}"));
    let end = if after.starts_with('\n') { "" } else { "\n" };
    Some((at, open, format!("]({address}){end}")))
}

/// What a picture is said to show until someone writes it: its file's name, less what would end
/// the brackets around it.
fn what_it_shows(path: &Path) -> String {
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let kept = |c: char| !c.is_control() && !"[]()`*_\\".contains(c);
    let words = name.split(|c| !kept(c)).flat_map(str::split_whitespace);
    words.collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_shows_what_its_file_is_called_without_what_ends_the_brackets() {
        assert_eq!(what_it_shows(Path::new("a/Boss [2](x).png")), "Boss 2 x");
        assert_eq!(what_it_shows(Path::new("a/the_way_in.jpg")), "the way in");
        assert_eq!(what_it_shows(Path::new("a/[].png")), "");
        assert_eq!(what_it_shows(Path::new("")), "");
    }

    /// `text` with `pictures` put in at the `|`, and the caret where it is then.
    fn put(text: &str, pictures: &[&str]) -> String {
        let at = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let sent = |shows: &&str| (shows.to_string(), address());
        let sent: Vec<Sent> = pictures.iter().map(sent).collect();
        let (at, open, close) = lines_for(&text, at..at, &sent).unwrap();
        let (before, after) = (&text[..at.start], &text[at.end..]);
        format!("{before}{open}|{close}{after}").replace(&address(), "P")
    }

    fn address() -> String {
        picture_address(yapp_domain::DocPictureId::from_uuid(uuid::Uuid::from_u128(
            7,
        )))
    }

    #[test]
    fn pictures_stand_on_lines_of_their_own() {
        assert_eq!(put("|", &["a"]), "![a|](P)\n");
        assert_eq!(put("one|", &["a"]), "one\n![a|](P)\n");
        assert_eq!(put("one| two", &["a"]), "one\n![a|](P)\n two");
        assert_eq!(put("one\n|\ntwo", &["a", ""]), "one\n![a](P)\n![|](P)\ntwo");
    }

    #[test]
    fn the_next_one_isnt_put_in_the_brackets_of_the_one_before() {
        let own = |text: &str| text.replace('P', &address());
        assert_eq!(put(&own("![a|](P)\n"), &["b"]), "![a](P)\n![b|](P)\n");
        assert_eq!(put(&own("![|](P)"), &["b"]), "![](P)\n![b|](P)\n");
    }
}
