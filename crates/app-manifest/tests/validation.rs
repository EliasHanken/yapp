//! What a manifest may say, field by field (ADR-0016 section 2).

use yapp_app_manifest::{
    ConfigType, EventType, FieldError, Manifest, ManifestErrors, OptionKind, Problem, Scope,
    WidgetSlot,
};

const FULL: &str = r#"
manifest = 1
id = "com.example.poll"
name = "  Poll  "
version = "1.2.0"
description = "Quick polls in any channel."
host_api = "^1"
scopes = ["widgets", "messages:write", "commands", "messages:read"]
events = ["message.created", "app.installed"]

[[commands]]
name = "poll"
description = "Start a poll"
usage = "<question> | <option> | <option>"

[[commands]]
name = "8ball"
description = "Ask the oracle"

[[widgets]]
id = "current-poll"
slot = "channel.details"
title = "Poll"

[[config]]
key = "max_options"
label = "Most options per poll"
type = "integer"
required = true

[limits]
writes_per_minute = 20
"#;

const MINIMAL: &str = r#"
manifest = 1
id = "dev.me.hello"
name = "Hello"
version = "0.1.0"
host_api = "^1"
"#;

/// The errors of a manifest that must not parse.
fn errors(toml: &str) -> Vec<FieldError> {
    match Manifest::from_toml(toml) {
        Ok(m) => panic!("expected errors, parsed {m:?}"),
        Err(e) => e.errors().to_vec(),
    }
}

/// The fields a manifest's errors name, in order.
fn fields(toml: &str) -> Vec<String> {
    errors(toml).into_iter().map(|e| e.field).collect()
}

fn minimal_with(extra: &str) -> String {
    format!("{MINIMAL}{extra}")
}

#[test]
fn a_full_manifest_parses_into_typed_fields() {
    let m = Manifest::from_toml(FULL).expect("valid");
    assert_eq!(m.id().as_str(), "com.example.poll");
    assert_eq!(m.id().last_segment(), "poll");
    assert_eq!(m.name(), "Poll", "text is trimmed");
    assert_eq!(m.version().to_string(), "1.2.0");
    assert_eq!(m.description(), Some("Quick polls in any channel."));
    assert_eq!(m.host_api().to_string(), "^1");
    assert_eq!(
        m.scopes().iter().copied().collect::<Vec<_>>(),
        vec![
            Scope::Commands,
            Scope::MessagesRead,
            Scope::MessagesWrite,
            Scope::Widgets
        ]
    );
    assert_eq!(
        m.events().iter().copied().collect::<Vec<_>>(),
        vec![EventType::AppInstalled, EventType::MessageCreated]
    );
    assert_eq!(m.commands().len(), 2);
    assert_eq!(m.commands()[0].name, "poll");
    assert_eq!(
        m.commands()[0].usage.as_deref(),
        Some("<question> | <option> | <option>")
    );
    assert_eq!(m.commands()[1].usage, None);
    assert_eq!(m.widgets()[0].slot, WidgetSlot::ChannelDetails);
    assert_eq!(m.widgets()[0].title, "Poll");
    assert_eq!(m.config()[0].kind, ConfigType::Integer);
    assert!(m.config()[0].required);
    assert_eq!(m.limits().writes_per_minute, Some(20));
    assert_eq!(m.limits().reads_per_minute, None);
}

#[test]
fn a_minimal_manifest_needs_only_its_identity() {
    let m = Manifest::from_toml(MINIMAL).expect("valid");
    assert!(m.scopes().is_empty());
    assert!(m.events().is_empty());
    assert!(m.commands().is_empty());
    assert_eq!(m.description(), None);
}

#[test]
fn canonical_json_is_exact_and_reads_back_the_same() {
    let m = Manifest::from_toml(FULL).expect("valid");
    let json = m.to_canonical_json();
    assert_eq!(
        json,
        concat!(
            r#"{"manifest":1,"id":"com.example.poll","name":"Poll","version":"1.2.0","#,
            r#""description":"Quick polls in any channel.","host_api":"^1","#,
            r#""scopes":["commands","messages:read","messages:write","widgets"],"#,
            r#""events":["app.installed","message.created"],"#,
            r#""commands":[{"name":"poll","description":"Start a poll","usage":"<question> | <option> | <option>"},"#,
            r#"{"name":"8ball","description":"Ask the oracle"}],"#,
            r#""widgets":[{"id":"current-poll","slot":"channel.details","title":"Poll"}],"#,
            r#""config":[{"key":"max_options","label":"Most options per poll","type":"integer","required":true}],"#,
            r#""limits":{"writes_per_minute":20}}"#
        )
    );
    assert_eq!(Manifest::from_json(&json).expect("reads back"), m);
}

#[test]
fn canonical_json_leaves_out_defaults_and_empty_lists() {
    let m = Manifest::from_toml(&minimal_with("scopes = []\n[limits]\n")).expect("valid");
    assert_eq!(
        m.to_canonical_json(),
        r#"{"manifest":1,"id":"dev.me.hello","name":"Hello","version":"0.1.0","host_api":"^1"}"#
    );
}

#[test]
fn unknown_fields_are_refused_wherever_they_are() {
    let toml = minimal_with(
        r#"homepage = "https://example.com"
scopes = ["commands"]
[[commands]]
name = "x"
description = "y"
hidden = true
[limits]
cpu = 3
"#,
    );
    assert_eq!(
        fields(&toml),
        ["homepage", "commands[0].hidden", "limits.cpu"]
    );
    assert!(
        errors(&toml)
            .iter()
            .all(|e| e.problem == Problem::UnknownField)
    );
}

#[test]
fn unknown_and_repeated_scopes_and_events_are_refused() {
    let errs = errors(&minimal_with(
        r#"scopes = ["messages:read", "admin", "messages:read"]
events = ["message.created", "message.exploded"]
"#,
    ));
    assert_eq!(
        errs,
        [
            FieldError::new("scopes[1]", Problem::UnknownScope("admin".into())),
            FieldError::new("scopes[2]", Problem::Duplicate),
            FieldError::new(
                "events[1]",
                Problem::UnknownEvent("message.exploded".into())
            ),
        ]
    );
}

#[test]
fn events_commands_widgets_and_actions_need_their_scopes() {
    let errs = errors(&minimal_with(
        r#"events = ["app.installed", "message.created", "workspace.member.joined"]
[[commands]]
name = "x"
description = "y"
[[widgets]]
id = "w"
slot = "channel.details"
title = "W"
[[actions]]
id = "order"
title = "Send an order"
"#,
    ));
    assert_eq!(
        errs,
        [
            FieldError::new("events[1]", Problem::NeedsScope(Scope::MessagesRead)),
            FieldError::new("events[2]", Problem::NeedsScope(Scope::MembersRead)),
            FieldError::new("commands", Problem::NeedsScope(Scope::Commands)),
            FieldError::new("widgets", Problem::NeedsScope(Scope::Widgets)),
            FieldError::new("actions", Problem::NeedsScope(Scope::Asks)),
        ]
    );
}

#[test]
fn oversized_text_is_refused_with_its_limit() {
    let toml = format!(
        r#"manifest = 1
id = "dev.me.hello"
name = "{}"
version = "0.1.0"
host_api = "^1"
description = "{}"
"#,
        "n".repeat(33),
        "é".repeat(201)
    );
    assert_eq!(
        errors(&toml),
        [
            FieldError::new("name", Problem::TooLong { max: 32 }),
            FieldError::new("description", Problem::TooLong { max: 200 }),
        ]
    );
    // Characters, not bytes: 32 two-byte characters fit.
    let fits = MINIMAL.replace("\"Hello\"", &format!("\"{}\"", "é".repeat(32)));
    assert!(Manifest::from_toml(&fits).is_ok());
}

#[test]
fn oversized_lists_are_refused_with_their_limit() {
    let mut toml = minimal_with("scopes = [\"commands\"]\n");
    for i in 0..26 {
        toml.push_str(&format!(
            "[[commands]]\nname = \"c{i}\"\ndescription = \"d\"\n"
        ));
    }
    assert_eq!(
        errors(&toml),
        [FieldError::new("commands", Problem::TooMany { max: 25 })]
    );
}

#[test]
fn text_must_be_one_line_without_control_or_direction_characters() {
    for bad in [
        "two\\nlines",
        "tab\\there",
        "bell\\u0007",
        "flip\\u202Eright",
    ] {
        let toml = MINIMAL.replace("\"Hello\"", &format!("\"{bad}\""));
        assert_eq!(
            errors(&toml),
            [FieldError::new("name", Problem::ControlCharacters)],
            "{bad}"
        );
    }
}

#[test]
fn required_text_cant_be_blank() {
    let toml = MINIMAL.replace("\"Hello\"", "\"   \"");
    assert_eq!(errors(&toml), [FieldError::new("name", Problem::Empty)]);
}

#[test]
fn bad_ids_are_refused() {
    for bad in [
        "poll",              // one segment
        "co",                // too short
        "com..poll",         // empty segment
        ".com.poll",         // empty first segment
        "com.poll.",         // empty last segment
        "Com.Example.Poll",  // upper case
        "com.example.9poll", // segment starting with a digit
        "com.example-.poll", // segment ending with `-`
        "com.exa_mple.poll", // underscore
        "com.example.pöll",  // not ASCII
    ] {
        let toml = MINIMAL.replace("dev.me.hello", bad);
        assert_eq!(fields(&toml), ["id"], "{bad}");
    }
    let long = format!("a.{}", "b".repeat(63));
    assert_eq!(fields(&MINIMAL.replace("dev.me.hello", &long)), ["id"]);
    let longest = format!("a.{}", "b".repeat(62));
    assert!(Manifest::from_toml(&MINIMAL.replace("dev.me.hello", &longest)).is_ok());
}

#[test]
fn bad_versions_and_host_ranges_are_refused() {
    for bad in ["1.2", "v1.2.0", "1.2.0+build.5", "01.2.0", ""] {
        let toml = MINIMAL.replace("\"0.1.0\"", &format!("\"{bad}\""));
        assert_eq!(fields(&toml), ["version"], "{bad:?}");
    }
    assert!(Manifest::from_toml(&MINIMAL.replace("\"0.1.0\"", "\"2.0.0-beta.1\"")).is_ok());

    assert_eq!(
        fields(&MINIMAL.replace("\"^1\"", "\"not a range\"")),
        ["host_api"]
    );
    assert_eq!(
        errors(&MINIMAL.replace("\"^1\"", "\"^2\"")),
        [FieldError::new(
            "host_api",
            Problem::HostApiUnsupported {
                host: "1.2.0".into()
            }
        )]
    );
    assert!(Manifest::from_toml(&MINIMAL.replace("\"^1\"", "\">=1.0, <2\"")).is_ok());
}

#[test]
fn missing_fields_and_wrong_types_are_named() {
    let errs = errors(
        r#"id = 7
name = "Hello"
version = "0.1.0"
scopes = "commands"
"#,
    );
    assert_eq!(
        errs,
        [
            FieldError::new("manifest", Problem::Missing),
            FieldError::new(
                "id",
                Problem::WrongType {
                    expected: "a string"
                }
            ),
            FieldError::new("host_api", Problem::Missing),
            FieldError::new("scopes", Problem::WrongType { expected: "a list" }),
        ]
    );
}

#[test]
fn only_manifest_format_1_is_read() {
    assert_eq!(
        errors(&MINIMAL.replace("manifest = 1", "manifest = 2")),
        [FieldError::new("manifest", Problem::UnsupportedFormat(2))]
    );
}

#[test]
fn names_ids_and_keys_must_be_unique_and_well_formed() {
    let errs = errors(&minimal_with(
        r#"scopes = ["commands", "widgets"]
[[commands]]
name = "poll"
description = "a"
[[commands]]
name = "poll"
description = "b"
[[commands]]
name = "Poll!"
description = "c"
[[widgets]]
id = "w"
slot = "channel.tab"
title = "W"
[[config]]
key = "max-options"
label = "L"
type = "float"
"#,
    ));
    assert_eq!(
        errs.iter().map(|e| e.field.as_str()).collect::<Vec<_>>(),
        [
            "commands[1].name",
            "commands[2].name",
            "widgets[0].slot",
            "config[0].key",
            "config[0].type"
        ]
    );
    assert_eq!(errs[0].problem, Problem::Duplicate);
}

#[test]
fn a_panel_isnt_called_like_a_tab_of_ours() {
    let titled = |slot: &str, title: &str| {
        minimal_with(&format!(
            "scopes = [\"widgets\"]\n[[widgets]]\nid = \"w\"\nslot = \"{slot}\"\ntitle = \"{title}\"\n"
        ))
    };
    // As they are, in capitals, spaced out, and with a Cyrillic `а`.
    for title in ["Chat", "PANELS", "D e tails", "Ch\u{430}t"] {
        let errs = errors(&titled("channel.panel", title));
        assert_eq!(errs.len(), 1, "{title}");
        assert_eq!(errs[0].field, "widgets[0].title", "{title}");
    }
    for (slot, title) in [("channel.panel", "Chatter"), ("channel.details", "Details")] {
        let m = Manifest::from_toml(&titled(slot, title)).expect("fine");
        assert_eq!(m.widgets()[0].title, title);
    }
}

#[test]
fn a_widgets_slot_says_where_it_goes() {
    let m = Manifest::from_toml(&minimal_with(
        r#"scopes = ["widgets"]
[[widgets]]
id = "scores"
slot = "channel.panel"
title = "Scores"
[[widgets]]
id = "poll"
slot = "channel.details"
title = "Poll"
"#,
    ))
    .expect("both slots");
    let ids = |slot| -> Vec<&str> { m.widgets_in(slot).map(|w| w.id.as_str()).collect() };
    assert_eq!(ids(WidgetSlot::ChannelPanel), ["scores"]);
    assert_eq!(ids(WidgetSlot::ChannelDetails), ["poll"]);
    assert!(m.to_canonical_json().contains(r#""slot":"channel.panel""#));
}

/// What an admin approves the app to ask a yes for (ADR-0016, 2026-12-28).
#[test]
fn an_action_has_an_id_and_a_title_of_its_own() {
    let with = |actions: &str| {
        minimal_with(&format!(
            "host_api = \"^1.2\"\nscopes = [\"asks\", \"messages:write\"]\n{actions}"
        ))
        .replacen("host_api = \"^1\"\n", "", 1)
    };
    let action =
        |id: &str, title: &str| format!("[[actions]]\nid = \"{id}\"\ntitle = \"{title}\"\n");

    let both =
        with(&(action("restart", "Restart a machine") + &action("order", " Send an order ")));
    let m = Manifest::from_toml(&both).expect("valid");
    let read: Vec<_> = (m
        .actions()
        .iter()
        .map(|a| (a.id.as_str(), a.title.as_str())))
    .collect();
    assert_eq!(
        read,
        [("restart", "Restart a machine"), ("order", "Send an order")]
    );
    let json = m.to_canonical_json();
    assert!(json.contains(
        r#""actions":[{"id":"restart","title":"Restart a machine"},{"id":"order","title":"Send an order"}]"#
    ));
    assert_eq!(Manifest::from_json(&json).as_ref(), Ok(&m));

    for (actions, field) in [
        (
            action("order", "One") + &action("order", "Two"),
            "actions[1].id",
        ),
        (
            action("a", "Send it") + &action("b", "send it"),
            "actions[1].title",
        ),
        // However wide a gap is, or whatever it's made of, people read a space.
        (
            action("a", "Send it") + &action("b", "Send\u{a0}it"),
            "actions[1].title",
        ),
        (
            action("a", "Send it") + &action("b", "Send  it"),
            "actions[1].title",
        ),
        (
            action("a", "Send it") + &action("b", "Send \u{2800}it"),
            "actions[1].title",
        ),
        (action("Order", "Send"), "actions[0].id"),
        (action("order", ""), "actions[0].title"),
        (action("order", &"x".repeat(61)), "actions[0].title"),
        (action("order", "a\u{202e}b"), "actions[0].title"),
        // What a card that asks refuses too, or no ask of this action could be made.
        (action("order", "Send\u{3164}it"), "actions[0].title"),
        (action("order", "\u{2800}"), "actions[0].title"),
        (
            action("order", "Send") + "always = true\n",
            "actions[0].always",
        ),
        (
            (0..26)
                .map(|n| action(&format!("a{n}"), &format!("T{n}")))
                .collect(),
            "actions",
        ),
    ] {
        assert_eq!(fields(&with(&actions)), [field]);
    }
}

/// The card is a message, so an app that may not write one could never ask.
#[test]
fn asking_needs_writing_messages() {
    let alone = minimal_with("scopes = [\"commands\", \"asks\"]\n");
    assert_eq!(
        errors(&alone),
        [FieldError::new(
            "scopes[1]",
            Problem::NeedsScope(Scope::MessagesWrite)
        )]
    );
    // As stored, it may not ask.
    let json = concat!(
        r#"{"manifest":1,"id":"com.example.shop","name":"Shop","version":"1.0.0","#,
        r#""host_api":"^1","scopes":["asks","commands"],"actions":[{"id":"a","title":"A"}]}"#
    );
    let (m, _) = Manifest::from_stored_json(json).expect("reads as stored");
    assert_eq!(
        m.scopes().iter().copied().collect::<Vec<_>>(),
        [Scope::Commands]
    );
    assert!(m.actions().is_empty());
}

/// Without the scope, with a key that may make it stricter, or with a title that no card can show,
/// an action read as stored isn't one: the bot can't ask for it, and the rest of the app goes on.
#[test]
fn a_stored_action_it_cant_read_or_isnt_granted_is_left_out() {
    let stored = |scopes: &str| {
        let json = format!(
            concat!(
                r#"{{"manifest":1,"id":"com.example.shop","name":"Shop","version":"1.0.0","#,
                r#""host_api":"^1","scopes":[{}],"actions":[{{"id":"a","title":"A"}},"#,
                r#"{{"id":"b","title":"B","two_people":true}},"#,
                r#"{{"id":"c","title":"Send{hides}it"}}]}}"#
            ),
            scopes,
            hides = "\u{3164}"
        );
        let (m, _) = Manifest::from_stored_json(&json).expect("reads as stored");
        m.actions().iter().map(|a| a.id.clone()).collect::<Vec<_>>()
    };
    assert_eq!(stored(r#""asks","messages:write""#), ["a"]);
    assert!(stored(r#""messages:write""#).is_empty());
}

#[test]
fn limits_are_whole_numbers_up_to_the_instances() {
    let errs = errors(&minimal_with(
        "[limits]\nwrites_per_minute = 31\nreads_per_minute = 0\nwrites_per_day = 1.5\n",
    ));
    assert_eq!(
        errs,
        [
            FieldError::new(
                "limits.writes_per_minute",
                Problem::OutOfRange { min: 1, max: 30 }
            ),
            FieldError::new(
                "limits.reads_per_minute",
                Problem::OutOfRange { min: 1, max: 120 }
            ),
            FieldError::new(
                "limits.writes_per_day",
                Problem::WrongType {
                    expected: "a whole number"
                }
            ),
        ]
    );
}

#[test]
fn a_file_over_64_kib_is_refused_before_it_is_read() {
    let toml = format!("{MINIMAL}# {}\n", "x".repeat(64 * 1024));
    assert_eq!(
        errors(&toml),
        [FieldError::new("", Problem::FileTooLarge { max: 65_536 })]
    );
}

#[test]
fn a_syntax_error_is_one_error_for_the_whole_file() {
    let errs = errors("manifest = = 1");
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].field, "");
    assert!(matches!(errs[0].problem, Problem::Syntax(_)));
}

#[test]
fn every_problem_is_reported_at_once_and_reads_as_one_line_each() {
    let err: ManifestErrors = Manifest::from_toml(
        r#"manifest = 1
id = "bad"
name = ""
version = "x"
host_api = "^1"
"#,
    )
    .expect_err("invalid");
    let text = err.to_string();
    assert_eq!(text.lines().count(), 3, "{text}");
    assert!(text.starts_with("id: "), "{text}");
    assert!(text.contains("\nname: can't be empty"), "{text}");
}

/// The errors for a manifest whose name has `c` in its middle.
fn name_with(c: char) -> Vec<FieldError> {
    errors(&MINIMAL.replace("\"Hello\"", &format!("\"He{c}llo\"")))
}

#[test]
fn names_refuse_line_and_paragraph_separators() {
    for c in ['\u{2028}', '\u{2029}'] {
        assert_eq!(
            name_with(c),
            [FieldError::new("name", Problem::ControlCharacters)]
        );
    }
}

#[test]
fn names_refuse_zero_width_characters() {
    // Between Latin letters, where even a non-joiner only hides.
    for c in ['\u{200B}', '\u{200C}', '\u{200D}', '\u{2060}'] {
        assert_eq!(
            name_with(c),
            [FieldError::new("name", Problem::ControlCharacters)]
        );
    }
}

#[test]
fn names_refuse_the_byte_order_mark_and_soft_hyphen() {
    for c in ['\u{FEFF}', '\u{00AD}'] {
        assert_eq!(
            name_with(c),
            [FieldError::new("name", Problem::ControlCharacters)]
        );
    }
}

#[test]
fn names_refuse_tag_characters() {
    for c in ['\u{E0001}', '\u{E0041}', '\u{E007F}'] {
        assert_eq!(
            name_with(c),
            [FieldError::new("name", Problem::ControlCharacters)]
        );
    }
}

#[test]
fn names_with_accents_and_emoji_still_pass() {
    for name in [
        "Zoë's Poll 🎉",
        "Family \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F} Poll",
        "\u{0645}\u{06CC}\u{200C}\u{062E}\u{0648}\u{0627}\u{0647}\u{0645}",
    ] {
        let toml = MINIMAL.replace("\"Hello\"", &format!("\"{name}\""));
        assert_eq!(Manifest::from_toml(&toml).expect(name).name(), name);
    }
}

#[test]
fn a_host_range_that_grows_when_written_out_is_refused() {
    // 63 characters as written, about 126 once semver writes each `1` as `^1, `: it
    // would be accepted here and then refused when its canonical JSON is read back.
    let range = vec!["1"; 32].join(",");
    assert_eq!(range.len(), 63);
    let toml = MINIMAL.replace("\"^1\"", &format!("\"{range}\""));
    assert_eq!(fields(&toml), ["host_api"]);
}

#[test]
fn a_long_unknown_key_is_named_but_cut_short() {
    let key = "k".repeat(500);
    let errs = errors(&minimal_with(&format!("{key} = 1\n")));
    assert_eq!(errs.len(), 1);
    assert_eq!(errs[0].problem, Problem::UnknownField);
    assert!(
        errs[0].field.chars().count() <= 41,
        "{}",
        errs[0].field.len()
    );
}

const REMIND: &str = r#"
scopes = ["commands"]

[[commands]]
name = "remind"
description = "Remind someone"
options = [
  { name = "who", kind = "person", required = true },
  { name = "when", kind = "time", required = true, hint = "tomorrow 9:00" },
  { name = "what", kind = "text" },
]

[[commands]]
name = "size"
description = "Pick a size"
options = [{ name = "size", kind = "choice", choices = ["Small", "Large"] }]
"#;

#[test]
fn a_commands_options_are_read_and_say_its_usage() {
    let m = Manifest::from_toml(&minimal_with(REMIND)).expect("valid");
    let remind = &m.commands()[0];
    let kinds: Vec<OptionKind> = remind.options.iter().map(|o| o.kind).collect();
    assert_eq!(
        kinds,
        [OptionKind::Person, OptionKind::Time, OptionKind::Text]
    );
    assert_eq!(
        remind.usage_or_derived().as_deref(),
        Some("<who> <when, tomorrow 9:00> [what]")
    );
    assert_eq!(m.commands()[1].options[0].choices, ["Small", "Large"]);
    // A written usage stays.
    let full = Manifest::from_toml(FULL).expect("valid");
    assert_eq!(
        full.commands()[0].usage_or_derived().as_deref(),
        Some("<question> | <option> | <option>")
    );
    // Stored and read back the same.
    let json = m.to_canonical_json();
    assert!(
        json.contains(r#"{"name":"who","kind":"person","required":true}"#),
        "{json}"
    );
    assert_eq!(Manifest::from_json(&json).expect("reads back"), m);
}

#[test]
fn bad_options_are_refused_with_their_field() {
    let toml = minimal_with(
        r#"
scopes = ["commands"]

[[commands]]
name = "bad"
description = "d"
options = [
  { name = "a", kind = "text" },
  { name = "b", kind = "person", required = true },
  { name = "a", kind = "number" },
  { name = "c", kind = "user" },
  { name = "d", kind = "text", choices = ["x"] },
  { name = "e", kind = "choice" },
  { name = "f", kind = "choice", choices = ["two words", "ok", "OK"] },
  { name = "g", kind = "text", colour = "red" },
]
"#,
    );
    assert_eq!(
        fields(&toml),
        [
            "commands[0].options[1].required",
            "commands[0].options[2].name",
            "commands[0].options[3].kind",
            "commands[0].options[4].choices",
            "commands[0].options[5].choices",
            "commands[0].options[6].choices[0]",
            "commands[0].options[6].choices[2]",
            "commands[0].options[7].colour",
        ]
    );
    let mut many = String::from(
        "scopes = [\"commands\"]\n[[commands]]\nname = \"m\"\ndescription = \"d\"\noptions = [",
    );
    for i in 0..11 {
        many.push_str(&format!("{{ name = \"o{i}\", kind = \"text\" }},"));
    }
    many.push_str("]\n");
    assert_eq!(
        errors(&minimal_with(&many)),
        [FieldError::new(
            "commands[0].options",
            Problem::TooMany { max: 10 }
        )]
    );
}

/// A manifest stored by a newer server (after a rollback, say) may have fields and kinds
/// this one doesn't know. Read as stored, it keeps everything it can read and says what
/// it left out; an upload is still refused for the same.
#[test]
fn a_stored_manifest_keeps_what_this_version_can_read() {
    let json = concat!(
        r#"{"manifest":1,"id":"com.example.poll","name":"Poll","version":"1.2.0","#,
        r#""host_api":"^1","newer":true,"#,
        r#""scopes":["commands","widgets","teleport"],"events":["message.later"],"#,
        r#""commands":[{"name":"poll","description":"Start a poll"},"#,
        r#"{"name":"zap","description":"Zap","options":[{"name":"x","kind":"hologram"}]},"#,
        r#"{"name":"ban","description":"Ban","admins_only":true}],"#,
        r#""widgets":[{"id":"current-poll","slot":"channel.side","title":"Poll"}]}"#
    );
    assert!(Manifest::from_json(json).is_err(), "strict as uploaded");

    let (m, left_out) = Manifest::from_stored_json(json).expect("reads as stored");
    let names: Vec<&str> = m.commands().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["poll"], "the command it can't read is left out");
    assert!(
        m.widgets().is_empty(),
        "a widget for a slot it doesn't know too"
    );
    let scopes: Vec<&str> = m.scopes().iter().map(|s| s.as_str()).collect();
    assert_eq!(
        scopes,
        ["commands", "widgets"],
        "an unknown scope grants nothing"
    );
    assert!(m.events().is_empty());
    let fields: Vec<&str> = left_out.iter().map(|e| e.field.as_str()).collect();
    for field in [
        "newer",
        "commands[2].admins_only",
        "commands[1].options[0].kind",
        "scopes[2]",
    ] {
        assert!(fields.contains(&field), "{field} in {fields:?}");
    }

    let broken = r#"{"manifest":1,"name":"Poll","version":"1.2.0","host_api":"^1"}"#;
    assert!(
        Manifest::from_stored_json(broken).is_err(),
        "without an id it's not one"
    );
}

/// Inside a command, option, widget or config field, a key this version doesn't know
/// may make it stricter (an `admins_only`), so the whole entry is left out, never kept
/// looser. What needs a scope the manifest doesn't grant is left out too.
#[test]
fn a_stored_entry_with_a_key_it_doesnt_know_is_left_out_whole() {
    let json = concat!(
        r#"{"manifest":1,"id":"com.example.poll","name":"Poll","version":"1.2.0","#,
        r#""host_api":"^1","scopes":["commands","widgets"],"#,
        r#""events":["message.created"],"#,
        r#""commands":[{"name":"poll","description":"Start a poll"},"#,
        r#"{"name":"roll","description":"Roll","options":[{"name":"n","kind":"number","max":6}]}],"#,
        r#""widgets":[{"id":"a","slot":"channel.details","title":"A"},"#,
        r#"{"id":"b","slot":"channel.details","title":"B","private":true}],"#,
        r#""config":[{"key":"k","label":"K","type":"string"},"#,
        r#"{"key":"s","label":"S","type":"string","secret":true}]}"#
    );
    let (m, left_out) = Manifest::from_stored_json(json).expect("reads as stored");
    let names: Vec<&str> = m.commands().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["poll"],
        "an option with an unknown key drops its command"
    );
    let ids: Vec<&str> = m.widgets().iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, ["a"]);
    let keys: Vec<&str> = m.config().iter().map(|c| c.key.as_str()).collect();
    assert_eq!(keys, ["k"]);
    assert!(m.events().is_empty(), "message.created needs messages:read");
    assert!(!m.needs_newer_host());
    let fields: Vec<&str> = left_out.iter().map(|e| e.field.as_str()).collect();
    assert!(fields.contains(&"commands[1].options[0].max"), "{fields:?}");

    let unscoped = concat!(
        r#"{"manifest":1,"id":"com.example.poll","name":"Poll","version":"1.2.0","#,
        r#""host_api":"^1","commands":[{"name":"poll","description":"Start a poll"}],"#,
        r#""widgets":[{"id":"a","slot":"channel.details","title":"A"}]}"#
    );
    let (m, _) = Manifest::from_stored_json(unscoped).expect("reads as stored");
    assert!(m.commands().is_empty(), "without the commands scope");
    assert!(m.widgets().is_empty(), "without the widgets scope");
}

/// A manifest for a newer host API or format, or with limits this version doesn't
/// know, still reads as stored (to name it, and let admins switch it off), but offers
/// and is granted nothing here: it needs a newer server. Its size isn't the upload's
/// to cap.
#[test]
fn a_stored_manifest_for_a_newer_server_reads_as_needing_one() {
    let base = |host: &str, format: u8, limits: &str| {
        format!(
            concat!(
                r#"{{"manifest":{},"id":"com.example.poll","name":"Poll","version":"1.2.0","#,
                r#""host_api":"{}","scopes":["commands","messages:read"],"#,
                r#""events":["message.created"],"#,
                r#""commands":[{{"name":"poll","description":"Start a poll"}}]{}}}"#
            ),
            format, host, limits
        )
    };
    for (json, why) in [
        (base("^2", 1, ""), "a newer host API"),
        (base("^1", 2, ""), "a newer format"),
        (
            base("^1", 1, r#","limits":{"events_per_minute":5}"#),
            "a newer limit",
        ),
    ] {
        let (m, left_out) = Manifest::from_stored_json(&json).expect(why);
        assert!(m.needs_newer_host(), "{why}");
        assert_eq!(m.name(), "Poll");
        assert!(m.commands().is_empty(), "{why}: offers nothing");
        assert!(
            m.scopes().is_empty() && m.events().is_empty(),
            "{why}: grants nothing"
        );
        assert!(!left_out.is_empty(), "{why}");
    }
    let missing = r#"{"manifest":1,"id":"com.example.poll","name":"Poll","version":"1.2.0"}"#;
    assert!(
        Manifest::from_stored_json(missing).is_err(),
        "no host API at all"
    );

    let big = format!(
        r#"{{"manifest":1,"id":"com.example.poll","name":"Poll","version":"1.2.0","host_api":"^1","later":"{}"}}"#,
        "x".repeat(70 * 1024)
    );
    assert!(
        Manifest::from_stored_json(&big).is_ok(),
        "bigger than an upload may be"
    );
}
