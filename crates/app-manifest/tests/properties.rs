//! Properties of the validator over generated manifests (ADR-0016 section 2).

use proptest::prelude::*;
use yapp_app_manifest::{EventType, FieldError, Manifest, Problem, Scope};

/// A manifest as a TOML table, built from generated parts. Always valid.
fn valid_table() -> impl Strategy<Value = toml::Table> {
    let segment = "[a-z][a-z0-9-]{0,8}[a-z0-9]";
    let id = (segment, segment, proptest::option::of(segment)).prop_map(|(a, b, c)| match c {
        Some(c) => format!("{a}.{b}.{c}"),
        None => format!("{a}.{b}"),
    });
    let text = |max: usize| {
        proptest::string::string_regex(&format!(
            "[A-Za-z0-9 éß!?<>|.,]{{0,{}}}[A-Za-z0-9]",
            max - 1
        ))
        .expect("a valid pattern")
    };
    let version = (
        0u64..50,
        0u64..50,
        0u64..50,
        proptest::option::of("[a-z]{1,5}"),
    )
        .prop_map(|(a, b, c, pre)| match pre {
            Some(pre) => format!("{a}.{b}.{c}-{pre}"),
            None => format!("{a}.{b}.{c}"),
        });
    let scopes = proptest::sample::subsequence(Scope::ALL.to_vec(), 0..=Scope::ALL.len());
    let command_name = "[a-z0-9_-]{1,32}";
    let commands =
        proptest::collection::btree_set(command_name, 0..=5).prop_flat_map(move |names| {
            let n = names.len();
            (
                Just(names),
                proptest::collection::vec(text(100), n),
                proptest::collection::vec(proptest::option::of(text(100)), n),
            )
        });
    (
        id,
        text(32),
        version,
        proptest::option::of(text(200)),
        scopes,
        commands,
        proptest::option::of(1i64..=30),
    )
        .prop_map(
            |(id, name, version, description, mut scopes, (names, descs, usages), writes)| {
                let mut t = toml::Table::new();
                t.insert("manifest".into(), 1.into());
                t.insert("id".into(), id.into());
                t.insert("name".into(), name.into());
                t.insert("version".into(), version.into());
                t.insert("host_api".into(), "^1".into());
                if let Some(d) = description {
                    t.insert("description".into(), d.into());
                }
                if !names.is_empty() && !scopes.contains(&Scope::Commands) {
                    scopes.push(Scope::Commands);
                }
                if scopes.contains(&Scope::Asks) && !scopes.contains(&Scope::MessagesWrite) {
                    scopes.push(Scope::MessagesWrite);
                }
                // Every event whose scope was granted.
                let events: Vec<toml::Value> = EventType::ALL
                    .iter()
                    .filter(|e| e.required_scope().is_none_or(|s| scopes.contains(&s)))
                    .map(|e| e.as_str().into())
                    .collect();
                t.insert(
                    "scopes".into(),
                    toml::Value::Array(
                        scopes
                            .iter()
                            .map(|s| toml::Value::from(s.as_str()))
                            .collect(),
                    ),
                );
                t.insert("events".into(), events.into());
                let commands: Vec<toml::Value> = names
                    .into_iter()
                    .zip(descs)
                    .zip(usages)
                    .map(|((name, description), usage)| {
                        let mut c = toml::Table::new();
                        c.insert("name".into(), name.into());
                        c.insert("description".into(), description.into());
                        if let Some(u) = usage {
                            c.insert("usage".into(), u.into());
                        }
                        c.into()
                    })
                    .collect();
                t.insert("commands".into(), commands.into());
                if let Some(w) = writes {
                    let mut l = toml::Table::new();
                    l.insert("writes_per_minute".into(), w.into());
                    t.insert("limits".into(), l.into());
                }
                t
            },
        )
}

fn parse(table: &toml::Table) -> Result<Manifest, Vec<FieldError>> {
    let text = toml::to_string(table).expect("serializable");
    Manifest::from_toml(&text).map_err(|e| e.errors().to_vec())
}

fn fields(table: &toml::Table) -> Vec<String> {
    match parse(table) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.into_iter().map(|e| e.field).collect(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn valid_manifests_parse_and_survive_canonical_json(table in valid_table()) {
        let manifest = parse(&table).map_err(|e| TestCaseError::fail(format!("{e:?}")))?;
        let json = manifest.to_canonical_json();
        let again = Manifest::from_json(&json).map_err(|e| TestCaseError::fail(e.to_string()))?;
        prop_assert_eq!(&again, &manifest);
        prop_assert_eq!(again.to_canonical_json(), json);
    }

    #[test]
    fn any_text_is_a_manifest_or_errors_never_a_panic(text in "(?s).{0,400}") {
        if let Err(e) = Manifest::from_toml(&text) {
            prop_assert!(!e.errors().is_empty());
        }
    }

    #[test]
    fn accepted_ids_keep_to_the_id_rules(
        // Mostly near misses, so both sides of each rule are tried.
        id in "[a-z0-9-]{0,5}(\\.[a-z0-9_-]{0,5}){0,3}|[a-z0-9.\\-_A-Zé]{0,70}",
    ) {
        let mut table = valid_table_fixed();
        table.insert("id".into(), id.clone().into());
        if parse(&table).is_ok() {
            prop_assert!((3..=64).contains(&id.len()));
            let segments: Vec<&str> = id.split('.').collect();
            prop_assert!(segments.len() >= 2);
            for s in segments {
                prop_assert!(s.starts_with(|c: char| c.is_ascii_lowercase()));
                prop_assert!(!s.ends_with('-'));
                prop_assert!(s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
            }
        } else {
            prop_assert_eq!(fields(&table), vec!["id".to_owned()]);
        }
    }

    #[test]
    fn a_name_over_32_characters_is_always_refused(name in "[a-zé]{33,80}") {
        let mut table = valid_table_fixed();
        table.insert("name".into(), name.into());
        prop_assert_eq!(
            parse(&table).err(),
            Some(vec![FieldError::new("name", Problem::TooLong { max: 32 })])
        );
    }

    #[test]
    fn an_unknown_field_is_refused_where_it_is(
        table in valid_table(),
        key in "[a-z_]{1,12}",
        in_limits in any::<bool>(),
    ) {
        let mut table = table;
        let known = ["manifest", "id", "name", "version", "description", "host_api", "scopes",
            "events", "commands", "widgets", "config", "limits", "writes_per_minute",
            "reads_per_minute", "writes_per_day"];
        prop_assume!(!known.contains(&key.as_str()));
        let field = if in_limits {
            let limits = table.entry("limits").or_insert_with(|| toml::Table::new().into());
            limits.as_table_mut().expect("a table").insert(key.clone(), 1.into());
            format!("limits.{key}")
        } else {
            table.insert(key.clone(), 1.into());
            key
        };
        prop_assert_eq!(
            parse(&table).err(),
            Some(vec![FieldError::new(&field, Problem::UnknownField)])
        );
    }

    #[test]
    fn each_broken_field_is_reported_once_and_only_it(
        table in valid_table(),
        broken in proptest::sample::subsequence(
            vec!["id", "name", "version", "description", "host_api"], 1..=5),
    ) {
        let mut table = table;
        for field in &broken {
            // A list where text belongs: wrong for every one of these.
            table.insert((*field).into(), toml::Value::Array(Vec::new()));
        }
        prop_assert_eq!(fields(&table), broken.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>());
    }
}

/// One fixed valid manifest, for properties that vary a single field.
fn valid_table_fixed() -> toml::Table {
    toml::from_str(
        r#"
manifest = 1
id = "dev.me.hello"
name = "Hello"
version = "0.1.0"
host_api = "^1"
"#,
    )
    .expect("valid TOML")
}
