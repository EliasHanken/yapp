//! How people and direct-message conversations are shown.

use yapp_protocol::http::UserDto;

/// Whether `user`'s account is deleted: the server gives those names nobody else may have.
pub(crate) fn is_deleted(user: &UserDto) -> bool {
    const BEGINS: &str = "deleted-";
    let start = user.username.get(..BEGINS.len());
    start.is_some_and(|start| start.eq_ignore_ascii_case(BEGINS))
}

/// A conversation is named by its other members, by display name.
pub fn conversation_name(others: &[UserDto]) -> String {
    if others.is_empty() {
        return "Just you".into();
    }
    others
        .iter()
        .map(|u| u.display_name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Does `person` match what was typed in the picker (username or display name, any case)?
pub fn matches_query(person: &UserDto, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    person.username.to_lowercase().contains(&q) || person.display_name.to_lowercase().contains(&q)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yapp_domain::UserId;

    fn user(username: &str, display: &str) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: username.into(),
            display_name: display.into(),
            avatar: None,
            bot: false,
        }
    }

    #[test]
    fn a_conversation_is_named_by_the_other_people() {
        assert_eq!(conversation_name(&[user("bob", "Bob")]), "Bob");
        let group = [
            user("bob", "Bob"),
            user("carol", "Carol K"),
            user("dan", "Dan"),
        ];
        assert_eq!(conversation_name(&group), "Bob, Carol K, Dan");
        assert_eq!(conversation_name(&[]), "Just you", "everyone else left");
    }

    #[test]
    fn the_picker_matches_names_in_any_case() {
        let carol = user("carol", "Carol Kowalski");
        assert!(matches_query(&carol, ""));
        assert!(matches_query(&carol, "  "));
        assert!(matches_query(&carol, "CAR"));
        assert!(matches_query(&carol, "kowal"));
        assert!(!matches_query(&carol, "bob"));
    }
}
