//! The shell's big parts (the rail, the sidebar, the messages, and the thread or details
//! beside them), each a view of its own, so that a new picture of a camera or a share
//! draws that picture and not all of these.
//!
//! GPUI draws a window from its root down whenever anything in it changed, but a cached
//! view hands back what it drew last until it's told it changed. A section is told with
//! every change of the shell, so all it shows must come from the shell, from something
//! the shell watches, or from a view inside it. Videos (`share_video.rs`) are the one
//! thing that changes on its own.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, Length,
    ParentElement as _, Render, StyleRefinement, Styled as _, Subscription, WeakEntity, Window,
    div, relative,
};

use crate::composer::ComposeTarget;
use crate::shell::Shell;

/// Draws a section of the shell.
type Draw = fn(&mut Shell, &mut Window, &mut Context<Shell>) -> AnyElement;

/// What draws a part of the window: one of the sections, or the shell itself, which is
/// drawn with every picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Shell,
    Rail,
    Sidebar,
    Messages,
    Side,
    /// Docs, For you, Events or Friends, whichever is open.
    Page,
    /// Your call in the settings, over the one in the sidebar.
    Call,
}

impl Part {
    /// What draws `pane`'s messages.
    pub(crate) fn of(pane: ComposeTarget) -> Part {
        match pane {
            ComposeTarget::Channel => Part::Messages,
            ComposeTarget::Thread => Part::Side,
        }
    }
}

/// The shell's sections, for as long as it lives.
#[derive(Clone)]
pub(crate) struct Sections {
    pub rail: Entity<Section>,
    pub sidebar: Entity<Section>,
    pub messages: Entity<Section>,
    /// The thread, an opened page, or the details, beside the messages.
    pub side: Entity<Section>,
    /// The page over the channel, or For you beside it.
    pub page: Entity<Section>,
    /// Your call, at the foot of the settings' list (`settings_popup.rs`).
    pub call: Entity<Section>,
}

impl Sections {
    pub(crate) fn new(cx: &mut Context<Shell>) -> Self {
        Sections {
            rail: Section::new(
                Part::Rail,
                |shell, window, cx| shell.render_rail(window, cx).into_any_element(),
                cx,
            ),
            sidebar: Section::new(
                Part::Sidebar,
                |shell, window, cx| shell.render_sidebar(window, cx).into_any_element(),
                cx,
            ),
            messages: Section::new(
                Part::Messages,
                |shell, window, cx| shell.render_body(window, cx),
                cx,
            ),
            side: Section::new(
                Part::Side,
                |shell, window, cx| {
                    if let Some(thread) = shell.render_thread_panel(window, cx) {
                        return thread;
                    }
                    if shell.panel_beside_the_chat().is_some()
                        && let Some(panel) = shell.render_panel(window, cx)
                    {
                        return panel;
                    }
                    if shell.doc_beside_the_chat().is_some()
                        && let Some(page) = shell.doc_to_draw_beside()
                    {
                        return page.into_any_element();
                    }
                    let leaves = shell.render_page_that_leaves(window, cx);
                    leaves.unwrap_or_else(|| shell.render_details(window, cx))
                },
                cx,
            ),
            page: Section::new(
                Part::Page,
                |shell, _, _| match shell.kept_page() {
                    Some(page) => page,
                    None => div().into_any_element(),
                },
                cx,
            ),
            call: Section::new(
                Part::Call,
                |shell, window, cx| shell.render_call_in_settings(window, cx),
                cx,
            ),
        }
    }
}

pub(crate) struct Section {
    shell: WeakEntity<Shell>,
    part: Part,
    draw: Draw,
    _shell_changes: Subscription,
    /// How often it was drawn, for tests.
    #[cfg(any(test, feature = "drawing-bench"))]
    pub drawn: usize,
}

impl Section {
    fn new(part: Part, draw: Draw, cx: &mut Context<Shell>) -> Entity<Self> {
        let shell = cx.entity();
        cx.new(|cx| Section {
            shell: shell.downgrade(),
            part,
            draw,
            _shell_changes: cx.observe(&shell, |_, _, cx| cx.notify()),
            #[cfg(any(test, feature = "drawing-bench"))]
            drawn: 0,
        })
    }
}

impl Render for Section {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(any(test, feature = "drawing-bench"))]
        {
            self.drawn += 1;
        }
        let (part, draw) = (self.part, self.draw);
        let drawn = (self.shell).update(cx, |shell, cx| {
            shell.close_person_menu_unless_drawn(part, window, cx);
            shell.close_row_menu_unless_drawn(part, window, cx);
            [ComposeTarget::Channel, ComposeTarget::Thread]
                .into_iter()
                .filter(|pane| Part::of(*pane) == part)
                .for_each(|pane| {
                    shell.look_for_edit(pane);
                    shell.begin_toast_room(pane);
                    shell.beside.cards.begin(pane);
                });
            draw(shell, window, cx)
        });
        let height = match part {
            // As high as it is: it's under a list that has the rest.
            Part::Call => Length::Auto,
            _ => relative(1.0).into(),
        };
        div()
            .debug_selector(move || format!("section-{part:?}"))
            .w_full()
            .h(height)
            .flex()
            .flex_col()
            .children(drawn.ok())
    }
}

/// `section`, laid out at `style` (never from what's in it) and drawn again only once it
/// changed. For a screen reader it's drawn every time: GPUI doesn't keep what a cached
/// view tells one.
pub(crate) fn place(
    section: &Entity<Section>,
    style: StyleRefinement,
    window: &Window,
) -> AnyElement {
    if !window.is_a11y_active() {
        return section.clone().cached(style).into_any_element();
    }
    let mut placed = div();
    *placed.style() = style;
    placed.child(section.clone()).into_any_element()
}
