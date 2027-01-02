//! The bot behind Game night's panels, with one answer of each kind: words only for the one
//! who pressed, at once or after a while, a message in the chat it takes them to, and a page
//! that changes. It fills those that people add while it runs. What it knows is gone when
//! it stops.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use yapp_bot::api::Client;
use yapp_bot::secret::BotToken;
use yapp_bot::{Bot, Interaction};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::apps::{BotTokenResponse, ListInstallationsResponse};
use yapp_protocol::interactions::{BotAnswerRequest, InteractionAction};
use yapp_protocol::panels::BotPanelsResponse;
use yapp_protocol::widgets::WidgetNode;

use super::{GAME_ID, Ladder, Thursday, live, people, scores, set_page, sign_in};
use crate::api::{Api, Session};
use crate::seed::proof;
use yapp_protocol::keys::ProofRequest;

/// Answer presses in the workspace called `place`, whose owner is `owner`, until stopped.
pub async fn run(server: &str, owner: &str, place: &str) -> Result<()> {
    let (bot, pages) = bot(server, owner, place).await?;
    tokio::select! {
        ran = bot.run() => ran?,
        () = pages.keep_filled() => {}
    }
    Ok(())
}

/// It gets a new token from its owner, so nobody keeps one.
async fn bot(server: &str, owner: &str, place: &str) -> Result<(Bot, Pages)> {
    let api = Api::new(server)?;
    let shown = ProofRequest {
        proof: Some(proof(owner)),
    };
    let (owner, place) = sign_in(&api, owner, place).await?;
    let path = ["v1", "workspaces", &place.id.to_string(), "apps"];
    let apps: ListInstallationsResponse = owner.get(&path).await?;
    let mut apps = apps.installations.into_iter();
    let game = apps.find(|app| app.manifest["id"] == format!("com.example.{GAME_ID}"));
    let game = game.context("the panels aren't seeded")?;
    let path = ["v1", "installations", &game.id.to_string(), "token"];
    let made: BotTokenResponse = owner.post(&path, &shown).await?;

    let client = Client::new(server, BotToken::new(made.token.clone())?)?;
    let session = api.as_bot(game.bot.id, made.token);
    let people = people(&owner, &place).await?;
    let thursday = Thursday::new(&people, OffsetDateTime::now_utc());
    let thursday = Shown {
        bot: session.clone(),
        panel: "thursday",
        page: Thursday::page,
        what: Arc::new(Mutex::new(thursday)),
    };
    let ladder = Shown {
        bot: session,
        panel: "ladder",
        page: Ladder::page,
        what: Arc::new(Mutex::new(Ladder::new(&people))),
    };
    let of_thursday = |change: fn(&mut Thursday, UserId, &str)| {
        let shown = thursday.clone();
        move |press: Interaction| changed(shown.clone(), press, change)
    };
    let of_ladder = |change: fn(&mut Ladder, UserId, &str)| {
        let shown = ladder.clone();
        move |press: Interaction| changed(shown.clone(), press, change)
    };
    let playing = ladder.clone();
    let pages = Pages {
        thursday: thursday.clone(),
        ladder: ladder.clone(),
        people,
    };
    let bot = Bot::new(client)
        .button("rules", |press| {
            press.reply_private("First to 11, and two ahead. Whoever loses makes the tea.")
        })
        .button("referee", ask_the_referee)
        .command("referee", ask_the_referee)
        .button("again", play_again)
        .button("in", of_thursday(|thursday, who, _| thursday.comes(who)))
        .button("bring", of_thursday(Thursday::brings))
        .button("mix", of_ladder(|ladder, _, _| ladder.mix()))
        .button("up", of_ladder(|ladder, _, row| ladder.up(row)))
        .button("play", move |press| play(playing.clone(), press))
        .live_lines(&live::log());
    Ok((bot, pages))
}

/// What Game night shows, wherever it's added.
struct Pages {
    thursday: Shown<Thursday>,
    ladder: Shown<Ladder>,
    people: Vec<UserId>,
}

impl Pages {
    /// Look every other second where its panels are, and fill each that wasn't there before.
    async fn keep_filled(&self) {
        let mut filled = HashSet::new();
        loop {
            match self.fill(&filled).await {
                Ok(now) => filled = now,
                Err(e) => eprintln!("the new panels aren't filled: {e:#}"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Fill those not `filled` yet. Where all of them are now.
    async fn fill(
        &self,
        filled: &HashSet<(ChannelId, String)>,
    ) -> Result<HashSet<(ChannelId, String)>> {
        let bot = &self.thursday.bot;
        let there: BotPanelsResponse = bot.get(&["v1", "bot", "panels"]).await?;
        let there = there.panels.into_iter().map(|p| (p.channel_id, p.panel_id));
        let there: HashSet<_> = there.collect();
        for (channel, panel) in there.difference(filled) {
            let channel = channel.to_string();
            match panel.as_str() {
                "thursday" => self.thursday.change(&channel, |_| {}).await,
                "ladder" => self.ladder.change(&channel, |_| {}).await,
                live::PANEL => set_page(bot, &channel, panel, live::page()).await?,
                panel => set_page(bot, &channel, panel, scores(&self.people)).await?,
            }
        }
        Ok(there)
    }
}

/// The referee takes their time.
async fn ask_the_referee(asked: Interaction) -> yapp_bot::Result<()> {
    tokio::time::sleep(Duration::from_secs(10)).await;
    (asked.reply_private("The referee says: that one was in.")).await
}

async fn play_again(press: Interaction) -> yapp_bot::Result<()> {
    let who = &press.user().display_name;
    let answer = BotAnswerRequest {
        body: Some(format!("{who} wants to play again. Who's in?")),
        take_there: true,
        ..BotAnswerRequest::default()
    };
    let (id, until) = (press.id(), press.expires_at());
    press.client().answer(id, until, &answer).await.map(drop)
}

/// What one panel shows, which presses change.
struct Shown<T> {
    bot: Session,
    panel: &'static str,
    page: fn(&T) -> Vec<WidgetNode>,
    what: Arc<Mutex<T>>,
}

impl<T> Clone for Shown<T> {
    fn clone(&self) -> Self {
        Shown {
            bot: self.bot.clone(),
            panel: self.panel,
            page: self.page,
            what: self.what.clone(),
        }
    }
}

impl<T> Shown<T> {
    async fn change(&self, channel: &str, change: impl FnOnce(&mut T)) {
        let page = {
            let mut what = self.what.lock().await;
            change(&mut what);
            (self.page)(&what)
        };
        if let Err(e) = set_page(&self.bot, channel, self.panel, page).await {
            eprintln!("the page didn't change: {e:#}");
        }
    }
}

/// `press` changes what's shown, by who pressed and on which row.
async fn changed<T>(
    shown: Shown<T>,
    press: Interaction,
    change: fn(&mut T, UserId, &str),
) -> yapp_bot::Result<()> {
    let row = match &press.data().action {
        InteractionAction::WidgetButton { row: Some(row), .. } => row.clone(),
        _ => String::new(),
    };
    let channel = press.channel_id().to_string();
    let who = press.user().id;
    // Answered first: a page may have to wait for the one before it.
    press.ack().await?;
    shown.change(&channel, |what| change(what, who, &row)).await;
    Ok(())
}

/// The ladder moves by itself for a minute.
async fn play(ladder: Shown<Ladder>, press: Interaction) -> yapp_bot::Result<()> {
    let channel = press.channel_id().to_string();
    press.ack().await?;
    tokio::spawn(async move {
        for _ in 0..15 {
            ladder.change(&channel, Ladder::mix).await;
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
    });
    Ok(())
}
