//! Panels on the wire, against a scripted server; and presses on them.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use yapp_bot::types::{ChannelId, DeliveryId, EventEnvelope, InteractionId, RowIcon, UserId};
use yapp_bot::{Bot, BotToken, Chart, Client, Dispatched, Error, PanelPage, Row, Sheet};

/// A server that answers one request with `status` and `body`; the request comes back.
async fn once(status: &str, body: Value) -> (Client, tokio::task::JoinHandle<String>) {
    let (client, seen) = one_by_one(vec![(status, body)]).await;
    (
        client,
        tokio::spawn(async move { seen.await.unwrap().remove(0) }),
    )
}

/// A server that answers one request after another with these; the requests come back.
async fn one_by_one(answers: Vec<(&str, Value)>) -> (Client, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let answers = answers.into_iter().map(|(status, body)| {
        let body = body.to_string();
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    });
    let answers: Vec<String> = answers.collect();
    let seen = tokio::spawn(async move {
        let mut seen = Vec::new();
        for answer in answers {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut buf = vec![0; 16384];
            let mut n = 0;
            while let Ok(Ok(read)) = tokio::time::timeout(
                std::time::Duration::from_millis(200),
                tcp.read(&mut buf[n..]),
            )
            .await
            {
                if read == 0 {
                    break;
                }
                n += read;
            }
            tcp.write_all(answer.as_bytes()).await.unwrap();
            seen.push(String::from_utf8_lossy(&buf[..n]).into_owned());
        }
        seen
    });
    let client = Client::new(&server, BotToken::new("yapp_b_panels-test").unwrap()).unwrap();
    (client, seen)
}

#[tokio::test]
async fn a_page_goes_out_as_blocks() {
    let (client, seen) = once("200 OK", json!({ "rev": 7, "changed": true })).await;
    let (channel, ada) = (ChannelId::new(), UserId::new());
    let page = PanelPage::new()
        .heading("This month")
        .row(Row::new("a").lead("1").person(ada).value("14"))
        .primary("again", "Play again");
    assert_eq!(
        client.set_panel(channel, "scores", page).await.unwrap().rev,
        7
    );
    let request = seen.await.unwrap();
    let path = format!("PUT /v1/bot/channels/{channel}/panels/scores ");
    assert!(request.starts_with(&path), "{request}");
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(body).unwrap(),
        json!({ "content": [
            { "type": "heading", "text": "This month" },
            { "type": "rows", "rows": [
                { "id": "a", "lead": "1", "person": ada, "value": "14" }] },
            { "type": "button", "custom_id": "again", "label": "Play again",
              "style": "primary" },
        ] })
    );
}

/// What the server says of the bot, with these `features`.
fn me(features: Value) -> Value {
    let mut me: Value = serde_json::from_str(include_str!(
        "../../protocol/tests/golden/app_bot_self.json"
    ))
    .unwrap();
    me["features"] = features;
    me
}

/// The kinds of the blocks on the page a request sets.
fn kinds(request: &str) -> Vec<String> {
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    let blocks = body["content"].as_array().unwrap().iter();
    blocks
        .map(|b| b["type"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_server_from_before_charts_gets_the_rest_of_the_page() {
    let set = json!({ "rev": 7, "changed": true });
    let page = || {
        let from = time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(11_000);
        let every = std::time::Duration::from_secs(60);
        let chart = Chart::line("Memory", from, every).series("All", [1, 2]);
        PanelPage::new().heading("Server").chart(chart).text("Up")
    };
    let (client, seen) = one_by_one(vec![
        ("200 OK", me(json!(["panels.v1", "lines.v1"]))),
        ("200 OK", set.clone()),
        // Updated meanwhile.
        ("200 OK", me(json!(["panels.v1", "lines.v1", "chart.v1"]))),
        ("200 OK", set.clone()),
        ("200 OK", set),
    ])
    .await;
    for _ in 0..3 {
        let set = client.set_panel(ChannelId::new(), "server", page()).await;
        set.unwrap();
    }
    let seen = seen.await.unwrap();
    assert_eq!(kinds(&seen[1]), ["heading", "text"]);
    assert_eq!(kinds(&seen[3]), ["heading", "chart", "text"]);
    assert_eq!(kinds(&seen[4]), ["heading", "chart", "text"]);
}

/// Of what only looks different, the words stay.
#[tokio::test]
async fn a_server_from_before_small_text_gets_the_same_words() {
    let set = json!({ "rev": 7, "changed": true });
    let row = |id, icon| Row::new(id).title("Shop").icon(icon);
    let page = || {
        let rows = [row("a", RowIcon::Box), row("b", RowIcon::Star)];
        PanelPage::new().rows(rows).small("A pretend shop")
    };
    let old = json!(["panels.v1", "lines.v1", "chart.v1"]);
    let new = json!(["panels.v1", "lines.v1", "chart.v1", "panels.v2"]);
    let (client, seen) = one_by_one(vec![
        ("200 OK", me(old)),
        ("200 OK", set.clone()),
        ("200 OK", me(new)),
        ("200 OK", set),
    ])
    .await;
    for _ in 0..2 {
        let set = client.set_panel(ChannelId::new(), "stock", page()).await;
        set.unwrap();
    }
    let seen = seen.await.unwrap();
    let looks = |request: &str| {
        let (_, body) = request.split_once("\r\n\r\n").unwrap();
        let body: Value = serde_json::from_str(body).unwrap();
        let (rows, text) = (&body["content"][0]["rows"], &body["content"][1]);
        assert_eq!(text["text"], "A pretend shop");
        json!([rows[0]["icon"], rows[1]["icon"], text["small"]])
    };
    assert_eq!(looks(&seen[1]), json!([null, "star", null]));
    assert_eq!(looks(&seen[3]), json!(["box", "star", true]));
}

#[tokio::test]
async fn a_server_from_before_lines_gets_the_rest_of_the_page() {
    let set = json!({ "rev": 7, "changed": true });
    let page = || {
        let log = Sheet::new("log", "Game log").lines(["ready"]);
        PanelPage::new().heading("Server").lines([log])
    };
    let (client, seen) = one_by_one(vec![
        ("200 OK", me(json!(["panels.v1"]))),
        ("200 OK", set.clone()),
        // Updated meanwhile, and asked no more once it takes them.
        ("200 OK", me(json!(["panels.v1", "lines.v1"]))),
        ("200 OK", set.clone()),
        ("200 OK", set),
    ])
    .await;
    for _ in 0..3 {
        let set = client.set_panel(ChannelId::new(), "server", page()).await;
        set.unwrap();
    }
    let seen = seen.await.unwrap();
    assert_eq!(kinds(&seen[1]), ["heading"]);
    assert_eq!(kinds(&seen[3]), ["heading", "lines"]);
    assert_eq!(kinds(&seen[4]), ["heading", "lines"]);
}

#[tokio::test]
async fn a_server_from_before_live_lines_gets_the_page_without_those_sheets() {
    let set = json!({ "rev": 7, "changed": true });
    let page = |sheets: &[Sheet]| PanelPage::new().heading("Server").lines(sheets.to_vec());
    let (live, kept) = (
        Sheet::live("log", "Game log"),
        Sheet::new("config", "Config").lines(["seats = 8"]),
    );
    let sheets = |request: &str| -> Vec<Value> {
        let (_, body) = request.split_once("\r\n\r\n").unwrap();
        let body: Value = serde_json::from_str(body).unwrap();
        let blocks = body["content"].as_array().unwrap().iter();
        let lines = blocks.filter(|b| b["type"] == "lines");
        lines
            .flat_map(|b| b["sheets"].as_array().unwrap().clone())
            .map(|sheet| sheet["id"].clone())
            .collect()
    };
    let (client, seen) = one_by_one(vec![
        ("200 OK", me(json!(["panels.v1", "lines.v1"]))),
        ("200 OK", set.clone()),
        ("200 OK", me(json!(["panels.v1", "lines.v1"]))),
        ("200 OK", set.clone()),
        // Updated meanwhile.
        (
            "200 OK",
            me(json!(["panels.v1", "lines.v1", "lines.live.v1"])),
        ),
        ("200 OK", set.clone()),
        ("200 OK", set),
    ])
    .await;
    let both = [live.clone(), kept];
    for sheets in [&both[..], &[live], &both, &both] {
        let set = client.set_panel(ChannelId::new(), "server", page(sheets));
        set.await.unwrap();
    }
    let seen = seen.await.unwrap();
    assert_eq!(sheets(&seen[1]), ["config"], "the sheet that's kept stays");
    assert_eq!(sheets(&seen[3]), [] as [&str; 0], "no block without sheets");
    assert_eq!(sheets(&seen[5]), ["log", "config"]);
    assert_eq!(sheets(&seen[6]), ["log", "config"]);
    assert!(seen[5].contains(r#"{"id":"log","title":"Game log","live":true}"#));
}

#[test]
fn a_live_sheet_has_no_lines_on_the_page() {
    let log = Sheet::live("log", "Game log");
    assert_eq!(PanelPage::new().lines([log.clone()]).problems(), []);
    let problems = PanelPage::new().lines([log.line("ready")]).problems();
    let [problem] = &problems[..] else {
        panic!("{problems:?}")
    };
    assert_eq!(problem.at, "content[0].sheets[0].lines");
    assert_eq!(
        problem.what,
        "Lines that come live don't stand on the page."
    );
}

#[tokio::test]
async fn whats_wrong_with_a_page_reads_as_what_to_do() {
    // Found here: nothing listens there.
    let token = BotToken::new("yapp_b_panels-test").unwrap();
    let client = Client::new("http://127.0.0.1:9", token).unwrap();
    let page = PanelPage::new().text("").row(Row::new("a"));
    let e = client.set_panel(ChannelId::new(), "scores", page).await;
    assert_eq!(
        e.unwrap_err().to_string(),
        "this page can't be shown (content[0] is its first block):\n  \
         content[0].text: This is empty. Write 1 to 1000 characters.\n  \
         content[1].rows[0]: This row says nothing about what it is. Give it a `title` or a \
         `person`."
    );

    // Found by a server with stricter rules.
    let problem = json!({ "at": "content[0]", "what": "Too loud.", "fix": "Whisper." });
    let error = json!({ "code": "invalid_page", "message": "no", "problems": [problem] });
    let (client, _) = once("400 Bad Request", json!({ "error": error })).await;
    let page = PanelPage::new().text("HELLO");
    let e = client.set_panel(ChannelId::new(), "scores", page).await;
    let Err(Error::Page(problems)) = e else {
        panic!("{e:?}")
    };
    assert_eq!(problems[0].fix, "Whisper.");
}

/// A press on a row of a panel.
fn press(custom_id: &str) -> EventEnvelope {
    let expires = time::OffsetDateTime::now_utc() + time::Duration::seconds(3);
    let expires = expires.format(&time::format_description::well_known::Rfc3339);
    let user = json!({ "id": UserId::new(), "username": "bo", "display_name": "Bo", "bot": false });
    let data = json!({ "interaction_id": InteractionId::new(), "channel_id": ChannelId::new(),
        "user": user, "expires_at": expires.unwrap(), "kind": "widget_button",
        "widget_id": "scores", "custom_id": custom_id, "row": "lift-2" });
    serde_json::from_value(json!({
        "version": yapp_bot::types::EVENT_VERSION,
        "delivery_id": DeliveryId::new(),
        "app_id": yapp_bot::types::AppId::new(),
        "installation_id": yapp_bot::types::InstallationId::new(),
        "workspace_id": yapp_bot::types::WorkspaceId::new(),
        "occurred_at": "2026-12-24T18:00:00Z",
        "type": "interaction",
        "data": data,
    }))
    .unwrap()
}

#[tokio::test]
async fn a_press_says_its_row_and_may_take_someone_to_the_answer() {
    // As while someone only tries the panel: the server gives no message back.
    let (client, seen) = once("200 OK", json!({})).await;
    let bot = Bot::new(client).button("play", |i| async move {
        assert_eq!((i.row(), i.custom_data()), (Some("lift-2"), "quiz"));
        i.reply_and_show("A quiz!").await?;
        panic!("nothing was posted")
    });
    let done = bot.dispatch(press("play:quiz")).await;
    assert_eq!(done.unwrap(), Dispatched::Handled, "and isn't tried again");
    let request = seen.await.unwrap();
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        (&body["body"], &body["take_there"]),
        (&json!("A quiz!"), &json!(true))
    );
}

/// They lost the right to start things after they pressed: the server says so only now.
#[tokio::test]
async fn who_may_not_start_things_is_told_privately_and_nothing_else_happens() {
    let refused = json!({ "error": { "code": "private_only", "message": "no" } });
    let answers = vec![("403 Forbidden", refused), ("200 OK", json!({}))];
    let (client, seen) = one_by_one(answers).await;
    let bot = Bot::new(client).button("play", |i| async move {
        assert!(!i.private_only());
        i.reply_and_show("A quiz!").await?;
        panic!("nothing was posted")
    });
    let done = bot.dispatch(press("play:quiz")).await;
    assert_eq!(done.unwrap(), Dispatched::Handled, "and isn't tried again");
    let requests = seen.await.unwrap();
    let (_, body) = requests[1].split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(
        (&body["body"], &body["ephemeral"]),
        (&json!(yapp_bot::interaction::PRIVATE_ONLY), &json!(true))
    );
}
