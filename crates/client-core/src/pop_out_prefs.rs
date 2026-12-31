//! Where a tile popped out of a call floats, on this device: the corner of the screen it
//! was last left in, how wide it was made, and on which display.

use serde::{Deserialize, Serialize};

use crate::client::ClientHandle;

const KEY: &str = "pop_out";

/// A corner of a display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PopOutPrefs {
    pub corner: Corner,
    /// How wide it is, in points. The app keeps it within what a tile may be.
    pub width: u32,
    /// The same for a screen or window someone shares, which has more to read on it.
    pub share_width: u32,
    /// The display it was on, as the system names it; `None` for the one YAPP is on.
    pub display: Option<String>,
}

impl Default for PopOutPrefs {
    fn default() -> Self {
        PopOutPrefs {
            corner: Corner::default(),
            width: 320,
            share_width: 640,
            display: None,
        }
    }
}

impl PopOutPrefs {
    /// As stored: what a newer or older build didn't write takes its default, and anything
    /// unreadable is the defaults.
    fn parse(stored: Option<&str>) -> PopOutPrefs {
        stored
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_default()
    }
}

impl ClientHandle {
    /// Where the next tile popped out goes (the defaults until one was moved or resized).
    pub fn pop_out_prefs(&self) -> PopOutPrefs {
        let stored = self.shared.cache.pref(KEY).ok().flatten();
        PopOutPrefs::parse(stored.as_deref())
    }

    /// Keep where a popped-out tile was left. Not waited for: it's said while a window is
    /// being dragged, and the last one said wins.
    pub fn set_pop_out_prefs(&self, prefs: &PopOutPrefs) {
        let kept = serde_json::to_string(prefs)
            .map_err(|e| e.to_string())
            .and_then(|json| (self.shared.cache.queue_pref(KEY, &json)).map_err(|e| e.to_string()));
        if let Err(e) = kept {
            tracing::warn!(error = %e, "couldn't keep where a popped-out tile was left");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_starts_bottom_right_at_320_until_it_was_moved() {
        let new = PopOutPrefs {
            corner: Corner::BottomRight,
            width: 320,
            share_width: 640,
            display: None,
        };
        for stored in [
            None,
            Some("[1]"),
            Some("{}"),
            Some(r#"{"later":1}"#),
            Some(r#"{"corner":"middle"}"#),
        ] {
            assert_eq!(PopOutPrefs::parse(stored), new, "{stored:?}");
        }
    }

    #[test]
    fn where_it_was_left_is_read_back() {
        let left = PopOutPrefs {
            corner: Corner::TopLeft,
            width: 480,
            share_width: 1200,
            display: Some("37D8832A-2D66-02CA-B9F7-8F30A301B230".to_owned()),
        };
        let json = serde_json::to_string(&left).unwrap();
        assert_eq!(PopOutPrefs::parse(Some(&json)), left);
        assert_eq!(
            PopOutPrefs::parse(Some(r#"{"corner":"top_right"}"#)),
            PopOutPrefs {
                corner: Corner::TopRight,
                ..PopOutPrefs::default()
            },
            "a part of it"
        );
    }
}
