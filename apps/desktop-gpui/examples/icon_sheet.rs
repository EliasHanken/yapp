//! A sheet for choosing icons: the app's icons in several styles side by side, drawn by
//! GPUI the way the app draws them, on the app's dark surface.
//!
//! `cargo run -p yapp-gpui --example icon_sheet -- <dir>`, where `<dir>` holds one folder
//! per style (`<n> <name>/<Icon>.svg`, in name order) and `roles.txt`, the icons in
//! order. `YAPP_DISPLAY=<n>` opens it on display `n`, as for the app.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, AssetSource, Bounds, Context, Hsla, IntoElement, ParentElement as _,
    Render, Result, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, size, svg,
};

/// The app's dark tokens (docs/design/tokens.json).
struct Colors {
    base: Hsla,
    side: Hsla,
    ink: Hsla,
    muted: Hsla,
    line: Hsla,
}

fn colors() -> Colors {
    Colors {
        base: rgb(0x17191d).into(),
        side: rgb(0x1c1e23).into(),
        ink: rgb(0xe6e8ec).into(),
        muted: rgb(0xa3a9b3).into(),
        line: rgb(0x2c3037).into(),
    }
}

/// The sizes each icon is drawn at: the app's, and one larger.
const SIZES: [f32; 2] = [16.0, 20.0];
/// Icons as the composer and the channel header show them.
const COMPOSER: [&str; 5] = ["Attach", "Gif", "Sticker", "Emoji", "Send"];
const HEADER: [&str; 4] = ["ChannelUnmuted", "Pin", "Members", "Search"];

struct Sheet {
    styles: Vec<String>,
    roles: Vec<String>,
}

/// Serves the sheet's folder to GPUI's `svg()`.
struct Folder(PathBuf);

impl AssetSource for Folder {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(std::fs::read(self.0.join(path)).ok().map(Cow::Owned))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn glyph(style: &str, role: &str, size: f32, color: Hsla) -> impl IntoElement {
    svg()
        .path(SharedString::from(format!("{style}/{role}.svg")))
        .size(px(size))
        .flex_none()
        .text_color(color)
}

/// A row of icons as buttons (28 px, like `icon_button`), in a box like the composer's.
fn strip(style: &str, roles: &[&str], size: f32, c: &Colors) -> impl IntoElement {
    div()
        .flex()
        .gap(px(2.0))
        .p(px(4.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(c.line)
        .bg(c.base)
        .children(roles.iter().map(|role| {
            div()
                .size(px(28.0))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(style, role, size, c.muted))
        }))
}

/// A style's name: the folder name without its ordering number.
fn label(style: &str) -> String {
    style
        .split_once(' ')
        .map_or(style, |(_, name)| name)
        .to_owned()
}

const NAME_W: f32 = 120.0;
const COL_W: f32 = 200.0;

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let c = colors();
        let heading = div()
            .flex()
            .child(div().w(px(NAME_W)).flex_none())
            .children(self.styles.iter().map(|s| {
                div()
                    .w(px(COL_W))
                    .flex_none()
                    .text_color(c.ink)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(label(s))
            }));
        let in_context = |size: f32| {
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(NAME_W))
                        .flex_none()
                        .text_color(c.muted)
                        .child(format!("In place, {size} px")),
                )
                .children(self.styles.iter().map(|s| {
                    div()
                        .w(px(COL_W))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(strip(s, &HEADER, size, &c))
                        .child(strip(s, &COMPOSER, size, &c))
                }))
        };
        let rows = self.roles.iter().enumerate().map(|(i, role)| {
            div()
                .flex()
                .items_center()
                .h(px(32.0))
                .when(i % 2 == 1, |d| d.bg(c.side))
                .child(
                    div()
                        .w(px(NAME_W))
                        .flex_none()
                        .text_color(c.muted)
                        .child(role.clone()),
                )
                .children(self.styles.iter().map(|s| {
                    div()
                        .w(px(COL_W))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(20.0))
                        .children(SIZES.map(|size| glyph(s, role, size, c.muted)))
                        .child(glyph(s, role, SIZES[0], c.ink))
                }))
        });
        div()
            .id("sheet")
            .size_full()
            .overflow_y_scroll()
            .bg(c.base)
            .font_family(".SystemUIFont")
            .text_size(px(13.0))
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .text_color(c.muted)
                    .child("Each row: 16 px and 20 px in the app's grey, then 16 px in full white (hover, active)."),
            )
            .child(heading)
            .child(in_context(16.0))
            .child(in_context(20.0))
            .child(div().flex().flex_col().children(rows))
    }
}

fn read_sheet(dir: &Path) -> std::io::Result<Sheet> {
    let mut styles: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    styles.sort();
    let roles = std::fs::read_to_string(dir.join("roles.txt"))?
        .lines()
        .map(str::to_owned)
        .filter(|l| !l.is_empty())
        .collect();
    Ok(Sheet { styles, roles })
}

fn main() {
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: icon_sheet <dir with one folder per style and roles.txt>"),
    );
    let sheet = read_sheet(&dir).expect("reading the sheet's folder");
    gpui_platform::application()
        .with_assets(Folder(dir))
        .run(move |cx: &mut App| {
            let displays = cx.displays();
            let display_id = std::env::var("YAPP_DISPLAY")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .and_then(|n| displays.get(n.checked_sub(1)?))
                .map(|d| d.id());
            let width = NAME_W + COL_W * sheet.styles.len() as f32 + 40.0;
            let bounds = Bounds::centered(display_id, size(px(width), px(1000.0)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    display_id,
                    focus: true,
                    ..Default::default()
                },
                move |_, cx| cx.new(|_| sheet),
            )
            .detach();
            cx.activate(true);
        });
}
