#![allow(clippy::unwrap_used)]

use yapp_protocol::invite::{InviteLink, link, parse};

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
