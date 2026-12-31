//! Which orders the agent's computer takes, and why it refuses the others.

// The shared helpers unwrap outside a `#[test]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use support::*;
use yapp_agent_orders::*;
use yapp_domain::{ChannelId, ClientMessageId, MessageId, UserId, WorkspaceId};

/// Where the parts of the example `order` begin.
const THREAD_MARK: usize = 19 + 16 + 32 + 32 + 16 + 16;
const FILE_COUNT: usize = THREAD_MARK + 1 + 16 + 16 + 32;
const SEEN_MARK: usize = FILE_COUNT + 1 + 2 * 32;
const ANSWERS_MARK: usize = SEEN_MARK + 1 + 32;
const ISSUED_AT: usize = ANSWERS_MARK + 1;
const NUMBER: usize = ISSUED_AT + 8 + 8;
const PREVIOUS_MARK: usize = NUMBER + 16;
const KIND: usize = PREVIOUS_MARK + 1;

/// Reads the example `order` after `change`, truly signed by the day's key.
fn read_changed(change: impl FnOnce(&mut Vec<u8>)) -> Result<SignedOrder, Malformed> {
    let mut signed = without_signature(&example("order")).to_vec();
    change(&mut signed);
    SignedOrder::from_bytes(&signed_anyway(&signed, "day_secret"))
}

#[test]
fn an_order_refused_for_another_reason_stays_refused() {
    let order = draft().sign(&day_key()).unwrap();
    let mut memory = Disk::default();
    let elsewhere = Desk {
        text: "Something else".into(),
        ..Desk::default()
    };
    assert!(elsewhere.take(&order, &mut memory).is_err());
    let again = Desk::default().take(&order, &mut memory);
    assert_eq!(again.err(), Some(Refusal::NotDoneBefore));
}

#[test]
fn a_change_anywhere_in_the_bytes_is_refused() {
    let whole = example("order");
    for at in 0..whole.len() {
        for bit in [0x01, 0x80] {
            let mut changed = whole.clone();
            changed[at] ^= bit;
            if let Ok(order) = SignedOrder::from_bytes(&changed) {
                let refused = Desk::default().take(&order, &mut Disk::default());
                assert!(
                    matches!(refused, Err(Refusal::Signature | Refusal::AnotherDayKey)),
                    "byte {at}: {refused:?}"
                );
            }
        }
    }
}

#[test]
fn cut_and_lengthened_orders_are_refused() {
    let whole = example("order");
    for length in 0..whole.len() {
        assert!(SignedOrder::from_bytes(&whole[..length]).is_err());
    }
    let longer = [whole.as_slice(), &[0]].concat();
    assert!(SignedOrder::from_bytes(&longer).is_err());

    // The same with a true signature over the wrong length.
    assert_eq!(
        read_changed(|signed| signed.push(0)).unwrap_err(),
        Malformed::LeftOver
    );
    let length = without_signature(&whole).len();
    for cut in 1..length - 19 {
        let read = read_changed(|signed| signed.truncate(length - cut));
        assert_eq!(read.unwrap_err(), Malformed::TooShort, "{cut} bytes cut");
    }
}

#[test]
fn what_this_program_doesnt_know_is_refused_though_its_signed() {
    let changed = |at: usize, byte: u8| read_changed(|signed| signed[at] = byte).unwrap_err();
    assert_eq!(changed(0, b'Y'), Malformed::AnotherType);
    assert_eq!(changed(17, b'2'), Malformed::UnknownVersion);
    assert_eq!(changed(THREAD_MARK, 2), Malformed::UnknownMark);
    assert_eq!(changed(SEEN_MARK, 0xff), Malformed::UnknownMark);
    assert_eq!(changed(ANSWERS_MARK, 2), Malformed::UnknownMark);
    assert_eq!(changed(PREVIOUS_MARK, 2), Malformed::UnknownMark);
    assert_eq!(changed(FILE_COUNT, 11), Malformed::TooManyFiles);
    assert_eq!(changed(KIND, 0), Malformed::UnknownKind);
    assert_eq!(changed(KIND, 5), Malformed::UnknownKind);
}

#[test]
fn zeros_dont_pass_for_an_id_or_a_number() {
    let zeros = |at: usize| read_changed(|signed| signed[at..at + 16].fill(0)).unwrap_err();
    assert_eq!(zeros(19), Malformed::EmptyId);
    assert_eq!(zeros(THREAD_MARK + 1), Malformed::EmptyId);
    assert_eq!(zeros(NUMBER), Malformed::EmptyNumber);
    let previous = OrderDraft {
        previous: Some(Number::from_random([0; 16])),
        ..draft()
    };
    assert_eq!(
        previous.sign(&day_key()).unwrap_err(),
        Malformed::EmptyNumber
    );
}

#[test]
fn a_day_key_cant_sign_what_needs_the_devices_own() {
    for kind in [Kind::YesBig, Kind::Policy, Kind::DeviceAdd] {
        let read = read_changed(|signed| signed[KIND] = kind as u8);
        assert_eq!(read.unwrap_err(), Malformed::NotForADayKey(kind));
    }
}

#[test]
fn one_type_doesnt_pass_for_another() {
    let wrong = [
        SignedOrder::from_bytes(&example("question")).err(),
        SignedOrder::from_bytes(&example("certificate")).err(),
        SignedDayCert::from_bytes(&example("order")).err(),
        SignedSaid::from_bytes(&example("order")).err(),
    ];
    assert_eq!(wrong, [Some(Malformed::AnotherType); 4]);
}

#[test]
fn an_order_cant_be_made_that_would_be_refused() {
    let sign = |draft: OrderDraft| draft.sign(&day_key()).unwrap_err();
    let lasting = |seconds: u64| OrderDraft {
        expires: time(ISSUED + seconds),
        ..draft()
    };
    assert_eq!(sign(lasting(601)), Malformed::GoodForTooLong);
    assert_eq!(sign(lasting(0)), Malformed::EndsBeforeItBegins);
    let files = |count| OrderDraft {
        files: vec![file("a.txt", "a file").hash(); count],
        ..draft()
    };
    assert!(files(MAX_FILES).sign(&day_key()).is_ok());
    assert_eq!(sign(files(MAX_FILES + 1)), Malformed::TooManyFiles);
    assert_eq!(sign(files(300)), Malformed::TooManyFiles);
}

#[test]
fn an_order_for_elsewhere_is_refused() {
    let elsewhere = |change: fn(&mut Where)| {
        let mut draft = draft();
        change(&mut draft.at);
        Desk::default().refuses(&draft)
    };
    assert_eq!(
        elsewhere(|at| at.agent = UserId::from_uuid(id(1))),
        Refusal::AnotherAgent
    );
    assert_eq!(
        elsewhere(|at| at.agent_key = AgentKeyFingerprint::from_bytes([1; 32])),
        Refusal::AnotherAgentKey
    );
    assert_eq!(
        elsewhere(
            |at| at.server = ServerFingerprint::of_address("https://other.example.org").unwrap()
        ),
        Refusal::AnotherServer
    );
    assert_eq!(
        elsewhere(|at| at.workspace = WorkspaceId::from_uuid(id(1))),
        Refusal::AnotherWorkspace
    );
    assert_eq!(
        elsewhere(|at| at.channel = ChannelId::from_uuid(id(1))),
        Refusal::AnotherChannel
    );
    assert_eq!(
        elsewhere(|at| at.thread = Some(MessageId::from_uuid(id(1)))),
        Refusal::AnotherThread
    );
    assert_eq!(elsewhere(|at| at.thread = None), Refusal::AnotherThread);
    assert_eq!(
        elsewhere(|at| at.message = ClientMessageId::from_uuid(id(1))),
        Refusal::AnotherMessage
    );
}

#[test]
fn the_time_is_checked_both_ways() {
    let at = |now: u64| {
        let desk = Desk {
            now,
            // Begins early enough that only the order's own time counts.
            certificate: certify(&DayCertDraft {
                issued: time(CERTIFICATE_ISSUED - 3600),
                expires: time(CERTIFICATE_ISSUED + 3600),
                ..certificate_draft()
            }),
            ..Desk::default()
        };
        let order = draft().sign(&day_key()).unwrap();
        desk.take(&order, &mut Disk::default()).err()
    };
    assert_eq!(at(ISSUED - 601), Some(Refusal::FromTheFuture));
    assert_eq!(at(ISSUED - 600), None);
    assert_eq!(at(ISSUED + 599), None);
    assert_eq!(at(ISSUED + 600), Some(Refusal::TooOld));
}

#[test]
fn an_order_can_be_good_for_less_than_ten_minutes() {
    let short = OrderDraft {
        expires: time(ISSUED + 4),
        ..draft()
    };
    assert_eq!(Desk::default().refuses(&short), Refusal::TooOld);
}

#[test]
fn another_text_and_other_files_are_refused() {
    let text = Desk {
        // One space more at the end: the exact bytes count.
        text: format!("{TEXT} "),
        ..Desk::default()
    };
    assert_eq!(text.refuses(&draft()), Refusal::AnotherText);

    let [first, second] = [files()[0].clone(), files()[1].clone()];
    // The same bytes under another name can do something else.
    let renamed = file("plan.sh", "first file");
    let changed = file("plan.md", "another file");
    for files in [
        vec![],
        vec![first.clone()],
        vec![second.clone(), first.clone()],
        vec![first, second.clone(), second.clone()],
        vec![renamed, second.clone()],
        vec![changed, second],
    ] {
        let desk = Desk {
            files,
            ..Desk::default()
        };
        assert_eq!(desk.refuses(&draft()), Refusal::OtherFiles);
    }
}

#[test]
fn an_order_given_while_seeing_something_else_is_refused() {
    let since = Desk {
        last_said: LastSaid::Said(SaidHash::from_bytes([1; 32])),
        ..Desk::default()
    };
    assert_eq!(since.refuses(&draft()), Refusal::SawSomethingElse);

    let silent = Desk {
        last_said: LastSaid::Nothing,
        ..Desk::default()
    };
    assert_eq!(silent.refuses(&draft()), Refusal::SawSomethingElse);

    let saw_nothing = OrderDraft {
        seen: None,
        ..draft()
    };
    assert_eq!(
        Desk::default().refuses(&saw_nothing),
        Refusal::SawSomethingElse
    );
    assert_eq!(silent.takes(&saw_nothing).text(), TEXT);
}

#[test]
fn an_agent_that_lost_what_it_said_takes_no_order() {
    // The server shows the owner an empty thread, so the order says that nothing was seen.
    let saw_nothing = OrderDraft {
        seen: None,
        ..draft()
    };
    let lost = Desk {
        last_said: LastSaid::Unknown,
        ..Desk::default()
    };
    assert_eq!(lost.refuses(&saw_nothing), Refusal::LastSaidUnknown);
    assert_eq!(lost.refuses(&draft()), Refusal::LastSaidUnknown);
}

/// Why the owner's yes to [`handed_in`] is refused when the server gives the agent something else.
fn refusal_after(change: impl FnOnce(&mut WholeMessage)) -> Option<Refusal> {
    let take_over = OrderDraft {
        what: What::TakeOver {
            original: handed_in().hash_as_handed_in().unwrap(),
        },
        ..draft()
    };
    let mut received = handed_in();
    change(&mut received);
    let desk = Desk {
        handed_in: Some(received),
        ..Desk::default()
    };
    let order = take_over.sign(&day_key()).unwrap();
    desk.take(&order, &mut Disk::default()).err()
}

#[test]
fn work_is_taken_over_only_with_everything_the_owner_saw() {
    assert_eq!(refusal_after(|_| {}), None);
    let desk = Desk {
        handed_in: Some(handed_in()),
        answers: Some(answered()),
        ..Desk::default()
    };
    let taken = desk.takes(&OrderDraft {
        what: What::TakeOver {
            original: handed_in().hash_as_handed_in().unwrap(),
        },
        answers: Some(answered().hash_as_answered().unwrap()),
        ..draft()
    });
    assert_eq!(taken.handed_in(), Some(&handed_in()));
    assert_eq!(taken.answers(), Some(&answered()));
    let refused = Some(Refusal::AnotherOriginal);
    assert_eq!(
        refusal_after(|work| work.message = MessageId::from_uuid(id(1))),
        refused
    );
    assert_eq!(
        refusal_after(|work| work.author = UserId::from_uuid(id(1))),
        refused
    );
    assert_eq!(refusal_after(|work| work.text.push('!')), refused);
}

#[test]
fn work_with_other_files_isnt_taken_over() {
    let refused = Some(Refusal::AnotherOriginal);
    let swapped = |work: &mut WholeMessage| work.files[0] = file("plan.md", "another file");
    assert_eq!(refusal_after(swapped), refused);
    let renamed = |work: &mut WholeMessage| work.files[0] = file("plan.sh", "first file");
    assert_eq!(refusal_after(renamed), refused);
    let added = |work: &mut WholeMessage| work.files.push(file("more.txt", "more"));
    assert_eq!(refusal_after(added), refused);
    let left_out = |work: &mut WholeMessage| work.files.truncate(1);
    assert_eq!(refusal_after(left_out), refused);
    assert_eq!(refusal_after(|work| work.files.clear()), refused);
    assert_eq!(refusal_after(|work| work.files.reverse()), refused);
    let too_many = |work: &mut WholeMessage| work.files = vec![file("a.txt", "a"); MAX_FILES + 1];
    assert_eq!(refusal_after(too_many), refused);
}

#[test]
fn nothing_is_taken_over_when_nothing_was_handed_in() {
    let take_over = OrderDraft {
        what: What::TakeOver {
            original: handed_in().hash_as_handed_in().unwrap(),
        },
        ..draft()
    };
    assert_eq!(
        Desk::default().refuses(&take_over),
        Refusal::AnotherOriginal
    );
}

#[test]
fn work_that_cant_be_named_in_one_way_has_no_hash() {
    let hash = |change: fn(&mut WholeMessage)| {
        let mut work = handed_in();
        change(&mut work);
        work.hash_as_handed_in().unwrap_err()
    };
    assert_eq!(
        hash(|work| work.message = MessageId::from_uuid(id(0))),
        Malformed::EmptyId
    );
    assert_eq!(
        hash(|work| work.author = UserId::from_uuid(id(0))),
        Malformed::EmptyId
    );
    assert_eq!(
        hash(|work| work.files = vec![file("a.txt", "a"); 300]),
        Malformed::TooManyFiles
    );
}

#[test]
fn work_handed_in_is_given_back_only_by_the_order_that_takes_it_over() {
    let desk = Desk {
        handed_in: Some(handed_in()),
        ..Desk::default()
    };
    let taken = desk.takes(&draft());
    assert_eq!(taken.handed_in(), None);
    assert_eq!(taken.answers(), None);
}

#[test]
fn a_server_has_one_address_however_its_written() {
    let server = |address| ServerFingerprint::of_address(address);
    let one = server("https://chat.example.org").unwrap();
    for same in [
        "https://chat.example.org/",
        "chat.example.org",
        " https://Chat.Example.org:443/ ",
        "https://chat.example.org/i/invite",
    ] {
        assert_eq!(server(same), Ok(one), "{same}");
    }
    for other in [
        "http://chat.example.org",
        "https://chat.example.org:8443",
        "https://chat.example.com",
    ] {
        assert_ne!(server(other), Ok(one), "{other}");
    }
    assert_eq!(server("not an address"), Err(BadAddress));
}

#[test]
fn the_longest_order_fits_and_anything_longer_than_ours_isnt_read() {
    let longest = OrderDraft {
        files: vec![file("a.txt", "a file").hash(); MAX_FILES],
        answers: Some(answered().hash_as_answered().unwrap()),
        previous: Some(Number::from_random([1; 16])),
        what: What::YesSmall {
            question: question_hash(),
        },
        ..draft()
    };
    let longest = longest.sign(&day_key()).unwrap();
    assert_eq!(longest.as_bytes().len(), 761);

    let too_long = [longest.as_bytes(), &[0; MAX_SIGNED_BYTES]].concat();
    let read = [
        SignedOrder::from_bytes(&too_long).err(),
        SignedDayCert::from_bytes(&too_long).err(),
        SignedSaid::from_bytes(&too_long).err(),
    ];
    assert_eq!(read, [Some(Malformed::TooLong); 3]);
}

#[test]
fn a_file_name_that_the_server_wouldnt_keep_is_refused() {
    let long = "a".repeat(256);
    for name in [
        "",
        "..",
        "../plan.md",
        "a\\b.txt",
        " plan.md",
        "plan\u{202E}dm.sh",
        &long,
    ] {
        let file = File::new(name, ContentHash::of(b"first file"));
        assert_eq!(file.unwrap_err(), Malformed::UncleanFileName, "{name:?}");
    }
}

/// Why an answer to [`answered`] is refused when the agent gets that message otherwise.
fn refusal_of_an_answer(what: What, change: impl FnOnce(&mut WholeMessage)) -> Option<Refusal> {
    let answer = OrderDraft {
        answers: Some(answered().hash_as_answered().unwrap()),
        what,
        ..draft()
    };
    let mut received = answered();
    change(&mut received);
    let desk = Desk {
        answers: Some(received),
        handed_in: Some(handed_in()),
        question: Some(OpenQuestion {
            hash: question_hash(),
            needs: Yes::Small,
        }),
        ..Desk::default()
    };
    let order = answer.sign(&day_key()).unwrap();
    desk.take(&order, &mut Disk::default()).err()
}

#[test]
fn an_order_of_any_kind_answers_only_the_message_the_owner_saw() {
    let kinds = [
        What::Order,
        What::Steer,
        What::TakeOver {
            original: handed_in().hash_as_handed_in().unwrap(),
        },
        What::YesSmall {
            question: question_hash(),
        },
    ];
    for what in kinds {
        assert_eq!(refusal_of_an_answer(what, |_| {}), None);
        assert_eq!(
            refusal_of_an_answer(what, |message| message.text.push('!')),
            Some(Refusal::AnswersAnotherMessage)
        );
    }
}

#[test]
fn an_answer_to_another_or_a_changed_message_is_refused() {
    let changes: [fn(&mut WholeMessage); 10] = [
        |message| message.message = MessageId::from_uuid(id(1)),
        |message| message.message = MessageId::from_uuid(id(0)),
        |message| message.author = UserId::from_uuid(id(1)),
        |message| message.text = "The button is too big.".to_owned(),
        // As a deleted one comes.
        |message| message.text.clear(),
        |message| message.files.clear(),
        |message| message.files[0] = file("button.png", "another picture"),
        |message| message.files[0] = file("button.sh", "a picture"),
        |message| message.files.push(file("more.txt", "more")),
        |message| message.files = vec![file("a.txt", "a"); MAX_FILES + 1],
    ];
    for (at, change) in changes.into_iter().enumerate() {
        assert_eq!(
            refusal_of_an_answer(What::Order, change),
            Some(Refusal::AnswersAnotherMessage),
            "change {at}"
        );
    }
}

#[test]
fn the_files_of_the_answered_message_keep_their_order() {
    let two = |files: Vec<File>| WholeMessage {
        files,
        ..answered()
    };
    let mut turned = files();
    turned.reverse();
    let answer = OrderDraft {
        answers: Some(two(files()).hash_as_answered().unwrap()),
        ..draft()
    };
    let desk = |received| Desk {
        answers: Some(received),
        ..Desk::default()
    };
    assert_eq!(desk(two(files())).takes(&answer).text(), TEXT);
    assert_eq!(
        desk(two(turned)).refuses(&answer),
        Refusal::AnswersAnotherMessage
    );
}

#[test]
fn an_answer_and_an_order_that_answers_nothing_dont_pass_for_each_other() {
    let came_as_an_answer = Desk {
        answers: Some(answered()),
        ..Desk::default()
    };
    assert_eq!(came_as_an_answer.refuses(&draft()), Refusal::AnswersNone);

    let answer = OrderDraft {
        answers: Some(answered().hash_as_answered().unwrap()),
        ..draft()
    };
    assert_eq!(
        Desk::default().refuses(&answer),
        Refusal::AnsweredMessageMissing
    );
}

#[test]
fn a_message_answered_doesnt_pass_for_one_handed_in() {
    let message = answered();
    let (answer, work) = (
        *message.hash_as_answered().unwrap().as_bytes(),
        *message.hash_as_handed_in().unwrap().as_bytes(),
    );
    assert_ne!(answer, work);

    let desk = Desk {
        answers: Some(message.clone()),
        handed_in: Some(message),
        ..Desk::default()
    };
    let wrong_answer = OrderDraft {
        answers: Some(AnsweredHash::from_bytes(work)),
        ..draft()
    };
    assert_eq!(desk.refuses(&wrong_answer), Refusal::AnswersAnotherMessage);
    let wrong_work = OrderDraft {
        answers: Some(AnsweredHash::from_bytes(answer)),
        what: What::TakeOver {
            original: HandedInHash::from_bytes(answer),
        },
        ..draft()
    };
    assert_eq!(desk.refuses(&wrong_work), Refusal::AnotherOriginal);
}

#[test]
fn a_yes_counts_for_the_open_question_only() {
    let yes = OrderDraft {
        what: What::YesSmall {
            question: question_hash(),
        },
        ..draft()
    };
    let desk = |question| Desk {
        question,
        ..Desk::default()
    };
    let open = OpenQuestion {
        hash: question_hash(),
        needs: Yes::Small,
    };
    assert_eq!(desk(Some(open)).takes(&yes).what().kind(), Kind::YesSmall);
    assert_eq!(desk(None).refuses(&yes), Refusal::NoOpenQuestion);

    let another = OpenQuestion {
        hash: SaidHash::from_bytes([1; 32]),
        ..open
    };
    assert_eq!(desk(Some(another)).refuses(&yes), Refusal::AnotherQuestion);

    let big = OpenQuestion {
        needs: Yes::Big,
        ..open
    };
    assert_eq!(desk(Some(big)).refuses(&yes), Refusal::NeedsABigYes);
}

#[test]
fn a_checked_order_keeps_its_text_out_of_logs() {
    let taken = Desk::default().takes(&draft());
    assert_eq!(format!("{taken:?}"), "CheckedOrder(Order)");
    assert!(!format!("{:?}", handed_in()).contains("blue"));
    assert!(!format!("{:?}", files()).contains("plan"));
}
