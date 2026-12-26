//! The page's files, from the package, and where the page may go: nowhere else.

use std::borrow::Cow;

use http::{Response, Uri};
use yapp_web_game::package::Package;
use yapp_web_game::page as made_of;

/// The page's address is `game://play/…`. On Windows it's `http://game.play/…`, which never leaves
/// the web view. Each system has the one, and there the other is as foreign as any.
pub const SCHEME: &str = if cfg!(windows) { "http" } else { "game" };
const HOST: &str = if cfg!(windows) { "game.play" } else { "play" };
pub const START: &str = match cfg!(windows) {
    true => "http://game.play/index.html",
    false => "game://play/index.html",
};

/// The content policy: the page may use its own files, and nothing else. `game:` is the Mac's.
const POLICY: &str = "default-src 'none'; \
    script-src 'self' game: blob: 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval'; \
    style-src 'self' game: 'unsafe-inline'; img-src 'self' game: data: blob:; \
    font-src 'self' game: data:; media-src 'self' game: data: blob:; \
    connect-src 'self' game: data: blob:; worker-src 'self' game: blob:; \
    frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'; \
    webrtc 'block'; sandbox allow-scripts allow-same-origin";

fn policy_here() -> Cow<'static, str> {
    match cfg!(windows) {
        true => POLICY.replace(" game:", "").into(),
        false => POLICY.into(),
    }
}

/// What the page may connect to, once more, in a newer header that only WebView2 knows. It's
/// there for the calls: Chromium takes no notice of `webrtc 'block'` above.
const CONNECTIONS: &str = "(response-origin);webrtc=block";

/// The answer to what the page asks for.
pub fn answer(package: &Package, asked: &Uri, policy: bool) -> Response<Cow<'static, [u8]>> {
    let name = asked.path().trim_start_matches('/');
    let name = if name.is_empty() {
        made_of::START
    } else {
        name
    };
    let file = package.file(name).zip(made_of::kind_of(name));
    let mut answer = Response::builder()
        .status(if file.is_some() { 200 } else { 404 })
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer");
    if policy {
        answer = answer
            .header("Content-Security-Policy", policy_here().as_ref())
            .header("Connection-Allowlist", CONNECTIONS);
    }
    let (bytes, kind) = file.unwrap_or((b"", "text/plain"));
    answer
        .header("Content-Type", kind)
        .body(Cow::Owned(bytes.to_vec()))
        .expect("only fixed headers")
}

/// The answer to whatever isn't the package's.
#[cfg(windows)]
pub fn no_answer() -> Response<Cow<'static, [u8]>> {
    let answer = Response::builder()
        .status(400)
        .body(Cow::Borrowed(&b""[..]));
    answer.expect("no headers at all")
}

/// Whether the page, or with `whole` false a frame in it, may go to `url`; if not, why.
pub fn may_go(url: &str, whole: bool) -> Result<(), &'static str> {
    if matches!(url, "about:blank" | "about:srcdoc") {
        return Ok(());
    }
    if !whole && (url.starts_with("blob:") || url.starts_with("data:")) {
        return Ok(());
    }
    if url.parse::<Uri>().is_err() {
        return Err("unreadable-address");
    }
    ours(url).map(|_| ()).ok_or("leaving")
}

/// The address, if it's one of the package's files'.
pub fn ours(url: &str) -> Option<Uri> {
    let uri: Uri = url.parse().ok()?;
    let at = (uri.scheme_str(), uri.authority().map(|a| a.as_str()));
    (at == (Some(SCHEME), Some(HOST))).then_some(uri)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use yapp_web_game::package::pack;

    use super::*;

    fn package() -> Package {
        let folder = std::path::Path::new("pages/hostile");
        let packed = pack(folder, &made_of::RULES).unwrap();
        Package::read(packed.bytes, &made_of::RULES).unwrap()
    }

    #[test]
    fn every_answer_carries_the_policy() {
        for (address, status) in [
            (START, 200),
            ("game://play/", 200),
            ("game://play/worker.js?http%3A%2F%2Fx", 200),
            ("game://play/missing.js", 404),
            ("game://play/%2e%2e/secret.txt", 404),
            ("game://play//etc/hosts", 404),
        ] {
            let answer = answer(&package(), &address.parse().unwrap(), true);
            assert_eq!(answer.status(), status, "{address}");
            let said = answer.headers()["Content-Security-Policy"]
                .to_str()
                .unwrap();
            assert_eq!(said, policy_here());
            assert_eq!(said.contains("game:"), !cfg!(windows));
            assert_eq!(answer.headers()["Connection-Allowlist"], CONNECTIONS);
        }
    }

    #[test]
    fn only_the_packages_addresses_are_ours() {
        assert_eq!(ours(START).unwrap().path(), "/index.html");
        let another_systems = match cfg!(windows) {
            true => "game://play/index.html",
            false => "http://game.play/index.html",
        };
        for url in [
            another_systems,
            "http://127.0.0.1/index.html",
            "https://game.play/index.html",
            "http://a@game.play/index.html",
            "http://game.play.example/index.html",
            "file:///index.html",
            "blob:game://play/1",
            "",
        ] {
            assert!(ours(url).is_none(), "{url}");
        }
    }

    #[test]
    fn the_page_goes_nowhere_else() {
        assert_eq!(may_go(START, true), Ok(()));
        assert_eq!(may_go("blob:game://play/1", false), Ok(()));
        for url in [
            "https://games.example/",
            "http://127.0.0.1:80/",
            "game://other/index.html",
            "game://play:80/index.html",
            "file:///etc/hosts",
            "data:text/html,x",
            "blob:game://play/1",
            "mailto:a@b.example",
            "",
        ] {
            assert!(may_go(url, true).is_err(), "{url}");
        }
    }
}
