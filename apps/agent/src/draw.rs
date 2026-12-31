//! A picture that the AI writes as SVG, drawn as a PNG file here. **It comes from the AI, and we're
//! outside its sandbox.** So the drawing opens no file and no address, whatever stands in it: every
//! link in it leads nowhere. It's done by a program of its own, `yapp-agent draw`, which knows
//! nothing of the agent, has no surroundings, and is held to so much memory and time
//! ([`limits`]). It's ended when the picture isn't wanted any more.
//!
//! What it may be made of is a short list, looked at before anything is made of it ([`source`]).
//! Nothing on it takes a lot of memory for a few words.
//!
//! With the picture come the words in it ([`Words`]), as they're written and as they're drawn: a
//! secret has many ways to be written in SVG, and only one to be read. What's drawn goes by the fonts of
//! this computer, so a picture with words that don't show is none.

mod limits;
mod source;
mod words;

use std::io::{Read as _, Write as _};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::fontdb::{Database, FaceInfo, ID, Style, Weight};
use resvg::usvg::{FontResolver, Group, ImageHrefResolver, Node, Options, Tree};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::time::{interval, sleep};
use yapp_bot::types::MAX_AGENT_PICTURE_BYTES;

use crate::checked::HELD_BACK;

pub use source::Source;
use words::Words;

/// The longest side, in pixels.
const MOST_WIDE: f32 = 1600.0;
const MOST_NODES: usize = 20_000;
/// How deep groups that need a layer of their own may lie in each other.
const MOST_LAYERS: usize = 3;
const MOST_DEEP: usize = 100;
/// As long as a call of the AI can be.
const MOST_SVG: u64 = 64 * 1024;
/// Of the words in it, as they're handed over.
const MOST_WORDS: u32 = 8 * 1024 * 1024;
/// How long one may take.
const TOO_LONG: Duration = Duration::from_secs(10);
/// How often it's asked whether it's still wanted.
const LOOKS: Duration = Duration::from_millis(100);

const TOO_MUCH: &str = "There's too much in it. Draw it simpler.";

/// What came of a drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawn {
    png: Vec<u8>,
    words: Words,
}

impl Drawn {
    /// The PNG file, unless the words in it look like a token, or some of them don't show.
    pub fn checked(self, secrets: &[String]) -> Result<Vec<u8>, String> {
        if self.words.look_like_a_token(secrets) {
            return Err(HELD_BACK.to_owned());
        }
        match self.words.unseen() {
            Some(words) => Err(format!(
                "These words don't show in it: {words}. This computer may have no font for them, or \
                 they aren't in a text of their own, or have no size. Write them another way or leave \
                 them out."
            )),
            None => Ok(self.png),
        }
    }
}

/// How a drawing is read: no link in it leads anywhere.
fn options(fonts: Database) -> Options<'static> {
    let usual = FontResolver::default_font_selector();
    Options {
        fontdb: Arc::new(fonts),
        // Without the font that's asked for, or the usual one, a text would be left out. Few Linux
        // computers have the usual one, Times New Roman.
        font_resolver: FontResolver {
            select_font: Box::new(move |font, fonts| {
                usual(font, fonts).or_else(|| any_font(fonts))
            }),
            ..FontResolver::default()
        },
        // By default one opens files.
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Options::default()
    }
}

/// Letters that it lacks are taken from the others.
fn any_font(fonts: &Database) -> Option<ID> {
    let is_plain = |face: &&FaceInfo| face.style == Style::Normal && face.weight == Weight::NORMAL;
    let plain = fonts.faces().find(is_plain);
    plain.or_else(|| fonts.faces().next()).map(|face| face.id)
}

/// The picture of `svg` with the fonts of this computer, or what's wrong with it, in words for the AI.
fn draw(svg: &str) -> Result<Drawn, String> {
    draw_with(system_fonts(), svg)
}

fn system_fonts() -> Database {
    let mut fonts = Database::new();
    fonts.load_system_fonts();
    fonts
}

fn draw_with(fonts: Database, svg: &str) -> Result<Drawn, String> {
    if svg.contains("<!DOCTYPE") {
        return Err("Leave out the DOCTYPE.".to_owned());
    }
    let xml = source::read(svg)?;
    let options = options(fonts);
    let tree = Tree::from_xmltree(&xml, &options);
    let tree = tree.map_err(|e| format!("It can't be read: {e}."))?;
    let size = tree.size().to_int_size();
    if tree.size().width().max(tree.size().height()) > MOST_WIDE {
        return Err(format!("At most {MOST_WIDE} pixels on each side."));
    }
    if !tree.patterns().is_empty() || !tree.filters().is_empty() {
        return Err(TOO_MUCH.to_owned());
    }
    if holds_too_much(tree.root(), 0, 0, &mut 0) {
        return Err(TOO_MUCH.to_owned());
    }
    let pixmap = Pixmap::new(size.width(), size.height());
    let mut pixmap = pixmap.ok_or("It has no size.")?;
    resvg::render(&tree, Transform::identity(), &mut pixmap.as_mut());
    let png = pixmap.encode_png().map_err(|e| e.to_string())?;
    let words = Words::of(&xml, &tree);
    Ok(Drawn { png, words })
}

/// Whether `group`, as it was made out, has more in it than is drawn, or something that the list for
/// the source should have kept out. It's `deep` in others, `layers` of which need a picture of their
/// own.
fn holds_too_much(group: &Group, deep: usize, layers: usize, nodes: &mut usize) -> bool {
    let layers = layers + usize::from(group.should_isolate());
    let is_cut = group.clip_path().is_some() || group.mask().is_some();
    if deep > MOST_DEEP || layers > MOST_LAYERS || is_cut {
        return true;
    }
    group.children().iter().any(|node| {
        *nodes += 1;
        *nodes > MOST_NODES
            || match node {
                Node::Group(inside) => holds_too_much(inside, deep + 1, layers, nodes),
                Node::Image(_) => true,
                Node::Path(_) | Node::Text(_) => false,
            }
    })
}

/// `yapp-agent draw`: the SVG on the input. On the output its words as JSON, with their length before
/// them, and the PNG file. An error is for the AI.
pub fn run() -> Result<(), String> {
    limits::hold(limits::MOST_MEMORY, limits::MOST_COMPUTING)?;
    let mut svg = String::new();
    let mut input = std::io::stdin().lock().take(MOST_SVG);
    input.read_to_string(&mut svg).map_err(|e| e.to_string())?;
    let drawn = draw(&svg)?;
    let words = serde_json::to_vec(&drawn.words).map_err(|e| e.to_string())?;
    let length = u32::try_from(words.len()).ok();
    let length = length.filter(|length| *length <= MOST_WORDS);
    let length = length.ok_or(TOO_MUCH)?.to_be_bytes();
    let mut out = std::io::stdout().lock();
    [&length[..], &words, &drawn.png]
        .iter()
        .try_for_each(|part| out.write_all(part))
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

/// Have `svg` drawn by a program of its own, as long as it's wanted.
pub async fn apart(svg: &Source, is_wanted: impl Fn() -> bool) -> Result<Drawn, String> {
    let called_off = async {
        let mut looks = interval(LOOKS);
        while is_wanted() {
            looks.tick().await;
        }
    };
    tokio::select! {
        came = by_another(svg.as_str()) => came,
        () = sleep(TOO_LONG) => Err("It takes too long to draw. Draw it simpler.".to_owned()),
        () = called_off => Err("It was called off.".to_owned()),
    }
}

async fn by_another(svg: &str) -> Result<Drawn, String> {
    let failed = |e: std::io::Error| format!("yapp-agent can't draw here: {e}.");
    let ours = std::env::current_exe().map_err(failed)?;
    let mut draws = Command::new(ours);
    draws.arg("draw").env_clear().kill_on_drop(true);
    draws
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut draws = draws.spawn().map_err(failed)?;
    let (input, output) = (draws.stdin.take(), draws.stdout.take());
    let (Some(mut input), Some(output)) = (input, output) else {
        return Err("yapp-agent can't draw here.".to_owned());
    };
    let gives = async move {
        // One that ended early says why.
        let _ = input.write_all(svg.as_bytes()).await;
    };
    let most = u64::from(MOST_WORDS) + MAX_AGENT_PICTURE_BYTES + 4;
    let mut all = Vec::new();
    let takes = async { output.take(most).read_to_end(&mut all).await };
    let ((), took) = tokio::join!(gives, takes);
    took.map_err(failed)?;
    let ended = draws.wait_with_output().await.map_err(failed)?;
    match ended.status.code() {
        Some(0) => taken_apart(&all),
        // What's wrong with it, in our own words.
        Some(1) => {
            let why = String::from_utf8_lossy(&ended.stderr);
            let why = why.lines().next().unwrap_or(TOO_MUCH);
            Err(why.trim_start_matches("Error: ").to_owned())
        }
        // Its limits ended it.
        _ => Err(TOO_MUCH.to_owned()),
    }
}

/// What [`run`] put out.
fn taken_apart(all: &[u8]) -> Result<Drawn, String> {
    let broken = || "yapp-agent can't draw here.".to_owned();
    let (length, rest) = all.split_first_chunk().ok_or_else(broken)?;
    let length = usize::try_from(u32::from_be_bytes(*length)).map_err(|_| broken())?;
    let (words, png) = rest.split_at_checked(length).ok_or_else(broken)?;
    if png.len() as u64 > MAX_AGENT_PICTURE_BYTES {
        return Err("The picture gets too big. Draw it smaller.".to_owned());
    }
    Ok(Drawn {
        words: serde_json::from_slice(words).map_err(|_| broken())?,
        png: png.to_vec(),
    })
}

#[cfg(test)]
mod tests;
