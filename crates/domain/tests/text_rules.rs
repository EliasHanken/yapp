#![allow(clippy::unwrap_used, clippy::expect_used)]

use yapp_domain::{BodyError, ChannelId, MessageBody, Seq, Username};

#[test]
fn body_limits_at_boundaries() {
    assert!(MessageBody::parse(&"a".repeat(4000)).is_ok());
    assert_eq!(
        MessageBody::parse(&"a".repeat(4001)),
        Err(BodyError::TooManyChars { chars: 4001 })
    );
    // 4000 four-byte scalars = 16000 bytes: within both limits.
    assert!(MessageBody::parse(&"😀".repeat(4000)).is_ok());
    assert_eq!(MessageBody::parse("   \n\t"), Err(BodyError::Empty));
    assert_eq!(MessageBody::parse("a\0b"), Err(BodyError::ContainsNul));
    assert_eq!(MessageBody::parse("a\r\nb").unwrap().as_str(), "a\nb");
}

#[test]
fn zwj_and_combining_count_as_scalars() {
    let family = "👨\u{200D}👩\u{200D}👧"; // 5 scalars
    assert!(MessageBody::parse(&family.repeat(800)).is_ok()); // 4000
    assert!(MessageBody::parse(&family.repeat(801)).is_err()); // 4005
}

#[test]
fn ids_roundtrip_as_strings() {
    let id = ChannelId::new();
    let s = serde_json::to_string(&id).unwrap();
    assert_eq!(serde_json::from_str::<ChannelId>(&s).unwrap(), id);
    assert_eq!(s.len(), 38); // quoted hyphenated uuid
    assert_eq!(s.to_lowercase(), s);
    assert_eq!(id.to_string().parse::<ChannelId>().unwrap(), id);
}

#[test]
fn username_rules() {
    assert_eq!(Username::parse("Alice").unwrap().as_str(), "alice");
    assert!(Username::parse("a").is_err());
    assert!(Username::parse("al ice").is_err());
    assert!(Username::parse(&"a".repeat(33)).is_err());
    assert!(Username::parse("bob_1.x-y").is_ok());
    assert!(Username::parse("bøb").is_err());
}

#[test]
fn seq_rejects_negative() {
    assert!(Seq::try_from(-1).is_err());
    assert_eq!(Seq::ZERO.next().get(), 1);
    assert_eq!(
        serde_json::to_string(&Seq::try_from(7).unwrap()).unwrap(),
        "7"
    );
}

#[test]
fn new_passwords_need_8_to_256_characters_and_no_nul() {
    use yapp_domain::{NewPassword, PasswordError};
    assert_eq!(NewPassword::parse("short7c"), Err(PasswordError::TooShort));
    assert!(NewPassword::parse("eight ch").is_ok());
    assert!(
        NewPassword::parse("åäöåäöåä").is_ok(),
        "counts characters, not bytes"
    );
    assert!(NewPassword::parse(&"x".repeat(256)).is_ok());
    assert_eq!(
        NewPassword::parse(&"x".repeat(257)),
        Err(PasswordError::TooLong)
    );
    assert_eq!(
        NewPassword::parse("abcd\0efgh"),
        Err(PasswordError::ContainsNul)
    );
    assert_eq!(
        NewPassword::parse("correct horse").unwrap().as_str(),
        "correct horse"
    );
}

#[test]
fn display_names_are_trimmed_1_to_64_characters_without_control_characters() {
    use yapp_domain::{DisplayName, DisplayNameError};
    assert_eq!(DisplayName::parse("  Dana Ö  ").unwrap().as_str(), "Dana Ö");
    assert_eq!(DisplayName::parse("   "), Err(DisplayNameError::Empty));
    assert!(DisplayName::parse(&"é".repeat(64)).is_ok());
    assert_eq!(
        DisplayName::parse(&"é".repeat(65)),
        Err(DisplayNameError::TooLong)
    );
    assert_eq!(
        DisplayName::parse("a\u{7}b"),
        Err(DisplayNameError::Control)
    );
    assert_eq!(DisplayName::parse("a\nb"), Err(DisplayNameError::Control));
}
