//! Putting pictures into a doc: from a file, or pasted. Each is sent at once, and stands in the
//! text on a line of its own, with the caret where it's written what it shows.

use std::path::Path;
use std::time::Duration;

use gpui::{Context, Entity, Task};
use yapp_client_core::ClientHandle;
use yapp_domain::DocId;
use yapp_protocol::docs::picture_address;

use super::markdown;
use super::text_editor::TextEditor;
use crate::attachments::PendingFile;
use crate::job::Jobs;
use crate::remote::Remote;
use crate::text_input::PastedFile;
use crate::text_model::normalize_pasted;

/// How long until it's tried again to put a picture in a text whose next letters are still
/// being composed.
const COMPOSING: Duration = Duration::from_millis(200);

/// A picture that was sent: what it's said to show, and its address.
type Sent = (String, String);

/// Where pictures are added.
pub(super) struct AddsTo {
    pub rt: Jobs,
    pub client: ClientHandle,
    pub doc: DocId,
    pub text: Entity<TextEditor>,
}

/// A view with a text that pictures can be put in.
pub(super) trait TakesPictures: Sized + 'static {
    /// Where one goes now, or why none does.
    fn adds_to(&self) -> Result<AddsTo, &'static str>;

    /// Its text, whatever may be added.
    fn words(&self) -> Option<Entity<TextEditor>>;

    /// One is on its way, or not any more.
    fn adding(&mut self) -> &mut Option<Task<()>>;

    /// Say what went wrong, or that nothing does.
    fn went(&mut self, wrong: Option<String>, cx: &mut Context<Self>);

    /// Whether pictures can be added now; says why not.
    fn may_add(&mut self, cx: &mut Context<Self>) -> Option<AddsTo> {
        let to = match self.adding().is_some() {
            true => Err("A picture is still being added. Try again when it’s there."),
            false => self.adds_to(),
        };
        match to {
            Ok(to) => Some(to),
            Err(why) => {
                self.went(Some(why.to_owned()), cx);
                None
            }
        }
    }

    /// Ask for files and add them.
    fn pick_pictures(&mut self, cx: &mut Context<Self>) {
        if self.may_add(cx).is_none() {
            return;
        }
        if let Some(text) = self.words() {
            text.update(cx, |text, cx| text.go_under_the_line(cx));
        }
        self.hold_place(cx);
        let picked = crate::file_dialog::several("Add", cx);
        cx.spawn(async move |this, cx| {
            let files: Vec<_> = (picked.await.into_iter()).map(PastedFile::Path).collect();
            let _ = this.update(cx, |this, cx| match (files.is_empty(), this.words()) {
                (false, _) => this.add_pictures(files, cx),
                (true, Some(text)) => text.update(cx, |text, _| text.let_go_of_place()),
                (true, None) => {}
            });
        })
        .detach();
    }

    /// Files or a picture were pasted. Some programs copy words together with a picture of
    /// them, a spreadsheet for one: then the words are what's meant.
    fn pasted(&mut self, files: Vec<PastedFile>, cx: &mut Context<Self>) {
        let is_image = |file: &PastedFile| matches!(file, PastedFile::Image(_));
        let words = (files.iter().all(is_image))
            .then(|| cx.read_from_clipboard()?.text())
            .flatten()
            .filter(|words| !words.trim().is_empty());
        match (words, self.words()) {
            (Some(words), Some(text)) => {
                let words = normalize_pasted(&words, true);
                text.update(cx, |input, cx| input.insert(&words, cx));
            }
            _ => {
                if self.may_add(cx).is_some() {
                    self.hold_place(cx);
                    self.add_pictures(files, cx);
                }
            }
        }
    }

    /// They go where the caret is now, wherever it is once they're there.
    fn hold_place(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.words() {
            text.update(cx, |text, _| text.hold_place());
        }
    }

    /// Send `files`, one after the other, and name them in the text once they're there. If one
    /// can't be sent, those before it are named all the same.
    fn add_pictures(&mut self, files: Vec<PastedFile>, cx: &mut Context<Self>) {
        let Some(AddsTo {
            rt,
            client,
            doc,
            text,
        }) = self.may_add(cx)
        else {
            return;
        };
        self.went(None, cx);
        // It stays until that's done, also where the page was left meanwhile.
        let stays = cx.entity();
        *self.adding() = Some(cx.spawn(async move |_, cx| {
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
            // Its place moved along with what you and others wrote meanwhile.
            while !text.update(cx, |text, cx| name_in_text(text, &all, cx)) {
                cx.background_executor().timer(COMPOSING).await;
            }
            stays.update(cx, |this, cx| {
                *this.adding() = None;
                if wrong.is_some() {
                    this.went(wrong, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// Put `pictures` in the place that was held for them. Says whether that's done: not while a
/// letter is being composed.
fn name_in_text(input: &mut TextEditor, pictures: &[Sent], cx: &mut Context<TextEditor>) -> bool {
    if input.is_composing() {
        return false;
    }
    let selected = input.selection();
    let at = input.held_place().unwrap_or(selected.end);
    // Nobody went on writing or elsewhere: what it shows is written next.
    let waits_there = selected == (at..at);
    if let Some((at, open, close)) = lines_for(&input.text(), at, pictures) {
        input.put_in(at, [&open, &close], waits_there, cx);
    }
    input.let_go_of_place();
    true
}

/// What to put where in `text`, for `pictures` to stand on lines of their own `at` a place: what
/// goes before the caret, and what after it. That's in the last one's brackets.
fn lines_for(text: &str, at: usize, pictures: &[Sent]) -> Option<(usize, String, String)> {
    let ((shows, address), earlier) = pictures.split_last()?;
    let line_start = text.get(..at)?.rfind('\n').map_or(0, |i| i + 1);
    let rest = text.get(at..)?;
    let line_end = rest.find('\n').map_or(text.len(), |i| at + i);
    // It's still in the brackets of the one before: this one comes after it.
    let at = match markdown::is_picture(text.get(line_start..line_end)?) {
        true => line_end,
        false => at,
    };
    let (before, after) = text.split_at_checked(at)?;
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
        let (at, open, close) = lines_for(&text, at, &sent).unwrap();
        let (before, after) = text.split_at(at);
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
