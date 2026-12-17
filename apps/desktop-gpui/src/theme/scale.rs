//! The named scales every view sizes itself by: spacing, corner radii, type sizes and
//! the shell's measurements. Small, dense and calm: 13 px body text, 6–8 px corners,
//! 28 px icon buttons, a 44 px header.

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
    /// Pills, tags, shortcut hints.
    pub xs: f32,
    /// Rows, icon buttons, menu items.
    pub sm: f32,
    /// Buttons, fields, menus, toasts.
    pub md: f32,
    /// Dialogs.
    pub lg: f32,
    /// The composer.
    pub xl: f32,
}

pub const RADIUS: Radius = Radius {
    xs: 4.0,
    sm: 6.0,
    md: 8.0,
    lg: 10.0,
    xl: 12.0,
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
    caption: 11.5,
    small: 12.0,
    body: 13.0,
    title: 15.0,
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
    pub message_group_gap: f32,
    /// A square icon-only button.
    pub icon_button: f32,
    /// An icon in a button or a row.
    pub icon: f32,
}

pub const LAYOUT: Layout = Layout {
    rail_width: 56.0,
    rail_tile: 36.0,
    sidebar_width: 236.0,
    inspector_width: 264.0,
    header_height: 44.0,
    avatar_size: 28.0,
    message_group_gap: 16.0,
    icon_button: 28.0,
    icon: 15.0,
};

// Type and corners grow with their names, checked as the app compiles.
const _: () =
    assert!(SIZE.caption < SIZE.small && SIZE.small < SIZE.body && SIZE.body < SIZE.title);
const _: () = assert!(
    RADIUS.xs < RADIUS.sm
        && RADIUS.sm < RADIUS.md
        && RADIUS.md < RADIUS.lg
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
