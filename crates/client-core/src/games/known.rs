//! Whom the program of a game may know, by a number and never by a name
//! (docs/plans/2026-12-25-networked-games.md, "Who is who"): your yes in a community, that you
//! play as a guest there for now, and taking the yes back.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{AppId, WorkspaceId};
use yapp_protocol::game_program::KnownToDto;

use super::seats::GamePlace;
use super::stores::{Keeps, Yes};
use super::{program_of, workspace_of};
use crate::client::{ClientEvent, ClientHandle};
use crate::engine::Shared;
use crate::error::Result;

/// The program of a game, in one community: it's asked for each of them, and its number for you
/// is another one in each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProgramThere {
    pub workspace: WorkspaceId,
    pub app: AppId,
}

impl ProgramThere {
    fn is(self, to: &KnownToDto) -> bool {
        (to.workspace_id, to.app_id) == (self.workspace, self.app)
    }

    fn path(self) -> String {
        let ProgramThere { workspace, app } = self;
        format!("/v1/workspaces/{workspace}/apps/{app}/player")
    }
}

/// Everything that knows this account, asked now and kept for whoever wants to know next.
pub(super) async fn ask(sh: &Shared) -> Result<Arc<Vec<KnownToDto>>> {
    let known_to = Arc::new(sh.api.known_to().await?);
    let mut held = sh.games.lock();
    let changed = match &mut held.list {
        Some(list) if list.known_to.as_ref() != Some(&known_to) => {
            list.known_to = Some(known_to.clone());
            true
        }
        _ => false,
    };
    drop(held);
    if changed {
        // What a game kept may have to go now.
        let _ = sh.events.send(ClientEvent::GamesChanged);
    }
    Ok(known_to)
}

impl ClientHandle {
    /// Whether games on this server can have a program of their own.
    pub fn server_has_game_programs(&self) -> bool {
        self.shared.server_game_programs.load(Ordering::Relaxed)
    }

    /// The program that `place`'s game has, if it's in a community. In a conversation everybody
    /// is a guest.
    pub fn program_at(&self, place: GamePlace) -> Option<ProgramThere> {
        let app = program_of(&self.shared, place.game)?;
        let workspace = workspace_of(&self.shared, place.channel)?;
        Some(ProgramThere { workspace, app })
    }

    /// Whether it may know you there, as last heard.
    pub fn is_known_to(&self, there: ProgramThere) -> bool {
        let held = self.shared.games.lock();
        let known_to = held.list.as_ref().and_then(|list| list.known_to.as_ref());
        known_to.is_some_and(|all| all.iter().any(|to| there.is(to)))
    }

    /// Whether you said that you'd rather be a guest there.
    pub fn is_guest_of(&self, there: ProgramThere) -> bool {
        self.shared.games.lock().guest_of.contains(&there)
    }

    /// Whether you still have to say who you'd be to the program of `place`'s game before you
    /// play there: asked of the server, as you may have said yes on another device. If it
    /// doesn't answer you aren't asked, and play as a guest.
    pub async fn asks_first(&self, place: GamePlace) -> Option<ProgramThere> {
        let there = self.program_at(place)?;
        if self.is_known_to(there) || self.is_guest_of(there) {
            return None;
        }
        match ask(&self.shared).await {
            Ok(known_to) => (!known_to.iter().any(|to| there.is(to))).then_some(there),
            Err(e) => {
                tracing::debug!(error = %e, "asking who knows you failed");
                None
            }
        }
    }

    /// Be a guest there until YAPP quits. That's written down nowhere.
    pub fn play_as_guest(&self, there: ProgramThere) {
        self.shared.games.lock().guest_of.insert(there);
    }

    /// Everything that may know you, in communities you've left too.
    pub async fn who_knows_me(&self) -> Result<Vec<KnownToDto>> {
        Ok(ask(&self.shared).await?.to_vec())
    }

    /// It may know you there from when you next sit down.
    pub async fn let_know_me(&self, there: ProgramThere) -> Result<()> {
        self.shared.api.send(Method::PUT, &there.path()).await?;
        self.shared.games.lock().guest_of.remove(&there);
        // It's said, whatever comes of this. Before you play there it's asked anew.
        if let Err(e) = ask(&self.shared).await {
            tracing::debug!(error = %e, "asking who knows you failed");
        }
        Ok(())
    }

    /// It may not any more: you get up from its table there, its page closes here, and it's
    /// asked to delete what it has about you.
    pub async fn forget_me(&self, there: ProgramThere) -> Result<()> {
        self.shared.api.send(Method::DELETE, &there.path()).await?;
        let pages: Vec<_> = {
            let held = self.shared.games.lock();
            let is_its = |keeps: &Option<Keeps>| match keeps {
                Some(Keeps::KnownTo(Yes { at, app, .. })) => {
                    (*at, *app) == (there.workspace, there.app)
                }
                Some(Keeps::Here | Keeps::Nothing) | None => false,
            };
            let its = held.plays.iter().filter(|(_, p)| is_its(&p.keeps));
            its.map(|(game, _)| *game).collect()
        };
        for game in &pages {
            self.hide_game(*game);
        }
        self.shared.games.close(|game| pages.contains(game)).await;
        if let Err(e) = ask(&self.shared).await {
            tracing::debug!(error = %e, "asking who knows you failed");
            let mut held = self.shared.games.lock();
            if let Some(known_to) = held.list.as_mut().and_then(|list| list.known_to.as_mut()) {
                Arc::make_mut(known_to).retain(|to| !there.is(to));
            }
            drop(held);
            let _ = self.shared.events.send(ClientEvent::GamesChanged);
        }
        Ok(())
    }
}
