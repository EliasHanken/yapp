//! The bot behind Game night's panels, with one answer of each kind: words only for the one
//! who pressed, a message in the chat it takes them to, and a page that changes. What it
//! knows is gone when it stops.

use std::sync::Arc;

use anyhow::{Context as _, Result};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use yapp_bot::api::Client;
use yapp_bot::secret::BotToken;
use yapp_bot::{Bot, Interaction};
use yapp_domain::UserId;
use yapp_protocol::apps::{BotTokenResponse, ListInstallationsResponse};
use yapp_protocol::interactions::{BotAnswerRequest, InteractionAction};

use super::{GAME_ID, Thursday, people, set_page, sign_in};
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
    let thursday = Arc::new(Mutex::new(thursday));
    let changes = |change: fn(&mut Thursday, UserId, &str)| {
        let (session, thursday) = (session.clone(), thursday.clone());
        move |press: Interaction| changed(session.clone(), thursday.clone(), press, change)
    };
    Ok(Bot::new(client)
        .button("rules", |press| {
            press.reply_private("First to 11, and two ahead. Whoever loses makes the tea.")
        })
        .button("again", play_again)
        .button("in", changes(|thursday, who, _| thursday.comes(who, true)))
        .button(
            "out",
            changes(|thursday, who, _| thursday.comes(who, false)),
        )
        .button("bring", changes(Thursday::brings)))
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

/// Thursday changes by `press`, and so does its page.
async fn changed(
    bot: Session,
    thursday: Arc<Mutex<Thursday>>,
    press: Interaction,
    change: fn(&mut Thursday, UserId, &str),
) -> yapp_bot::Result<()> {
    let row = match &press.data().action {
        InteractionAction::WidgetButton { row: Some(row), .. } => row.clone(),
        _ => String::new(),
    };
    let page = {
        let mut thursday = thursday.lock().await;
        change(&mut thursday, press.user().id, &row);
        thursday.page()
    };
    let channel = press.channel_id().to_string();
    // Answered first: a page may have to wait for the one before it.
    press.ack().await?;
    if let Err(e) = set_page(&bot, &channel, "thursday", page).await {
        eprintln!("the page didn't change: {e:#}");
    }
    Ok(())
}
