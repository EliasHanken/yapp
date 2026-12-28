//! What an app card says and does, apart from drawing it: who added the app and when,
//! which of its commands work in the open channel, and what pressing the card's
//! buttons asks for.

use jiff::tz::TimeZone;
use time::OffsetDateTime;
use yapp_protocol::apps::WorkspaceAppDto;
use yapp_protocol::http::UserDto;
use yapp_protocol::interactions::CommandDto;

/// What a button on the card asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppCardAction {
    /// Start typing this command (its name) in the channel's composer.
    UseCommand(String),
    /// Open the Apps page (owners and admins).
    Manage,
}

/// "Added by Alice · 16 December 2026", or without the name once their account is gone.
pub fn added_line(by: Option<&UserDto>, at: OffsetDateTime, tz: &TimeZone) -> String {
    let day = jiff::Timestamp::from_second(at.unix_timestamp())
        .map(|ts| ts.to_zoned(tz.clone()).strftime("%-d %B %Y").to_string())
        .unwrap_or_default();
    match by {
        Some(user) => format!("Added by {} · {day}", shown_name(user)),
        None => format!("Added {day}"),
    }
}

/// The names of `app`'s commands that can be used in the open channel, whose commands
/// are `here`: the bot must be able to read the channel for them to reach it.
pub fn usable_here(app: &WorkspaceAppDto, here: &[CommandDto]) -> Vec<String> {
    app.commands
        .iter()
        .filter(|c| {
            here.iter()
                .any(|h| h.bot.id == app.bot.id && h.name == c.name)
        })
        .map(|c| c.name.clone())
        .collect()
}

/// The name a person or bot goes by: the display name, or the username if there's none.
pub fn shown_name(user: &UserDto) -> &str {
    match user.display_name.is_empty() {
        true => &user.username,
        false => &user.display_name,
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use yapp_domain::{InstallationId, UserId};
    use yapp_protocol::apps::AppCommandDto;

    use super::*;

    fn user(name: &str, bot: bool) -> UserDto {
        UserDto {
            id: UserId::new(),
            username: name.to_lowercase(),
            display_name: name.to_owned(),
            avatar: None,
            bot,
        }
    }

    fn app(commands: &[&str]) -> WorkspaceAppDto {
        WorkspaceAppDto {
            app_id: None,
            bot: user("Dice", true),
            name: "Dice".into(),
            description: None,
            added_by: None,
            added_at: datetime!(2026-12-16 10:00 UTC),
            commands: commands
                .iter()
                .map(|n| AppCommandDto {
                    name: (*n).into(),
                    description: String::new(),
                    options: vec![],
                })
                .collect(),
            scopes: vec![],
            official: false,
            made_by_you: false,
        }
    }

    #[test]
    fn it_says_who_added_the_app_and_on_which_day() {
        let at = datetime!(2026-12-16 23:30 UTC);
        let utc = TimeZone::UTC;
        assert_eq!(
            added_line(Some(&user("Alice", false)), at, &utc),
            "Added by Alice · 16 December 2026"
        );
        assert_eq!(added_line(None, at, &utc), "Added 16 December 2026");
        // The day where you are.
        let tokyo = TimeZone::get("Asia/Tokyo").unwrap();
        assert_eq!(added_line(None, at, &tokyo), "Added 17 December 2026");
    }

    #[test]
    fn only_commands_that_reach_its_bot_here_can_be_used() {
        let dice = app(&["roll", "flip"]);
        let command = |name: &str, bot: &UserDto| CommandDto {
            installation_id: InstallationId::new(),
            name: name.into(),
            description: String::new(),
            usage: None,
            options: vec![],
            bot: bot.clone(),
        };
        let other = user("Other", true);
        let here = [command("roll", &dice.bot), command("flip", &other)];
        assert_eq!(usable_here(&dice, &here), ["roll"]);
        assert!(usable_here(&dice, &[]).is_empty());
    }
}
