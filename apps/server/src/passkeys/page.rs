//! The page a passkey is added or used on, in the person's own browser. Server-rendered
//! and plain like the invite page: one style and one script, ours, each allowed by its
//! hash, and nothing from elsewhere, no cookie, no referrer, never cached. It may be shown
//! in no frame, and may send a form only to the loopback port of the app that started it.
//!
//! Its address is a secret while it lasts: the proxy leaves `/passkeys/` out of its log
//! (`log_skip /passkeys/*`) and this server never logs it. The code it hands back goes in
//! a form's body, never an address, so there's nothing in the address bar to be talked
//! into copying.

use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use sha2::Digest as _;
use yapp_protocol::passkeys::HAND_BACK_PATH;

use super::Site;
use super::pages::View;
use crate::invite_page::escape;

const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#fbfaf7;--fg:#1d1c1a;--muted:#55524c;--accent:#3a4fb8;--on:#fff}\
@media (prefers-color-scheme:dark){:root{--bg:#171716;--fg:#f1efe9;--muted:#bdb8ad;--accent:#a9b6ff;--on:#171716}}\
body{margin:0;background:var(--bg);color:var(--fg);font:1rem/1.5 system-ui,sans-serif}\
main{max-width:34rem;margin:0 auto;padding:3rem 1.25rem}\
h1{font-size:1.6rem;line-height:1.25;margin:0 0 1rem}\
p{margin:0 0 1rem}\
.muted{color:var(--muted)}\
button{font:inherit;font-weight:600;padding:.6rem 1.25rem;border:0;border-radius:.5rem;background:var(--accent);color:var(--on);margin:0 0 1rem;cursor:pointer}\
button:disabled{opacity:.6;cursor:default}";

/// Asks the browser for the passkey, sends its answer here, and hands the code that
/// comes back to the app.
const SCRIPT: &str = include_str!("page.js");

fn hash(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(text))
}

/// The page `view` of `site`, for as long as it lasts. It says which server it is, to the
/// person and to the app: from the settings, never from the request.
pub(super) fn show(view: &View, site: &Site) -> Response {
    let (kind, title, words) = match &view.adding_for {
        Some(username) => (
            "add",
            format!("Add a passkey for {} to YAPP", escape(username)),
            "Continue only if you just pressed the button in YAPP and this is your server. \
             Your browser asks for your fingerprint, face, PIN or security key.",
        ),
        None => (
            "sign-in",
            "Sign in to YAPP on this computer".to_owned(),
            "Continue only if you just pressed the button in YAPP and this is your server.",
        ),
    };
    let main = format!(
        "<main data-kind=\"{kind}\" data-options=\"{options}\"><h1>{title}</h1>\
         <p>Server: <strong>{host}</strong></p><p>{words}</p>\
         <button id=\"go\" hidden>Continue</button>\
         <p id=\"say\" role=\"status\"></p>\
         <noscript><p>This page needs JavaScript to reach your passkey. You can sign in \
         with your password in YAPP.</p></noscript>\
         <form id=\"back\" method=\"post\" action=\"http://127.0.0.1:{port}{HAND_BACK_PATH}\">\
         <input type=\"hidden\" name=\"server\" value=\"{server}\">\
         <input type=\"hidden\" name=\"code\"></form></main>\
         <script>{SCRIPT}</script>",
        options = escape(&view.options),
        port = view.port,
        host = escape(site.host()),
        server = escape(site.origin()),
    );
    let csp = format!(
        "default-src 'none'; style-src 'sha256-{}'; script-src 'sha256-{}'; \
         connect-src 'self'; form-action http://127.0.0.1:{}; base-uri 'none'; \
         frame-ancestors 'none'",
        hash(STYLE),
        hash(SCRIPT),
        view.port,
    );
    page(StatusCode::OK, &csp, &main)
}

/// The one answer for a page that's used up, ran out or never was.
pub(super) fn gone() -> Response {
    plain(
        StatusCode::NOT_FOUND,
        "This page has run out",
        "It works once, for a few minutes. Go back to YAPP and press the button again.",
    )
}

pub(super) fn too_many(retry_after_s: u64) -> Response {
    let mut r = plain(
        StatusCode::TOO_MANY_REQUESTS,
        "Too many tries",
        "Too many of these pages were opened from your network. Wait a little and try again.",
    );
    r.headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(retry_after_s));
    r
}

fn plain(status: StatusCode, title: &str, words: &str) -> Response {
    let csp = format!(
        "default-src 'none'; style-src 'sha256-{}'; base-uri 'none'; form-action 'none'; \
         frame-ancestors 'none'",
        hash(STYLE)
    );
    page(
        status,
        &csp,
        &format!("<main><h1>{title}</h1><p>{words}</p></main>"),
    )
}

fn page(status: StatusCode, csp: &str, body: &str) -> Response {
    let html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\">\
         <title>YAPP passkey</title><style>{STYLE}</style></head>\
         <body>{body}</body></html>\n"
    );
    let mut r = (status, html).into_response();
    let h = r.headers_mut();
    let fixed = |v| HeaderValue::from_static(v);
    for (name, value) in [
        (header::CONTENT_TYPE, fixed("text/html; charset=utf-8")),
        (
            header::CONTENT_SECURITY_POLICY,
            // Numbers and base64 only: always a header value.
            HeaderValue::from_str(csp).unwrap_or(fixed("default-src 'none'")),
        ),
        (header::REFERRER_POLICY, fixed("no-referrer")),
        (header::CACHE_CONTROL, fixed("no-store")),
        (header::X_CONTENT_TYPE_OPTIONS, fixed("nosniff")),
        (header::X_FRAME_OPTIONS, fixed("DENY")),
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            fixed("same-origin"),
        ),
    ] {
        h.insert(name, value);
    }
    r
}
