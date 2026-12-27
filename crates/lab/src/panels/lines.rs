//! Panels with lines (`yapp_protocol::lines`): a change with its files and what broke, and a
//! log that's longer than what's shown of it.

use anyhow::{Context as _, Result};
use yapp_domain::ChannelKind;
use yapp_protocol::lines::{Ink, Line, LineMark, Run, Sheet};
use yapp_protocol::widgets::WidgetNode;

use super::{Fill, Panel, text};

/// The channel with both.
pub const LINES: &str = "panels-with-lines";

const ROOM: [Panel; 2] = [("change", "Changes"), ("log", "Game log")];

/// As its bot would send it.
const CHANGE: &str = include_str!("code_room.json");

impl Fill {
    pub(super) async fn with_lines(&self) -> Result<()> {
        let channel = self.channel(LINES, ChannelKind::Public).await?;
        let app = self.app("code-room", "Code room", &ROOM).await?;
        let change = serde_json::from_str(CHANGE).context("code_room.json")?;
        self.add(channel, &app, "change", Some(change)).await?;
        self.add(channel, &app, "log", Some(log())).await
    }
}

/// What a game server says in ten minutes, with the line that matters on it.
fn log() -> Vec<WidgetNode> {
    const LINES: u32 = 120;
    /// Which of them went wrong, a while before the end.
    const BAD: u32 = 96;
    let lines = (0..LINES).map(|i| {
        let time = Run::inked(
            format!("20:{:02}:{:02} ", 34 + i / 12, i % 12 * 5),
            Ink::Soft,
        );
        let (level, ink, words) = match i {
            BAD => ("ERROR", Ink::Red, "Out of memory: 4.0 of 4.0 GB".to_owned()),
            _ if i > BAD => (
                "WARN ",
                Ink::Yellow,
                format!("Can't keep up, {} ticks behind", (i - BAD) * 20),
            ),
            _ if i % 9 == 4 => ("INFO ", Ink::Teal, "Saved the world in 212 ms".to_owned()),
            _ if i % 7 == 2 => (
                "INFO ",
                Ink::Teal,
                format!("Mira found {} diamonds", i % 5 + 1),
            ),
            _ => (
                "INFO ",
                Ink::Teal,
                format!("Tick {} took {} ms", 18_000 + i * 20, 9 + i * 7 % 23),
            ),
        };
        Line {
            text: vec![
                time,
                Run::inked(level, ink),
                Run::plain(format!(" {words}")),
            ],
            mark: (i == BAD).then_some(LineMark::Bad),
            ..Line::default()
        }
    });
    let sheet = Sheet {
        id: "log".into(),
        title: "Game log".into(),
        lines: lines.collect(),
        ..Sheet::default()
    };
    vec![
        text("The last ten minutes, until it went down."),
        WidgetNode::Lines {
            sheets: vec![sheet, chat()],
        },
    ]
}

/// What players wrote: lines longer than the box, some in letters that other fonts draw.
fn chat() -> Sheet {
    let plain = [
        "Mira: found it",
        "Silas: the bridge by the old mill is out again, so go round by the north gate until it is mended",
        "春: 東の門はまだ閉まっています。北の門から入って、古い水車小屋のそばの橋を渡ってください。終わり",
        "Кофи: мост у старой мельницы снова сломан, идите через северные ворота, пока его не починят",
        "Ines: 🎉🎉🎉 we did it 🎉🎉🎉 all ten of us, and nobody fell into the lava this time 🌋🧑‍🤝‍🧑 the end",
        "Bram: gg",
    ];
    let mut lines: Vec<Line> = plain.into_iter().map(Line::plain).collect();
    for (line, mark) in lines.iter_mut().skip(1).zip(MARKS) {
        line.mark = mark;
    }
    Sheet {
        id: "chat".into(),
        title: "Chat".into(),
        lines,
        ..Sheet::default()
    }
}

/// Of the longer lines in [`chat`].
const MARKS: [Option<LineMark>; 4] = [
    None,
    Some(LineMark::Added),
    Some(LineMark::Removed),
    Some(LineMark::Here),
];
