//! What each app scope lets an app do, in plain words: one wording for every place that
//! shows it, the Apps settings page's review and the app card members open.

/// What `scope` lets an app do; an unknown one by its name.
pub fn scope_meaning(scope: &str) -> &str {
    match scope {
        "asks" => "Ask the owner and admins for a yes, with a card in the chat",
        "commands" => "Add slash commands, and answer them and its buttons",
        "docs:read" => "Read the docs its owner let it into",
        "docs:write" => "Change the docs its owner lets it write in",
        "games" => "Run its game's program, and hear what people do in that game",
        "members:read" => "See who's in the workspace",
        "messages:read" => "Read messages in the channels it can see",
        "messages:write" => "Post messages, and edit and delete its own",
        "reactions:write" => "Add and remove its own reactions",
        "voice:speak" => {
            "Play sound in the voice rooms you allow, and see who's there and when they talk, \
             without hearing them"
        }
        "widgets" => "Show panels on a tab beside the chat, and widgets in Details",
        other => other,
    }
}

/// What an app with `scopes` may do besides showing its panels, as a sentence.
pub fn besides_panels(scopes: &[String]) -> Option<String> {
    let others = scopes.iter().filter(|s| *s != "widgets");
    let others: Vec<String> = others
        .map(|scope| {
            let mut words = scope_meaning(scope).chars();
            let first = words.next().map(|c| c.to_ascii_lowercase());
            first.into_iter().chain(words).collect()
        })
        .collect();
    (!others.is_empty()).then(|| format!("It may also {}.", others.join("; ")))
}

/// What an app with `scopes` gets to read, before anyone says yes to it.
pub fn reads(scopes: &[String]) -> Vec<&'static str> {
    let has = |scope: &str| scopes.iter().any(|s| s == scope);
    // Its buttons are on what it says and on what it shows.
    let presses = !has("commands") && has("widgets");
    let reads = [
        ("messages:read", "messages in the channels it can see"),
        ("docs:read", "the docs its owner let it into"),
        ("members:read", "who's in the workspace"),
        (
            "commands",
            "what's typed into its commands, and who presses its buttons",
        ),
        ("games", "what people do in its game, without their names"),
        (
            "asks",
            "what's answered when it asks for a yes, without by whom",
        ),
        // From our API it hears whether anyone is there and listens. The media server tells
        // everything that's connected to a room the rest.
        (
            "voice:speak",
            "who's in the voice rooms you allow it in, and when they talk",
        ),
    ];
    let reads = reads.into_iter().filter(|(scope, _)| has(scope));
    let presses = presses.then_some("who presses its buttons");
    reads.map(|(_, what)| what).chain(presses).collect()
}

/// What people may worry an app with `scopes` does, and it can't.
pub fn cannot(scopes: &[String]) -> Vec<&'static str> {
    let has = |scope: &str| scopes.iter().any(|s| s == scope);
    [
        (!has("messages:read"), "read your messages"),
        (!has("members:read"), "list who's in the workspace"),
        // There's no such scope: a bot that plays sound in a call can't hear it.
        (true, "listen in on calls"),
    ]
    .into_iter()
    .filter(|(cannot, _)| *cannot)
    .map(|(_, what)| what)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_reads_and_cant_do_never_contradict() {
        let scopes = |all: &[&str]| all.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let quiet = scopes(&["commands", "messages:write"]);
        assert_eq!(
            reads(&quiet),
            ["what's typed into its commands, and who presses its buttons"]
        );
        assert_eq!(
            cannot(&quiet),
            [
                "read your messages",
                "list who's in the workspace",
                "listen in on calls"
            ]
        );
        let all = scopes(&["commands", "members:read", "messages:read"]);
        assert_eq!(reads(&all).len(), 3);
        assert_eq!(cannot(&all), ["listen in on calls"]);
        assert_eq!(
            reads(&scopes(&["games"])),
            ["what people do in its game, without their names"]
        );
        assert_eq!(
            reads(&scopes(&["asks", "messages:write"])),
            ["what's answered when it asks for a yes, without by whom"]
        );
        let plays = scopes(&["voice:speak"]);
        assert_eq!(
            reads(&plays),
            ["who's in the voice rooms you allow it in, and when they talk"]
        );
        assert!(scope_meaning("voice:speak").contains("see who's there and when they talk"));
        assert!(cannot(&plays).contains(&"listen in on calls"));
        assert!(reads(&[]).is_empty());
        assert_eq!(reads(&scopes(&["widgets"])), ["who presses its buttons"]);
    }

    #[test]
    fn what_a_bot_may_do_besides_its_panels_is_a_sentence() {
        let besides =
            |all: &[&str]| besides_panels(&all.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(besides(&["widgets"]), None);
        assert_eq!(
            besides(&["members:read", "widgets", "reactions:write"]).as_deref(),
            Some("It may also see who's in the workspace; add and remove its own reactions.")
        );
    }

    #[test]
    fn every_scope_has_plain_words() {
        for scope in yapp_app_manifest::Scope::ALL {
            assert_ne!(scope_meaning(scope.as_str()), scope.as_str(), "{scope}");
        }
        assert_eq!(scope_meaning("calendar:read"), "calendar:read");
    }
}
