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

/// A link to a channel (right-click menus, slice 1) takes the invite link's shape, with
/// the channel's id where the code goes, and only for an origin the app can open.
#[test]
fn a_channel_link_names_the_host_and_the_channel() {
    use yapp_domain::ChannelId;
    use yapp_protocol::invite::channel_link;
    let channel = ChannelId::from_uuid(uuid::Uuid::from_u128(
        0x0190_0000_0000_7000_8000_0000_0000_0003,
    ));
    assert_eq!(
        channel_link("https://Chat.example.org/", channel).as_deref(),
        Some("yapp://channel/chat.example.org/01900000-0000-7000-8000-000000000003")
    );
    assert_eq!(
        channel_link("http://127.0.0.1:7292", channel).as_deref(),
        Some("yapp://channel/127.0.0.1:7292/01900000-0000-7000-8000-000000000003")
    );
    for bad in [
        "http://chat.example.org",
        "https://chat.example.org/path",
        "x",
    ] {
        assert_eq!(channel_link(bad, channel), None, "{bad}");
    }
}

#[test]
fn a_message_link_names_the_host_the_channel_and_the_message() {
    use yapp_domain::{ChannelId, MessageId};
    use yapp_protocol::invite::message_link;
    let channel = ChannelId::from_uuid(uuid::Uuid::from_u128(
        0x0190_0000_0000_7000_8000_0000_0000_0003,
    ));
    let message = MessageId::from_uuid(uuid::Uuid::from_u128(
        0x0190_0000_0000_7000_8000_0000_0000_0009,
    ));
    assert_eq!(
        message_link("https://Chat.example.org", channel, message).as_deref(),
        Some(
            "yapp://message/chat.example.org/01900000-0000-7000-8000-000000000003/\
             01900000-0000-7000-8000-000000000009"
        )
    );
    assert_eq!(
        message_link("http://chat.example.org", channel, message),
        None
    );
}

#[test]
fn an_app_link_gives_the_server_and_the_code() {
    use yapp_protocol::invite::{AppInvite, app_link, parse_app_link};
    let invite = |origin: &str, host: &str, code: &str| AppInvite {
        origin: origin.into(),
        host: host.into(),
        code: code.into(),
    };
    for (url, want) in [
        (
            "yapp://invite/chat.example.org/yapp_i_abc-_9",
            invite(
                "https://chat.example.org",
                "chat.example.org",
                "yapp_i_abc-_9",
            ),
        ),
        // A loopback server is http (a dev box); anything else is https.
        (
            "yapp://invite/127.0.0.1:7171/yapp_i_abc",
            invite("http://127.0.0.1:7171", "127.0.0.1:7171", "yapp_i_abc"),
        ),
        (
            "yapp://invite/[::1]:7171/yapp_i_abc",
            invite("http://[::1]:7171", "[::1]:7171", "yapp_i_abc"),
        ),
        (
            "yapp://invite/10.0.0.5:7171/yapp_i_abc",
            invite("https://10.0.0.5:7171", "10.0.0.5:7171", "yapp_i_abc"),
        ),
        // Schemes and host names aren't case sensitive; the host is shown in lower case.
        (
            "YAPP://invite/Chat.Example.ORG/yapp_i_abc",
            invite("https://chat.example.org", "chat.example.org", "yapp_i_abc"),
        ),
        // Some systems hand a URL over with one slash added.
        (
            "yapp://invite/chat.example.org/yapp_i_abc/",
            invite("https://chat.example.org", "chat.example.org", "yapp_i_abc"),
        ),
    ] {
        assert_eq!(parse_app_link(url), Some(want), "{url}");
    }
    // What the invite page links to opens the same server.
    for origin in ["https://chat.example.org", "http://127.0.0.1:7171"] {
        let url = app_link(origin, "yapp_i_abc").unwrap();
        assert_eq!(parse_app_link(&url).unwrap().origin, origin);
    }
}

#[test]
fn anything_else_is_refused() {
    use yapp_protocol::invite::parse_app_link;
    let long_label = format!("yapp://invite/{}.example.org/yapp_i_abc", "a".repeat(64));
    let long_host = format!(
        "yapp://invite/{}example.org/yapp_i_abc",
        "abcdefghi.".repeat(25)
    );
    let long_code = format!("yapp://invite/chat.example.org/yapp_i_{}", "a".repeat(200));
    let mut hostile: Vec<&str> = vec![
        "",
        "yapp://",
        "yapp://invite",
        "yapp://invite/",
        "yapp://invite/chat.example.org",
        "yapp://invite/chat.example.org/",
        "yapp://invite//yapp_i_abc",
        // Only invites, and only in this shape.
        "yapp://join/chat.example.org/yapp_i_abc",
        "yapp://Invite/chat.example.org/yapp_i_abc",
        "yapp:invite/chat.example.org/yapp_i_abc",
        "yapp:/invite/chat.example.org/yapp_i_abc",
        "yapp:///invite/chat.example.org/yapp_i_abc",
        "yappx://invite/chat.example.org/yapp_i_abc",
        "https://chat.example.org/i/yapp_i_abc",
        " yapp://invite/chat.example.org/yapp_i_abc",
        "yapp://invite/chat.example.org/yapp_i_abc ",
        "yapp://invite/chat.example.org/yapp_i_abc/extra",
        "yapp://invite/chat.example.org/x/yapp_i_abc",
        "yapp://invite/chat.example.org/yapp_i_abc//",
        "yapp://invite/evil.example/i/yapp_i_abc",
        // Nothing smuggled after the code.
        "yapp://invite/chat.example.org/yapp_i_abc?next=evil",
        "yapp://invite/chat.example.org/yapp_i_abc#x",
        "yapp://invite/chat.example.org?x=/yapp_i_abc",
        // A host that reads as one server and is another.
        "yapp://invite/user@chat.example.org/yapp_i_abc",
        "yapp://invite/chat.example.org@evil.example/yapp_i_abc",
        "yapp://invite/chat%2Eexample.org/yapp_i_abc",
        "yapp://invite/evil.example%2fchat.example.org/yapp_i_abc",
        "yapp://invite/chat.example.org/yapp_i_%61bc",
        "yapp://invite/evil.example\\chat.example.org/yapp_i_abc",
        "yapp://invite/../yapp_i_abc",
        "yapp://invite/./yapp_i_abc",
        "yapp://invite/chаt.example.org/yapp_i_abc",
        "yapp://invite/chat.example.org\u{202e}/yapp_i_abc",
        "yapp://invite/chat\u{3002}example.org/yapp_i_abc",
        "yapp://invite/chat.example.org\u{0}/yapp_i_abc",
        "yapp://invite/chat.example.org/yapp_i_abc\n",
        "yapp://invite/chat\texample.org/yapp_i_abc",
        "yapp://invite/-chat.example.org/yapp_i_abc",
        "yapp://invite/chat-.example.org/yapp_i_abc",
        "yapp://invite/chat..example.org/yapp_i_abc",
        "yapp://invite/.example.org/yapp_i_abc",
        "yapp://invite/chat.example.org./yapp_i_abc",
        "yapp://invite/chat_example.org/yapp_i_abc",
        "yapp://invite/http:chat.example.org/yapp_i_abc",
        // Numbers that aren't an address.
        "yapp://invite/127.1/yapp_i_abc",
        "yapp://invite/0x7f.0.0.1/yapp_i_abc",
        "yapp://invite/999.0.0.1/yapp_i_abc",
        // Ports.
        "yapp://invite/chat.example.org:/yapp_i_abc",
        "yapp://invite/chat.example.org:0/yapp_i_abc",
        "yapp://invite/chat.example.org:65536/yapp_i_abc",
        "yapp://invite/chat.example.org:80a/yapp_i_abc",
        "yapp://invite/chat.example.org:-1/yapp_i_abc",
        "yapp://invite/chat.example.org:443:1/yapp_i_abc",
        "yapp://invite/[::1/yapp_i_abc",
        "yapp://invite/[zz::1]/yapp_i_abc",
        "yapp://invite/[::1]x/yapp_i_abc",
        "yapp://invite/[::1]:/yapp_i_abc",
        // Not an invite code.
        "yapp://invite/chat.example.org/yapp_s_abc",
        "yapp://invite/chat.example.org/yapp_i_",
        "yapp://invite/chat.example.org/yapp_i_a.b",
        "yapp://invite/chat.example.org/YAPP_I_abc",
    ];
    hostile.extend([long_label.as_str(), long_host.as_str(), long_code.as_str()]);
    for url in hostile {
        assert_eq!(parse_app_link(url), None, "{url:?}");
    }
}

#[test]
fn a_pasted_app_link_is_understood_and_only_as_one() {
    assert_eq!(
        parse("yapp://invite/chat.example.org/yapp_i_abc"),
        Some(InviteLink {
            server: Some("https://chat.example.org".into()),
            code: "yapp_i_abc".into(),
        })
    );
    // Not read as `<server>/i/<code>` with a server of `yapp://invite/evil.example`.
    assert_eq!(parse("yapp://invite/evil.example/i/yapp_i_abc"), None);
}

#[test]
fn an_app_invite_never_prints_its_code() {
    let invite =
        yapp_protocol::invite::parse_app_link("yapp://invite/chat.example.org/yapp_i_secret")
            .unwrap();
    let printed = format!("{invite:?}");
    assert!(printed.contains("chat.example.org"), "{printed}");
    assert!(!printed.contains("secret"), "{printed}");
}
