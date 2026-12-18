//! What the palette's preview pane shows for an action (#165): plain data, and at most
//! one smart hint.
//!
//! The hint rule (founder decision, #165): a hint uses only what the person can already
//! see (presence and status), never anything newly tracked; it is one line; and it never
//! changes a choice or sends anything. [`Hint`] can only be made from a
//! [`SeenPresence`], so nothing else can leak in. AI hints come later, marked as AI and
//! under the AI decision record.

use yapp_domain::Status;

use super::context::SeenPresence;

/// What an action will do, for the palette's preview pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub title: String,
    /// What happens when it runs, in a sentence or two.
    pub body: String,
    /// Labelled facts under it: a command's usage, the app it's from.
    pub facts: Vec<(&'static str, String)>,
    pub hint: Option<Hint>,
}

/// One line of context beside a preview, from what the person can already see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint(String);

impl Hint {
    /// The hint `person`'s shown status gives, if any: nothing while they're online.
    pub fn from_presence(person: &SeenPresence) -> Option<Hint> {
        let name = &person.name;
        let line = match (person.status, person.back_at) {
            (Status::Online, _) => return None,
            // A status a newer server shows: nothing known to say.
            (Status::Unknown, _) => return None,
            (Status::Idle, Some(back)) => {
                format!(
                    "{name} is away until {:02}:{:02}",
                    back.hour(),
                    back.minute()
                )
            }
            (Status::Idle, None) => format!("{name} is idle"),
            (Status::DoNotDisturb, _) => format!("{name} has Do not disturb on"),
            (Status::Offline, _) => format!("{name} is offline"),
        };
        Some(Hint(line))
    }

    /// The line to show.
    pub fn line(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann(status: Status, back_at: Option<time::Time>) -> SeenPresence {
        SeenPresence {
            name: "Ann".into(),
            status,
            back_at,
        }
    }

    #[test]
    fn a_hint_says_only_what_their_status_shows() {
        let line = |p: SeenPresence| Hint::from_presence(&p).map(|h| h.line().to_owned());
        assert_eq!(
            line(ann(
                Status::Idle,
                Some(time::Time::from_hms(8, 30, 0).unwrap())
            ))
            .as_deref(),
            Some("Ann is away until 08:30")
        );
        assert_eq!(
            line(ann(Status::Idle, None)).as_deref(),
            Some("Ann is idle")
        );
        assert_eq!(
            line(ann(Status::DoNotDisturb, None)).as_deref(),
            Some("Ann has Do not disturb on")
        );
        assert_eq!(
            line(ann(Status::Offline, None)).as_deref(),
            Some("Ann is offline")
        );
        assert_eq!(line(ann(Status::Online, None)), None, "nothing to say");
    }
}
