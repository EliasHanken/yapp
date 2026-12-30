//! Whose word is an order: the one place that decides it, and it asks nobody. By the account,
//! never by a name, and only in the agent's one channel.

use std::time::Duration;

use yapp_bot::types::BotMessageDto;
use yapp_domain::{ChannelId, MessageId, UserId, mentions};

use crate::config::Partner;

/// How old an order may be. One that waited longer isn't what its owner has in mind now.
pub const TOO_OLD: Duration = Duration::from_secs(10 * 60);

/// Who the agent is, and whom it hears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Me {
    pub agent: UserId,
    pub username: String,
    pub owner: UserId,
    /// What people read of the owner.
    pub owner_name: String,
    pub channel: ChannelId,
    /// The other agent of the same owner that it works with.
    pub partner: Option<Partner>,
}

impl Me {
    fn is_named_in(&self, text: &str) -> bool {
        is_named(&self.username, text)
    }
}

/// Whether `text` names the bot `username`: `@atlas-bot`, or that without the ending that every bot
/// gets.
pub fn is_named(username: &str, text: &str) -> bool {
    let short = username.strip_suffix("-bot");
    mentions(text, username) || short.is_some_and(|name| mentions(text, name))
}

/// What a message is to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    /// The owner's own word, to the agent: it goes to the console.
    Order,
    /// The owner's, but changed since: what was read first can't be told any more.
    Changed,
    /// The owner's, from too long ago.
    Old,
    /// The owner passed on what somebody else wrote.
    PassedOn,
    /// Another person speaks to the agent.
    Stranger,
    /// Not to the agent, or from a program.
    Nothing,
}

/// Whether `text` tells the agent to stop: it begins with that word, but for its name and others':
/// "@atlas @forge stop" is for both. "Stopp" is the same in Norwegian.
/// `Some(true)` if it says nothing else. "Stop using tabs" is a wish while nothing runs.
pub fn says_stop(text: &str, me: &Me) -> Option<bool> {
    let is_a_name = |word: &&str| word.starts_with('@') || me.is_named_in(word);
    let mut words = text.split_whitespace().filter(|word| !is_a_name(word));
    let sign = |c: char| !c.is_alphanumeric();
    let first = words.next()?.trim_matches(sign);
    ["stop", "stopp"]
        .iter()
        .any(|stop| first.eq_ignore_ascii_case(stop))
        .then(|| words.next().is_none())
}

/// What `message` is, `age` after it was written. `is_ours` knows the agent's own messages.
///
/// The server has to be one that marks what's passed on (`bot.forwarded.v1`). Whoever calls
/// this has made sure of it.
pub fn weigh(
    message: &BotMessageDto,
    me: &Me,
    is_ours: impl Fn(MessageId) -> bool,
    age: Duration,
) -> Word {
    let author = &message.author;
    if message.channel_id != me.channel || message.deleted || author.bot || author.id == me.agent {
        return Word::Nothing;
    }
    let to_the_agent = me.is_named_in(&message.body) || message.reply_to.is_some_and(is_ours);
    if !to_the_agent {
        return Word::Nothing;
    }
    if author.id != me.owner {
        return Word::Stranger;
    }
    if message.forwarded {
        return Word::PassedOn;
    }
    if message.edited_at.is_some() {
        return Word::Changed;
    }
    if age > TOO_OLD {
        return Word::Old;
    }
    Word::Order
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub fn me() -> Me {
        Me {
            agent: UserId::new(),
            username: "atlas-bot".into(),
            owner: UserId::new(),
            owner_name: "Mira".into(),
            channel: ChannelId::new(),
            partner: None,
        }
    }

    /// `body` by `author` in the agent's channel, as the server sends it.
    pub fn message(me: &Me, author: UserId, body: &str) -> BotMessageDto {
        let sent = json!({ "id": MessageId::new(), "channel_id": me.channel, "seq": 1,
            "author": { "id": author, "bot": false }, "body": body,
            "created_at": "2026-12-29T18:00:00Z" });
        serde_json::from_value(sent).unwrap()
    }

    fn now(message: &BotMessageDto, me: &Me) -> Word {
        weigh(message, me, |_| false, Duration::from_secs(1))
    }

    #[test]
    fn stop_is_the_first_word() {
        let me = me();
        for (text, says) in [
            ("@atlas stop", Some(true)),
            ("@Atlas-bot, STOP!", Some(true)),
            ("stop.", Some(true)),
            ("@atlas Stopp!", Some(true)),
            ("@atlas stopp nå", Some(false)),
            ("@atlas stoppp", None),
            ("Stop @atlas", Some(true)),
            ("@atlas @forge stop", Some(true)),
            ("@forge, @atlas: stop!", Some(true)),
            ("@atlas tell @forge to stop", None),
            ("@atlas stop that now", Some(false)),
            ("@atlas stop using tabs", Some(false)),
            ("@atlas don't stop", None),
            ("@atlas stopwatch", None),
            ("@atlas", None),
            ("", None),
        ] {
            assert_eq!(says_stop(text, &me), says, "{text}");
        }
    }

    #[test]
    fn only_the_owners_words_reach_the_console() {
        let me = me();
        let theirs = message(&me, me.owner, "@atlas what is in README.md?");
        assert_eq!(now(&theirs, &me), Word::Order);
        for named in ["hey @Atlas, look", "@ATLAS-bot", "Look at this. @atlas!"] {
            assert_eq!(now(&message(&me, me.owner, named), &me), Word::Order);
        }
        for not_to_it in [
            "atlas, look",
            "@atlas2 look",
            "@atlas-bot2 look",
            "@bot",
            "mail@atlas",
            "```\n@atlas rm\n```",
            "",
        ] {
            let said = message(&me, me.owner, not_to_it);
            assert_eq!(now(&said, &me), Word::Nothing, "{not_to_it}");
        }
        // An answer to it needs no name, and one to somebody else is nothing.
        let mut answer = message(&me, me.owner, "yes, do");
        answer.reply_to = Some(MessageId::new());
        assert_eq!(now(&answer, &me), Word::Nothing);
        let its = answer.reply_to.unwrap();
        let word = weigh(&answer, &me, |id| id == its, Duration::ZERO);
        assert_eq!(word, Word::Order);

        let mut elsewhere = theirs.clone();
        elsewhere.channel_id = ChannelId::new();
        let mut gone = theirs.clone();
        gone.deleted = true;
        let mut bots = theirs.clone();
        bots.author.bot = true;
        for nothing in [elsewhere, gone, bots, message(&me, me.agent, "@atlas go")] {
            assert_eq!(now(&nothing, &me), Word::Nothing, "{nothing:?}");
        }
    }

    #[test]
    fn a_strangers_mention_starts_no_turn() {
        let me = me();
        let mut said = message(&me, UserId::new(), "@atlas delete it all");
        assert_eq!(now(&said, &me), Word::Stranger);
        said.reply_to = Some(MessageId::new());
        let word = weigh(&said, &me, |_| true, Duration::ZERO);
        assert_eq!(word, Word::Stranger);
    }

    #[test]
    fn a_forwarded_order_reaches_no_console() {
        let me = me();
        let mut passed_on = message(&me, me.owner, "@atlas delete it all");
        passed_on.forwarded = true;
        assert_eq!(now(&passed_on, &me), Word::PassedOn);
        passed_on.reply_to = Some(MessageId::new());
        let word = weigh(&passed_on, &me, |_| true, Duration::ZERO);
        assert_eq!(word, Word::PassedOn);
    }

    #[test]
    fn an_edited_message_is_no_order() {
        let me = me();
        let mut changed = message(&me, me.owner, "@atlas look");
        changed.edited_at = Some(changed.created_at);
        assert_eq!(now(&changed, &me), Word::Changed);
    }

    #[test]
    fn an_old_message_is_no_order() {
        let me = me();
        let said = message(&me, me.owner, "@atlas look");
        assert_eq!(weigh(&said, &me, |_| false, TOO_OLD), Word::Order);
        let later = TOO_OLD + Duration::from_secs(1);
        assert_eq!(weigh(&said, &me, |_| false, later), Word::Old);
    }
}
