//! Which key types what. The system takes a combination by the key's place on the
//! keyboard, people know it by what's printed on it, and GPUI reports what it types: with
//! Shift held, ⇧⌘2 arrives as ⌘" on a Norwegian keyboard and ⌘@ on an American one.

use crate::{Combination, Modifiers};

/// A key's place on the keyboard, by the system's number for it: macOS's or Windows'
/// virtual key codes.
pub type Place = u16;

/// What each key types, alone and with Shift.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layout {
    plain: Vec<(Place, String)>,
    shifted: Vec<(Place, String)>,
}

/// Keys that are in the same place on every keyboard, by GPUI's names; Windows' numbers
/// for them are in [`windows_fixed`].
const FIXED: [(&str, Place); 28] = [
    ("space", 49),
    ("enter", 36),
    ("tab", 48),
    ("backspace", 51),
    ("delete", 117),
    ("home", 115),
    ("end", 119),
    ("pageup", 116),
    ("pagedown", 121),
    ("left", 123),
    ("right", 124),
    ("down", 125),
    ("up", 126),
    ("f1", 122),
    ("f2", 120),
    ("f3", 99),
    ("f4", 118),
    ("f5", 96),
    ("f6", 97),
    ("f7", 98),
    ("f8", 100),
    ("f9", 101),
    ("f10", 109),
    ("f11", 103),
    ("f12", 111),
    ("f13", 105),
    ("f14", 107),
    ("f15", 113),
];

/// The American keyboard, for when the system says nothing: each key's place (Windows'
/// is [`windows_place`]), what it types, and with Shift.
const US: [(Place, char, char); 47] = [
    (0, 'a', 'A'),
    (1, 's', 'S'),
    (2, 'd', 'D'),
    (3, 'f', 'F'),
    (4, 'h', 'H'),
    (5, 'g', 'G'),
    (6, 'z', 'Z'),
    (7, 'x', 'X'),
    (8, 'c', 'C'),
    (9, 'v', 'V'),
    (11, 'b', 'B'),
    (12, 'q', 'Q'),
    (13, 'w', 'W'),
    (14, 'e', 'E'),
    (15, 'r', 'R'),
    (16, 'y', 'Y'),
    (17, 't', 'T'),
    (18, '1', '!'),
    (19, '2', '@'),
    (20, '3', '#'),
    (21, '4', '$'),
    (22, '6', '^'),
    (23, '5', '%'),
    (24, '=', '+'),
    (25, '9', '('),
    (26, '7', '&'),
    (27, '-', '_'),
    (28, '8', '*'),
    (29, '0', ')'),
    (30, ']', '}'),
    (31, 'o', 'O'),
    (32, 'u', 'U'),
    (33, '[', '{'),
    (34, 'i', 'I'),
    (35, 'p', 'P'),
    (37, 'l', 'L'),
    (38, 'j', 'J'),
    (39, '\'', '"'),
    (40, 'k', 'K'),
    (41, ';', ':'),
    (42, '\\', '|'),
    (43, ',', '<'),
    (44, '/', '?'),
    (45, 'n', 'N'),
    (46, 'm', 'M'),
    (47, '.', '>'),
    (50, '`', '~'),
];

impl Layout {
    /// What `types` says the key in each of `places` types, alone and (`true`) with
    /// Shift; the American keyboard if it says nothing at all.
    pub fn from_keys(
        places: impl Iterator<Item = Place> + Clone,
        types: impl Fn(Place, bool) -> Option<String>,
    ) -> Layout {
        let read = |shift| {
            (places.clone())
                .filter_map(|place| Some((place, types(place, shift)?)))
                .filter(|(_, typed)| !typed.trim().is_empty())
                .collect::<Vec<_>>()
        };
        let layout = Layout {
            plain: read(false),
            shifted: read(true),
        };
        match layout.plain.is_empty() {
            true => Layout::us(),
            false => layout,
        }
    }

    /// The American keyboard.
    pub fn us() -> Layout {
        let place = |key: &(Place, char, char)| match cfg!(windows) {
            true => windows_place(key.1),
            false => key.0,
        };
        let side = |pick: fn(&(Place, char, char)) -> char| {
            US.iter()
                .map(|key| (place(key), pick(key).to_string()))
                .collect()
        };
        Layout {
            plain: side(|k| k.1),
            shifted: side(|k| k.2),
        }
    }

    /// Where the key named `key` is.
    pub fn place(&self, key: &str) -> Option<Place> {
        let fixed = match cfg!(windows) {
            true => windows_fixed(key),
            false => FIXED.iter().find(|(name, _)| *name == key).map(|f| f.1),
        };
        fixed.or_else(|| find(&self.plain, key))
    }

    /// The keys behind what GPUI reported as pressed: named by what the key types on
    /// its own, with Shift said if it was held. `None` for a key it doesn't know.
    pub fn pressed(&self, modifiers: Modifiers, key: &str) -> Option<Combination> {
        let named = |modifiers, key: &str| Combination {
            modifiers,
            key: key.to_owned(),
        };
        if self.place(key).is_some() {
            return Some(named(modifiers, key));
        }
        let place = find(&self.shifted, key)?;
        let (_, plain) = self.plain.iter().find(|(p, _)| *p == place)?;
        let held = Modifiers {
            shift: true,
            ..modifiers
        };
        Some(named(held, plain))
    }

    /// `combination` as keys on this layout: "2" on a French keyboard is typed with
    /// Shift, on the key that types "é" on its own.
    pub fn place_of(&self, combination: &Combination) -> Option<Place> {
        let key = combination.key.as_str();
        self.place(key).or_else(|| {
            combination
                .modifiers
                .shift
                .then(|| find(&self.shifted, key))
                .flatten()
        })
    }
}

/// Where Windows has the key that types `plain` on an American keyboard: letters and
/// digits go by their own characters, the others by numbers of Windows'.
fn windows_place(plain: char) -> Place {
    match plain {
        ';' => 0xBA,
        '=' => 0xBB,
        ',' => 0xBC,
        '-' => 0xBD,
        '.' => 0xBE,
        '/' => 0xBF,
        '`' => 0xC0,
        '[' => 0xDB,
        '\\' => 0xDC,
        ']' => 0xDD,
        '\'' => 0xDE,
        _ => plain.to_ascii_uppercase() as Place,
    }
}

/// [`FIXED`], as Windows has them.
fn windows_fixed(key: &str) -> Option<Place> {
    Some(match key {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" => 0x0D,
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "delete" => 0x2E,
        // F1 to F24, one after the other.
        _ => {
            let number: Place = key.strip_prefix('f')?.parse().ok()?;
            return (1..=24).contains(&number).then_some(0x6F + number);
        }
    })
}

fn find(side: &[(Place, String)], key: &str) -> Option<Place> {
    side.iter()
        .find(|(_, typed)| typed.eq_ignore_ascii_case(key))
        .map(|(place, _)| *place)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD: Modifiers = Modifiers {
        command: true,
        control: false,
        alt: false,
        shift: false,
    };

    /// A few keys of a layout: place, alone, with Shift.
    fn layout(keys: &'static [(Place, &'static str, &'static str)]) -> Layout {
        Layout::from_keys(0..=50, |place, shift| {
            let key = keys.iter().find(|k| k.0 == place)?;
            Some(if shift { key.2 } else { key.1 }.to_owned())
        })
    }

    #[test]
    fn what_shift_makes_of_a_key_is_that_key_with_shift() {
        let norwegian = layout(&[(19, "2", "\""), (0, "a", "A"), (41, "ø", "Ø")]);
        for (layout, reported) in [(Layout::us(), "@"), (norwegian, "\"")] {
            let pressed = layout.pressed(CMD, reported).unwrap();
            assert_eq!(pressed.to_string(), "cmd-shift-2");
            assert_eq!(layout.place_of(&pressed), layout.place("2"));
        }
    }

    #[test]
    fn letters_and_function_keys_keep_the_shift_gpui_reports() {
        let shift = Modifiers { shift: true, ..CMD };
        let us = Layout::us();
        assert_eq!(us.pressed(shift, "a").unwrap().to_string(), "cmd-shift-a");
        assert_eq!(us.pressed(shift, "f5").unwrap().to_string(), "cmd-shift-f5");
        assert_eq!(us.pressed(CMD, "2").unwrap().to_string(), "cmd-2");
        assert_eq!(us.pressed(CMD, "§"), None);
    }

    #[test]
    fn a_letter_is_found_where_this_keyboard_has_it() {
        let french = layout(&[(12, "a", "A"), (0, "q", "Q"), (19, "é", "2")]);
        assert_eq!(french.place("a"), Some(12));
        let suggested: Combination = "cmd-shift-2".parse().unwrap();
        assert_eq!(
            french.place_of(&suggested),
            Some(19),
            "the same key as elsewhere"
        );
    }

    #[test]
    fn a_silent_system_means_the_american_keyboard() {
        assert_eq!(Layout::from_keys(0..=50, |_, _| None), Layout::us());
    }

    /// As Windows' own list has them (learn.microsoft.com, "Virtual-Key Codes").
    #[test]
    fn windows_has_keys_by_numbers_of_its_own() {
        let typed = [
            ('a', 0x41),
            ('z', 0x5A),
            ('0', 0x30),
            ('2', 0x32),
            (';', 0xBA),
            ('-', 0xBD),
            ('`', 0xC0),
            ('\'', 0xDE),
        ];
        for (typed, place) in typed {
            assert_eq!(windows_place(typed), place, "{typed}");
        }
        let named = [("space", 0x20), ("left", 0x25), ("f1", 0x70), ("f24", 0x87)];
        for (key, place) in named {
            assert_eq!(windows_fixed(key), Some(place), "{key}");
        }
        for key in ["f", "f0", "f25", "2", "escape"] {
            assert_eq!(windows_fixed(key), None, "{key}");
        }
    }

    #[test]
    fn no_two_keys_of_the_american_keyboard_share_a_place_on_windows() {
        let mut places: Vec<_> = US.iter().map(|key| windows_place(key.1)).collect();
        places.sort_unstable();
        places.dedup();
        assert_eq!(places.len(), US.len());
    }
}
