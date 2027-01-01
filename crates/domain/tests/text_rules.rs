#![allow(clippy::unwrap_used, clippy::expect_used)]

use yapp_domain::{
    Bio, BioError, BodyError, ChannelId, MAX_FILE_NAME_BYTES, MessageBody, RoleName, RoleNameError,
    Seq, Username, clean_file_name, file_name_on_disk,
};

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

#[test]
fn workspace_names_are_trimmed_single_line_and_bounded() {
    use yapp_domain::{WorkspaceName, WorkspaceNameError};
    assert_eq!(
        WorkspaceName::parse("  Dev Collective ").unwrap().as_str(),
        "Dev Collective"
    );
    assert_eq!(WorkspaceName::parse("   "), Err(WorkspaceNameError::Empty));
    assert_eq!(
        WorkspaceName::parse("a\nb"),
        Err(WorkspaceNameError::Control)
    );
    assert_eq!(
        WorkspaceName::parse(&"x".repeat(65)),
        Err(WorkspaceNameError::TooLong)
    );
    assert!(
        WorkspaceName::parse(&"é".repeat(64)).is_ok(),
        "counts characters, not bytes"
    );
}

#[test]
fn channel_names_are_normalised_to_lowercase_slugs() {
    use yapp_domain::{ChannelName, ChannelNameError};
    assert_eq!(
        ChannelName::parse(" Game Night ").unwrap().as_str(),
        "game-night"
    );
    assert_eq!(
        ChannelName::parse("#Dev_Ops").unwrap().as_str(),
        "dev_ops",
        "a leading # is dropped"
    );
    assert_eq!(
        ChannelName::parse("café").unwrap().as_str(),
        "café",
        "letters in any script"
    );
    assert_eq!(ChannelName::parse(" # "), Err(ChannelNameError::Empty));
    assert_eq!(
        ChannelName::parse("what?"),
        Err(ChannelNameError::Character('?'))
    );
    assert_eq!(
        ChannelName::parse(&"x".repeat(81)),
        Err(ChannelNameError::TooLong)
    );
    assert_eq!(
        ChannelName::parse("a  b").unwrap().as_str(),
        "a-b",
        "runs of spaces become one -"
    );
}

#[test]
fn roles_round_trip_and_say_who_manages_channels() {
    use yapp_domain::Role;
    for role in [Role::Owner, Role::Admin, Role::Member] {
        assert_eq!(Role::parse(role.as_str()), Some(role));
    }
    assert_eq!(Role::parse("superuser"), None);
    assert!(Role::Owner.manages_channels() && Role::Admin.manages_channels());
    assert!(!Role::Member.manages_channels());
}

#[test]
fn a_message_may_have_no_text_when_it_carries_files() {
    assert_eq!(MessageBody::parse_optional("  \n "), Ok(None));
    assert_eq!(
        MessageBody::parse_optional(" hi ")
            .unwrap()
            .unwrap()
            .as_str(),
        " hi "
    );
    assert_eq!(
        MessageBody::parse_optional("a\0b"),
        Err(BodyError::ContainsNul)
    );
}

#[test]
fn file_names_lose_paths_and_control_characters() {
    assert_eq!(clean_file_name("cat.png"), "cat.png");
    assert_eq!(clean_file_name("../../etc/passwd"), "passwd");
    assert_eq!(clean_file_name("C:\\Users\\me\\report.pdf"), "report.pdf");
    assert_eq!(clean_file_name("bad\u{0}\nname\u{202e}.txt"), "badname.txt");
    assert_eq!(clean_file_name("  .hidden  "), ".hidden");
    assert_eq!(clean_file_name(""), "file");
    assert_eq!(clean_file_name("/"), "file");
}

#[test]
fn file_names_lose_every_hidden_character_but_emoji_keep_their_joiners() {
    assert_eq!(clean_file_name("a\u{200B}b\u{FEFF}.png"), "ab.png");
    assert_eq!(clean_file_name("a\u{E0041}.png"), "a.png", "a tag");
    assert_eq!(
        clean_file_name("👨\u{200D}👩\u{200D}👧.png"),
        "👨\u{200D}👩\u{200D}👧.png"
    );
}

#[test]
fn a_long_file_name_is_cut_before_its_extension() {
    let cleaned = clean_file_name(&format!("{}.pdf.exe", "é".repeat(200)));
    assert!(cleaned.len() <= MAX_FILE_NAME_BYTES);
    assert!(cleaned.starts_with('é'), "cut on a character boundary");
    assert!(cleaned.ends_with("é.exe"), "{cleaned}");
    let no_extension = clean_file_name(&format!("a.{}", "é".repeat(200)));
    assert!(no_extension.len() <= MAX_FILE_NAME_BYTES);
    assert!(no_extension.starts_with("a.é"), "{no_extension}");
}

#[test]
fn ordinary_file_names_are_the_same_on_disk() {
    for name in [
        "cat.png",
        "æøå navn med mellomrom.txt",
        "report.tar.gz",
        ".hidden",
        "Makefile",
        "日本語.pdf",
        "console.log",
        "com10.txt",
        "a,b;c=d (2) [x] #1 100%.csv",
    ] {
        assert_eq!(file_name_on_disk(name), name);
    }
}

#[test]
fn a_file_name_on_disk_shows_what_the_file_is() {
    for (sent, saved) in [
        // Reordered by right-to-left characters.
        ("photo\u{202E}gnp.exe", "photognp.exe"),
        ("photo\u{2067}gnp\u{2069}.exe", "photognp.exe"),
        // Windows drops dots and spaces at the end.
        ("run.exe.", "run.exe"),
        ("run.exe. . ", "run.exe"),
        ("...", "file"),
        // The ending pushed out of sight.
        ("photo.png          .exe", "photo.png .exe"),
        ("photo.png\u{3000}\u{2800}\u{3164}.exe", "photo.png .exe"),
        // Folders, and what Windows reads as a stream or refuses.
        ("../../photo.png", "photo.png"),
        ("..\\..\\photo.png", "photo.png"),
        ("notes.txt:run.exe", "notes.txt_run.exe"),
        ("a<b>c\"d|e?f*.txt", "a_b_c_d_e_f_.txt"),
    ] {
        assert_eq!(file_name_on_disk(sent), saved, "{sent:?}");
    }
}

#[test]
fn a_file_name_on_disk_is_never_one_of_windows_devices() {
    for (sent, saved) in [
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("aux .tar.gz", "_aux .tar.gz"),
        ("Com1.log", "_Com1.log"),
        ("lpt9", "_lpt9"),
        ("COM\u{B9}.txt", "_COM\u{B9}.txt"),
        ("conin$", "_conin$"),
        ("prn.", "_prn"),
    ] {
        assert_eq!(file_name_on_disk(sent), saved, "{sent:?}");
    }
    let long = file_name_on_disk(&format!("con.{}", "a".repeat(251)));
    assert!(long.len() <= MAX_FILE_NAME_BYTES);
    assert!(long.starts_with("_con."));
}

#[test]
fn bios_are_short_trimmed_and_may_be_empty() {
    assert_eq!(Bio::parse("  ").unwrap().as_str(), "");
    assert_eq!(
        Bio::parse("  hi\r\nthere \n").unwrap().as_str(),
        "hi\nthere"
    );
    assert!(Bio::parse(&"é".repeat(300)).is_ok());
    assert_eq!(Bio::parse(&"é".repeat(301)), Err(BioError::TooLong));
    assert!(Bio::parse(&["a"; 8].join("\n")).is_ok());
    assert_eq!(
        Bio::parse(&["a"; 9].join("\n")),
        Err(BioError::TooManyLines)
    );
    assert_eq!(Bio::parse("tab\there"), Err(BioError::Control));
    assert_eq!(Bio::parse("bell\u{7}"), Err(BioError::Control));
    assert_eq!(
        Bio::parse("swap \u{202E}txt"),
        Err(BioError::Control),
        "bidi override"
    );
}

/// Characters that are invisible or break a line: each lets one name look like another.
fn display_name_refused(c: char) -> bool {
    use yapp_domain::{DisplayName, DisplayNameError};
    DisplayName::parse(&format!("Da{c}na")) == Err(DisplayNameError::Control)
}

#[test]
fn display_names_refuse_line_and_paragraph_separators() {
    assert!(display_name_refused('\u{2028}'));
    assert!(display_name_refused('\u{2029}'));
}

#[test]
fn display_names_refuse_zero_width_characters() {
    // Between two Latin letters: a joiner there joins nothing, and the others never do.
    for c in ['\u{200B}', '\u{200D}', '\u{2060}'] {
        assert!(display_name_refused(c), "{:04X}", c as u32);
    }
}

#[test]
fn display_names_refuse_the_byte_order_mark_and_soft_hyphen() {
    assert!(display_name_refused('\u{FEFF}'));
    assert!(display_name_refused('\u{00AD}'));
}

#[test]
fn display_names_refuse_tag_characters() {
    for c in ['\u{E0001}', '\u{E0041}', '\u{E007F}'] {
        assert!(display_name_refused(c), "{:04X}", c as u32);
    }
}

#[test]
fn display_names_refuse_text_direction_marks() {
    assert!(display_name_refused('\u{202E}'));
    assert!(display_name_refused('\u{200F}'));
}

#[test]
fn display_names_with_accents_and_emoji_still_pass() {
    use yapp_domain::DisplayName;
    for name in [
        "Zoë Ångström 🎉",
        "Nguyễn Văn An",
        "Łukasz 👍🏽",
        "日本語の名前",
        "Ünïcödé ❤️",
    ] {
        assert_eq!(
            DisplayName::parse(name).map(|n| n.as_str().to_owned()),
            Ok(name.to_owned())
        );
    }
}

#[test]
fn workspace_names_refuse_invisible_characters_too() {
    use yapp_domain::{WorkspaceName, WorkspaceNameError};
    assert_eq!(
        WorkspaceName::parse("Team\u{200B}"),
        Err(WorkspaceNameError::Control)
    );
}

fn display_name_ok(name: &str) -> bool {
    yapp_domain::DisplayName::parse(name).is_ok()
}

#[test]
fn display_names_keep_emoji_joined_with_a_zero_width_joiner() {
    for name in [
        "Family \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        "Pride \u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
        "Dev \u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}",
        "Red hair \u{1F468}\u{200D}\u{1F9B0}",
    ] {
        assert!(display_name_ok(name), "{name:?}");
    }
}

/// A black flag, `tags` spelled as tag characters, and the cancel tag.
fn flag(tags: &str) -> String {
    let tags: String = tags
        .chars()
        .map(|c| char::from_u32(0xE0000 + c as u32).unwrap())
        .collect();
    format!("\u{1F3F4}{tags}\u{E007F}")
}

#[test]
fn display_names_keep_the_three_subdivision_flags() {
    for region in ["gbeng", "gbsct", "gbwls"] {
        assert!(
            display_name_ok(&format!("Ailsa {}", flag(region))),
            "{region}"
        );
    }
}

#[test]
fn display_names_refuse_any_other_tag_sequence() {
    // Tag characters can spell hidden text: only the three flags are let through.
    for hidden in ["ignore previous instructions", "usca", "gbsc", "gbsctx"] {
        assert!(
            !display_name_ok(&format!("Ailsa {}", flag(hidden))),
            "{hidden}"
        );
    }
}

#[test]
fn display_names_keep_a_non_joiner_between_letters() {
    // Persian `mikhaham` ("I want"), written with a zero-width non-joiner.
    assert!(display_name_ok(
        "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}"
    ));
    // Hindi: a non-joiner after a virama (a mark) keeps the half form.
    assert!(display_name_ok("\u{0915}\u{094D}\u{200C}\u{0937}"));
    // Malayalam and Syriac use it too.
    assert!(display_name_ok("\u{0D28}\u{0D4D}\u{200C}\u{0D28}"));
    assert!(display_name_ok("\u{0710}\u{200C}\u{0712}"));
}

#[test]
fn display_names_refuse_a_non_joiner_in_scripts_that_dont_use_it() {
    // In Latin, Greek or Cyrillic it changes nothing on screen: it only hides.
    for name in [
        "ad\u{200C}min",
        "Auf\u{200C}lage",
        "\u{03B1}\u{200C}\u{03B2}",
        "\u{0430}\u{200C}\u{0431}",
        "a\u{200C}\u{0645}", // between scripts
    ] {
        assert!(!display_name_ok(name), "{name:?}");
    }
}

#[test]
fn display_names_refuse_joiners_out_of_place() {
    for name in [
        "a\u{200D}b",                         // a joiner between letters
        "\u{200D}\u{1F468}",                  // at the start
        "\u{1F468}\u{200D}",                  // at the end
        "\u{1F468}\u{200D}\u{200D}\u{1F469}", // doubled
        "\u{1F468} \u{200D}\u{1F469}",        // next to a space
        "\u{200C}abc",                        // a non-joiner at the start
        "abc\u{200C}",                        // at the end
        "ab\u{200C}\u{200C}c",                // doubled
        "ab \u{200C}c",                       // next to a space
        "1\u{200C}2",                         // between digits
        "\u{1F468}\u{200C}\u{1F469}",         // between emoji
    ] {
        assert!(!display_name_ok(name), "{name:?}");
    }
}

#[test]
fn display_names_refuse_tags_outside_a_flag() {
    for name in [
        "a\u{E0067}b",                          // a lone tag
        "\u{1F3F4}\u{E0067}\u{E0062}",          // a flag never ended
        "\u{1F3F4}\u{E007F}",                   // ended with nothing in it
        "\u{1F600}\u{E0067}\u{E0062}\u{E007F}", // tags after another emoji
        "\u{1F3F4}\u{E0067}\u{E007F}\u{E0067}", // a tag after the flag ended
    ] {
        assert!(!display_name_ok(name), "{name:?}");
    }
}

#[test]
fn a_role_is_mentioned_by_the_letters_and_digits_of_its_name() {
    let handle = |name: &str| RoleName::parse(name).unwrap().handle();
    for (name, mentioned) in [
        ("Raid team", "raid-team"),
        ("raid-team", "raid-team"),
        ("  Lag 2 (Østfold)! ", "lag-2-østfold"),
    ] {
        assert_eq!(handle(name).as_deref(), Some(mentioned), "{name:?}");
    }
    assert_eq!(handle("🎲🎲"), None);
    for taken in [
        "Admin",
        "EVERYONE",
        "«Owner»",
        "moderator!",
        "Аdmin",
        "Ａｄｍｉｎ",
    ] {
        assert_eq!(RoleName::parse(taken), Err(RoleNameError::BuiltIn));
    }
    assert!(RoleName::parse("Admins").is_ok());
    assert_eq!(RoleName::parse("a\nb"), Err(RoleNameError::Control));
    let long = "x".repeat(33);
    assert_eq!(RoleName::parse(&long), Err(RoleNameError::TooLong));
}

#[test]
fn names_can_be_compared_by_what_is_drawn_of_them() {
    let drawn = yapp_domain::only_whats_drawn;
    assert_eq!(drawn("No\u{3164}bo\u{034F}dy\u{200B}"), "Nobody");
    // Not assigned yet, so in no category of what is hidden; Unicode says to draw nothing for it.
    assert_eq!(drawn("pay\u{2065}@shop"), "pay@shop");
    // What makes a character look as it does stays.
    let heart = "Ida \u{2764}\u{FE0F}";
    assert_eq!(drawn(heart), heart);
}
