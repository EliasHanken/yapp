//! The named scales every view sizes itself by: spacing, corner radii, type sizes and
//! the shell's measurements. Calm, with room: 14 px body text, soft corners,
//! round buttons, a 52 px header.

/// The spacing scale, in px, by step: 4, 8, 12, 16, 24.
pub(super) fn space(step: u8) -> f32 {
    match step {
        1 => 4.0,
        2 => 8.0,
        3 => 12.0,
        4 => 16.0,
        _ => 24.0,
    }
}

/// Corner radii, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Radius {
    /// Tags, shortcut hints.
    pub xs: f32,
    /// Rows, menu items.
    pub sm: f32,
    /// Fields, cards, pictures.
    pub md: f32,
    /// Menus: a row's corner and the room round it.
    pub menu: f32,
    /// The page on the window's ground, large cards.
    pub lg: f32,
    /// Dialogs, and you at the foot of the sidebar.
    pub xl: f32,
}

pub const RADIUS: Radius = Radius {
    xs: 6.0,
    sm: 10.0,
    md: 12.0,
    menu: 15.0,
    lg: 18.0,
    xl: 20.0,
};

/// Type sizes, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontSize {
    /// Section labels, timestamps, hints.
    pub caption: f32,
    /// Secondary lines, buttons, menus.
    pub small: f32,
    /// Messages, rows, the header.
    pub body: f32,
    /// A dialog's or page's title.
    pub title: f32,
}

pub const SIZE: FontSize = FontSize {
    caption: 12.0,
    small: 13.0,
    body: 14.0,
    title: 17.0,
};

/// The shell's measurements, in px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub rail_width: f32,
    /// A workspace's tile in the rail.
    pub rail_tile: f32,
    pub sidebar_width: f32,
    pub inspector_width: f32,
    /// The bar across the top of the page, the sidebar and the details panel.
    pub header_height: f32,
    /// A message author's picture.
    pub avatar_size: f32,
    /// The room over the first of someone's messages in a row.
    pub message_group_gap: f32,
    /// A square icon-only button.
    pub icon_button: f32,
    /// An icon in a button or a row.
    pub icon: f32,
}

pub const LAYOUT: Layout = Layout {
    rail_width: 64.0,
    rail_tile: 40.0,
    sidebar_width: 244.0,
    inspector_width: 268.0,
    header_height: 52.0,
    avatar_size: 36.0,
    message_group_gap: 12.0,
    icon_button: 30.0,
    icon: 16.0,
};

// Type and corners grow with their names, checked as the app compiles.
const _: () =
    assert!(SIZE.caption < SIZE.small && SIZE.small < SIZE.body && SIZE.body < SIZE.title);
const _: () = assert!(
    RADIUS.xs < RADIUS.sm
        && RADIUS.sm < RADIUS.md
        && RADIUS.md < RADIUS.menu
        && RADIUS.menu < RADIUS.lg
        && RADIUS.lg < RADIUS.xl
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spacing_follows_the_scale() {
        let steps: Vec<f32> = (1..=6).map(space).collect();
        assert_eq!(steps, [4.0, 8.0, 12.0, 16.0, 24.0, 24.0]);
    }
}
