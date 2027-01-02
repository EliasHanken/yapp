//! Making your own panel ([`APPS_MAKE`](yapp_protocol::version::APPS_MAKE)), or a bot that answers
//! ([`APPS_ANSWER`](yapp_protocol::version::APPS_ANSWER)): the server makes the app, and a code
//! links the computer that runs it.

use std::sync::atomic::Ordering;

use reqwest::Method;
use yapp_domain::{ChannelId, GameId, InstallationId};
use yapp_protocol::apps::InstallationDto;
use yapp_protocol::keys::{Proof, ProofRequest};
use yapp_protocol::making::{
    AppLinkDto, LinkCodeDto, MadeBotDto, MadeBotResponse, MadePanelResponse, MakeBotRequest,
    MakePanelRequest, RunGamesRequest,
};

use crate::apps::decode;
use crate::client::ClientHandle;
use crate::error::Result;
use crate::keys;
use crate::two_factor::password_error;

impl ClientHandle {
    /// Whether the server said it makes apps, on the last connection.
    pub fn server_makes_apps(&self) -> bool {
        self.shared.server_makes_apps.load(Ordering::Relaxed)
    }

    /// Pretend the last connection said whether it does, for an app's tests with an offline
    /// client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_makes_apps(&self, makes: bool) {
        (self.shared.server_makes_apps).store(makes, Ordering::Relaxed);
    }

    /// Whether the server said it makes bots that answer, on the last connection.
    pub fn server_makes_bots(&self) -> bool {
        self.shared.server_makes_bots.load(Ordering::Relaxed)
    }

    /// [`Self::pretend_server_makes_apps`], for bots that answer.
    #[cfg(feature = "testing")]
    pub fn pretend_server_makes_bots(&self, makes: bool) {
        (self.shared.server_makes_bots).store(makes, Ordering::Relaxed);
    }

    /// The server's address for a computer that isn't this one: as people outside reach it, if
    /// the server says how.
    pub fn address_for_others(&self) -> String {
        self.link_origin()
    }

    /// Have the server make an app with one panel by this name, which you try in `channel`.
    pub async fn make_panel(
        &self,
        channel: ChannelId,
        req: &MakePanelRequest,
    ) -> Result<MadePanelResponse> {
        let path = format!("/v1/channels/{channel}/panels/make");
        let req = MakePanelRequest {
            proof: keys::checked(req.proof.clone())?,
            ..req.clone()
        };
        let asked = self.shared.api.send_json(Method::POST, &path, &req).await;
        decode(asked.map_err(password_error)?).await
    }

    /// Have the server make a bot that answers, which you alone can use at first, in `channel`
    /// and wherever else it is.
    pub async fn make_bot(
        &self,
        channel: ChannelId,
        req: &MakeBotRequest,
    ) -> Result<MadeBotResponse> {
        let path = format!("/v1/channels/{channel}/bots/make");
        let req = MakeBotRequest {
            proof: keys::checked(req.proof.clone())?,
            ..req.clone()
        };
        let asked = self.shared.api.send_json(Method::POST, &path, &req).await;
        decode(asked.map_err(password_error)?).await
    }

    /// How the bot you made is.
    pub async fn made_bot(&self, installation: InstallationId) -> Result<MadeBotDto> {
        let path = format!("/v1/installations/{installation}/bot");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// Let everyone use the bot you made. There's no way back but switching it off.
    pub async fn open_bot(&self, installation: InstallationId) -> Result<()> {
        let path = format!("/v1/installations/{installation}/open");
        let nothing = serde_json::json!({});
        (self.shared.api.send_json(Method::POST, &path, &nothing)).await?;
        Ok(())
    }

    /// How linking a computer to the app you made is going.
    pub async fn app_link(&self, installation: InstallationId) -> Result<AppLinkDto> {
        let path = format!("/v1/installations/{installation}/link");
        Ok(self.shared.api.get_json(&path).await?)
    }

    /// A new code for the app you made; the one before ends. `proof` as in
    /// [`install_app`](Self::install_app).
    pub async fn new_link_code(
        &self,
        installation: InstallationId,
        proof: Option<Proof>,
    ) -> Result<LinkCodeDto> {
        let proof = keys::checked(proof)?;
        let body = ProofRequest { proof };
        self.of_made(installation, "link", &body).await
    }

    /// Let the bot of an app the server made write messages in the chat.
    pub async fn let_app_write(&self, installation: InstallationId) -> Result<InstallationDto> {
        let nothing = serde_json::json!({});
        self.of_made(installation, "writes", &nothing).await
    }

    /// Let the app be the program of the games that name it ([`InstallationDto::games`]), which
    /// whoever says so was shown as `games`.
    pub async fn let_app_run_its_games(
        &self,
        installation: InstallationId,
        games: Vec<GameId>,
    ) -> Result<InstallationDto> {
        let shown = RunGamesRequest { games };
        self.of_made(installation, "games", &shown).await
    }

    async fn of_made<T: serde::de::DeserializeOwned>(
        &self,
        installation: InstallationId,
        what: &str,
        body: &impl serde::Serialize,
    ) -> Result<T> {
        let path = format!("/v1/installations/{installation}/{what}");
        let asked = self.shared.api.send_json(Method::POST, &path, body).await;
        decode(asked.map_err(password_error)?).await
    }
}
