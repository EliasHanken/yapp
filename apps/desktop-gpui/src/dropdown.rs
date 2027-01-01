//! A dropdown: one row showing the current pick, which opens a list to pick from. GPUI
//! has no native select, so this is ours, built on [`DropdownModel`] (keys and pointer)
//! and drawn here.
//!
//! For assistive technology it's a combo box named by its owner, whose value is the
//! pick; open, it holds a list box whose highlighted option is reported as focused.
//! Focus moves into the list while it's open and back to the button after (GPUI
//! reports a highlighted option only under a focused ancestor, and the list is drawn
//! apart from the button); the keys work the same on either. Its list follows `docs/design/hover.md`: drawn only
//! while open, in front of the page (it blocks hover below but not the scroll wheel),
//! with rows as wide as the list, and the button stays lit while it's open.

mod model;

use std::time::Instant;

use gpui::{
    App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseDownEvent, ParentElement as _, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, actions, deferred, div,
    prelude::FluentBuilder as _, px,
};

pub use model::{DropdownModel, DropdownOption};

use crate::icons::{Icon, icon};
use crate::paged::find::Findable as _;
use crate::popover;
use crate::theme::Theme;
use crate::ui::focus::says_disabled;
use crate::ui::scrollbar::Scrolls as _;

actions!(
    yapp_dropdown,
    [
        SelectPrev,
        SelectNext,
        SelectFirst,
        SelectLast,
        Confirm,
        Close,
        Leave
    ]
);

pub(crate) const KEY_CONTEXT: &str = "Dropdown";

/// The tallest the list gets before it scrolls.
const LIST_MAX_HEIGHT: f32 = 260.0;

/// An option was picked: its index among the options last given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picked(pub usize);

pub struct Dropdown {
    id: SharedString,
    /// What it picks ("Microphone"): its name for assistive technology.
    name: SharedString,
    model: DropdownModel,
    /// The button's.
    focus: FocusHandle,
    /// The open list's.
    list_focus: FocusHandle,
    /// Where the open list is scrolled to.
    scroll: ScrollHandle,
    theme: Theme,
}

impl EventEmitter<Picked> for Dropdown {}

impl Focusable for Dropdown {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Dropdown {
    pub fn new(
        id: impl Into<SharedString>,
        name: impl Into<SharedString>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        Dropdown {
            id: id.into(),
            name: name.into(),
            model: DropdownModel::default(),
            focus: cx.focus_handle().tab_stop(true),
            list_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            theme,
        }
    }

    /// Draw in `theme` from now on.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// The options and which is picked now; a change only redraws.
    pub fn set_options(
        &mut self,
        options: Vec<DropdownOption>,
        selected: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if self.model.options() != options || self.model.selected() != selected {
            self.model.set_options(options, selected);
            cx.notify();
        }
    }

    /// After a key or a click: say what was picked, keep focus where the list is, and what's lit
    /// in sight.
    fn after(&mut self, picked: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = picked {
            cx.emit(Picked(index));
        }
        if let Some(lit) = self.model.highlighted() {
            self.scroll.scroll_to_item(lit);
        }
        if self.model.is_open() {
            if !self.list_focus.is_focused(window) {
                window.focus(&self.list_focus, cx);
            }
        } else if self.list_focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &ev.keystroke;
        if keys.modifiers.modified() {
            return;
        }
        let Some(ch) = keys.key_char.as_deref().and_then(single_char) else {
            return;
        };
        if ch.is_alphanumeric() {
            self.model.type_char(ch, Instant::now());
            cx.stop_propagation();
            self.after(None, window, cx);
        }
    }

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = self.theme;
        let c = t.colors;
        let selected = self.model.selected();
        let highlighted = self.model.highlighted();
        let rows = self.model.options().iter().enumerate().map(|(i, option)| {
            let lit = highlighted == Some(i);
            let picked = selected == Some(i);
            div()
                .id(SharedString::from(format!("{}-option-{i}", self.id)))
                .debug_selector(|| format!("option-{i}"))
                .role(Role::ListBoxOption)
                .aria_label(option.label.clone())
                .aria_selected(picked)
                .when(lit, |d| d.aria_active_descendant().bg(c.hover))
                .flex()
                .items_center()
                .gap(Theme::space(2))
                .px(Theme::space(2))
                .py(px(6.0))
                .rounded(px(t.radius.sm))
                .when(!option.enabled, |d| says_disabled(d).text_color(c.muted))
                .when(option.enabled, |d| {
                    d.cursor_pointer()
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            if *over && this.model.highlighted() != Some(i) {
                                this.model.hover(i);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            let picked = this.model.pick(i);
                            this.after(picked, window, cx);
                        }))
                })
                .child(
                    div()
                        .w(px(14.0))
                        .flex_none()
                        .when(picked, |d| d.child(icon(Icon::Check, 14.0, c.text))),
                )
                .children((option.sign).map(|sign| icon(sign, 14.0, c.muted).flex_none()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().truncate().child(option.label.clone()))
                        .children(option.detail.clone().map(|detail| {
                            div()
                                .text_size(px(t.size.caption))
                                .text_color(c.warning)
                                .child(detail)
                        })),
                )
        });
        div()
            .absolute()
            .top_full()
            .left_0()
            .right_0()
            .pt(px(4.0))
            .child(
                deferred(
                    div()
                        .id(SharedString::from(format!("{}-list", self.id)))
                        .debug_selector(|| "options".into())
                        .role(Role::ListBox)
                        .aria_label(self.name.clone())
                        .track_focus(&self.list_focus)
                        .w_full()
                        .max_h(px(LIST_MAX_HEIGHT))
                        .p(px(4.0))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .bg(c.panel)
                        .border_1()
                        .border_color(c.line)
                        .rounded(px(t.radius.md))
                        .shadow_md()
                        .block_mouse_except_scroll()
                        .on_mouse_down_out(cx.listener(
                            |this, press: &MouseDownEvent, window, cx| {
                                this.model.pressed_outside(popover::may_click(press));
                                this.after(None, window, cx);
                            },
                        ))
                        .children(rows)
                        .scrolls_with(&self.scroll, &t),
                )
                .with_priority(1),
            )
    }
}

impl Render for Dropdown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = crate::appearance::theme(window, cx);
        let t = self.theme;
        let c = t.colors;
        let open = self.model.is_open();
        let value = self
            .model
            .selected_option()
            .map(|o| o.label.clone())
            .unwrap_or_else(|| "Choose…".into());
        let sign = self.model.selected_option().and_then(|o| o.sign);
        div()
            .id(self.id.clone())
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .role(Role::ComboBox)
            .aria_label(self.name.clone())
            .aria_value(value.clone())
            .aria_expanded(open)
            .relative()
            .w_full()
            .on_action(cx.listener(|this, _: &SelectPrev, window, cx| {
                this.model.step(-1);
                this.after(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                this.model.step(1);
                this.after(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectFirst, window, cx| {
                this.model.first();
                this.after(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLast, window, cx| {
                this.model.last();
                this.after(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                let picked = this.model.confirm();
                this.after(picked, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Close, window, cx| {
                if this.model.escape() {
                    this.after(None, window, cx);
                } else {
                    // Closed: Escape is for whatever is around it.
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Leave, window, cx| {
                // Tabbing away closes the list; the Tab itself goes on to move focus.
                if this.model.escape() {
                    this.after(None, window, cx);
                }
                cx.propagate();
            }))
            .on_key_down(
                cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)),
            )
            .flex()
            .items_center()
            .gap(Theme::space(2))
            .h(px(32.0))
            .px(Theme::space(3))
            .rounded(px(t.radius.md))
            .border_1()
            .border_color(if open { c.focus_ring } else { c.line })
            .bg(if open { c.hover } else { c.sidebar })
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .focus_visible(|s| s.border_color(c.focus_ring))
            .on_click(cx.listener(|this, click: &ClickEvent, window, cx| {
                // Keys are handled by the actions above.
                if !click.is_keyboard() {
                    this.model.clicked(popover::pressed_at(click));
                    this.after(None, window, cx);
                }
            }))
            .children(sign.map(|sign| icon(sign, 14.0, c.muted).flex_none()))
            .child(div().flex_1().min_w_0().truncate().child(value))
            .child(icon(
                if open { Icon::Fold } else { Icon::Unfold },
                14.0,
                c.muted,
            ))
            .when(open, |d| d.child(self.render_list(cx)))
            .takes_found_keys()
    }
}

/// The one character in `text`, if it is one.
fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let ch = chars.next()?;
    chars.next().is_none().then_some(ch)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, size};

    use super::*;
    use crate::a11y_tree;

    const MICS: [&str; 3] = [
        "System default (MacBook Pro Microphone)",
        "iPhone Microphone",
        "MacBook Pro Microphone",
    ];

    /// A focused microphone dropdown in a window, and what it picks.
    fn mics(
        cx: &mut TestAppContext,
    ) -> (
        Entity<Dropdown>,
        &mut VisualTestContext,
        Rc<RefCell<Vec<usize>>>,
    ) {
        cx.update(crate::keys::bind_keys);
        let (dropdown, cx) = cx.add_window_view(|_, cx| {
            let mut d = Dropdown::new("mic", "Microphone", Theme::load(true), cx);
            d.set_options(MICS.map(DropdownOption::new).to_vec(), Some(0), cx);
            d
        });
        let picked = Rc::new(RefCell::new(Vec::new()));
        let log = picked.clone();
        cx.update(|window, cx| {
            cx.subscribe(&dropdown, move |_, Picked(i): &Picked, _| {
                log.borrow_mut().push(*i)
            })
            .detach();
            window.focus(&dropdown.focus_handle(cx), cx);
        });
        (dropdown, cx, picked)
    }

    #[gpui::test]
    fn it_is_a_combo_box_named_by_its_owner_showing_the_pick(cx: &mut TestAppContext) {
        let (_, cx, _) = mics(cx);
        let tree = a11y_tree::tree(cx);
        let combo = tree.one("ComboBox");
        assert_eq!(combo.label.as_deref(), Some("Microphone"));
        assert_eq!(combo.value.as_deref(), Some(MICS[0]));
        assert!(
            tree.with_role("ListBox").is_empty(),
            "closed: no list drawn"
        );
    }

    #[gpui::test]
    fn an_option_that_cant_be_picked_says_so(cx: &mut TestAppContext) {
        let (dropdown, cx, _) = mics(cx);
        cx.update(|_, cx| {
            dropdown.update(cx, |d, cx| {
                let mut options = MICS.map(DropdownOption::new).to_vec();
                options[1].enabled = false;
                d.set_options(options, Some(0), cx);
            })
        });
        cx.simulate_keystrokes("down");
        let tree = a11y_tree::tree(cx);
        let options = tree.with_role("ListBoxOption");
        let disabled: Vec<_> = options.iter().map(|o| o.disabled).collect();
        assert_eq!(disabled, [false, true, false]);
    }

    #[gpui::test]
    fn the_keys_open_it_move_and_pick(cx: &mut TestAppContext) {
        let (dropdown, cx, picked) = mics(cx);
        cx.simulate_keystrokes("down");
        let tree = a11y_tree::tree(cx);
        let list = tree.one("ListBox");
        let options = tree.children_of(list);
        assert_eq!(options.len(), 3);
        assert!(options.iter().all(|o| o.role == "ListBoxOption"));
        assert_eq!(
            tree.active.as_deref(),
            Some(options[0].key.as_str()),
            "the highlighted option is announced as focused"
        );

        cx.simulate_keystrokes("down enter");
        assert_eq!(*picked.borrow(), [1]);
        cx.update(|_, cx| assert!(!dropdown.read(cx).model.is_open()));
    }

    /// Whether option `i` is seen in the open list, all of it.
    fn sees(cx: &mut VisualTestContext, i: usize) -> bool {
        cx.run_until_parked();
        let list = cx.debug_bounds("options").unwrap();
        let option = cx.debug_bounds(format!("option-{i}").leak()).unwrap();
        option.top() >= list.top() && option.bottom() <= list.bottom()
    }

    #[gpui::test]
    fn a_long_list_scrolls_along_with_the_keys(cx: &mut TestAppContext) {
        let (dropdown, cx, _) = mics(cx);
        cx.simulate_resize(size(px(400.0), px(800.0)));
        let many = |picked, cx: &mut VisualTestContext| {
            let named = |i| DropdownOption::new(format!("{i}"));
            cx.update(|_, cx| {
                dropdown.update(cx, |d, cx| {
                    d.set_options((0..40).map(named).collect(), Some(picked), cx)
                })
            });
        };
        many(0, cx);
        cx.simulate_keystrokes("down");
        assert!(sees(cx, 0) && !sees(cx, 20), "the test needs too many");
        // The pointer lies on it meanwhile, which changes nothing.
        let on_it = cx.debug_bounds("option-3").unwrap().center();
        cx.simulate_mouse_move(on_it, None, Modifiers::default());
        for i in 4..40 {
            cx.simulate_keystrokes("down");
            assert!(sees(cx, i), "{i}, going down");
        }
        cx.simulate_keystrokes("home");
        assert!(sees(cx, 0));
        cx.simulate_keystrokes("end");
        assert!(sees(cx, 39));
        cx.simulate_keystrokes("2 5");
        assert!(sees(cx, 25), "typed");
        cx.simulate_keystrokes("escape");

        // It opens where the picked one is.
        many(30, cx);
        cx.simulate_keystrokes("down");
        assert!(sees(cx, 30));
    }

    #[gpui::test]
    fn escape_closes_it_without_picking(cx: &mut TestAppContext) {
        let (dropdown, cx, picked) = mics(cx);
        cx.simulate_keystrokes("down down escape");
        cx.update(|_, cx| {
            let d = dropdown.read(cx);
            assert!(!d.model.is_open());
            assert_eq!(d.model.selected(), Some(0));
        });
        assert!(picked.borrow().is_empty());
    }

    #[gpui::test]
    fn tabbing_away_closes_it(cx: &mut TestAppContext) {
        let (dropdown, cx, picked) = mics(cx);
        cx.simulate_keystrokes("down down tab");
        cx.update(|_, cx| assert!(!dropdown.read(cx).model.is_open()));
        assert!(picked.borrow().is_empty());
    }

    #[gpui::test]
    fn typing_jumps_to_an_option(cx: &mut TestAppContext) {
        let (_, cx, picked) = mics(cx);
        cx.simulate_keystrokes("m enter");
        assert_eq!(*picked.borrow(), [2]);
    }

    #[gpui::test]
    fn a_press_on_it_closes_the_list_for_good(cx: &mut TestAppContext) {
        let (_, cx, picked) = mics(cx);
        let at = gpui::point(px(40.0), px(16.0));
        assert_eq!(crate::menu_button_tests::problem_with(cx, at), None);
        assert!(picked.borrow().is_empty());
    }
}
