//! The web view on a Mac, which `wry` makes and puts into the window.

use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionResponse, ProxyConfig, ProxyEndpoint, Rect,
    WebView, WebViewBuilder, WebViewBuilderExtDarwin, WebViewBuilderExtMacos, WebViewExtMacOS,
};

use super::Store;
use crate::locks::Opening;
use crate::page;
use crate::window::{Event, Limits};

/// `NSWritingToolsBehaviorNone`.
const NO_WRITING_TOOLS: isize = -1;

pub struct View(WebView);

impl View {
    pub fn open(opening: &Opening) -> Result<View, String> {
        let mut builder = dress(common(opening), opening.store, opening.limits)?;
        if let Some(nowhere) = opening.nowhere {
            builder = builder.with_proxy_config(ProxyConfig::Http(ProxyEndpoint {
                host: nowhere.ip().to_string(),
                port: nowhere.port().to_string(),
            }));
        }
        let view = builder.build_as_child(opening.window);
        view.map(View).map_err(|e| e.to_string())
    }

    pub(super) fn webview(&self) -> Retained<WKWebView> {
        Retained::into_super(self.0.webview())
    }

    pub fn load(&self) -> Result<(), String> {
        self.0.load_url(page::START).map_err(|e| e.to_string())
    }

    // These only fail for a view that is already gone.

    pub fn focus(&self) {
        let _ = self.0.focus();
    }

    pub fn hide(&self) {
        let _ = self.0.set_visible(false);
    }

    /// As large as its window, whose inside has this size.
    pub fn fill(&self, size: PhysicalSize<u32>, scale: f64) {
        let size = size.to_logical::<u32>(scale);
        let _ = self.0.set_bounds(Rect {
            position: LogicalPosition::new(0, 0).into(),
            size: LogicalSize::new(size.width, size.height).into(),
        });
    }
}

/// What wry can lock by itself. Our own delegate decides most of it instead.
fn common(opening: &Opening) -> WebViewBuilder<'static> {
    let refuse = |what: &'static str| {
        let to_loop = opening.to_loop.clone();
        move |detail: String| drop(to_loop.send_event(Event::Refused(what, detail)))
    };
    let (window, download) = (refuse("new-window"), refuse("download"));
    let (permission, leaving) = (refuse("permission"), refuse("leaving"));
    let loaded = opening.to_loop.clone();
    let package = opening.package.clone();
    let policy = opening.limits.walls && opening.limits.policy;
    WebViewBuilder::new()
        // Else it would bring its whole program to the front.
        .with_focused(opening.focused)
        .with_devtools(false)
        .with_general_autofill_enabled(false)
        .with_new_window_req_handler(move |url, _| {
            window(url);
            NewWindowResponse::Deny
        })
        .with_download_started_handler(move |url, _| {
            download(url);
            false
        })
        .with_permission_handler(move |kind| {
            permission(kind.to_string());
            PermissionResponse::Deny
        })
        // Our own delegate decides this instead, knowing about frames.
        .with_navigation_handler(move |url| {
            let may = page::may_go(&url, true).is_ok();
            if !may {
                leaving(url);
            }
            may
        })
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = loaded.send_event(Event::Loaded);
            }
        })
        .with_custom_protocol(page::SCHEME.into(), move |_, request| {
            page::answer(&package, request.uri(), policy)
        })
}

fn dress(
    builder: WebViewBuilder<'static>,
    store: &Store,
    limits: Limits,
) -> Result<WebViewBuilder<'static>, String> {
    let mtm = MainThreadMarker::new().ok_or("not the main thread")?;
    // Safety: plain calls on the main thread; the newer one is checked for first.
    let settings = unsafe {
        let settings = WKWebViewConfiguration::new(mtm);
        settings.setWebsiteDataStore(&store.kept);
        // Writing Tools send text to other computers. macOS 14 has none.
        if limits.walls && settings.respondsToSelector(sel!(setWritingToolsBehavior:)) {
            let _: () = msg_send![&settings, setWritingToolsBehavior: NO_WRITING_TOOLS];
        }
        settings
    };
    Ok(builder
        .with_allow_link_preview(false)
        .with_webview_configuration(settings))
}
