//! Windows: settings that the browser in WebView2 has, and gives no program a way to set. It
//! reads them from two files of its own in the game's folder as it starts, so they're put
//! there before that. The rest of the files is the browser's and stays as it is.
//!
//! trial/run.py tells whether a browser heeds them: one that doesn't know them any more says
//! nothing.
//!
//! And [`other`]: whether those that can be set in the ordinary way are as we want them.

use std::path::Path;
use std::{fs, io};

use serde_json::{Map, Value, json};

/// Set them for the browser that keeps its things in `folder`. It mustn't be running.
pub fn write(folder: &Path) -> io::Result<()> {
    let browser = folder.join("EBWebView");
    // No file picker, for a press either.
    let picker = ["select_file_dialogs", "allowed"];
    set(&browser.join("Local State"), picker, json!(false))?;
    // A call goes through the proxy, which leads nowhere, or not at all.
    let calls = ["webrtc", "ip_handling_policy"];
    let proxied = json!("disable_non_proxied_udp");
    set(&browser.join("Default").join("Preferences"), calls, proxied)
}

/// The first setting that isn't as it should be, of those the web view `says` it has. `open` is
/// for the trial without the wall that these are: the browser's own round the page is there then.
pub fn other(says: &[(&'static str, bool)], open: bool) -> Option<&'static str> {
    let differs = says.iter().find(|&&(name, on)| {
        on != match name {
            "scripts" | "messages" => true,
            "status" | "menus" | "tools" | "zoom" | "keys" => open,
            _ => false,
        }
    });
    differs.map(|(name, _)| *name)
}

fn set(file: &Path, [group, name]: [&str; 2], value: Value) -> io::Result<()> {
    let now = match fs::read(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        now => now.unwrap_or_default(),
    };
    // The browser starts anew from a file it can't read, and so does this.
    let mut all: Map<String, Value> = serde_json::from_slice(&now).unwrap_or_default();
    let group = all.entry(group).or_insert_with(|| json!({}));
    if !group.is_object() {
        *group = json!({});
    }
    group[name] = value;
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, serde_json::to_vec(&all)?)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn one_that_is_another_way_is_found() {
        let ours = [
            ("scripts", true),
            ("messages", true),
            ("tools", false),
            ("autofill", false),
        ];
        assert_eq!(other(&ours, false), None);
        assert_eq!(other(&ours, true), Some("tools"));
        for at in 0..ours.len() {
            let mut says = ours;
            says[at].1 = !says[at].1;
            assert_eq!(other(&says, false), Some(ours[at].0));
        }
        assert_eq!(other(&[("a new one", true)], true), Some("a new one"));
    }

    #[test]
    fn they_are_set_and_the_rest_stays() {
        let name = format!("yapp-game-settings-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let calls = folder.join("EBWebView/Default/Preferences");
        let read =
            |file: &Path| -> Value { serde_json::from_slice(&fs::read(file).unwrap()).unwrap() };

        write(&folder).unwrap();
        let state = read(&folder.join("EBWebView/Local State"));
        assert_eq!(state, json!({"select_file_dialogs": {"allowed": false}}));
        let ours = json!({"webrtc": {"ip_handling_policy": "disable_non_proxied_udp"}});
        assert_eq!(read(&calls), ours);

        // As the browser leaves it, with ours set back.
        let theirs = r#"{"zoom": 1, "webrtc": {"ip_handling_policy": "default", "x": [2]}}"#;
        fs::write(&calls, theirs).unwrap();
        write(&folder).unwrap();
        let both = json!({"zoom": 1, "webrtc": {"ip_handling_policy": "disable_non_proxied_udp", "x": [2]}});
        assert_eq!(read(&calls), both);

        for broken in ["", "{\"webrtc\": ", "[]", "{\"webrtc\": 7}"] {
            fs::write(&calls, broken).unwrap();
            write(&folder).unwrap();
            assert_eq!(read(&calls), ours, "{broken}");
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
