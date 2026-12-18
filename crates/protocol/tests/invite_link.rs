#![allow(clippy::unwrap_used)]

use yapp_protocol::invite::{InviteLink, is_loopback, link, parse};

#[test]
fn links_are_the_server_origin_then_the_code() {
    assert_eq!(
        link("http://127.0.0.1:7171/", "yapp_i_abc-_9"),
        "http://127.0.0.1:7171/i/yapp_i_abc-_9"
    );
}

#[test]
fn a_pasted_link_or_bare_code_is_understood() {
    assert_eq!(
        parse("  http://127.0.0.1:7171/i/yapp_i_abc-_9 \n"),
        Some(InviteLink {
            server: Some("http://127.0.0.1:7171".into()),
            code: "yapp_i_abc-_9".into(),
        })
    );
    assert_eq!(
        parse("yapp_i_abc"),
        Some(InviteLink {
            server: None,
            code: "yapp_i_abc".into(),
        })
    );
    for junk in [
        "",
        "hello",
        "http://x/i/",
        "http://x/i/yapp_i_",
        "yapp_i_a b",
        "yapp_s_abc",
    ] {
        assert_eq!(parse(junk), None, "{junk:?}");
    }
}

#[test]
fn a_link_to_this_computer_is_told_apart() {
    for local in [
        "http://127.0.0.1:7292",
        "http://127.8.9.10",
        "http://localhost:7171",
        "HTTP://LOCALHOST",
        "http://app.localhost",
        "http://[::1]:7171",
    ] {
        assert!(is_loopback(local), "{local}");
    }
    for elsewhere in [
        "https://chat.example.org",
        "https://host.tail1.ts.net",
        "http://10.0.0.5:7171",
        "http://[fd7a:115c:a1e0::1]:7171",
        "https://localhost.example.org",
    ] {
        assert!(!is_loopback(elsewhere), "{elsewhere}");
    }
}

#[test]
fn the_app_link_names_the_host_and_the_code() {
    use yapp_protocol::invite::app_link;
    assert_eq!(
        app_link("https://chat.example.org", "yapp_i_abc").as_deref(),
        Some("yapp://invite/chat.example.org/yapp_i_abc")
    );
    assert_eq!(
        app_link("http://127.0.0.1:7171/", "yapp_i_abc").as_deref(),
        Some("yapp://invite/127.0.0.1:7171/yapp_i_abc")
    );
    for bad in [
        "chat.example.org",
        "ftp://chat.example.org",
        "https://",
        "https://chat.example.org/path",
        "https://user@chat.example.org",
        "https://chat.example.org?x=1",
        // The app takes a scheme-less host as https unless it's loopback: an http server
        // elsewhere (a LAN or tailnet dev box) would get a link the app can't open.
        "http://chat.example.org",
        "http://192.168.1.5:7171",
    ] {
        assert_eq!(app_link(bad, "yapp_i_abc"), None, "{bad}");
    }
}
