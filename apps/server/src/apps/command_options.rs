//! A command's typed options (M3 slice 11): every value is checked, and resolved to
//! what it names, before the bot sees it. A person is a member of the channel's
//! workspace, a channel is one of its channels the person using the command can read,
//! a number is finite, a choice is one the manifest lists, a time is ahead and within a
//! year, required values are there, and text is one bounded line. Nothing outside the
//! workspace can be named, and a channel the person can't read answers as one that
//! doesn't exist.

use std::collections::HashMap;

use sqlx::PgConnection;
use time::{OffsetDateTime, PrimitiveDateTime, UtcOffset};
use uuid::Uuid;
use yapp_app_manifest::{Command, CommandOption, OptionKind};
use yapp_domain::command_option::{
    MAX_OPTIONS, OptionError, Slot, channel_name, choice_of, number_of, person_name, split_line,
    time_of, typed_value,
};
use yapp_domain::{ChannelId, ProfileImageId, UserId, WorkspaceId};
use yapp_protocol::bot::BotMemberDto;
use yapp_protocol::interactions::{ChannelRefDto, OptionInputDto, OptionValue, OptionValueDto};

use crate::apps::live::known_to;
use crate::authz::readable_predicate;
use crate::error::AppError;

/// The furthest a person's clock may be from UTC: 14 hours.
const MAX_OFFSET_MINUTES: i16 = 14 * 60;

/// Who used the command, where, and when.
pub struct Used {
    pub person: UserId,
    pub workspace: WorkspaceId,
    pub now: OffsetDateTime,
    /// The person's offset from UTC, in minutes.
    pub offset_minutes: i16,
}

/// `command`'s options' values: from `inputs` when the person's app filled them in,
/// else read from `text` a word each. Checked and resolved, in the manifest's order,
/// the empty optional ones left out.
pub async fn resolve(
    conn: &mut PgConnection,
    used: &Used,
    command: &Command,
    text: &str,
    inputs: Vec<OptionInputDto>,
) -> Result<Vec<OptionValueDto>, AppError> {
    if command.options.is_empty() {
        if !inputs.is_empty() {
            return Err(invalid(format!("/{} takes no options", command.name)));
        }
        return Ok(Vec::new());
    }
    if !(-MAX_OFFSET_MINUTES..=MAX_OFFSET_MINUTES).contains(&used.offset_minutes) {
        return Err(invalid("utc_offset_minutes is out of range".to_owned()));
    }
    let offset = UtcOffset::from_whole_seconds(i32::from(used.offset_minutes) * 60)
        .map_err(|_| invalid("utc_offset_minutes is out of range".to_owned()))?;
    let raw = raw_values(command, text, inputs, used.now, offset)?;
    let mut values = Vec::new();
    for (option, raw) in command.options.iter().zip(raw) {
        let typed = typed_value(&raw).map_err(|e| said(option, e))?;
        let Some(typed) = typed else {
            if option.required {
                return Err(said(option, OptionError::Missing));
            }
            continue;
        };
        let value = match option.kind {
            OptionKind::Text => OptionValue::Text {
                text: typed.to_owned(),
            },
            OptionKind::Number => {
                let number = number_of(typed).map_err(|e| said(option, e))?;
                OptionValue::Number {
                    number: json_number(number)
                        .ok_or_else(|| said(option, OptionError::NotNumber))?,
                }
            }
            OptionKind::Choice => OptionValue::Choice {
                choice: choice_of(typed, &option.choices)
                    .map_err(|e| said(option, e))?
                    .to_owned(),
            },
            OptionKind::Time => OptionValue::Time {
                at: time_of(typed, used.now, offset).map_err(|e| said(option, e))?,
            },
            OptionKind::Person => OptionValue::Person {
                user: member(conn, used, person_name(typed))
                    .await?
                    .ok_or_else(|| said(option, OptionError::NoSuchPerson))?,
            },
            OptionKind::Channel => OptionValue::Channel {
                channel: channel(conn, used, channel_name(typed))
                    .await?
                    .ok_or_else(|| said(option, OptionError::NoSuchChannel))?,
            },
        };
        values.push(OptionValueDto {
            name: option.name.clone(),
            value,
        });
    }
    Ok(values)
}

/// One raw value per option, in order: the inputs by name (each a declared option,
/// once), or `text` split a word each.
fn raw_values(
    command: &Command,
    text: &str,
    inputs: Vec<OptionInputDto>,
    now: OffsetDateTime,
    offset: UtcOffset,
) -> Result<Vec<String>, AppError> {
    if inputs.is_empty() {
        let slots: Vec<Slot> = (command.options.iter())
            .map(|o| Slot {
                kind: o.kind,
                required: o.required,
            })
            .collect();
        let local = now.to_offset(offset);
        let here = PrimitiveDateTime::new(local.date(), local.time());
        return Ok(split_line(&slots, text, here));
    }
    if inputs.len() > MAX_OPTIONS {
        return Err(invalid(format!("at most {MAX_OPTIONS} options")));
    }
    let mut by_name: HashMap<String, String> = HashMap::new();
    for input in inputs {
        if !command.options.iter().any(|o| o.name == input.name) {
            return Err(invalid(format!(
                "/{} has no option called {}",
                command.name,
                shown(&input.name)
            )));
        }
        if by_name.insert(input.name.clone(), input.value).is_some() {
            return Err(invalid(format!("{} is given twice", input.name)));
        }
    }
    Ok(command
        .options
        .iter()
        .map(|o| by_name.remove(&o.name).unwrap_or_default())
        .collect())
}

/// A finite number for JSON, whole numbers kept whole.
fn json_number(n: f64) -> Option<serde_json::Number> {
    const WHOLE: f64 = 9_007_199_254_740_992.0; // 2^53: exact as an f64
    if n.fract() == 0.0 && n.abs() <= WHOLE {
        #[allow(clippy::cast_possible_truncation)] // whole and within 2^53
        return Some(serde_json::Number::from(n as i64));
    }
    serde_json::Number::from_f64(n)
}

/// The member of the workspace called `username`, if the person may know of them.
async fn member(
    conn: &mut PgConnection,
    used: &Used,
    username: &str,
) -> Result<Option<BotMemberDto>, AppError> {
    let row: Option<(Uuid, String, String, Option<Uuid>, bool)> = sqlx::query_as(concat!(
        "SELECT u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' \
         FROM users u JOIN memberships m ON m.user_id = u.id \
         WHERE m.workspace_id = $1 AND lower(u.username) = lower($2) AND ",
        known_to!("u.id", "$3"),
    ))
    .bind(used.workspace.as_uuid())
    .bind(username)
    .bind(used.person.as_uuid())
    .fetch_optional(conn)
    .await?;
    Ok(
        row.map(|(id, username, display_name, avatar, bot)| BotMemberDto {
            id: UserId::from_uuid(id),
            username,
            display_name,
            avatar: avatar.map(ProfileImageId::from_uuid),
            bot,
        }),
    )
}

/// The channel of the person's workspace called `name` that they can read. Rooms may share
/// a name: a channel that stays comes first, then the room there longest.
async fn channel(
    conn: &mut PgConnection,
    used: &Used,
    name: &str,
) -> Result<Option<ChannelRefDto>, AppError> {
    let row: Option<(Uuid, String)> = sqlx::query_as(concat!(
        "SELECT c.id, c.name FROM channels c WHERE c.workspace_id = $2 AND c.name = lower($3) \
         AND c.kind <> 'direct' AND ",
        readable_predicate!("$1"),
        " ORDER BY c.is_room, c.created_at, c.id LIMIT 1"
    ))
    .bind(used.person.as_uuid())
    .bind(used.workspace.as_uuid())
    .bind(name)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(id, name)| ChannelRefDto {
        id: ChannelId::from_uuid(id),
        name,
    }))
}

fn said(option: &CommandOption, error: OptionError) -> AppError {
    invalid(format!("{} {error}", option.name))
}

fn invalid(message: String) -> AppError {
    AppError::InvalidRequest(message)
}

/// A name someone sent, cut short and without hidden characters, to say back.
fn shown(name: &str) -> String {
    name.chars()
        .filter(|c| !yapp_domain::has_hidden_characters(c.encode_utf8(&mut [0; 4])))
        .take(32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_number_stays_whole() {
        assert_eq!(
            json_number(3.0).map(|n| n.to_string()),
            Some("3".to_owned())
        );
        assert_eq!(
            json_number(2.5).map(|n| n.to_string()),
            Some("2.5".to_owned())
        );
        assert_eq!(
            json_number(-0.0).map(|n| n.to_string()),
            Some("0".to_owned())
        );
    }
}
