//! Who your calls may connect to directly (`/v1/account/direct-settings`), and calling a
//! direct connection off.
//!
//! Choosing "never", blocking someone and ending a friendship end what they forbid on
//! this device first, and tell the server after ([`Shared::call_off_direct`]): what you
//! took back never waits on the network. Until the server has answered, nothing goes
//! direct and no address leaves this device, whatever the other side or the server asks.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, PoisonError};

use yapp_domain::{DirectConnections, Known, UserId};
use yapp_protocol::direct_calls::{DirectSettingsDto, UpdateDirectSettingsRequest};
use yapp_protocol::version::CALLS_DIRECT;

use super::DirectWord;
use crate::api::ApiError;
use crate::client::ClientHandle;
use crate::engine::Shared;
use crate::error::ClientError;

const PATH: &str = "/v1/account/direct-settings";

/// Whether something is being called off now, and how often it was.
#[derive(Debug, Default)]
pub(crate) struct CallingOff(Mutex<Times>);

#[derive(Debug, Default)]
struct Times {
    under_way: u32,
    ever: u64,
}

/// What a try at a direct connection was begun under: it goes on only while
/// [`CallingOff::stands`] says so.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Leave(u64);

impl CallingOff {
    /// To begin a try with; `None` while something is being called off.
    pub(crate) fn leave(&self) -> Option<Leave> {
        let times = self.lock();
        (times.under_way == 0).then_some(Leave(times.ever))
    }

    /// Whether nothing was called off since.
    pub(crate) fn stands(&self, leave: Leave) -> bool {
        self.lock().ever == leave.0
    }

    fn lock(&self) -> MutexGuard<'_, Times> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A change on its way to the server that direct connections wait for.
pub(crate) struct CalledOff<'a>(&'a CallingOff);

impl Drop for CalledOff<'_> {
    fn drop(&mut self) {
        self.0.lock().under_way -= 1;
    }
}

impl Shared {
    /// End the direct connection with `them` (`None`: whoever it's with) now, and let none
    /// be made until what this returns is dropped.
    #[must_use]
    pub(crate) fn call_off_direct(&self, them: Option<UserId>) -> CalledOff<'_> {
        let calling_off = &self.calls.calling_off;
        {
            let mut times = calling_off.lock();
            times.under_way += 1;
            times.ever += 1;
        }
        self.calls.direct_word(DirectWord::CallOff(them));
        CalledOff(calling_off)
    }

    pub(crate) async fn direct_connections(&self) -> Result<DirectConnections, ApiError> {
        let settings: DirectSettingsDto = self.api.get_json(PATH).await?;
        Ok(settings.connections)
    }
}

/// After `ready`: note whether calls may go direct with this server, if this app speaks it.
pub(crate) fn known(sh: &Shared, server_has: bool) {
    let may = server_has && sh.api.speaks(CALLS_DIRECT);
    sh.server_direct_calls.store(may, Ordering::Relaxed);
}

impl ClientHandle {
    /// Whether calls may go direct with this server and this app (`calls.direct.v1`), as of
    /// the last connection: offer the choice only then.
    pub fn server_has_direct_calls(&self) -> bool {
        self.shared.server_direct_calls.load(Ordering::Relaxed)
    }

    /// Pretend the server says `frame` now, for tests of what a server may not say.
    #[cfg(feature = "testing")]
    pub async fn pretend_server_says(&self, frame: yapp_protocol::gateway::ServerFrame) {
        crate::engine::handle_frame(&self.shared, frame, &mut 0).await;
    }

    /// Pretend the last connection said so, for an app's tests with an offline client.
    #[cfg(feature = "testing")]
    pub fn pretend_server_has_direct_calls(&self, has: bool) {
        self.shared
            .server_direct_calls
            .store(has, Ordering::Relaxed);
    }

    /// Who your calls may connect to directly, from the server.
    pub async fn direct_connections(&self) -> Result<DirectConnections, ClientError> {
        Ok(self.shared.direct_connections().await?)
    }

    /// Choose who your calls may connect to directly. A direct connection there is ends at
    /// once, before the server is told; the call goes on through it. If the new choice
    /// allows one it's made again soon, and so it is if the server couldn't be told.
    pub async fn set_direct_connections(
        &self,
        connections: DirectConnections,
    ) -> Result<(), ClientError> {
        if !self.server_has_direct_calls() {
            return Err(ClientError::ServerOutdated);
        }
        if !connections.is_known() {
            return Err(ClientError::Refused(
                "that choice isn't one this app knows".into(),
            ));
        }
        self.ensure_not_trying_out()?;
        let _off =
            (connections != DirectConnections::Talk).then(|| self.shared.call_off_direct(None));
        let body = UpdateDirectSettingsRequest { connections };
        self.shared
            .api
            .send_json(reqwest::Method::PUT, PATH, &body)
            .await?;
        Ok(())
    }
}
