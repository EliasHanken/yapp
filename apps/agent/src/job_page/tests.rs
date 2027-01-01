use serde_json::json;
use yapp_domain::{
    DocText, MAX_DOC_CHANGES, MAX_DOC_CHANGES_BYTES, change_doc, check_changes, mentioned_names,
};

use super::*;

const SOON: Duration = Duration::from_secs(5);

fn show(with: Value) -> Show {
    Show::read(&with, &[]).unwrap()
}

fn checked(text: &str) -> Checked {
    Checked::new(text, &[]).unwrap()
}

fn steps(ticks: &[(&str, bool)]) -> Value {
    let step = |(text, done): &(&str, bool)| json!({ "text": text, "done": done });
    ticks.iter().map(step).collect()
}

fn asked(words: &str) -> Asked {
    Asked {
        by: MessageId::new(),
        words: Some(checked(words)),
    }
}

fn begins(place: DocId) -> Job {
    let steps = steps(&[("Look", false), ("Look again", false)]);
    let first = show(json!({ "title": "A weekend", "steps": steps }));
    let asked = asked("@atlas plan a weekend\nfor five");
    let mut job = Job::new(Some(place), &asked, first).unwrap().0;
    job.at_work = WORKS.to_owned();
    job
}

/// A text as the server keeps it, without what's empty at its end.
fn kept(text: &str) -> String {
    DocText::parse(text).unwrap().as_str().to_owned()
}

/// The page as the server has it.
struct Docs {
    id: DocId,
    text: String,
    inside: Vec<MakePageRequest>,
    pace: Pace,
}

impl Docs {
    /// The page that `job` makes first.
    fn of(job: &mut Job, now: Instant) -> Docs {
        let mut pace = Pace::default();
        let Some(Write::Page(page)) = job.next(now, &mut pace) else {
            panic!("no page");
        };
        let docs = Docs {
            id: DocId::new(),
            text: kept(&page.text),
            inside: Vec::new(),
            pace,
        };
        job.wrote(Ok(Some(docs.id)), now);
        docs
    }

    fn takes(&mut self, job: &mut Job, now: Instant) {
        while let Some(write) = job.next(now, &mut self.pace) {
            match write {
                Write::Page(page) => {
                    assert_eq!(page.parent, self.id);
                    self.inside.push(page);
                    job.wrote(Ok(Some(DocId::new())), now);
                }
                Write::Pieces(page, _, pieces) => {
                    assert_eq!(page, self.id);
                    let changes: Vec<_> = pieces.into_iter().map(|piece| piece.change).collect();
                    check_changes(&changes).unwrap();
                    let edit = change_doc(&self.text, &changes, "atlas-bot").unwrap();
                    self.text = kept(&edit.apply(&self.text).unwrap());
                    job.wrote(Ok(None), now);
                }
            }
        }
    }
}

/// Long enough for a page to grow again.
const EVERY_FEW_SECONDS: Duration = Duration::from_secs(6);
const WORKS: &str = "**Working on it** since 2026-12-31 01:05 UTC. This page grows while I work.";
const FIRST: &str = "**Working on it** since 2026-12-31 01:05 UTC. This page grows while I work.\n\n\
    ## What was asked\n```\n@atlas plan a weekend\nfor five\n```\n\n## Steps\n- [ ] Look\n- [ ] Look again\n\n---";

#[test]
fn the_page_grows_and_ends_with_the_result_at_the_top() {
    let (now, place, mut pace) = (Instant::now(), DocId::new(), Pace::default());
    let mut job = begins(place);
    let Some(Write::Page(first)) = job.next(now, &mut pace) else {
        panic!("no page");
    };
    assert_eq!((first.parent, &*first.title), (place, "A weekend"));
    assert_eq!(kept(&first.text), FIRST);
    assert_eq!((job.next(now, &mut pace), job.page()), (None, None));
    let id = DocId::new();
    let (text, inside) = (kept(&first.text), Vec::new());
    let mut docs = Docs {
        id,
        text,
        inside,
        pace,
    };
    job.wrote(Ok(Some(id)), now);
    assert_eq!(
        job.line(),
        "0 of 2 steps done. See it grow in Docs: `A weekend`."
    );

    let more = steps(&[("Look", true), ("Look again", false), ("Add it up", false)]);
    let told = job.shows(show(json!({ "steps": more, "add": "By **train**." })));
    assert!(told.unwrap().contains(&id.to_string()));
    docs.takes(&mut job, now);
    // What comes at once afterwards is gathered, and goes out as one change.
    let picture = DocPictureId::new();
    job.adds_picture(picture, &checked("The beach"));
    job.shows(show(json!({ "add": "And a boat." }))).unwrap();
    assert_eq!(job.next(now, &mut docs.pace), None);
    let now = now + SOON;
    docs.takes(&mut job, now);
    let grown = format!(
        "{}- [x] Look\n- [ ] Look again\n- [ ] Add it up\n\n---\n\nBy **train**.\n\n\
         ![The beach](yapp:{picture})\n\nAnd a boat.",
        FIRST.split("- [").next().unwrap()
    );
    assert_eq!(docs.text, grown);

    // A step that's dropped goes, and the end doesn't wait.
    let end = json!({ "steps": steps(&[("Look", true), ("Add it up", true)]),
        "result": "Go to **Hvaler**.", "not_checked": "The prices.", "how": "`cargo test`" });
    job.shows(show(end)).unwrap();
    docs.takes(&mut job, now);
    let done = grown
        .replace(
            WORKS,
            "**Done.**\n\nGo to **Hvaler**.\n\n**Not checked:** The prices.",
        )
        .replace("- [ ] Look again\n", "")
        .replace("- [ ] Add", "- [x] Add");
    assert_eq!(docs.text, done);
    let [how] = &docs.inside[..] else {
        panic!("{:?}", docs.inside);
    };
    assert_eq!((&*how.title, &*how.text), (HOW_TITLE, "`cargo test`"));
    assert!(job.is_over());
    assert_eq!(
        job.line(),
        "The result is at the top of `A weekend` in Docs."
    );
    job.shows(show(json!({ "add": "more" }))).unwrap_err();
    job.ends("**Ended with an error.**");
    assert_eq!(job.next(now + SOON, &mut docs.pace), None);
}

#[test]
fn after_a_stop_only_that_is_written() {
    let now = Instant::now();
    let why = || "**Stopped.** By Mira.".to_owned();
    let end = json!({ "add": "more", "steps": steps(&[("Look", true)]),
        "result": "All", "not_checked": "Nothing", "how": "x" });

    // What waits stays out, the result too, whatever became of the change before it.
    for came in [
        None,
        Some(Err(Not::CalledOff)),
        Some(Err(Not::Lost)),
        Some(Err(Not::Yet(Duration::ZERO))),
    ] {
        let mut job = begins(DocId::new());
        let mut docs = Docs::of(&mut job, now);
        if came.is_some() {
            job.shows(show(json!({ "add": "on its way" }))).unwrap();
            job.next(now, &mut docs.pace).unwrap();
        }
        job.shows(show(end.clone())).unwrap();
        assert!(job.is_wanted());
        job.stops(&why());
        assert!(!job.is_wanted());
        assert_eq!(job.page(), None);
        if let Some(came) = came {
            assert_eq!(job.next(now, &mut docs.pace), None);
            job.wrote(came, now);
        }
        docs.takes(&mut job, now);
        assert_eq!(docs.text, FIRST.replace(WORKS, &why()), "{came:?}");
        assert!(docs.inside.is_empty() && job.is_over());
        assert_eq!(job.line(), "1 of 1 steps done. It's in Docs: `A weekend`.");
    }

    // The word about it goes out until it's there.
    let mut job = begins(DocId::new());
    let mut docs = Docs::of(&mut job, now);
    job.stops(&why());
    let last = job.next(now, &mut docs.pace).unwrap();
    assert!(job.is_wanted());
    job.wrote(Err(Not::Lost), now);
    assert_eq!(
        (job.is_over(), job.next(now, &mut docs.pace)),
        (false, None)
    );
    assert_eq!(job.next(now + AGAIN, &mut docs.pace), Some(last));

    // No page is made only to say it.
    let mut job = begins(DocId::new());
    job.next(now, &mut docs.pace).unwrap();
    job.stops(&why());
    assert!(!job.is_wanted());
    job.wrote(Err(Not::CalledOff), now);
    assert!(job.next(now + AGAIN, &mut docs.pace).is_none() && job.is_over());

    // One that's done keeps its result, and says only that the rest is missing.
    let no_more = format!("\n\n{NO_MORE}");
    for made in [
        None,
        Some(Err(Not::CalledOff)),
        Some(Err(Not::Lost)),
        Some(Ok(())),
    ] {
        let mut job = begins(DocId::new());
        let mut docs = Docs::of(&mut job, now);
        job.shows(show(end.clone())).unwrap();
        let Some(Write::Pieces(_, _, pieces)) = job.next(now, &mut docs.pace) else {
            panic!("no result");
        };
        let changes: Vec<_> = pieces.into_iter().map(|piece| piece.change).collect();
        let edit = change_doc(&docs.text, &changes, "").unwrap();
        docs.text = kept(&edit.apply(&docs.text).unwrap());
        job.wrote(Ok(None), now);
        let result = docs.text.clone();
        if made.is_some() {
            assert!(matches!(
                job.next(now, &mut docs.pace),
                Some(Write::Page(_))
            ));
        }
        job.stops(&why());
        if let Some(made) = made {
            assert!(!job.is_wanted());
            job.wrote(made.map(|()| Some(DocId::new())), now);
        }
        docs.takes(&mut job, now + AGAIN);
        let missing = if made == Some(Ok(())) { "" } else { &no_more };
        assert_eq!(docs.text, format!("{result}{missing}"), "{made:?}");
        assert!(docs.inside.is_empty() && job.is_over());
    }

    // The result may have got there, and nobody knows. That it was stopped is still true.
    let mut job = begins(DocId::new());
    let mut docs = Docs::of(&mut job, now);
    job.shows(show(end)).unwrap();
    job.next(now, &mut docs.pace).unwrap();
    job.stops(&why());
    job.wrote(Err(Not::Lost), now);
    let Some(Write::Pieces(_, _, pieces)) = job.next(now, &mut docs.pace) else {
        panic!("nothing about the Stop");
    };
    assert_eq!(
        pieces[0].or_at_the_end.as_deref(),
        Some(&*format!("\n{}\n", why()))
    );
}

/// What nobody answered is sent again as the same request, and what's refused isn't.
#[test]
fn it_goes_by_what_the_server_says() {
    let (now, mut pace) = (Instant::now(), Pace::default());
    let mut job = begins(DocId::new());
    let first = job.next(now, &mut pace).unwrap();
    job.wrote(Err(Not::Lost), now);
    job.shows(show(json!({ "add": "more" }))).unwrap();
    assert_eq!(job.next(now + AGAIN / 2, &mut pace), None);
    assert_eq!(job.next(now + AGAIN, &mut pace), Some(first));
    job.wrote(Ok(Some(DocId::new())), now);
    let change = job.next(now + AGAIN, &mut pace).unwrap();
    job.wrote(Err(Not::Yet(4 * AGAIN)), now);
    assert_eq!(job.next(now + 3 * AGAIN, &mut pace), None);
    let again = job.next(now + 4 * AGAIN, &mut pace).unwrap();
    let (Write::Pieces(_, _, one), Write::Pieces(_, _, other)) = (change, again) else {
        panic!("another page");
    };
    assert_eq!(one, other);
    job.wrote(Err(Not::Ever), now);
    assert!(!job.has_page() && job.next(now + 9 * AGAIN, &mut pace).is_none());
    assert_eq!(job.line(), format!("0 of 2 steps done. {GONE}"));
    assert_eq!(job.at_work(), None, "that page is gone");

    // Nobody answers for long. It may be there all the same.
    for (is_there, why) in [(false, MAYBE_A_PAGE), (true, MAYBE_NOT_ALL)] {
        let mut job = begins(DocId::new());
        if is_there {
            job.next(now, &mut pace).unwrap();
            job.wrote(Ok(Some(DocId::new())), now);
            job.ends("**Ended.**");
        }
        for n in 0..u32::from(TRIES) {
            assert!(job.next(now + AGAIN * n, &mut pace).is_some());
            job.wrote(Err(Not::Lost), now + AGAIN * n);
        }
        assert!(!job.has_page());
        assert_eq!(job.where_it_is().as_deref(), Some(why));
        // Whoever comes next says in it that nobody works on it.
        assert_eq!(job.at_work().is_some(), is_there);
    }

    // Its page can't be made for long, or not for those who'd see it: the job goes on without.
    for (not, why) in [
        (Not::Yet(PATIENT * 2), TOO_MANY),
        (Not::ForSomeOnly, FOR_SOME_ONLY),
        (Not::OthersSeeIt, OTHERS_SEE_IT),
    ] {
        let mut job = begins(DocId::new());
        job.next(now, &mut pace).unwrap();
        job.wrote(Err(not), now);
        assert_eq!(job.line(), format!("0 of 2 steps done. {why}"));
        let told = job.shows(show(json!({ "add": "x" }))).unwrap();
        assert!(told.contains("whole result with reply"), "{told}");
        assert!(job.next(now + 9 * AGAIN, &mut pace).is_none());
    }
}

/// The page alone says that somebody works on it, so nobody else may say so there.
#[test]
fn only_the_program_says_how_the_job_goes() {
    let (work, stop) = (WORKS, "**Stopped.** Mira stopped me");
    for ours in [work, stop, NO_MORE, LEFT, REST] {
        let step = json!([{ "text": ours }]);
        for with in [
            json!({ "add": format!("x\n{ours}") }),
            json!({ "steps": step }),
            json!({ "result": ours, "not_checked": "Nothing" }),
            json!({ "result": "x", "not_checked": ours }),
            json!({ "result": "x", "not_checked": "x", "how": ours }),
        ] {
            let why = Show::read(&with, &[]).unwrap_err();
            assert!(why.contains(NOT_OURS), "{with}: {why}");
        }
    }

    let (now, mut job) = (Instant::now(), begins(DocId::new()));
    let docs = Docs::of(&mut job, now);
    let put = |old: &str, new: &str| {
        let (old, new) = (old.to_owned(), new.to_owned());
        [DocChange::Replace { old, new }]
    };
    let append = |text: &str| {
        let text = text.to_owned();
        [DocChange::Append { text }]
    };
    let allows = |changes: &[DocChange]| job.keeps_ours(docs.id, changes).is_ok();
    assert!(allows(&put("a weekend", "two")) && allows(&append("More.")));
    for changes in [
        put("**Working on it**", "**Ready**"),
        put("This page grows", "x"),
        put("while I work.\n\n## What was asked", "x"),
        put("for five", stop),
        append(NO_MORE),
        append(work),
    ] {
        assert!(!allows(&changes), "{changes:?}");
        // Any other page is the AI's to write.
        assert!(job.keeps_ours(DocId::new(), &changes).is_ok());
    }
}

/// The order stands there as it is, and calls nobody.
#[test]
fn a_name_in_what_was_asked_is_no_mention() {
    for order in [
        "@atlas ask @mira",
        "```\n@mira\n```\n@mira",
        "x\n````\n@mira\n   `````\n@mira",
        "`@mira`",
        "# @mira\n\n> [@mira](https://yapp.example) **@mira**\n## Steps\n---",
        &format!("{}\n@mira", "`".repeat(ASKED_CHARS - 6)),
    ] {
        let first = show(json!({ "title": "x", "steps": steps(&[("Look", false)]) }));
        let (mut job, _) = Job::new(Some(DocId::new()), &asked(order), first).unwrap();
        let docs = Docs::of(&mut job, Instant::now());
        assert!(docs.text.contains("mira"), "{}", docs.text);
        assert_eq!(mentioned_names(&docs.text), [""; 0], "{}", docs.text);
        // All of it is in the one block, and none of its lines is like one of ours.
        let blocks = yapp_domain::code_blocks(&docs.text);
        assert!(matches!(&blocks[..], [one] if one.closed), "{}", docs.text);
        for ours in ["\n## Steps\n", "\n---"] {
            assert_eq!(docs.text.matches(ours).count(), 1, "{}", docs.text);
        }
        assert!(docs.text.ends_with("## Steps\n- [ ] Look\n\n---"));
    }
    // Nor is a line of it taken for one of ours.
    let first = show(json!({ "title": "x", "steps": steps(&[("Look", false)]) }));
    let order = asked("@atlas\n- [ ] Look\n- [ ] Eat");
    let (mut job, _) = Job::new(Some(DocId::new()), &order, first).unwrap();
    let mut docs = Docs::of(&mut job, Instant::now());
    let done = json!({ "steps": steps(&[("Look", true)]) });
    job.shows(show(done)).unwrap();
    docs.takes(&mut job, Instant::now());
    assert!(docs.text.contains("\n- [x] Look\n"), "{}", docs.text);
}

/// The result is in the page, or with the AI's answer, or the program says it itself.
#[test]
fn a_result_that_gets_nowhere_is_owed() {
    let now = Instant::now();
    let end = || show(json!({ "result": "Hvaler", "not_checked": "Nothing" }));
    let says = "**Done.**\n\nHvaler\n\n**Not checked:** Nothing";
    for (came, told) in [
        (Ok(None), AT_THE_TOP),
        (Err(Not::Ever), NO_PAGE),
        (Err(Not::Lost), NOT_FOR_NOW),
        (Err(Not::Yet(AGAIN)), NOT_FOR_NOW),
    ] {
        for answers in [false, true] {
            let mut job = begins(DocId::new());
            let mut docs = Docs::of(&mut job, now);
            job.shows(end()).unwrap();
            // An answer before that's known may be a short one.
            job.answered();
            job.next(now, &mut docs.pace).unwrap();
            job.answered();
            assert!(job.is_open() && job.owed().is_none());
            job.wrote(came, now);
            assert_eq!((job.is_open(), job.settled()), (false, Some(told)));
            assert_eq!(
                job.line().contains("The result is at the top"),
                came.is_ok()
            );
            if answers {
                job.answered();
            }
            let owed = (came.is_err() && !answers).then(|| says.to_owned());
            assert_eq!((job.owed(), job.owed()), (owed, None), "{came:?} {answers}");
        }
    }
    // Not after a Stop.
    let mut job = begins(DocId::new());
    job.shows(end()).unwrap();
    job.stops("**Stopped.**");
    assert_eq!(job.owed(), None);
    // It fits into one message.
    const { assert!(RESULT_BYTES + NOT_CHECKED_BYTES + 40 <= 4000) };
}

/// Others can see the page all at once: of the job nothing goes in any more, whatever comes.
#[test]
fn a_page_that_others_see_gets_only_a_fixed_line() {
    let now = Instant::now();
    let is_ours = |write: &Write| match write {
        Write::Page(_) => false,
        Write::Pieces(_, _, pieces) => pieces.iter().all(|piece| piece.is_ours),
    };
    let end = || {
        show(
            json!({ "result": "Hvaler", "not_checked": "Nothing", "how": "By boat",
            "steps": steps(&[("Look", true)]) }),
        )
    };
    for (not, why) in [
        (Not::OthersSeeIt, SHUT_OTHERS),
        (Not::ForSomeOnly, SHUT_CLOSED),
    ] {
        // While it grows, with its result, and with a Stop right after.
        for (ends, stops) in [(false, false), (true, false), (true, true)] {
            let mut job = begins(DocId::new());
            let mut docs = Docs::of(&mut job, now);
            job.shows(if ends {
                end()
            } else {
                show(json!({ "add": "x" }))
            })
            .unwrap();
            let refused = job.next(now, &mut docs.pace).unwrap();
            assert!(!is_ours(&refused), "{refused:?}");
            job.wrote(Err(not), now);
            assert!(job.line().ends_with(why), "{}", job.line());
            assert_eq!((job.has_page(), job.page()), (false, None));
            if stops {
                job.stops("**Stopped.** Mira stopped me.");
            } else if ends {
                assert_eq!(job.settled(), Some(NO_PAGE));
                assert!(job.owed().unwrap().contains("Hvaler"));
            } else {
                assert_eq!(job.shows(show(json!({ "add": "y" }))).unwrap(), NO_PAGE);
            }
            let later = now + EVERY_FEW_SECONDS;
            let line = job.next(later, &mut docs.pace).unwrap();
            assert!(is_ours(&line), "{line:?}");
            job.wrote(Ok(None), later);
            let Write::Pieces(_, _, pieces) = line else {
                panic!("a page");
            };
            let says = if stops {
                "**Stopped.** Mira stopped me."
            } else {
                REST
            };
            let changes = [pieces[0].change.clone()];
            let edit = change_doc(&docs.text, &changes, "atlas-bot").unwrap();
            assert_eq!(
                kept(&edit.apply(&docs.text).unwrap()),
                FIRST.replace(WORKS, says)
            );
            if !ends {
                job.shows(end()).unwrap();
                assert!(job.owed().unwrap().contains("Hvaler"));
            }
            assert!(job.next(later + AGAIN, &mut docs.pace).is_none());
            assert!(job.is_over() && job.at_work().is_none() && job.owed().is_none());
        }
    }

    // The result stands there already: only the page beside it isn't made.
    let mut job = begins(DocId::new());
    let mut docs = Docs::of(&mut job, now);
    job.shows(end()).unwrap();
    job.next(now, &mut docs.pace).unwrap();
    job.wrote(Ok(None), now);
    let how = job.next(now, &mut docs.pace).unwrap();
    assert!(!is_ours(&how));
    job.wrote(Err(Not::OthersSeeIt), now);
    assert!(job.is_over() && job.owed().is_none());
    assert!(job.line().contains("The result is at the top"));

    // Not even if the result is all there is to write.
    let mut job = begins(DocId::new());
    let mut docs = Docs::of(&mut job, now);
    job.shows(show(
        json!({ "result": "Hvaler", "not_checked": "Nothing" }),
    ))
    .unwrap();
    assert!(!is_ours(&job.next(now, &mut docs.pace).unwrap()));

    // It ended without a result: there's no rest to speak of.
    let mut job = begins(DocId::new());
    let mut docs = Docs::of(&mut job, now);
    job.shows(show(json!({ "add": "x" }))).unwrap();
    job.ends("The console was closed.");
    job.next(now, &mut docs.pace).unwrap();
    job.wrote(Err(Not::OthersSeeIt), now);
    docs.takes(&mut job, now);
    assert_eq!(docs.text, FIRST.replace(WORKS, "The console was closed."));
}

/// A `yapp-agent` that was ended in the middle leaves its page to the next one.
#[test]
fn whoever_comes_next_ends_the_page() {
    let now = Instant::now();
    let mut job = begins(DocId::new());
    assert_eq!(job.at_work(), None);
    let mut docs = Docs::of(&mut job, now);
    let kept = AtWork::kept(&job.at_work().into_iter().collect::<Vec<_>>());
    let [left] = &AtWork::read(&kept)[..] else {
        panic!("{kept}");
    };
    let mut next = Job::left(left.clone());
    assert_eq!(next.at_work().as_ref(), Some(left));
    docs.takes(&mut next, now);
    assert_eq!(docs.text, FIRST.replace(WORKS, LEFT));
    assert!(next.is_over() && next.at_work().is_none() && next.owed().is_none());

    // Whoever took the line out has said what there is to say.
    let mut next = Job::left(left.clone());
    let Some(Write::Pieces(_, _, pieces)) = next.next(now, &mut docs.pace) else {
        panic!("nothing");
    };
    assert_eq!(pieces[0].or_at_the_end, None);
    // One that can't be reached stays for the one after it.
    for _ in 1..TRIES {
        next.wrote(Err(Not::Lost), now);
        next.next(now + AGAIN, &mut docs.pace).unwrap();
    }
    next.wrote(Err(Not::Lost), now);
    assert!(next.is_over());
    assert_eq!(next.at_work().as_ref(), Some(left));

    // Only what we wrote is ever looked for.
    let page = DocId::new();
    let line = "Pay the rent".to_owned();
    assert_eq!(AtWork::read(&AtWork::kept(&[AtWork { page, line }])), []);
    assert_eq!(AtWork::read("nonsense"), []);
}

/// However much there was to write, the result and a Stop still get into the page.
#[test]
fn the_end_never_waits_for_room() {
    let now = Instant::now();
    for stops in [false, true] {
        let mut job = begins(DocId::new());
        let mut docs = Docs::of(&mut job, now);
        let change = Request::Change(100);
        while docs.pace.has_room(now, change) {
            docs.pace.sends(now, change);
        }
        job.shows(show(json!({ "add": "more" }))).unwrap();
        docs.takes(&mut job, now);
        assert_eq!(docs.text, FIRST);
        match stops {
            true => job.stops("**Stopped.**"),
            false => {
                let end = json!({ "result": "All", "not_checked": "Nothing" });
                job.shows(show(end)).unwrap();
            }
        }
        docs.takes(&mut job, now);
        assert!(!docs.text.contains(WORKS) && job.is_over());
        assert_eq!(docs.text.contains("more"), !stops);
    }
}

#[test]
fn a_page_doesnt_grow_without_end() {
    let mut job = begins(DocId::new());
    let more = || show(json!({ "add": "y".repeat(ADD_BYTES) }));
    let full = (0..20).find_map(|_| job.shows(more()).err());
    assert!(full.unwrap().contains("full"));
    // As full as it gets, in letters and in lines, it still takes the end.
    let now = Instant::now();
    for add in ["y".repeat(ADD_BYTES), "y\n".repeat(499) + "y"] {
        let mut job = begins(DocId::new());
        let mut docs = Docs::of(&mut job, now);
        while job.shows(show(json!({ "add": add }))).is_ok() {}
        let lines = "r\n".repeat(END_LINES);
        job.shows(show(json!({ "result": lines, "not_checked": lines })))
            .unwrap();
        docs.takes(&mut job, now);
        assert!(job.is_over() && docs.text.starts_with("**Done.**"));
    }
}

/// The most that one change can have in it is still one that the server takes.
#[test]
fn the_longest_change_fits() {
    let now = Instant::now();
    let long = |from: u8| -> Value {
        let text = |n: u8| char::from(from + n).to_string().repeat(STEP_BYTES);
        (0..8).map(|n| json!({ "text": text(n) })).collect()
    };
    let first = show(json!({ "title": "x", "steps": long(b'a') }));
    let asked = asked(&"å".repeat(5000));
    let (mut job, _) = Job::new(Some(DocId::new()), &asked, first).unwrap();
    let mut docs = Docs::of(&mut job, now);
    assert!(docs.text.len() < MAX_DOC_CHANGES_BYTES);
    for _ in 0..3 {
        let add = json!({ "add": "x".repeat(ADD_BYTES) });
        job.shows(show(add)).unwrap();
    }
    let end = json!({ "steps": long(b'k'), "result": "r".repeat(RESULT_BYTES),
        "needs_you": "y".repeat(OPEN_BYTES), "not_checked": "n".repeat(NOT_CHECKED_BYTES - OPEN_BYTES) });
    let no = crate::job::shown::TOO_LONG_TO_ASK;
    job.shows(show(end).after_a_no(Some(no))).unwrap();
    docs.takes(&mut job, now);
    assert!(job.is_over());
    const { assert!(2 * MOST_STEPS + 3 <= MAX_DOC_CHANGES) };
}

#[test]
fn a_no_after_the_result_changes_what_the_page_begins_with() {
    let now = Instant::now();
    let no = "It left its walls.";
    for (more, begins) in [
        (
            json!({}),
            "**Not all of it is done.** It left its walls.\n\n",
        ),
        (
            json!({ "not_done": "The rest" }),
            "**Not all of it is done.** It left its walls.\n\n",
        ),
        (
            json!({ "needs_you": "A name", "not_done": "The rest" }),
            "**Needs you:** A name\n\n**Not done:** It left its walls.\n\n",
        ),
    ] {
        let mut job = super::tests::begins(DocId::new());
        let mut docs = Docs::of(&mut job, now);
        let mut end =
            json!({ "result": "**Done.**\n\nAll\tof it\nholds.", "not_checked": "Nothing" });
        for (name, text) in more.as_object().unwrap() {
            end[name] = text.clone();
        }
        job.shows(show(end)).unwrap();
        docs.takes(&mut job, now);
        let below = docs.text.split_once("\n\n").unwrap().1.to_owned();
        job.hears_a_no(no);
        docs.takes(&mut job, now);
        assert_eq!(docs.text, format!("{begins}{below}"));
        assert_ne!(job.ended(), Some(Ended::Done));
        // It's said once.
        job.hears_a_no(no);
        assert!(job.is_over());
    }
}

#[test]
fn a_call_that_doesnt_fit_shows_nothing() {
    let one = steps(&[("Look", false)]);
    let nine: Vec<_> = (0..9).map(|n| json!({ "text": n.to_string() })).collect();
    for (with, why) in [
        (json!({ "title": "a\nb" }), "title:"),
        (json!({ "title": "a`b" }), "title:"),
        (json!({ "title": "For @mira" }), "title:"),
        (json!({ "title": "x".repeat(81) }), "title:"),
        (json!({ "steps": [] }), "steps:"),
        (json!({ "steps": nine }), "steps:"),
        (json!({ "steps": [{ "text": "a\n- [x] b" }] }), "steps:"),
        (
            json!({ "steps": [{ "text": "a" }, { "text": " a" }] }),
            "steps:",
        ),
        (json!({ "add": " " }), "add:"),
        (json!({ "add": "x".repeat(ADD_BYTES + 1) }), "add:"),
        (json!({ "result": "All" }), "go together"),
        (json!({ "how": "cargo test" }), "come with the result"),
        (json!({ "needs_you": "A yes" }), "come with the result"),
        (
            json!({ "result": "r".repeat(RESULT_BYTES), "not_checked": "n",
            "needs_you": "y".repeat(OPEN_BYTES), "not_done": "d".repeat(OPEN_BYTES) }),
            "in all",
        ),
        (json!({ "page": DocId::new() }), "unknown field"),
    ] {
        let said = Show::read(&with, &[]).unwrap_err();
        assert!(said.contains(why), "{with}: {said}");
    }
    for first in [json!({}), json!({ "title": "x" }), json!({ "steps": one })] {
        assert!(Job::new(None, &asked("x"), show(first)).is_err());
    }
    for shows in ["", "a](x) ![b", "a\nb", &"x".repeat(SHOWS_CHARS + 1)] {
        assert!(caption(shows, &[]).is_err(), "{shows}");
    }
    let tab = show(json!({ "steps": [{ "text": "a\tb" }] }));
    assert_eq!(&*tab.steps.unwrap()[0].text, "a b");
    // What nobody sees doesn't get into the page.
    let hidden = show(json!({ "add": "a\u{202e}b" }));
    assert_eq!(&*hidden.add.unwrap(), "ab");
}

#[test]
fn without_a_place_only_the_count_is_told() {
    let steps = steps(&[("Look", true), ("Add", false)]);
    let first = show(json!({ "title": "A weekend", "steps": steps }));
    let (mut job, _) = Job::new(None, &asked("look"), first).unwrap();
    let next = job.next(Instant::now(), &mut Pace::default());
    assert_eq!((next, job.has_page()), (None, false));
    assert_eq!(job.line(), "1 of 2 steps done.");
    let told = job.shows(show(json!({}))).unwrap();
    assert!(told.contains("There's no page"), "{told}");
    job.ends("done");
    assert!(job.is_over());
}
