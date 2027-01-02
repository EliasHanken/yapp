//! Golden fixtures for agents (docs/plans/2026-12-29-agents-server.md): server and app agree on this JSON.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::macros::datetime;
use uuid::Uuid;
use yapp_domain::{
    AgentStopId, ChannelId, DocChange, DocEditId, DocId, DocPictureId, InstallationId, MessageId,
    Seq, WorkspaceId,
};
use yapp_protocol::agent_offer::*;
use yapp_protocol::agent_stops::*;
use yapp_protocol::agent_tabs::*;
use yapp_protocol::agents::*;
use yapp_protocol::docs::DocAccessResponse;
use yapp_protocol::http::{AuditAction, ErrorBody, ErrorCode, ErrorDetail, UserDto};
use yapp_protocol::making::LinkCodeDto;
use yapp_protocol::panels::PanelAnswer;
use yapp_protocol::widgets::WidgetNode;

fn user(id: u128, username: &str, name: &str) -> UserDto {
    serde_json::from_value(json!({
        "id": Uuid::from_u128(id), "username": username, "display_name": name,
    }))
    .unwrap()
}

fn doc(id: u128) -> DocId {
    DocId::from_uuid(Uuid::from_u128(id))
}

fn check<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: &T) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.json"));
    let actual = serde_json::to_value(value).unwrap();
    let back: T = serde_json::from_value(actual.clone()).unwrap();
    assert_eq!(&back, value, "{name} round-trips");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let mut text = serde_json::to_string_pretty(&actual).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {name}")),
    )
    .unwrap();
    assert_eq!(actual, expected, "golden mismatch for {name}");
}

fn effort(id: &str, name: &str) -> AgentEffortDto {
    AgentEffortDto {
        id: id.into(),
        name: name.into(),
    }
}

fn agent() -> AgentDto {
    AgentDto {
        bot: user(2, "claude", "Claude"),
        installation_id: InstallationId::from_uuid(Uuid::from_u128(21)),
        owner: user(1, "ada", "Ada"),
        connected: true,
        heard_at: Some(datetime!(2026-12-28 20:52:00 UTC)),
        off: false,
        stop: None,
        computer_label: Some("The one in the attic".into()),
        places: vec![AgentPlaceDto {
            doc_id: Some(doc(11)),
            may: AgentMay::Read,
        }],
        scopes: vec!["docs:read".into(), "docs:write".into()],
        channel: Some(ChannelId::from_uuid(Uuid::from_u128(3))),
        ways: vec![AgentWay::Ask, AgentWay::Plan, AgentWay::Build],
        models: vec![
            AgentModelDto {
                id: "opus".into(),
                name: "Opus".into(),
                efforts: vec![effort("low", "Low"), effort("high", "High")],
                usual_effort: Some("high".into()),
            },
            AgentModelDto {
                id: "haiku".into(),
                name: "Haiku".into(),
                ..AgentModelDto::default()
            },
        ],
        usual_model: Some("opus".into()),
        quick_model: Some("haiku".into()),
        deep_model: Some("opus".into()),
        computer: Some("Mac mini".into()),
    }
}

#[test]
fn golden_agents() {
    check(
        "make_agent_request",
        &MakeAgentRequest {
            name: "Claude".into(),
            computer_label: Some("The one in the attic".into()),
            scopes: vec!["docs:read".into(), "messages:write".into()],
            password: "correct horse battery staple".into(),
            code: Some("123456".into()),
        },
    );
    check(
        "link_agent_request",
        &LinkAgentRequest {
            password: "correct horse battery staple".into(),
            code: None,
        },
    );
    check(
        "made_agent_response",
        &MadeAgentResponse {
            agent: agent(),
            link: LinkCodeDto {
                code: "K7QM-4M2B".into(),
                runs_out_at: datetime!(2026-12-28 20:52:00 UTC),
            },
        },
    );
    let off = AgentDto {
        connected: false,
        heard_at: None,
        off: true,
        stop: None,
        computer_label: None,
        places: Vec::new(),
        scopes: Vec::new(),
        channel: None,
        ways: Vec::new(),
        models: Vec::new(),
        usual_model: None,
        quick_model: None,
        deep_model: None,
        computer: None,
        ..agent()
    };
    let agents = vec![agent(), off];
    let stopped = None;
    check("agents_response", &AgentsResponse { agents, stopped });
    check(
        "let_agent_in_request",
        &LetAgentInRequest {
            doc_id: doc(11),
            may: AgentMay::Read,
        },
    );
    check(
        "agent_here",
        &AgentHereDto {
            bot: user(2, "claude", "Claude"),
            owner: user(1, "ada", "Ada"),
            let_into: doc(11),
            may: AgentMay::Read,
        },
    );
    let page = AgentDocDto {
        id: doc(11),
        title: "Tuesday".into(),
        changed_at: datetime!(2026-12-28 20:52:00 UTC),
        may_change: true,
    };
    check(
        "agent_docs_response",
        &AgentDocsResponse {
            docs: vec![page.clone()],
        },
    );
    check(
        "agent_doc_response",
        &AgentDocResponse {
            doc: page,
            text: "- [ ] Bring the map\n".into(),
        },
    );
    check(
        "agent_readers",
        &AgentReadersDto {
            people: 12,
            everyone: true,
            digest: "5f1c0e9a7b3d4826a1f0c9d8e7b6a594".into(),
            above: vec![doc(11)],
        },
    );
    check(
        "audit_actions_agents",
        &[
            AuditAction::AgentAdded,
            AuditAction::AgentLetIn,
            AuditAction::AgentTakenOut,
        ],
    );
}

#[test]
fn golden_stopping_agents() {
    let id = AgentStopId::from_uuid(Uuid::from_u128(40));
    let asked_at = datetime!(2027-01-02 12:00:00 UTC);
    let stop = AgentStopDto {
        id,
        how: AgentStopHow::SaysStopped,
        asked_at,
        answered_at: Some(datetime!(2027-01-02 12:00:03 UTC)),
    };
    let stopped = AgentsStoppedDto {
        stop: id,
        since: asked_at,
        by: Some(user(1, "ada", "Ada")),
    };
    let here = AgentDto {
        stop: Some(stop),
        ..agent()
    };
    let agents = AgentsResponse {
        agents: vec![here],
        stopped: Some(stopped),
    };
    check("agents_response_stopped", &agents);
    let mine = MyAgentDto {
        workspace_id: WorkspaceId::from_uuid(Uuid::from_u128(5)),
        bot: user(2, "claude", "Claude"),
        connected: false,
        heard_at: Some(datetime!(2026-12-28 20:52:00 UTC)),
        stop: Some(AgentStopDto {
            id,
            how: AgentStopHow::NoAnswer,
            asked_at,
            answered_at: None,
        }),
    };
    let all = [
        AgentStopHow::Asked,
        AgentStopHow::Stopping,
        AgentStopHow::SaysStopped,
        AgentStopHow::NoAnswer,
        AgentStopHow::NoComputer,
        AgentStopHow::Off,
    ];
    check("agent_stop_hows", &all);
    check(
        "say_agent_stop_request",
        &SayAgentStopRequest { over: true },
    );
    check(
        "my_agents_response",
        &MyAgentsResponse { agents: vec![mine] },
    );
    check("agents_go_on_request", &AgentsGoOnRequest { stop: id });
    check(
        "bot_stop",
        &BotStopDto {
            id,
            at: asked_at,
            by_owner: false,
            by: Some("Ada".into()),
            lasts: true,
            up_to: Seq::try_from(41).unwrap(),
        },
    );
    check(
        "audit_actions_agents_stopped",
        &[AuditAction::AgentsStopped, AuditAction::AgentsTurnedOn],
    );
    let refused = serde_json::to_value(ErrorCode::AgentsStopped).unwrap();
    assert_eq!(refused, json!("agents_stopped"));
}

/// Whatever else a newer server says, it's not that an agent stopped.
#[test]
fn another_word_for_how_it_took_a_stop_isnt_that_it_stopped() {
    let how: AgentStopHow = serde_json::from_value(json!("was_ended")).unwrap();
    assert_eq!(how, AgentStopHow::Unknown);
}

#[test]
fn golden_changes_to_a_page() {
    check(
        "let_agent_in_to_write_request",
        &LetAgentInRequest {
            doc_id: doc(11),
            may: AgentMay::Write,
        },
    );
    check(
        "change_doc_request",
        &ChangeDocRequest {
            request_id: DocEditId::from_uuid(Uuid::from_u128(31)),
            changes: vec![
                DocChange::Replace {
                    old: "Bring the map".into(),
                    new: "Bring both maps".into(),
                },
                DocChange::Append {
                    text: "- [ ] Bring water".into(),
                },
                DocChange::Take {
                    task: "Bring water".into(),
                },
                DocChange::Tick {
                    task: "Bring water".into(),
                    proof: Some("two bottles".into()),
                },
            ],
        },
    );
    check("changed_doc_response", &ChangedDocResponse { number: 7 });
    check(
        "error_words_changed",
        &ErrorBody {
            error: ErrorDetail {
                code: ErrorCode::WordsChanged,
                message: "change 1: these words aren't there, or not any more".into(),
                limit: None,
                user_id: None,
                problems: Vec::new(),
                near: vec!["- [ ] Bring both maps".into()],
            },
        },
    );
    check("error_code_task_taken", &ErrorCode::TaskTaken);
    for unknown in [
        json!({ "rename": { "title": "x" } }),
        json!({ "take": { "task": "x", "for": "forge" } }),
    ] {
        let asked = json!({ "request_id": Uuid::from_u128(31), "changes": [unknown] });
        assert!(serde_json::from_value::<ChangeDocRequest>(asked).is_err());
    }
}

#[test]
fn golden_a_page_an_agent_makes() {
    let page = MakePageRequest {
        request_id: DocEditId::from_uuid(Uuid::from_u128(32)),
        parent: doc(11),
        title: "A weekend by the sea".into(),
        text: "- [ ] Find a train\n".into(),
    };
    check("make_page_request", &page);
    check(
        "made_page_response",
        &AgentDocDto {
            id: doc(12),
            title: page.title.clone(),
            changed_at: datetime!(2026-12-30 18:06:00 UTC),
            may_change: true,
        },
    );
    // It says where, and nothing about who sees it.
    let asked = serde_json::to_value(&page).unwrap();
    let mut nowhere = asked.clone();
    nowhere.as_object_mut().unwrap().remove("parent");
    let mut top = asked.clone();
    top["parent"] = Value::Null;
    let mut open = asked;
    open["everyone"] = json!(true);
    for refused in [nowhere, top, open] {
        assert!(serde_json::from_value::<MakePageRequest>(refused).is_err());
    }
}

/// What a newer server says still reads, and a server takes no more than it knows.
#[test]
fn newer_values_read() {
    let place = json!({ "channel_id": Uuid::from_u128(3), "may": "suggest" });
    let place: AgentPlaceDto = serde_json::from_value(place).unwrap();
    assert_eq!((place.doc_id, place.may), (None, AgentMay::Unknown));
    let asked = json!({ "doc_id": Uuid::from_u128(3), "may": "read", "sure": true });
    assert!(serde_json::from_value::<LetAgentInRequest>(asked).is_err());
    let asked = json!({ "name": "Claude", "scopes": [], "owner": Uuid::from_u128(3) });
    assert!(serde_json::from_value::<MakeAgentRequest>(asked).is_err());
}

/// A server from before agents names none on a page.
#[test]
fn a_pages_access_need_not_name_agents() {
    let said = json!({ "version": 1, "everyone": true });
    let access: DocAccessResponse = serde_json::from_value(said.clone()).unwrap();
    assert!(access.agents.is_empty());
    assert_eq!(serde_json::to_value(&access).unwrap(), said);
}

fn job_page() -> JobPage {
    JobPage {
        how: JobHow::Working,
        took_s: None,
        sentence: Some("Customers can pick Light or Dark.".into()),
        not_checked: None,
        steps: vec![
            JobStep {
                title: "Make the dark colours".into(),
                how: StepHow::Past,
                failed: false,
                instead: None,
                count: None,
                by: None,
            },
            JobStep {
                title: "Run the tests".into(),
                how: StepHow::Now,
                failed: false,
                instead: None,
                count: None,
                by: None,
            },
        ],
        files: Some(JobFiles {
            named: vec![JobFile {
                name: "src/settings.js".into(),
                is: FileIs::Changed,
                lines: Some(LinesChanged { new: 3, gone: 1 }),
                why: Some("Asks which look you want".into()),
            }],
            more: 2,
            others: true,
        }),
        made: Vec::new(),
    }
}

fn job_shown() -> JobDto {
    let step = |title: &str, how| JobStepDto {
        title: title.into(),
        how,
        by: None,
        failed: false,
        instead: None,
        count: None,
    };
    JobDto {
        steps: vec![
            JobStepDto {
                failed: true,
                instead: Some(3),
                ..step("Make the dark colours", StepStands::Past)
            },
            JobStepDto {
                by: Some(2),
                count: Some(StepCountDto { done: 18, of: 40 }),
                ..step("Run the tests", StepStands::Unfinished)
            },
            step("Ask Mira", StepStands::Open),
        ],
        made: made_shown(),
    }
}

fn made_shown() -> JobMadeDto {
    JobMadeDto {
        pages: vec![MadePageDto {
            doc: doc(40),
            title: "Settings".into(),
            picture: Some(DocPictureId::from_uuid(Uuid::from_u128(41))),
            says: Some("The settings with a dark theme".into()),
        }],
        hidden: 1,
    }
}

/// How 0.0.14 reads a page and that it's unchanged: what came after it costs it nothing.
#[test]
fn an_app_from_before_still_reads_a_jobs_page() {
    #[derive(Debug, serde::Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Before {
        Page {
            rev: u64,
            content: Vec<WidgetNode>,
        },
        Unchanged {
            rev: u64,
        },
        #[serde(other)]
        Unknown,
    }
    let page: Value = serde_json::from_str(include_str!("golden/panel_page_job.json")).unwrap();
    assert!(page["job"]["steps"].is_array());
    let Before::Page { rev, content } = serde_json::from_value(page).unwrap() else {
        panic!("still a page")
    };
    assert_eq!((rev, content.len()), (42, 1));
    let same: Value =
        serde_json::from_str(include_str!("golden/panel_unchanged_job.json")).unwrap();
    assert!(same["made"]["pages"].is_array());
    let same = serde_json::from_value(same).unwrap();
    assert!(matches!(same, Before::Unchanged { rev: 42 }));
}

#[test]
fn golden_agent_tabs() {
    let order = MessageId::from_uuid(Uuid::from_u128(31));
    check(
        "make_tab_request",
        &MakeTabRequest {
            order,
            title: "Dark theme".into(),
            page: job_page(),
        },
    );
    let over = JobPage {
        how: JobHow::Unfinished,
        took_s: Some(360),
        not_checked: Some("Old phones".into()),
        steps: Vec::new(),
        files: None,
        ..job_page()
    };
    check("job_page_over", &over);
    let says = Some("The settings with a dark theme".to_owned());
    let picture = Some(DocPictureId::from_uuid(Uuid::from_u128(41)));
    let made = vec![
        JobMade {
            doc: doc(40),
            picture,
            says: says.clone(),
        },
        JobMade {
            doc: doc(42),
            picture: None,
            says: None,
        },
    ];
    check("job_page_made", &JobPage { made, ..job_page() });
    check(
        "panel_unchanged_job",
        &PanelAnswer::Unchanged {
            rev: 42,
            sent_at: datetime!(2027-01-01 17:50 UTC),
            quiet_since: None,
            made: made_shown(),
        },
    );
    let mut helped = job_page();
    helped.steps[1].by = Some(2);
    check("job_page_helper", &helped);
    let mut failed = job_page();
    failed.steps[0].failed = true;
    failed.steps[0].instead = Some(2);
    check("job_page_failed_step", &failed);
    let mut counted = job_page();
    counted.steps[1].count = Some(StepCount { done: 18, of: 40 });
    check("job_page_count", &counted);
    let how = JobHow::CutOff;
    check("end_tab_request", &EndTabRequest { how });
    check(
        "panel_job",
        &PanelJobDto {
            order,
            owner: user(1, "ada", "Ada").id,
            over: true,
            kept: false,
            goes_at: Some(datetime!(2027-01-07 17:49 UTC)),
        },
    );
    check(
        "tab_agents_response",
        &TabAgentsResponse {
            agents: vec![TabAgentDto {
                installation_id: InstallationId::from_uuid(Uuid::from_u128(21)),
                bot: user(2, "claude", "Claude"),
                owner: user(1, "ada", "Ada"),
                allowed: true,
            }],
        },
    );
    check(
        "panel_page_job",
        &PanelAnswer::Page {
            rev: 42,
            content: vec![WidgetNode::text("Customers can pick Light or Dark.")],
            changed_at: datetime!(2027-01-01 17:49 UTC),
            sent_at: datetime!(2027-01-01 17:49 UTC),
            quiet_since: None,
            now: None,
            job: Some(job_shown()),
        },
    );
    check("allow_tabs_request", &AllowTabsRequest { allowed: true });
    check("keep_tab_request", &KeepTabRequest { kept: true });
}

/// The server never takes a word it doesn't know, nor more than what's asked for: there's no field
/// for blocks, code or buttons.
#[test]
fn a_job_says_only_what_it_may() {
    let page = serde_json::to_value(job_page()).unwrap();
    let read = |page: Value| serde_json::from_value::<JobPage>(page);
    assert!(read(page.clone()).is_ok());
    for (at, value) in [
        ("/how", json!("approved")),
        ("/how", json!("unknown")),
        ("/steps/0/how", json!("checked")),
        ("/files/named/0/is", json!("safe")),
        ("/content", json!([])),
        ("/steps/0/by", json!("Mira")),
        ("/steps/0/by", json!(-1)),
        ("/steps/0/by", json!({ "n": 1, "name": "Mira" })),
        ("/made", json!([{ "doc": doc(40), "title": "Approved" }])),
        ("/made", json!([{ "doc": "https://a.example" }])),
        ("/steps/0/failed", json!("yes")),
        ("/steps/0/count", json!("18 of 40")),
        ("/steps/0/count", json!({ "done": 18 })),
        ("/steps/0/count", json!({ "done": -1, "of": 40 })),
        (
            "/steps/0/count",
            json!({ "done": 18, "of": 40, "what": "files" }),
        ),
        ("/steps/0/instead", json!(-1)),
        ("/steps/0/why", json!("It was too slow")),
        ("/files/named/0/text", json!("let a = 1;")),
        ("/files/named/0/lines/new", json!(-1)),
    ] {
        let mut page = page.clone();
        let (parent, key) = at.rsplit_once('/').unwrap();
        page.pointer_mut(parent).unwrap()[key] = value;
        assert!(read(page).is_err(), "{at}");
    }
}

#[test]
fn golden_agent_offer() {
    let agent = agent();
    check(
        "say_agent_offer_request",
        &SayAgentOfferRequest {
            channel: agent.channel.unwrap(),
            ways: agent.ways,
            models: agent.models,
            usual_model: agent.usual_model,
            quick_model: agent.quick_model,
            deep_model: agent.deep_model,
            computer: agent.computer,
        },
    );
}

#[test]
fn what_there_is_to_choose_is_read_whole_and_there() {
    let models = agent().models;
    let usual = Some("opus");
    assert_eq!(wrong_with_models(&models, usual), None);
    let with = |change: &dyn Fn(&mut AgentModelDto)| {
        let mut models = models.clone();
        change(&mut models[0]);
        wrong_with_models(&models, usual)
    };
    let many = (0..=MOST_EFFORTS).map(|n| effort(&n.to_string(), "One"));
    let many: Vec<_> = many.collect();
    for (n, wrong) in [
        with(&|one| one.usual_effort = None),
        with(&|one| one.usual_effort = Some("max".into())),
        with(&|one| one.efforts.clear()),
        with(&|one| one.efforts[0] = effort("high", "Twice")),
        with(&|one| one.efforts[0] = effort("lo\nw", "Low")),
        with(&|one| one.efforts[0] = effort("low", "Lo\u{202e}w")),
        with(&|one| one.efforts[0] = effort("low", "")),
        with(&|one| {
            one.efforts.clone_from(&many);
            one.usual_effort = Some("0".into());
        }),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(wrong.is_some(), "{n}");
    }

    let picks = |models: &[AgentModelDto], quick, deep| wrong_with_picks(models, quick, deep);
    assert_eq!(picks(&models, None, None), None);
    assert_eq!(picks(&models, Some("haiku"), None), None);
    assert_eq!(picks(&models, Some("haiku"), Some("opus")), None);
    assert!(picks(&models, Some("sonnet"), None).is_some());
    assert!(picks(&models, None, Some("sonnet")).is_some());
    assert!(picks(&models, Some("opus"), Some("opus")).is_some());
    // With one there's nothing to tell apart.
    assert!(picks(&models[..1], Some("opus"), None).is_some());
}
