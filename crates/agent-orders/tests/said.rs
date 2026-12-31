//! What the app shows as an agent's own words.

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::*;
use yapp_agent_orders::*;
use yapp_domain::ChannelId;

fn check(said: &SignedSaid, text: &str) -> Result<CheckedSaid, Refusal> {
    let (key, at) = (agent_key().public(), question_place());
    SaidCheck { key: &key, at: &at }.check(said, text, &[])
}

#[test]
fn a_question_gives_the_hash_that_a_yes_names() {
    let (question, hash) = question_draft().sign(&agent_key()).unwrap();
    let checked = check(&question, QUESTION).unwrap();
    assert_eq!(checked.hash(), hash);
    assert_eq!(checked.kind(), SaidKind::Question(Yes::Small));
    assert_eq!(checked.issued(), time(1_800_000_060));
}

#[test]
fn a_message_and_a_big_question_say_what_they_are() {
    for kind in [
        SaidKind::Message,
        SaidKind::Question(Yes::Big),
        SaidKind::Aside,
    ] {
        let said = SaidDraft {
            kind,
            ..question_draft()
        };
        let (said, _) = said.sign(&agent_key()).unwrap();
        assert_eq!(check(&said, QUESTION).unwrap().kind(), kind);
    }
}

#[test]
fn a_question_drawn_with_other_words_is_refused() {
    let question = SignedSaid::from_bytes(&example("question")).unwrap();
    assert_eq!(
        check(&question, "Shall I delete the tests too?"),
        Err(Refusal::AnotherText)
    );
    let (key, at) = (agent_key().public(), question_place());
    let with_a_file = SaidCheck { key: &key, at: &at }.check(&question, QUESTION, &files());
    assert_eq!(with_a_file, Err(Refusal::OtherFiles));
}

#[test]
fn a_question_with_a_file_covers_what_is_in_it_and_its_name() {
    let asked = vec![file("change.diff", "one line")];
    let with_file = SaidDraft {
        files: hashes(&asked),
        ..question_draft()
    };
    let (question, hash) = with_file.sign(&agent_key()).unwrap();
    let (key, at) = (agent_key().public(), question_place());
    let check = |files: &[File]| SaidCheck { key: &key, at: &at }.check(&question, QUESTION, files);
    assert_eq!(check(&asked).unwrap().hash(), hash);
    assert_ne!(hash, Some(question_hash()));
    for shown in [
        vec![],
        vec![file("change.diff", "two lines")],
        vec![file("change.sh", "one line")],
    ] {
        assert_eq!(check(&shown), Err(Refusal::OtherFiles));
    }
}

#[test]
fn a_change_anywhere_in_the_bytes_is_refused() {
    let whole = example("question");
    for at in 0..whole.len() {
        let mut changed = whole.clone();
        changed[at] ^= 1;
        if let Ok(said) = SignedSaid::from_bytes(&changed) {
            assert_eq!(check(&said, QUESTION), Err(Refusal::Signature), "byte {at}");
        }
    }
    for length in 0..whole.len() {
        assert!(SignedSaid::from_bytes(&whole[..length]).is_err());
    }
}

#[test]
fn words_from_elsewhere_or_by_another_key_are_refused() {
    let mut elsewhere = question_draft();
    elsewhere.at.channel = ChannelId::from_uuid(id(1));
    let (said, _) = elsewhere.sign(&agent_key()).unwrap();
    assert_eq!(check(&said, QUESTION), Err(Refusal::AnotherChannel));

    // An agent the server put behind the same name.
    let other = AgentKey::from_random(&[9; 32]).unwrap();
    let mut theirs = question_draft();
    assert_eq!(theirs.sign(&other).unwrap_err(), Malformed::AnotherKey);
    theirs.at.agent_key = other.public().fingerprint();
    let (said, _) = theirs.sign(&other).unwrap();
    assert_eq!(check(&said, QUESTION), Err(Refusal::Signature));

    // Signed by the agent's key, naming another one.
    let mut signed = without_signature(&example("question")).to_vec();
    signed[18 + 16] ^= 1;
    let said = SignedSaid::from_bytes(&signed_anyway(&signed, "agent_secret")).unwrap();
    assert_eq!(check(&said, QUESTION), Err(Refusal::AnotherAgentKey));
}

#[test]
fn an_unknown_kind_and_bytes_left_over_are_refused() {
    let read = |change: fn(&mut Vec<u8>)| {
        let mut signed = without_signature(&example("question")).to_vec();
        change(&mut signed);
        SignedSaid::from_bytes(&signed_anyway(&signed, "agent_secret")).unwrap_err()
    };
    // The kind comes after the type and the place.
    assert_eq!(
        read(|signed| signed[18 + 16 + 32 + 32 + 16 + 16 + 17 + 16] = 5),
        Malformed::UnknownKind
    );
    assert_eq!(read(|signed| signed.push(0)), Malformed::LeftOver);
}

/// As the app checks the example aside.
fn check_aside(said: &SignedSaid) -> Result<CheckedSaid, Refusal> {
    let (key, at) = (agent_key().public(), aside_draft().at);
    SaidCheck { key: &key, at: &at }.check(said, ASIDE, &[])
}

/// What hash the aside's bytes would have, if it had one.
fn hash_of_the_aside() -> SaidHash {
    let whole = example("aside");
    let hash = ContentHash::of(without_signature(&whole));
    SaidHash::from_bytes(*hash.as_bytes())
}

#[test]
fn an_answer_to_somebody_else_doesnt_make_the_owners_order_wrong() {
    // The agent asks, then another member writes to it and it answers them.
    let (question, asked) = question_draft().sign(&agent_key()).unwrap();
    let (aside, answered) = aside_draft().sign(&agent_key()).unwrap();
    let agent_said = LastSaid::Nothing.after(asked).after(answered);

    // The owner's app shows both.
    let question = check(&question, QUESTION).unwrap();
    let aside = check_aside(&aside).unwrap();
    assert!(question.kind().counts() && !aside.kind().counts());
    let on_screen = LastSaid::Nothing.after(question.hash()).after(aside.hash());
    assert_eq!(on_screen, LastSaid::Said(question_hash()));

    let desk = Desk {
        last_said: agent_said,
        ..Desk::default()
    };
    assert_eq!(desk.takes(&draft()).text(), TEXT);

    // The same words as a message that counts would have made it wrong.
    let counting = SaidDraft {
        kind: SaidKind::Message,
        ..aside_draft()
    };
    let (_, said) = counting.sign(&agent_key()).unwrap();
    let desk = Desk {
        last_said: agent_said.after(said),
        ..Desk::default()
    };
    assert_eq!(desk.refuses(&draft()), Refusal::SawSomethingElse);
}

#[test]
fn an_aside_doesnt_end_not_knowing() {
    let (_, aside) = aside_draft().sign(&agent_key()).unwrap();
    assert_eq!(LastSaid::Unknown.after(aside), LastSaid::Unknown);
    let (_, question) = question_draft().sign(&agent_key()).unwrap();
    assert_eq!(
        LastSaid::Unknown.after(question),
        LastSaid::Said(question_hash())
    );
}

#[test]
fn an_aside_and_something_that_counts_cant_be_turned_into_each_other() {
    const KIND: usize = 18 + 16 + 32 + 32 + 16 + 16 + 17 + 16;
    let with_kind = |name: &str, code: u8| {
        let mut whole = example(name);
        whole[KIND] = code;
        SignedSaid::from_bytes(&whole).unwrap()
    };
    assert!(check_aside(&with_kind("aside", 4)).is_ok());
    for code in [1, 2, 3] {
        assert_eq!(
            check_aside(&with_kind("aside", code)),
            Err(Refusal::Signature)
        );
    }
    assert_eq!(
        check(&with_kind("question", 4), QUESTION),
        Err(Refusal::Signature)
    );
}

#[test]
fn an_aside_is_no_question_to_say_yes_to() {
    let yes = OrderDraft {
        what: What::YesSmall {
            question: hash_of_the_aside(),
        },
        ..draft()
    };
    assert_eq!(Desk::default().refuses(&yes), Refusal::NoOpenQuestion);
    let while_another_is_open = Desk {
        question: Some(OpenQuestion {
            hash: question_hash(),
            needs: Yes::Small,
        }),
        ..Desk::default()
    };
    assert_eq!(
        while_another_is_open.refuses(&yes),
        Refusal::AnotherQuestion
    );
    // Nor can an order say that it was the last thing seen.
    let seen = OrderDraft {
        seen: Some(hash_of_the_aside()),
        ..draft()
    };
    assert_eq!(Desk::default().refuses(&seen), Refusal::SawSomethingElse);
}

#[test]
fn the_agents_own_words_arent_work_handed_in_to_it() {
    let aside = WholeMessage {
        author: place().agent,
        text: ASIDE.to_owned(),
        files: vec![],
        ..handed_in()
    };
    let take_over = OrderDraft {
        what: What::TakeOver {
            original: aside.hash_as_handed_in().unwrap(),
        },
        ..draft()
    };
    let desk = Desk {
        handed_in: Some(aside),
        ..Desk::default()
    };
    assert_eq!(desk.refuses(&take_over), Refusal::OwnWordsHandedIn);
}
