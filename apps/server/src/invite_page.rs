//! The invite page (beta slice 4): what an invite link (`<origin>/i/<code>`) shows in a
//! browser. Server-rendered and plain: one inline style allowed by its hash and nothing
//! else (no script, fonts, images or anything from another origin), no cookie, no
//! referrer, never cached. It names the workspace and nothing more about it (not its
//! members, channels or counts, nor who made the link: a link travels, and its holder
//! may not be whom it was made for), offers the downloads with the visitor's system
//! first and, with `--public-origin`, the link to copy and "Open in YAPP"
//! (`yapp://invite/<host>/<code>`, which the installers register).
//!
//! Every unusable code gets the same page, byte for byte, by the same rule as signing up
//! and joining ([`invites::preview`]). Showing it never uses the invite. The code is in
//! the path, which the proxy leaves out of its log (`log_skip /i/*`) and this server
//! never logs; it isn't in a query string, and the page sends no referrer.

use std::sync::LazyLock;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use sha2::Digest as _;

use crate::app::AppState;
use crate::client_addr::Client;
use crate::invites;

const STYLE: &str = "\
:root{color-scheme:light dark;--bg:#fbfaf7;--fg:#1d1c1a;--muted:#55524c;--accent:#3a4fb8;--line:#d9d5cc}\
@media (prefers-color-scheme:dark){:root{--bg:#171716;--fg:#f1efe9;--muted:#bdb8ad;--accent:#a9b6ff;--line:#3b3a37}}\
body{margin:0;background:var(--bg);color:var(--fg);font:1rem/1.5 system-ui,sans-serif}\
main{max-width:34rem;margin:0 auto;padding:3rem 1.25rem}\
h1{font-size:1.6rem;line-height:1.25;margin:0 0 1rem}\
p{margin:0 0 1rem}\
.muted{color:var(--muted)}\
ul{list-style:none;padding:0;margin:0 0 1.5rem}\
li{margin:0 0 .5rem}\
a{color:var(--accent)}\
.new{margin:0 0 1rem;padding:0 0 0 1rem;border-left:3px solid var(--accent)}\
.open{display:inline-block;padding:.6rem 1rem;border:1px solid var(--accent);border-radius:.5rem;font-weight:600;text-decoration:none;margin:0 0 1.5rem}\
label{display:block;font-size:.9rem;color:var(--muted);margin:0 0 .25rem}\
input{width:100%;box-sizing:border-box;font:inherit;padding:.5rem;border:1px solid var(--line);border-radius:.375rem;background:transparent;color:inherit}";

static CSP: LazyLock<HeaderValue> = LazyLock::new(|| {
    let hash = base64::engine::general_purpose::STANDARD.encode(sha2::Sha256::digest(STYLE));
    HeaderValue::from_str(&format!(
        "default-src 'none'; style-src 'sha256-{hash}'; base-uri 'none'; \
         form-action 'none'; frame-ancestors 'none'"
    ))
    .unwrap_or_else(|_| HeaderValue::from_static("default-src 'none'"))
});

/// The one answer for every code that can't be used now.
const NOT_FOUND: &str = "<h1>This invite link doesn’t work</h1>\
<p>It may have expired, been used up or been taken back. Ask whoever sent it for a new one.</p>";

const LIMITED: &str = "<h1>Too many tries</h1>\
<p>Too many invite links were opened from your network. Wait a little and try again.</p>";

const BROKEN: &str = "<h1>Something went wrong</h1>\
<p>The server couldn’t look at this invite just now. Try again in a moment.</p>";

/// The per-address limit on looking at invites, which the app's preview shares
/// (`POST /v1/invites/preview`).
pub(crate) fn limit_key(client: &Client) -> String {
    format!("invite_page:{}", client.limit_key())
}

/// `GET /i/{code}`.
pub async fn show(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Path(code): Path<String>,
) -> Response {
    if let Err(wait) = state.login_ip_limiter.check(&limit_key(&client)) {
        let mut r = page(StatusCode::TOO_MANY_REQUESTS, LIMITED);
        if let Ok(v) = HeaderValue::from_str(&wait.0.to_string()) {
            r.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return r;
    }
    match invites::preview(&state.pool, &code, state.config.workspace_sign_up).await {
        Ok(Some(preview)) => {
            // Only the configured address: from the request alone the server can't tell
            // whether people reach it over https, and a guessed link may not work.
            let origin = state.config.public_origin.as_deref();
            let agent = headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            let body = invite_body(
                &preview,
                &code,
                origin,
                state.config.downloads_url.as_deref(),
                agent,
            );
            page(StatusCode::OK, &body)
        }
        Ok(None) => page(StatusCode::NOT_FOUND, NOT_FOUND),
        Err(e) => {
            // The code stays out of the log.
            tracing::error!(error = %e, "reading an invite for its page");
            page(StatusCode::INTERNAL_SERVER_ERROR, BROKEN)
        }
    }
}

fn page(status: StatusCode, main: &str) -> Response {
    let html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\">\
         <title>YAPP invite</title><style>{STYLE}</style></head>\
         <body><main>{main}</main></body></html>\n"
    );
    let mut r = (status, html).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CONTENT_SECURITY_POLICY, CSP.clone());
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum System {
    MacOs,
    Windows,
    Linux,
}

impl System {
    fn name(self) -> &'static str {
        match self {
            System::MacOs => "macOS",
            System::Windows => "Windows",
            System::Linux => "Linux",
        }
    }

    fn anchor(self) -> &'static str {
        match self {
            System::MacOs => "#macos",
            System::Windows => "#windows",
            System::Linux => "#linux",
        }
    }
}

/// The visitor's system as the User-Agent says, if it plainly does.
fn visitor(agent: &str) -> Option<System> {
    if agent.contains("Windows") {
        Some(System::Windows)
    } else if agent.contains("Linux") && !agent.contains("Android") {
        Some(System::Linux)
    } else if agent.contains("Macintosh") {
        Some(System::MacOs)
    } else {
        None
    }
}

/// Whether "Open in YAPP" works there: on each of the three a link reaches the running
/// app (on Windows and Linux, a start for it hands it over and ends) or starts it. A
/// system the page can't tell gets only the link to copy.
fn opens_app_links(system: Option<System>) -> bool {
    system.is_some()
}

/// The three systems, the visitor's first, guessed from the User-Agent.
fn systems(agent: &str) -> [System; 3] {
    let first = visitor(agent).unwrap_or(System::MacOs);
    let mut all = [System::MacOs, System::Windows, System::Linux];
    if let Some(i) = all.iter().position(|s| *s == first) {
        all[..=i].rotate_right(1);
    }
    all
}

fn invite_body(
    preview: &invites::Preview,
    code: &str,
    origin: Option<&str>,
    downloads: Option<&str>,
    agent: &str,
) -> String {
    let mut out = match &preview.workspace_name {
        Some(name) => format!("<h1>You’re invited to {}</h1>", escape(name)),
        None => "<h1>Join this YAPP server</h1>".to_owned(),
    };
    let app = origin
        .filter(|_| opens_app_links(visitor(agent)))
        .and_then(|origin| yapp_protocol::invite::app_link(origin, code))
        .map(|app| {
            format!(
                "<p><a class=\"open\" href=\"{}\">Open in YAPP</a></p>",
                escape(&app)
            )
        })
        .unwrap_or_default();
    let downloads = downloads
        .map(|url| download_list(url, agent))
        .unwrap_or_default();
    if preview.creates_accounts {
        out.push_str("<p>Get YAPP, then open this link in it to make your account.</p>");
        out.push_str(&downloads);
        out.push_str(&app);
    } else {
        // Who hasn't an account can't do what the rest of the page says: first what's missing
        // and what to ask for, in the words of the app's page that makes links. Not whom by
        // name: a link travels.
        let server = match origin.and_then(|origin| origin.split_once("://")) {
            Some((_, host)) => escape(host),
            None => "this server".to_owned(),
        };
        out.push_str(&format!(
            "<p>This link is for people who <strong>already have an account</strong> on \
             {server}.</p>\
             <p class=\"new\"><strong>New here?</strong><br>This link can’t make an account for \
             you. Ask whoever sent it for a link “for someone new to YAPP”.</p>\
             <p><strong>Have an account?</strong> Get YAPP, sign in, and open this link in \
             it.</p>"
        ));
        // They may well have YAPP already.
        out.push_str(&app);
        out.push_str(&downloads);
    }
    if let Some(origin) = origin {
        let link = yapp_protocol::invite::link(origin, code);
        out.push_str(&format!(
            "<p><label for=\"link\">Invite link</label>\
             <input id=\"link\" readonly value=\"{}\"></p>",
            escape(&link)
        ));
    }
    out.push_str(
        "<p class=\"muted\">YAPP is a calm chat app for groups: messages, voice and screen \
         sharing, on a server your community runs.</p>",
    );
    out
}

/// The three downloads, the visitor's own first.
fn download_list(url: &str, agent: &str) -> String {
    let items = systems(agent).map(|system| {
        format!(
            "<li><a href=\"{}{}\">Download for {}</a></li>",
            escape(url),
            system.anchor(),
            system.name()
        )
    });
    format!("<ul>{}</ul>", items.concat())
}

/// Text for HTML, inside an element or a quoted attribute.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_visitors_system_comes_first_and_the_rest_keep_their_order() {
        use System::*;
        assert_eq!(systems("Windows NT 10.0"), [Windows, MacOs, Linux]);
        assert_eq!(systems("X11; Linux x86_64"), [Linux, MacOs, Windows]);
        assert_eq!(
            systems("Macintosh; Intel Mac OS X"),
            [MacOs, Windows, Linux]
        );
        assert_eq!(systems("Linux; Android 14"), [MacOs, Windows, Linux]);
        assert_eq!(systems(""), [MacOs, Windows, Linux]);
    }

    #[test]
    fn escaping_covers_elements_and_attributes() {
        assert_eq!(
            escape("<a href=\"x\" title='y'>&</a>"),
            "&lt;a href=&quot;x&quot; title=&#39;y&#39;&gt;&amp;&lt;/a&gt;"
        );
    }
}
