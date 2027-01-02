//! What's wrong with a game, a sentence for each, with what to change. Its maker may never have
//! written code, and gives these to their AI.

use std::path::Path;

use serde::Deserialize;
use yapp_web_game::link::talk::{
    BYTES_A_SECOND, Counts, LONGEST_NOW, LONGEST_SAY, MESSAGES_A_SECOND,
};
use yapp_web_game::package::Error;
use yapp_web_game::page::{START, kind_of};

/// What the page tells us itself (`door.js`).
#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wrong {
    /// The browser kept the page from something, as YAPP would.
    Blocked { what: String, from: String },
    /// Its own code failed.
    Failed {
        message: String,
        file: String,
        at: u32,
    },
}

#[derive(Deserialize)]
struct Says {
    wrong: Wrong,
}

impl Wrong {
    /// `None`: that's no such word, but one of `yapp`'s.
    pub fn read(text: &str) -> Option<Wrong> {
        let may_be = text.starts_with("{\"wrong\":");
        may_be
            .then(|| serde_json::from_str::<Says>(text).ok())?
            .map(|says| says.wrong)
    }

    /// The sentence. `port` is ours: a file's address is said without it.
    pub fn words(&self, port: u16) -> String {
        match self {
            Wrong::Blocked { what, from } => blocked(what, from),
            Wrong::Failed { message, file, at } => {
                let ours = format!("http://127.0.0.1:{port}/");
                let file = file.strip_prefix(&ours).unwrap_or(file);
                let file = file.split('?').next().unwrap_or(file);
                match file {
                    "" => format!("The page failed: {message}"),
                    _ => format!("The page failed: {message} ({file}, line {at})"),
                }
            }
        }
    }
}

fn blocked(what: &str, from: &str) -> String {
    let thing = match what.trim_end_matches("-elem").trim_end_matches("-attr") {
        "font-src" => "a font",
        "img-src" => "a picture",
        "media-src" => "a sound or a video",
        "style-src" => "a stylesheet",
        "script-src" | "worker-src" => "a script",
        "frame-src" | "object-src" => {
            return "It shows another page inside its own. A game is one page: put what's needed \
                    into it."
                .to_owned();
        }
        "form-action" => {
            return "It sends a form. A game can't send anything anywhere but with `yapp.say`: take \
                    the form's `action` away, and read its fields in the page."
                .to_owned();
        }
        "base-uri" => {
            return "It has a <base> element, which a game can't: take it out.".to_owned();
        }
        _ => {
            return format!(
                "It wants something from {from}. Games have no internet: put what's needed in the \
                 folder, and talk to the others with `yapp.say`."
            );
        }
    };
    format!(
        "It loads {thing} from {from}. Games have no internet: put the file in the folder, and load \
         it from there."
    )
}

/// Why what a page just said went no further, by how the counts changed.
pub fn refused(before: Counts, now: Counts) -> &'static str {
    const _: () = assert!(LONGEST_SAY == 16 * 1024 && LONGEST_NOW == 1024);
    const _: () = assert!(MESSAGES_A_SECOND == 30 && BYTES_A_SECOND == 32 * 1024);
    if now.too_long > before.too_long {
        "It said something too long, and nobody heard it: `yapp.say` takes 16 KB at most, and \
         `yapp.now` 1 KB. Say only what changed."
    } else if now.too_many > before.too_many {
        "It says too much, and some of that nobody heard: 30 messages and 32 KB a second at most, \
         `yapp.say` and `yapp.now` together. Say where somebody stands 10 to 15 times a second."
    } else {
        "It said something that YAPP can't pass on, and nobody heard it. A message is anything \
         JSON can hold, so not `undefined` or a function, and it goes to \"all\", \"program\", \
         \"lead\" or a seat's number."
    }
}

/// Why what's in `folder` is no game.
pub fn not_a_game(why: &Error, folder: &Path) -> String {
    match why {
        Error::NoStart(_) => format!(
            "There's no {START} in {}, which is the page a game starts with.",
            folder.display()
        ),
        Error::Io(e) => format!("Can't read {}: {e}", folder.display()),
        other => {
            let said = other.to_string();
            let mut letters = said.chars();
            let first = letters.next().map(|first| first.to_uppercase().to_string());
            format!("{}{}.", first.unwrap_or_default(), letters.as_str())
        }
    }
}

/// The page asked for `name`, which isn't in the game. Mostly it's nearly there.
pub fn no_file(name: &str, folder: &Path) -> String {
    let asks = format!("It asks for {name:?}");
    if let Some(other) = with_other_letters(name, folder) {
        return format!(
            "{asks}, and the file is called {other:?}. Large and small letters count: write both \
             the same way."
        );
    }
    let plain = !name
        .split('/')
        .any(|part| part.is_empty() || part.starts_with('.'));
    if plain && folder.join(name).is_file() && kind_of(name).is_none() {
        return format!(
            "{asks}, which is a kind of file that a game can't use. Save it as another kind, such \
             as .json, .png, .ogg or .bin."
        );
    }
    format!("{asks}, which isn't in the folder.")
}

/// A file in the same place whose name is the same but for that.
fn with_other_letters(name: &str, folder: &Path) -> Option<String> {
    let (above, last) = name.rsplit_once('/').unwrap_or(("", name));
    if above.split('/').any(|part| part.starts_with('.')) {
        return None;
    }
    let files = std::fs::read_dir(folder.join(above)).ok()?;
    let mut names = files.filter_map(|file| file.ok()?.file_name().into_string().ok());
    let other = names.find(|other| other != last && other.eq_ignore_ascii_case(last))?;
    Some(match above {
        "" => other,
        _ => format!("{above}/{other}"),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_the_browser_kept_from_the_page_is_said_with_what_to_do() {
        let text = r#"{"wrong":{"blocked":{"what":"font-src","from":"https://fonts.example/a"}}}"#;
        let wrong = Wrong::read(text).unwrap();
        assert_eq!(
            wrong.words(7000),
            "It loads a font from https://fonts.example/a. Games have no internet: put the file in \
             the folder, and load it from there."
        );
        let said = |what: &str| blocked(what, "https://a.example/");
        assert!(said("script-src-elem").starts_with("It loads a script from"));
        assert!(said("connect-src").starts_with("It wants something from https://a.example/."));
        assert!(said("frame-src").starts_with("It shows another page"));
        assert_eq!(Wrong::read(r#"{"say":{"to":"all","m":1}}"#), None);
    }

    #[test]
    fn a_failure_says_where_in_the_folder_it_is() {
        let text = r#"{"wrong":{"failed":{"message":"x is not defined","file":"http://127.0.0.1:7000/js/play.js?2","at":12}}}"#;
        let words = Wrong::read(text).unwrap().words(7000);
        assert_eq!(
            words,
            "The page failed: x is not defined (js/play.js, line 12)"
        );
    }

    #[test]
    fn a_file_that_isnt_there_is_often_nearly_there() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("art")).unwrap();
        for name in ["art/Cat.PNG", "world.sqlite"] {
            std::fs::write(folder.path().join(name), "").unwrap();
        }
        let said = |name| no_file(name, folder.path());
        assert!(said("art/cat.png").contains("the file is called \"art/Cat.PNG\""));
        assert!(said("world.sqlite").contains("a kind of file that a game can't use"));
        assert_eq!(
            said("dog.png"),
            "It asks for \"dog.png\", which isn't in the folder."
        );
        // Nothing outside the folder is looked for.
        assert!(said("../dog.png").ends_with("isn't in the folder."));
    }
}
