//! The one door for orders. **Everything the AI is told to do comes through [`Door::take`]**, and
//! nothing else makes an [`Order`]: what the server says besides is material, and has no way to
//! become one. By whose account a word counts is for [`crate::words`] to say, as in a console.
//!
//! Signed orders will be checked here too, over the bytes as they came. Nothing signs yet. An agent
//! that wants signatures takes no order until then, but a Stop always holds.

use std::time::Duration;

use time::OffsetDateTime;
use yapp_bot::types::{BotMessageDto, BotStopDto};
use yapp_domain::{MessageId, Seq, UserId};

use crate::own::Own;
use crate::trust::{Newest, Trust};
use crate::ways::Choice;
use crate::words::{Me, Word, says_stop, weigh};

/// Something that came from the server, not looked at yet: the bytes, and who sent them by its word.
#[derive(Debug, Clone, Copy)]
pub struct Came<'a> {
    bytes: &'a [u8],
    by: &'a BotMessageDto,
}

impl<'a> Came<'a> {
    pub fn new(by: &'a BotMessageDto) -> Came<'a> {
        Came {
            bytes: by.body.as_bytes(),
            by,
        }
    }
}

/// The owner's own word to their agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    id: MessageId,
    seq: Option<Seq>,
    by: UserId,
    text: String,
    /// What was chosen with it, as it came.
    said: Choice,
    /// What holds for it: that, and for the rest what held for the one before it.
    choice: Choice,
    /// The message that it answers.
    answers: Option<MessageId>,
}

impl Order {
    pub fn id(&self) -> MessageId {
        self.id
    }

    pub fn seq(&self) -> Option<Seq> {
        self.seq
    }

    /// Who gave it, by the server's word.
    pub fn by(&self) -> UserId {
        self.by
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn said(&self) -> &Choice {
        &self.said
    }

    pub fn choice(&self) -> &Choice {
        &self.choice
    }

    pub fn answers(&self) -> Option<MessageId> {
        self.answers
    }

    /// As the door would make it of `message`.
    #[cfg(test)]
    pub(crate) fn made_up(message: &BotMessageDto) -> Order {
        Order::of(message, &message.body)
    }

    fn of(by: &BotMessageDto, text: &str) -> Order {
        Order {
            id: by.id,
            seq: by.seq,
            by: by.author.id,
            text: text.to_owned(),
            said: chosen(by),
            choice: chosen(by),
            answers: by.reply_to,
        }
    }

    /// It was said while `before` waited, or ran.
    pub fn comes_behind(&mut self, before: &Order) {
        self.choice = self.said.clone().behind(&before.choice);
    }

    /// Whether it still stands there, letter for letter. One that waited may be gone by now.
    pub fn is_still(&self, now: Option<&BotMessageDto>) -> bool {
        now.is_some_and(|now| {
            let is_it = now.id == self.id && now.body == self.text && now.reply_to == self.answers;
            is_it && !now.deleted && now.edited_at.is_none() && chosen(now) == self.said
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    /// It narrows and never widens, so it needs less than an order does.
    Stop(MessageId),
    Order(Order),
}

/// Why something is no order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum No {
    /// By its author or its place: see [`Word`].
    Word(Word),
    /// It isn't newer than the last one that was taken.
    Again,
    /// Its owner stopped all of their agents after it.
    Stopped,
    /// This agent wants a signature.
    Unsigned,
    /// It couldn't be written down as taken, so it could be given twice.
    Unkept,
}

/// What it needs to know to let an order in.
#[derive(Debug)]
pub struct Door {
    own: Own,
    trust: Trust,
    /// When the owner stopped all of their agents last, since this program began.
    stopped_at: Option<OffsetDateTime>,
}

impl Door {
    pub fn of(own: &Own) -> anyhow::Result<Door> {
        Ok(Door {
            own: own.clone(),
            trust: Trust::read(own)?,
            stopped_at: None,
        })
    }

    /// The owner stopped all of their agents at that time. What they wrote before it is no order any
    /// more, also after a restart.
    pub fn shuts_out_before(&mut self, stop: &BotStopDto) -> anyhow::Result<()> {
        self.stopped_at = Some(stop.at);
        if self.trust.newest.is_some_and(|newest| newest.at > stop.at) {
            return Ok(());
        }
        self.trust.newest = Some(Newest {
            at: stop.at,
            // No message has this one: what counts is the time.
            id: MessageId::from_uuid(stop.id.as_uuid()),
        });
        self.trust.keep(&self.own)
    }

    /// Whether what came is the owner's word to the agent. `works` says that a job is going on: then
    /// whatever begins with "stop" is one. An order is written down as taken before anybody gets it.
    pub fn take(
        &mut self,
        came: Came<'_>,
        me: &Me,
        is_ours: impl Fn(MessageId) -> bool,
        works: bool,
        now: OffsetDateTime,
    ) -> Result<Said, No> {
        let Came { bytes, by } = came;
        let age = Duration::try_from(now - by.created_at).unwrap_or_default();
        let word = weigh(by, me, is_ours, age);
        let text = std::str::from_utf8(bytes).map_err(|_| No::Word(Word::Nothing))?;
        let is_theirs = matches!(word, Word::Order | Word::Old | Word::Changed);
        if is_theirs && says_stop(text).is_some_and(|alone| alone || works) {
            return Ok(Said::Stop(by.id));
        }
        if word != Word::Order {
            return Err(No::Word(word));
        }
        if self.stopped_at.is_some_and(|at| by.created_at <= at) {
            return Err(No::Stopped);
        }
        if self.trust.wants_signatures {
            return Err(No::Unsigned);
        }
        if !self.trust.is_new(by.created_at, by.id) {
            return Err(No::Again);
        }
        let trust = Trust {
            newest: Some(Newest {
                at: by.created_at,
                id: by.id,
            }),
            ..self.trust.clone()
        };
        trust.keep(&self.own).map_err(|_| No::Unkept)?;
        self.trust = trust;
        Ok(Said::Order(Order::of(by, text)))
    }
}

fn chosen(message: &BotMessageDto) -> Choice {
    Choice {
        way: message.way,
        model: message.model.clone(),
        effort: message.effort.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::tests::{me, message};
    use yapp_domain::UserId;

    struct Env {
        _dir: tempfile::TempDir,
        own: Own,
        me: Me,
    }

    impl Env {
        fn new(wants_signatures: bool) -> Env {
            let dir = tempfile::tempdir().unwrap();
            let own = Own::at(dir.path().to_owned());
            let trust = Trust {
                wants_signatures,
                ..Trust::default()
            };
            trust.keep(&own).unwrap();
            Env {
                _dir: dir,
                own,
                me: me(),
            }
        }

        /// By a door that was opened just now, as after a restart.
        fn take(&self, message: &BotMessageDto) -> Result<Said, No> {
            self.take_at_work(message, false)
        }

        fn take_at_work(&self, message: &BotMessageDto, works: bool) -> Result<Said, No> {
            let now = message.created_at + time::Duration::SECOND;
            let mut door = Door::of(&self.own).unwrap();
            door.take(Came::new(message), &self.me, |_| false, works, now)
        }
    }

    #[test]
    fn an_order_is_taken_once_also_after_a_restart() {
        let env = Env::new(false);
        let first = message(&env.me, env.me.owner, "@atlas look");
        let Ok(Said::Order(order)) = env.take(&first) else {
            panic!()
        };
        assert_eq!((order.id(), order.text()), (first.id, "@atlas look"));
        assert_eq!(order.by(), env.me.owner);
        assert_eq!(env.take(&first), Err(No::Again));
        // One from before it, that the server held back.
        let mut before = message(&env.me, env.me.owner, "@atlas delete it all");
        before.created_at -= time::Duration::SECOND;
        assert_eq!(env.take(&before), Err(No::Again));
        let next = message(&env.me, env.me.owner, "@atlas and now?");
        assert!(matches!(env.take(&next), Ok(Said::Order(_))));

        assert!(order.is_still(Some(&first)));
        let mut changed = first.clone();
        changed.body = "@atlas delete it all".into();
        let mut gone = first.clone();
        gone.deleted = true;
        let mut wider = first.clone();
        wider.way = Some(yapp_bot::types::AgentWay::Build);
        let mut answers = first.clone();
        answers.reply_to = Some(next.id);
        for not in [
            None,
            Some(&changed),
            Some(&gone),
            Some(&next),
            Some(&wider),
            Some(&answers),
        ] {
            assert!(!order.is_still(not));
        }
    }

    #[test]
    fn what_was_written_before_a_stop_for_all_is_no_order() {
        let env = Env::new(false);
        let before = message(&env.me, env.me.owner, "@atlas look");
        let stop = BotStopDto {
            id: yapp_domain::AgentStopId::new(),
            at: before.created_at + time::Duration::SECOND,
        };
        let mut door = Door::of(&env.own).unwrap();
        door.shuts_out_before(&stop).unwrap();
        let now = stop.at + time::Duration::SECOND;
        let mut take = |message| door.take(Came::new(message), &env.me, |_| false, false, now);
        assert_eq!(take(&before), Err(No::Stopped));
        // Also after a restart.
        assert_eq!(env.take(&before), Err(No::Again));
        let mut after = message(&env.me, env.me.owner, "@atlas and now?");
        after.created_at = now;
        assert!(matches!(take(&after), Ok(Said::Order(_))));
        // The server tells of it once more, after a newer order: that one still counts as taken.
        door.shuts_out_before(&stop).unwrap();
        assert_eq!(env.take(&after), Err(No::Again));
    }

    #[test]
    fn nobody_elses_word_gets_in() {
        let env = Env::new(false);
        let stranger = message(&env.me, UserId::new(), "@atlas stop");
        assert_eq!(env.take(&stranger), Err(No::Word(Word::Stranger)));
        let mut passed_on = message(&env.me, env.me.owner, "@atlas stop");
        passed_on.forwarded = true;
        assert_eq!(env.take(&passed_on), Err(No::Word(Word::PassedOn)));
        assert_eq!(Trust::read(&env.own).unwrap().newest, None);
    }

    #[test]
    fn stop_with_more_words_is_one_while_it_works() {
        let env = Env::new(false);
        let said = message(&env.me, env.me.owner, "@atlas stop using tabs");
        assert_eq!(env.take_at_work(&said, true), Ok(Said::Stop(said.id)));
        assert!(matches!(env.take(&said), Ok(Said::Order(_))));
    }

    /// The server can't talk it out of that: the wish lies here.
    #[test]
    fn one_that_wants_signatures_takes_none_without_but_stops() {
        let env = Env::new(true);
        let order = message(&env.me, env.me.owner, "@atlas look");
        assert_eq!(env.take(&order), Err(No::Unsigned));
        let mut stop = message(&env.me, env.me.owner, "@atlas stop");
        assert_eq!(env.take(&stop), Ok(Said::Stop(stop.id)));
        stop.edited_at = Some(stop.created_at);
        assert_eq!(env.take(&stop), Ok(Said::Stop(stop.id)));
    }

    #[test]
    fn one_that_cant_be_written_down_isnt_given() {
        let env = Env::new(false);
        let mut door = Door::of(&env.own).unwrap();
        std::fs::remove_dir_all(env.own.path()).unwrap();
        let order = message(&env.me, env.me.owner, "@atlas look");
        let now = order.created_at;
        let taken = door.take(Came::new(&order), &env.me, |_| false, false, now);
        assert_eq!(taken, Err(No::Unkept));
    }
}
