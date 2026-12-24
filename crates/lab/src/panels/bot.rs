//! The bot behind Game night's panels, with one answer of each kind: words only for the one
//! who pressed, a message in the chat it takes them to, and a page that changes. What it
//! knows is gone when it stops.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use yapp_bot::api::Client;
use yapp_bot::secret::BotToken;
use yapp_bot::{Bot, Interaction};
use yapp_domain::UserId;
use yapp_protocol::apps::{BotTokenResponse, ListInstallationsResponse};
use yapp_protocol::interactions::{BotAnswerRequest, InteractionAction};
use yapp_protocol::widgets::WidgetNode;

use super::{GAME_ID, Ladder, Thursday, people, set_page, sign_in};
use crate::api::{Api, Session};

/// Answer presses in the workspace called `place`, whose owner is `owner`, until stopped.
pub async fn run(server: &str, owner: &str, place: &str) -> Result<()> {
    bot(server, owner, place).await?.run().await?;
    Ok(())
}

/// It gets a new token from its owner, so nobody keeps one.
async fn bot(server: &str, owner: &str, place: &str) -> Result<Bot> {
    let api = Api::new(server)?;
    let (owner, place) = sign_in(&api, owner, place).await?;
    let path = ["v1", "workspaces", &place.id.to_string(), "apps"];
    let apps: ListInstallationsResponse = owner.get(&path).await?;
    let mut apps = apps.installations.into_iter();
    let game = apps.find(|app| app.manifest["id"] == format!("com.example.{GAME_ID}"));
    let game = game.context("the panels aren't seeded")?;
    let path = ["v1", "installations", &game.id.to_string(), "token"];
    let made: BotTokenResponse = owner.post(&path, &()).await?;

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
    Ok(Bot::new(client)
        .button("rules", |press| {
            press.reply_private("First to 11, and two ahead. Whoever loses makes the tea.")
        })
        .button("again", play_again)
        .button(
            "in",
            of_thursday(|thursday, who, _| thursday.comes(who, true)),
        )
        .button(
            "out",
            of_thursday(|thursday, who, _| thursday.comes(who, false)),
        )
        .button("bring", of_thursday(Thursday::brings))
        .button("mix", of_ladder(|ladder, _, _| ladder.mix()))
        .button("up", of_ladder(|ladder, _, row| ladder.up(row)))
        .button("play", move |press| play(playing.clone(), press)))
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
