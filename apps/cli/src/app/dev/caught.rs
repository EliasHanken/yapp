//! Answers caught by the pass-through. A replayed interaction isn't known to the
//! server, so its answer would only be refused: the pass-through answers it itself and
//! prints what the bot would have posted or shown, and never sends it on.
//!
//! An answer in the channel comes back with a stand-in message (a fresh id, never
//! stored anywhere), as the SDKs expect a posted message; editing or deleting a
//! stand-in is caught the same way. `press <custom_id>` presses the newest stand-in
//! with that button.

use std::sync::{Arc, Mutex, PoisonError};

use panel_helper::{Output, terminal_safe};
use time::OffsetDateTime;
use yapp_domain::{ChannelId, InteractionId, MessageId, UserId};
use yapp_protocol::bot::{BotAuthorDto, BotEditRequest, BotMessageDto};
use yapp_protocol::interactions::{
    BotAnswerRequest, BotAnswerResponse, ComponentDto, LATER_SECONDS,
};

use super::recent::Recent;

/// What `later` adds to the three seconds a replay gives.
const LONGER: time::Duration = time::Duration::seconds(LATER_SECONDS as i64 - 3);

/// What a caught request is answered with: a status and a JSON body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caught {
    pub status: u16,
    pub body: Vec<u8>,
}

/// A channel, and its name as people say it (`#general`).
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub channel: ChannelId,
    pub name: &'a str,
}

/// One replayed interaction.
#[derive(Debug, Clone)]
struct Replayed {
    channel: ChannelId,
    /// Where it happened, as people say it (`#general`).
    channel_name: String,
    /// What was done (`/hello world`, `press wave`).
    what: String,
    /// The answer's deadline, as the server would hold the bot to it.
    expires_at: OffsetDateTime,
    /// The bot said that it needs longer: then the deadline is a later one.
    later: bool,
    answered: bool,
}

/// Each forgets after ten minutes or a thousand entries ([`Recent`]).
#[derive(Debug, Default)]
struct State {
    interactions: Recent<InteractionId, Replayed>,
    stand_ins: Recent<MessageId, ChannelId>,
    /// The newest stand-in carrying each button.
    buttons: Recent<String, MessageId>,
}

/// The replayed interactions and the stand-in messages their answers made.
pub struct Replays {
    /// The bot's own user: a stand-in's author.
    bot: UserId,
    state: Mutex<State>,
    out: Output,
}

impl Replays {
    pub fn new(bot: UserId, out: Output) -> Arc<Replays> {
        Arc::new(Replays {
            bot,
            state: Mutex::new(State::default()),
            out,
        })
    }

    /// Remember that interaction `id` was replayed, so its answer is caught.
    pub fn replayed(
        &self,
        id: InteractionId,
        at: Place<'_>,
        what: &str,
        expires_at: OffsetDateTime,
    ) {
        self.state().interactions.insert(
            id,
            Replayed {
                channel: at.channel,
                channel_name: at.name.to_owned(),
                what: what.to_owned(),
                expires_at,
                later: false,
                answered: false,
            },
        );
    }

    /// The stand-in message carrying button `custom_id`, newest first.
    pub fn message_with_button(&self, custom_id: &str) -> Option<MessageId> {
        self.state().buttons.get(custom_id).copied()
    }

    /// The answer to `method` `path` with `body`, if it's one to catch: an answer to a
    /// replayed interaction, or a change to a stand-in. `None`: pass it on.
    pub fn catch(&self, method: &str, path: &str, body: &[u8]) -> Option<Caught> {
        let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        match (method, segments.as_slice()) {
            ("POST", ["v1", "bot", "interactions", id, "answer"]) => {
                let id = id.parse::<InteractionId>().ok()?;
                let replayed = self.state().interactions.get(&id).cloned()?;
                Some(self.answer(id, replayed, body))
            }
            (method @ ("PATCH" | "DELETE"), ["v1", "bot", "channels", _, "messages", id]) => {
                let id = id.parse::<MessageId>().ok()?;
                let channel = *self.state().stand_ins.get(&id)?;
                Some(if method == "PATCH" {
                    self.edit(id, channel, body)
                } else {
                    self.say("caught: the bot would delete its answer");
                    Caught {
                        status: 204,
                        body: Vec::new(),
                    }
                })
            }
            _ => None,
        }
    }

    fn answer(&self, id: InteractionId, replayed: Replayed, body: &[u8]) -> Caught {
        let what = terminal_safe(&replayed.what);
        // As the server would: an interaction is answered once, in time.
        if replayed.answered {
            self.say(&format!(
                "caught: a second answer to {what}; the server would refuse it"
            ));
            return error(410, "interaction_expired");
        }
        if OffsetDateTime::now_utc() > replayed.expires_at {
            self.say(&format!(
                "caught: the answer to {what} came too late (after {}); the server would refuse it",
                if replayed.later { "2 minutes" } else { "3 s" }
            ));
            return error(410, "interaction_expired");
        }
        let Ok(answer) = serde_json::from_slice::<BotAnswerRequest>(body) else {
            self.say(&format!(
                "caught: an answer to {what} the server would refuse"
            ));
            return error(400, "invalid_request");
        };
        if answer.later {
            return self.later(id, &replayed, &answer);
        }
        if let Some(r) = self.state().interactions.get_mut(&id) {
            r.answered = true;
        }
        let message = match (&answer.body, answer.ephemeral) {
            (None, _) => {
                self.say(&format!(
                    "caught: the bot acknowledged {what} without a word"
                ));
                None
            }
            (Some(text), true) => {
                self.say(&format!(
                    "caught: to {what}, the bot would show only to you: {}",
                    terminal_safe(text)
                ));
                None
            }
            (Some(text), false) => {
                self.say(&format!(
                    "caught: to {what}, the bot would post in {}: {}{}",
                    terminal_safe(&replayed.channel_name),
                    terminal_safe(text),
                    buttons(&answer.components)
                ));
                Some(self.stand_in(replayed.channel, text, answer.components))
            }
        };
        let answered = BotAnswerResponse {
            message,
            expires_at: None,
        };
        json(200, &answered)
    }

    /// The bot needs longer: two minutes from the use, once, as the server gives it.
    fn later(&self, id: InteractionId, replayed: &Replayed, answer: &BotAnswerRequest) -> Caught {
        let what = terminal_safe(&replayed.what);
        let alone = BotAnswerRequest {
            later: true,
            ..BotAnswerRequest::default()
        };
        if *answer != alone {
            self.say(&format!(
                "caught: `later` with something else for {what}; the server would refuse it"
            ));
            return error(400, "invalid_request");
        }
        let mut until = replayed.expires_at;
        if !replayed.later {
            until += LONGER;
            if let Some(r) = self.state().interactions.get_mut(&id) {
                (r.later, r.expires_at) = (true, until);
            }
            self.say(&format!("caught: the bot needs longer for {what}"));
        }
        json(
            200,
            &BotAnswerResponse {
                message: None,
                expires_at: Some(until),
            },
        )
    }

    fn edit(&self, id: MessageId, channel: ChannelId, body: &[u8]) -> Caught {
        let Ok(edit) = serde_json::from_slice::<BotEditRequest>(body) else {
            self.say("caught: an edit of its answer the server would refuse");
            return error(400, "invalid_request");
        };
        self.say(&format!(
            "caught: the bot would change its answer to: {}{}",
            terminal_safe(&edit.body),
            buttons(edit.components.as_deref().unwrap_or_default())
        ));
        let mut message =
            self.message(id, channel, &edit.body, edit.components.unwrap_or_default());
        message.edited_at = Some(OffsetDateTime::now_utc());
        json(200, &message)
    }

    /// A stand-in for an answer posted in `channel`, remembered with its buttons.
    fn stand_in(
        &self,
        channel: ChannelId,
        text: &str,
        components: Vec<ComponentDto>,
    ) -> BotMessageDto {
        let message = self.message(MessageId::new(), channel, text, components);
        let mut state = self.state();
        state.stand_ins.insert(message.id, channel);
        for c in &message.components {
            if let ComponentDto::Button(b) = c {
                state.buttons.insert(b.custom_id.clone(), message.id);
            }
        }
        message
    }

    fn message(
        &self,
        id: MessageId,
        channel: ChannelId,
        text: &str,
        components: Vec<ComponentDto>,
    ) -> BotMessageDto {
        BotMessageDto {
            id,
            channel_id: channel,
            seq: None,
            thread_root: None,
            reply_to: None,
            author: BotAuthorDto {
                id: self.bot,
                bot: true,
            },
            body: text.to_owned(),
            created_at: OffsetDateTime::now_utc(),
            edited_at: None,
            deleted: false,
            forwarded: false,
            way: None,
            model: None,
            effort: None,
            components,
        }
    }

    fn say(&self, line: &str) {
        (self.out)(format!("[replay] {line}"));
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// ` [Wave back: wave]` for a message's buttons, selects, note and card.
fn buttons(components: &[ComponentDto]) -> String {
    let shown: Vec<String> = components
        .iter()
        .filter_map(|c| match c {
            ComponentDto::Button(b) => Some(format!(
                "{}: {}",
                terminal_safe(&b.label),
                terminal_safe(&b.custom_id)
            )),
            ComponentDto::Select(s) => Some(format!("a select: {}", terminal_safe(&s.custom_id))),
            ComponentDto::Note(n) => Some(format!("note: {}", terminal_safe(&n.text))),
            ComponentDto::Card(card) => Some(match card.content.len() {
                1 => "a card: 1 node".to_owned(),
                n => format!("a card: {n} nodes"),
            }),
            ComponentDto::Unknown(_) => None,
        })
        .collect();
    if shown.is_empty() {
        String::new()
    } else {
        format!(" [{}]", shown.join(", "))
    }
}

fn json(status: u16, value: &impl serde::Serialize) -> Caught {
    Caught {
        status,
        body: serde_json::to_vec(value).unwrap_or_default(),
    }
}

fn error(status: u16, code: &str) -> Caught {
    json(
        status,
        &serde_json::json!({ "error": { "code": code, "message": "caught by yapp-cli app dev" } }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soon() -> OffsetDateTime {
        OffsetDateTime::now_utc() + time::Duration::seconds(3)
    }

    fn at(channel: ChannelId) -> Place<'static> {
        Place {
            channel,
            name: "#general",
        }
    }

    fn replays() -> (Arc<Replays>, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&lines);
        let out: Output = Arc::new(move |l| sink.lock().unwrap().push(l));
        (Replays::new(UserId::new(), out), lines)
    }

    #[test]
    fn only_a_replayed_interactions_answer_is_caught() {
        let (r, lines) = replays();
        let known = InteractionId::new();
        let channel = ChannelId::new();
        r.replayed(known, at(channel), "/hello", soon());
        let body = br#"{"body":"Hello, Alice!","components":[{"type":"button","custom_id":"wave","label":"Wave back"}]}"#;

        let other = format!("/v1/bot/interactions/{}/answer", InteractionId::new());
        assert_eq!(r.catch("POST", &other, body), None, "a real one passes on");

        let path = format!("/v1/bot/interactions/{known}/answer");
        let caught = r.catch("POST", &path, body).expect("caught");
        assert_eq!(caught.status, 200);
        let answer: BotAnswerResponse = serde_json::from_slice(&caught.body).unwrap();
        let message = answer.message.expect("a stand-in");
        assert_eq!(message.channel_id, channel);
        assert_eq!(message.body, "Hello, Alice!");
        assert_eq!(r.message_with_button("wave"), Some(message.id));
        let said = lines.lock().unwrap().join("\n");
        assert!(
            said.contains("would post in #general: Hello, Alice! [Wave back: wave]"),
            "{said}"
        );

        let again = r.catch("POST", &path, body).expect("still caught");
        assert_eq!(again.status, 410, "answered once");
    }

    #[test]
    fn a_private_answer_and_an_ack_are_described() {
        let (r, lines) = replays();
        let (a, b) = (InteractionId::new(), InteractionId::new());
        r.replayed(a, at(ChannelId::new()), "press wave", soon());
        r.replayed(b, at(ChannelId::new()), "/quiet", soon());
        let caught = r
            .catch(
                "POST",
                &format!("/v1/bot/interactions/{a}/answer"),
                br#"{"body":"hi","ephemeral":true}"#,
            )
            .unwrap();
        assert_eq!(caught.body, br#"{}"#);
        r.catch("POST", &format!("/v1/bot/interactions/{b}/answer"), b"{}")
            .unwrap();
        let said = lines.lock().unwrap().join("\n");
        assert!(
            said.contains("to press wave, the bot would show only to you: hi"),
            "{said}"
        );
        assert!(
            said.contains("acknowledged /quiet without a word"),
            "{said}"
        );
    }

    #[test]
    fn editing_a_stand_in_is_caught_and_a_real_message_is_not() {
        let (r, _) = replays();
        let id = InteractionId::new();
        let channel = ChannelId::new();
        r.replayed(id, at(channel), "/hello", soon());
        r.catch(
            "POST",
            &format!("/v1/bot/interactions/{id}/answer"),
            br#"{"body":"one","components":[{"type":"button","custom_id":"again","label":"Again"}]}"#,
        )
        .unwrap();
        let stand_in = r.message_with_button("again").unwrap();
        let edit = format!("/v1/bot/channels/{channel}/messages/{stand_in}");
        let caught = r.catch("PATCH", &edit, br#"{"body":"two"}"#).unwrap();
        let message: BotMessageDto = serde_json::from_slice(&caught.body).unwrap();
        assert_eq!((message.id, message.body.as_str()), (stand_in, "two"));
        assert_eq!(r.catch("DELETE", &edit, b"").unwrap().status, 204);
        let real = format!("/v1/bot/channels/{channel}/messages/{}", MessageId::new());
        assert_eq!(r.catch("PATCH", &real, br#"{"body":"x"}"#), None);
    }

    #[test]
    fn a_late_answer_is_refused_as_the_server_would() {
        let (r, lines) = replays();
        let id = InteractionId::new();
        let past = OffsetDateTime::now_utc() - time::Duration::seconds(1);
        r.replayed(id, at(ChannelId::new()), "/slow", past);
        let caught = r
            .catch(
                "POST",
                &format!("/v1/bot/interactions/{id}/answer"),
                br#"{"body":"x"}"#,
            )
            .unwrap();
        assert_eq!(caught.status, 410);
        assert!(lines.lock().unwrap().join("").contains("too late"));
    }

    #[test]
    fn a_bot_that_needs_longer_gets_the_time_the_server_would_give() {
        let (r, lines) = replays();
        let id = InteractionId::new();
        let used = OffsetDateTime::now_utc();
        r.replayed(id, at(ChannelId::new()), "/slow", soon());
        let path = format!("/v1/bot/interactions/{id}/answer");
        for _ in 0..2 {
            let caught = r.catch("POST", &path, br#"{"later":true}"#).unwrap();
            assert_eq!(caught.status, 200);
            let answer: BotAnswerResponse = serde_json::from_slice(&caught.body).unwrap();
            let given = answer.expires_at.expect("a new time") - used;
            assert!((120..=121).contains(&given.whole_seconds()), "{given}");
        }
        let caught = r.catch("POST", &path, br#"{"body":"Done"}"#).unwrap();
        assert_eq!(caught.status, 200, "it isn't answered yet");
        let said = lines.lock().unwrap().join("\n");
        assert_eq!(said.matches("the bot needs longer for /slow").count(), 1);
    }

    #[test]
    fn what_the_bot_says_is_made_safe_for_the_terminal() {
        let (r, lines) = replays();
        let id = InteractionId::new();
        r.replayed(id, at(ChannelId::new()), "/hello", soon());
        r.catch(
            "POST",
            &format!("/v1/bot/interactions/{id}/answer"),
            "{\"body\":\"hi\\u001b]52;c;x\\u0007\"}".as_bytes(),
        )
        .unwrap();
        let said = lines.lock().unwrap().join("\n");
        assert!(!said.contains('\u{1b}'), "{said:?}");
    }
}
