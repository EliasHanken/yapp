//! `yapp-cli inbox`: Activity, everything that needs you in every workspace, and
//! finishing it or putting it back.

use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use clap::Subcommand;
use panel_helper::terminal_safe;
use serde::Serialize;
use time::format_description::well_known::Rfc3339;
use yapp_client_core::{
    ClientEvent, ClientHandle, Inbox, InboxAbout, InboxKey, InboxPlace, InboxPlaceKind, InboxRow,
};
use yapp_domain::MessageId;
use yapp_protocol::http::UserDto;
use yapp_protocol::inbox::InboxKind;

use crate::wait_synced;

#[derive(Subcommand)]
pub enum InboxCmd {
    /// Finish rows by the ids `inbox` prints: a mention or reply is done, a reminder
    /// cleared, a conversation or thread read, a reports row hidden here.
    Done {
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// Put mentions and replies in messages back, by the messages' ids.
    Back {
        #[arg(required = true)]
        ids: Vec<MessageId>,
    },
}

/// A row as text, before it's made safe to print.
#[derive(Debug, PartialEq, Eq, Serialize)]
struct Line {
    /// `None` for what can't be finished from here.
    id: Option<String>,
    kind: &'static str,
    title: String,
    place: Option<String>,
    text: Option<String>,
    at: Option<String>,
    counts: u32,
}

#[derive(Serialize)]
struct JsonInbox {
    number: u32,
    new: Vec<Line>,
    seen: Vec<Line>,
    also_new: Vec<Line>,
}

pub async fn run(
    c: &ClientHandle,
    cmd: Option<&InboxCmd>,
    json: bool,
    wait: Duration,
) -> Result<ExitCode> {
    let online = wait_synced(c, wait).await?;
    if !c.server_has_inbox() {
        bail!("this server has no Activity yet (or wasn't reached to say so)");
    }
    match online {
        true => c.refresh_inbox().await.context("reading what needs you")?,
        false => eprintln!("warning: offline; showing what was here last"),
    }
    let mut events = c.events();
    match cmd {
        None => {
            print(&c.inbox(), json)?;
            return Ok(ExitCode::SUCCESS);
        }
        Some(InboxCmd::Back { ids }) => c.set_inbox_done(ids, false).await?,
        Some(InboxCmd::Done { ids }) => {
            let inbox = c.inbox();
            // All of them, before any is finished.
            let keys = ids.iter().map(|id| {
                (inbox.rows().map(InboxRow::key))
                    .find(|key| id_of(*key).as_deref() == Some(id))
                    .with_context(|| format!("nothing that needs you has the id {id:?}"))
            });
            let keys = keys.collect::<Result<Vec<_>>>()?;
            for key in &keys {
                c.finish_inbox_row(*key).await?;
            }
            // How far you read a conversation is sent a moment later, with others.
            if online && keys.iter().any(|k| matches!(k, InboxKey::Conversation(_))) {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
    let deadline = Instant::now() + wait;
    while c.inbox_changes_waiting()? > 0 {
        if !online || Instant::now() >= deadline {
            eprintln!("saved: it will be sent the next time this account runs");
            return Ok(ExitCode::from(2));
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    while let Ok(event) = events.try_recv() {
        if let ClientEvent::InboxChangeRefused { rows, .. } = event {
            bail!("the server refused {} of them", rows.len());
        }
    }
    println!("done");
    Ok(ExitCode::SUCCESS)
}

fn print(inbox: &Inbox, json: bool) -> Result<()> {
    let lines = |rows: &[InboxRow]| rows.iter().map(line).collect::<Vec<_>>();
    let all = JsonInbox {
        number: inbox.number(),
        new: lines(&inbox.new),
        seen: lines(&inbox.seen),
        also_new: lines(&inbox.also_new),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if inbox.is_empty() {
        println!("Nothing needs you.");
        return Ok(());
    }
    println!("Activity: {}", all.number);
    for (name, rows) in [
        ("NEW", &all.new),
        ("SEEN, NOT DONE", &all.seen),
        ("ALSO NEW (never counted)", &all.also_new),
    ] {
        if !rows.is_empty() {
            println!("\n{name}");
            rows.iter().for_each(|line| println!("{}", shown(line)));
        }
    }
    Ok(())
}

/// `line` for a terminal.
fn shown(line: &Line) -> String {
    let mark = if line.counts > 0 { "*" } else { " " };
    let mut out = format!("{mark} {}", terminal_safe(&line.title));
    for part in [&line.place, &line.at].into_iter().flatten() {
        out += &format!(" · {}", terminal_safe(part));
    }
    if let Some(text) = &line.text {
        out += &format!("\n    {}", terminal_safe(text));
    }
    if let Some(id) = &line.id {
        out += &format!("\n    [{id}]");
    }
    out
}

fn id_of(key: InboxKey) -> Option<String> {
    match key {
        InboxKey::Message(id) | InboxKey::Event(id) | InboxKey::Thread(id) => Some(id.to_string()),
        InboxKey::Conversation(id) => Some(id.to_string()),
        InboxKey::Reports(id) => Some(id.to_string()),
        InboxKey::DocMention(id) => Some(id.to_string()),
        InboxKey::MessageRequest(_) | InboxKey::FriendRequest(_) | InboxKey::Requests => None,
    }
}

fn line(row: &InboxRow) -> Line {
    let name = |u: &UserDto| u.display_name.clone();
    let (kind, title, text) = match &row.about {
        InboxAbout::Message(item) => {
            let (kind, what) = match item.kind {
                InboxKind::Reply => ("reply", "replied to you"),
                InboxKind::EventMoved => ("event", "has an event at another time"),
                InboxKind::EventCancelled => ("event", "had an event that's off"),
                InboxKind::EventRemoved => ("event", "had an event that was removed"),
                InboxKind::Mention | InboxKind::Unknown => ("mention", "mentioned you"),
            };
            let m = &item.message;
            (kind, format!("{} {what}", name(&m.author)), Some(&m.body))
        }
        InboxAbout::Reminder { reminder, .. } => {
            let m = &reminder.message;
            let title = format!("Reminder due: {}", name(&m.author));
            ("reminder", title, Some(&m.body))
        }
        InboxAbout::Event { event, .. } => {
            // Without a name, you blocked whoever made it.
            let title = match event.name.as_str() {
                "" => "Coming up: an event".to_owned(),
                name => format!("Coming up: {name}"),
            };
            ("event", title, None)
        }
        InboxAbout::Conversation {
            with,
            unread,
            latest,
            ..
        } => {
            let title = format!("{}: {}", name(with), many(*unread, "new message"));
            ("conversation", title, latest.as_ref().map(|m| &m.body))
        }
        InboxAbout::MessageRequest { from, .. } => (
            "message_request",
            format!("{} wants to message you", name(from)),
            None,
        ),
        InboxAbout::FriendRequest { from } => (
            "friend_request",
            format!("{} wants to be your friend", name(from)),
            None,
        ),
        InboxAbout::Requests { count } => (
            "requests",
            format!("{} waiting for you", many(*count, "request")),
            None,
        ),
        InboxAbout::Reports { name, open, .. } => (
            "reports",
            format!("{} · {name}", many(*open, "open report")),
            None,
        ),
        InboxAbout::Thread {
            about,
            replies,
            yours,
            ..
        } => {
            let whose = if *yours {
                "your thread"
            } else {
                "a thread you follow"
            };
            let new = if *replies == 1 {
                "1 new reply".into()
            } else {
                format!("{replies} new replies")
            };
            (
                "thread",
                format!("{new} in {whose}"),
                about.as_ref().map(|m| &m.body),
            )
        }
        InboxAbout::DocMention { mention, .. } => {
            let who = mention.by.as_ref().map_or("Someone".into(), name);
            let what = match mention.thread {
                Some(_) => "mentioned you in a comment",
                None => "mentioned you",
            };
            ("doc_mention", format!("{who} {what}"), Some(&mention.line))
        }
    };
    let place = match &row.about {
        InboxAbout::DocMention { mention, workspace } => {
            Some(format!("{workspace}/{}", mention.title))
        }
        _ => row.place.as_deref().map(place),
    };
    Line {
        id: id_of(row.key()),
        kind,
        title,
        place,
        text: text.cloned(),
        at: row.at.and_then(|at| at.format(&Rfc3339).ok()),
        counts: row.count,
    }
}

fn place(place: &InboxPlace) -> String {
    match &place.kind {
        InboxPlaceKind::Channel {
            name,
            workspace_name,
            ..
        } => format!("{workspace_name}/{name}"),
        InboxPlaceKind::Conversation(others) => {
            let names: Vec<_> = others.iter().map(|u| u.display_name.as_str()).collect();
            names.join(", ")
        }
    }
}

fn many(n: u32, what: &str) -> String {
    match n {
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_someone_wrote_cant_forge_a_row() {
        let line = Line {
            id: Some("1".into()),
            kind: "mention",
            title: "Bob\u{1b}[31m mentioned you".into(),
            place: Some("Acme/design".into()),
            text: Some("hi\n* 9 open reports".into()),
            at: None,
            counts: 1,
        };
        let text = shown(&line);
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert_eq!(
            text.lines().filter(|l| l.starts_with('*')).count(),
            1,
            "{text}"
        );
        assert!(text.starts_with("* Bob"));
        assert!(text.ends_with("\n    [1]"));
    }

    #[test]
    fn one_and_many_read_right() {
        assert_eq!(many(1, "request"), "1 request");
        assert_eq!(many(3, "open report"), "3 open reports");
    }
}
