//! What a web game is made of.

use yapp_game_package::Rules;

/// The page a web game starts with.
pub const START: &str = "index.html";

/// A web game's package. A file of a kind that a page can't use isn't packed, and isn't served.
pub const RULES: Rules = Rules {
    start: START,
    max_bytes: 64 * 1024 * 1024,
    max_files: 2000,
    takes: |name| kind_of(name).is_some(),
};

const TEXT: &str = "text/plain; charset=utf-8";

/// What the file at `path` is, as the page is told, or `None` for one that a page has no use
/// for.
pub fn kind_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next()?;
    // A game's licence goes where the game goes.
    if ["LICENSE", "LICENCE", "COPYING", "NOTICE"].contains(&name) {
        return Some(TEXT);
    }
    let (_, end) = name.rsplit_once('.')?;
    Some(match end.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "xml" => "text/xml; charset=utf-8",
        "txt" | "md" | "csv" | "glsl" | "vert" | "frag" | "obj" | "mtl" => TEXT,
        "wasm" => "application/wasm",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "ogg" | "oga" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "glb" | "bin" | "data" | "pck" => "application/octet-stream",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_told_what_a_file_is_by_the_end_of_its_name() {
        for (path, kind) in [
            ("index.html", Some("text/html; charset=utf-8")),
            ("js/play.JS", Some("text/javascript; charset=utf-8")),
            ("fonts/LICENSE", Some(TEXT)),
            ("LICENSE/tool", None),
            ("tool.exe", None),
            ("Rakefile", None),
            ("", None),
        ] {
            assert_eq!(kind_of(path), kind, "{path}");
            assert_eq!((RULES.takes)(path), kind.is_some());
        }
    }
}
