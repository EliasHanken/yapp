//! Windows' list of what starts when a person signs in: a value for each program in the `Run`
//! key of that person's own registry
//! (<https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys>).
//! Beside it Windows keeps what was turned off in Settings › Apps › Startup and in Task
//! Manager. Microsoft doesn't document that key, so YAPP only reads it, and what it can't
//! read counts as on.
#![allow(unsafe_code)] // Registry calls; each block says why it is sound.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, w};

use super::{BY_ITSELF, StartList, Starts};

/// Both lists are below it.
const REAL: &str = r"Software\Microsoft\Windows\CurrentVersion";
/// The variable that names another place for the lists, below the person's own registry: a
/// debug build offers this only with it, so no build folder ends up in someone's startup.
const TEST: &str = "YAPP_TEST_STARTUP";
/// Longer than any value looked at here: a path has at most 32767 letters.
const LONGEST: usize = 32 * 1024;

pub(super) struct List {
    run: HSTRING,
    turned_off: HSTRING,
    /// What starts this YAPP.
    command: String,
}

/// The list of whoever runs YAPP.
pub(super) fn list() -> Option<List> {
    let below = match cfg!(debug_assertions) {
        true => std::env::var(TEST).ok().filter(|name| !name.is_empty())?,
        false => REAL.to_owned(),
    };
    let exe = std::env::current_exe().ok()?;
    Some(List::new(&below, exe.to_str()?))
}

impl List {
    fn new(below: &str, exe: &str) -> List {
        List {
            run: format!(r"{below}\Run").into(),
            turned_off: format!(r"{below}\Explorer\StartupApproved\Run").into(),
            command: format!("\"{exe}\" {BY_ITSELF}"),
        }
    }
}

impl StartList for List {
    fn starts(&self) -> Starts {
        // Another YAPP's, in another folder, isn't this one's.
        let ours: Vec<u8> = (self.command.encode_utf16().chain([0]))
            .flat_map(u16::to_le_bytes)
            .collect();
        if read(&self.run, RRF_RT_REG_SZ) != Some(ours) {
            return Starts::No;
        }
        // The first byte is odd for what is turned off; what follows is since when.
        match read(&self.turned_off, RRF_RT_REG_BINARY) {
            Some(said) if said.first().is_some_and(|first| first & 1 == 1) => Starts::OffInWindows,
            _ => Starts::Yes,
        }
    }

    fn choose(&self, on: bool) -> Result<(), String> {
        let done = match on {
            true => write(&self.run, &self.command),
            false => remove(&self.run),
        };
        match done.ok() {
            Err(_) if !on && done == ERROR_FILE_NOT_FOUND => Ok(()),
            done => done.map_err(|e| e.message()),
        }
    }
}

/// YAPP's value in `key`, if there is one of this kind.
fn read(key: &HSTRING, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let mut value = vec![0_u8; LONGEST];
    let mut length = LONGEST as u32;
    // SAFETY: the names end in a 0, and Windows writes at most `length` bytes into `value`,
    // which has that many.
    let done = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("YAPP"),
            kind,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut length),
        )
    };
    value.truncate(length as usize);
    done.is_ok().then_some(value)
}

/// Make YAPP's value in `key` this text, and `key` too if it isn't there.
fn write(key: &HSTRING, text: &str) -> WIN32_ERROR {
    let text = HSTRING::from(text);
    let REG_VALUE_TYPE(kind) = REG_SZ;
    let length = (text.len() + 1) * size_of::<u16>();
    // SAFETY: the names end in a 0, and so does `text`, which has `length` bytes with it.
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key,
            w!("YAPP"),
            kind,
            Some(text.as_ptr().cast()),
            length as u32,
        )
    }
}

fn remove(key: &HSTRING) -> WIN32_ERROR {
    // SAFETY: the names end in a 0.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, w!("YAPP")) }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Registry::{REG_BINARY, RegDeleteTreeW};

    use super::*;

    /// Lists of the test's own, gone with it: never the ones Windows reads.
    struct Own {
        below: HSTRING,
        list: List,
    }

    impl Own {
        fn new(name: &str) -> Own {
            let below = format!(r"Software\YAPP-test-{}-{name}", std::process::id());
            Own {
                list: List::new(&below, r"C:\Some where\YAPP.exe"),
                below: below.into(),
            }
        }

        /// As Windows notes it when it's turned off (3) or on (2) in its settings.
        fn windows_says(&self, first: u8) {
            let said = [first, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
            let REG_VALUE_TYPE(kind) = REG_BINARY;
            // SAFETY: the names end in a 0, and `said` has as many bytes as are named.
            let done = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    &self.list.turned_off,
                    w!("YAPP"),
                    kind,
                    Some(said.as_ptr().cast()),
                    said.len() as u32,
                )
            };
            done.ok().expect("noted");
        }
    }

    impl Drop for Own {
        fn drop(&mut self) {
            // SAFETY: the name ends in a 0, and the key is this test's.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &self.below) };
        }
    }

    #[test]
    fn chosen_it_is_on_the_list_with_its_path_in_quotes_and_off_it_is_gone() {
        let own = Own::new("chosen");
        assert_eq!(own.list.starts(), Starts::No, "until it's chosen");
        own.list.choose(false).expect("nothing to take off");
        own.list.choose(true).expect("on the list");
        assert_eq!(own.list.starts(), Starts::Yes);
        assert_eq!(
            own.list.command,
            "\"C:\\Some where\\YAPP.exe\" --started-by-windows"
        );
        own.list.choose(false).expect("off the list");
        assert_eq!(own.list.starts(), Starts::No);
        assert_eq!(read(&own.list.run, RRF_RT_REG_SZ), None);
    }

    #[test]
    fn turned_off_in_windows_it_stays_off() {
        let own = Own::new("windows");
        own.list.choose(true).expect("on the list");
        own.windows_says(3);
        assert_eq!(own.list.starts(), Starts::OffInWindows);
        own.list.choose(false).expect("off the list");
        own.list.choose(true).expect("on it again");
        assert_eq!(
            own.list.starts(),
            Starts::OffInWindows,
            "Windows' switch wins"
        );
        own.windows_says(2);
        assert_eq!(own.list.starts(), Starts::Yes);
    }

    #[test]
    fn another_yapp_on_the_list_isnt_this_one() {
        let own = Own::new("another");
        own.list.choose(true).expect("on the list");
        let here = List {
            command: r#""D:\YAPP.exe" --started-by-windows"#.into(),
            ..List::new(&own.below.to_string(), "")
        };
        assert_eq!(here.starts(), Starts::No);
    }
}
