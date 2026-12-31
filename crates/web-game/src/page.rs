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

const BYTES: &str = "application/octet-stream";

/// The name of what is packed in the file at `path`, if that's a gzip file by its name.
///
/// Unity's page asks for `game.wasm.gz` and expects it unpacked, as a web server would have it.
/// So the file keeps that name in a package, and whoever packs the game unpacks what's in it.
pub fn without_gz(path: &str) -> Option<&str> {
    let (rest, end) = path.rsplit_once('.')?;
    end.eq_ignore_ascii_case("gz").then_some(rest)
}

/// What the file at `path` is, as the page is told, or `None` for one that a page has no use
/// for. One ending in `.gz` is what it's without that ([`without_gz`]).
pub fn kind_of(path: &str) -> Option<&'static str> {
    if let Some(rest) = without_gz(path) {
        return plain_kind_of(rest);
    }
    // Unity's "Decompression Fallback": packed, and its own loader unpacks it in the page.
    let unity = |end: &str| end.eq_ignore_ascii_case("unityweb");
    match path.rsplit_once('.') {
        Some((_, end)) if unity(end) => Some(BYTES),
        _ => plain_kind_of(path),
    }
}

fn plain_kind_of(path: &str) -> Option<&'static str> {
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
        "glb" | "bin" | "data" | "pck" => BYTES,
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
            // Unity's default, unpacked as the game is added: it's told what's inside.
            ("Build/a.wasm.gz", Some("application/wasm")),
            (
                "Build/a.framework.js.GZ",
                Some("text/javascript; charset=utf-8"),
            ),
            ("Build/a.data.gz", Some(BYTES)),
            ("Build/a.framework.js.unityweb", Some(BYTES)),
            // Nothing is packed twice, and `.br` nobody unpacks.
            ("a.js.gz.gz", None),
            ("a.js.unityweb.gz", None),
            ("a.wasm.br", None),
            ("tool.exe.gz", None),
            ("a/.gz", None),
            (".gz", None),
            ("gz", None),
        ] {
            assert_eq!(kind_of(path), kind, "{path}");
            assert_eq!((RULES.takes)(path), kind.is_some());
        }
    }
}
