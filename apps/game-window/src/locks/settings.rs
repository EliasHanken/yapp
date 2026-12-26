//! Windows: what the browser in WebView2 is told as it starts. Most are words on its command
//! line ([`words`]). For two it gives no program a way: it reads those from two files of its own
//! in the game's folder, so they're put there before that ([`write`]). The rest of the files is
//! the browser's and stays as it is.
//!
//! trial/run.py tells whether a browser heeds them.

use std::net::SocketAddr;
use std::path::Path;
use std::{fs, io};

use serde_json::{Map, Value, json};

/// The words on its command line. `nowhere`: the proxy that leads there, one of the walls;
/// `quiet`: no sound, and no devices of this computer's.
pub fn words(nowhere: Option<SocketAddr>, quiet: bool) -> String {
    // The first two are wry's own, which naming any takes away.
    let mut words =
        vec!["--disable-features=msWebOOUI,msPdfOOUI,WebBluetooth,WebUSB,Serial,WebHID".to_owned()];
    if let Some(nowhere) = nowhere {
        // No use without internet, or to a single page. A voice may be made on a server.
        for feature in ["notifications", "shared-workers", "speech-api"] {
            words.push(format!("--disable-{feature}"));
        }
        words.push(format!("--proxy-server=http://{nowhere}"));
        // Chromium leaves this computer's own addresses out of the proxy unless told not to.
        words.push("--proxy-bypass-list=<-loopback>".to_owned());
        words.push("--disable-quic".to_owned());
        words.push("--dns-prefetch-disable".to_owned());
        // A name alone can carry something out, to whoever runs its domain. None is looked up.
        let nothing = format!("MAP * ~NOTFOUND , EXCLUDE {}", nowhere.ip());
        words.push(format!("--host-resolver-rules=\"{nothing}\""));
    }
    if quiet {
        words.push("--mute-audio".to_owned());
        words.push("--use-fake-device-for-media-stream".to_owned());
    }
    words.join(" ")
}

/// Set the two for the browser that keeps its things in `folder`. It mustn't be running.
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
    fn the_proxy_is_the_only_address_there_is() {
        let nowhere = "127.0.0.1:4321".parse().unwrap();
        let walls = words(Some(nowhere), false);
        for word in [
            "--proxy-server=http://127.0.0.1:4321",
            "--proxy-bypass-list=<-loopback>",
            "--host-resolver-rules=\"MAP * ~NOTFOUND , EXCLUDE 127.0.0.1\"",
        ] {
            assert!(walls.contains(word), "{word} in {walls}");
        }
        assert!(!walls.contains("mute"));
        let none = words(None, true);
        assert!(
            !none.contains("proxy") && none.contains("--mute-audio"),
            "{none}"
        );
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
