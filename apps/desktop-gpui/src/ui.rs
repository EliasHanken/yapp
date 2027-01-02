//! YAPP's component kit (#140): the small pieces every page is built from, in the
//! Workbench look. Each takes the [`Theme`](crate::theme::Theme) and returns an element
//! the caller finishes (`.on_click`, a role, an accessible name), so views stay thin.
//!
//! Which to reach for:
//! - [`focus::reachable`]: make a control reachable by Tab without clicks moving focus.
//! - `fitting`: a row that says less where there's less room.
//! - `gliding`: what marks the chosen one in a row, gliding to the next.
//! - `in_view`: a dialog's parts, scrolled to as the keys come into them.
//! - `over_buttons`: a dialog's parts, which scroll in a low window, over its buttons.
//! - [`icon_button`]: an action shown as an icon, with a tooltip and its shortcut.
//! - [`button`]: an action in words: primary, secondary, ghost or danger.
//! - [`check_box`]: the box of a choice that is on or off.
//! - `choice`: one of a few small things to pick, with a ring round the chosen one.
//! - `closed_up`: names in a line, with no gap after one that is cut.
//! - `day_grid`: a month to pick a day in, by the keys too.
//! - [`grid`]: things to pick from in rows or columns, walked with the arrows.
//! - `list`: one line for each thing, in columns, with groups, a tree, and what's done on hover.
//! - [`row`]: one entry in a list: an icon, a label, something at the end.
//! - [`section_label`]: the small heading over a group of rows.
//! - [`say`]: what a screen reader says by itself, politely or at once.
//! - `scrollbar`: whatever scrolls up and down, with its bar.
//! - `scroll_keys`: the arrows and Page Up and Page Down, for words that scroll.
//! - `press`: a button's box, which gives as it's pressed.
//! - [`property_row`]: a key and its value, as in a call's details.
//! - [`menu`]: a list of actions that opens from a button or (later) a right click.
//! - `cut`: shapes in the colour of what they lie on, and the test that they are.
//! - `sheet`: the page, round at its corners on the window's ground.
//! - [`steady`]: a button that turns up under the pointer and must not be hit by accident.
//! - [`toast`]: "Done. Undo" after a reversible action.
//! - [`empty_state`]: what a page shows when it has nothing to show.
//! - [`load_failed`]: what a page shows when it couldn't load, with Try again.
//! - [`waiting`]: the empty place of what's on its way, and the word "Loading…": neither says
//!   anything if it comes soon.
//! - [`note`]: a sentence that explains, which a screen reader finds too.
//! - [`problem`]: why something didn't work, which a screen reader says too.
//! - [`pill`]: a count badge or a small tag.
//! - [`above`]: a card over what it belongs to, no higher than there's room for.
//! - [`avatar`]: a picture's sizes, with the status badge on its corner.
//! - [`shortcut`]: a key combination in words, for hints.
//! - [`keycap`]: a key in a small frame, beside what it does.
//! - [`tooltip`]: the hint that appears over a control.
//! - [`qr_code`]: a QR code drawn as squares on white.

pub(crate) mod above;
pub mod avatar;
pub mod button;
pub(crate) mod card_parts;
pub mod check_box;
pub(crate) mod choice;
pub(crate) mod closed_up;
pub(crate) mod cut;
pub(crate) mod day_grid;
pub mod empty_state;
pub(crate) mod fitting;
pub mod focus;
pub(crate) mod gliding;
pub mod grid;
pub(crate) mod grows;
pub mod icon_button;
pub(crate) mod in_view;
pub mod keycap;
pub(crate) mod keys_to;
pub(crate) mod list;
pub mod load_failed;
pub mod look;
pub mod menu;
pub mod note;
pub(crate) mod over_buttons;
pub mod pill;
pub(crate) mod press;
pub mod problem;
pub mod property_row;
pub mod qr_code;
pub mod row;
pub mod save_bar;
pub mod say;
pub(crate) mod scroll_keys;
pub(crate) mod scrollbar;
pub mod section_label;
pub(crate) mod shapes;
pub(crate) mod sheet;
pub mod shortcut;
pub(crate) mod slider;
pub mod steady;
pub mod switch;
pub mod tabs;
pub mod toast;
pub mod toolbar;
pub mod tooltip;
pub mod waiting;
pub(crate) mod way_back;
