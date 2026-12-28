//! The page (games/chess) as it comes with the server's program.

use crate::Page;

/// The file of the page called this, with its name.
macro_rules! file {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("../../../../games/chess/", $name)),
        )
    };
}

pub const PAGE: Page = Page {
    app: "yapp.chess",
    note: include_str!("../../../../games/chess/yapp-game.toml"),
    files: &[
        file!("README.md"),
        file!("board.js"),
        file!("grain.js"),
        file!("index.html"),
        file!("page.js"),
        file!("places.js"),
        file!("premoves.js"),
        file!("settings.js"),
        file!("state.js"),
        file!("style.css"),
        file!("words.js"),
    ],
};
