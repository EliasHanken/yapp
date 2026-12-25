//! What each app scope lets an app do, in plain words: one wording for every place that
//! shows it, the Apps settings page's review and the app card members open.

/// What `scope` lets an app do; an unknown one by its name.
pub fn scope_meaning(scope: &str) -> &str {
    match scope {
        "commands" => "Add slash commands, and answer them and its buttons",
        "members:read" => "See who's in the workspace",
        "messages:read" => "Read messages in the channels it can see",
        "messages:write" => "Post messages, and edit and delete its own",
        "reactions:write" => "Add and remove its own reactions",
        "widgets" => "Show widgets in Details, and pages on a tab beside the chat",
        other => other,
    }
}

/// What an app with `scopes` gets to read, before anyone says yes to it.
pub fn reads(scopes: &[String]) -> Vec<&'static str> {
    let has = |scope: &str| scopes.iter().any(|s| s == scope);
    [
        ("messages:read", "messages in the channels it can see"),
        ("members:read", "who's in the workspace"),
        (
            "commands",
            "what's typed into its commands, and who presses its buttons",
        ),
    ]
    .into_iter()
    .filter(|(scope, _)| has(scope))
    .map(|(_, what)| what)
    .collect()
}

/// What people may worry an app with `scopes` does, and it can't.
pub fn cannot(scopes: &[String]) -> Vec<&'static str> {
    let has = |scope: &str| scopes.iter().any(|s| s == scope);
    [
        (!has("messages:read"), "read your messages"),
        (!has("members:read"), "list who's in the workspace"),
        // There's no such scope: the bot API has no way into a call.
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
        assert!(reads(&[]).is_empty());
    }

    #[test]
    fn every_scope_has_plain_words() {
        for scope in yapp_app_manifest::Scope::ALL {
            assert_ne!(scope_meaning(scope.as_str()), scope.as_str(), "{scope}");
        }
        assert_eq!(scope_meaning("calendar:read"), "calendar:read");
    }
}
