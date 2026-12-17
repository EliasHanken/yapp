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
        "widgets" => "Show widgets in the Details panel",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scope_has_plain_words() {
        for scope in yapp_app_manifest::Scope::ALL {
            assert_ne!(scope_meaning(scope.as_str()), scope.as_str(), "{scope}");
        }
        assert_eq!(scope_meaning("calendar:read"), "calendar:read");
    }
}
