//! Joining a room without the waits that could have gone before it (Fast voice slice 5,
//! docs/plans/2026-12-20-fast-voice.md): what the first call in a run needs is made ready
//! while nothing is going on, and the connection a call will want is opened on the click,
//! beside asking for the seat. Nothing here happens before you join in the sense that counts:
//! no device is touched, and no server hears that you might.

use std::sync::Arc;
use std::time::Duration;

use url::Url;
use yapp_domain::ChannelId;
use yapp_protocol::http::MediaGrantDto;

use super::{CallEngine, CallState};
use crate::client::ConnectionState;
use crate::engine::Shared;

/// Where the last pass led: the scheme, host and port of a media server, and never a pass.
const MEDIA_SERVER_KEY: &str = "voice.media_server";

/// How long after you came online it's calm: the lists are in and drawn.
const CALM: Duration = Duration::from_secs(5);

/// Has `engine` make itself ready, once, when it's calm. Signing out and closing wait for
/// none of it: a client may never come online, and holds its own state open meanwhile.
pub(crate) async fn when_calm(sh: Arc<Shared>, engine: Arc<dyn CallEngine>) {
    tokio::select! {
        () = get_ready(&sh, &*engine) => {}
        () = sh.cancel.cancelled() => {}
    }
}

async fn get_ready(sh: &Shared, engine: &dyn CallEngine) {
    let mut state = sh.state.subscribe();
    let online = state.wait_for(|state| *state == ConnectionState::Online);
    if online.await.is_err() {
        return;
    }
    tokio::time::sleep(CALM).await;
    engine.get_ready().await;
}

/// A seat in `channel` is being asked for: tells the engine where the call will likely be,
/// if a pass has ever said.
pub(crate) fn seat_asked(sh: &Shared, channel: ChannelId) {
    // Joining again where the call is up brings no other.
    let up = sh.voice.here() == Some(channel) && sh.calls.state() == CallState::Connected;
    if let Some(engine) = sh.calls.engine()
        && !up
        && let Some(server) = last_server(sh)
    {
        engine.expect_call(Some(&server));
    }
}

/// No call comes of the seat that was asked for: it was refused, or you didn't wait for it.
/// The hint stays, as nothing was said of where the next one will be.
pub(crate) fn no_call(sh: &Shared) {
    if let Some(engine) = sh.calls.engine()
        && last_server(sh).is_some()
    {
        engine.expect_call(None);
    }
}

/// You're leaving, or this client ends: a call that was still coming doesn't.
pub(crate) fn leaving(sh: &Shared) {
    let wanted = sh.voice.here().or(sh.voice.joining()).is_some();
    if wanted && sh.calls.state() != CallState::Connected {
        no_call(sh);
    }
}

/// The seat is yours, with `pass`: the hint is right, or put right. Without one this engine
/// can use (as without a media service) there's nowhere to expect the next call either.
pub(crate) fn seat_given(sh: &Shared, pass: Option<&MediaGrantDto>) {
    let Some(engine) = sh.calls.engine() else {
        return;
    };
    let server = pass
        .filter(|pass| pass.engine == engine.kind())
        .and_then(|pass| server_of(&pass.url));
    let hint = last_server(sh);
    if server == hint {
        return;
    }
    if hint.is_some() {
        engine.expect_call(None);
    }
    let kept = match server {
        Some(server) => sh.cache.queue_pref(MEDIA_SERVER_KEY, &server),
        None => sh.cache.queue_no_pref(MEDIA_SERVER_KEY),
    };
    if let Err(e) = kept {
        tracing::warn!(error = %e, "remembering the media server failed");
    }
}

fn last_server(sh: &Shared) -> Option<String> {
    sh.cache.pref(MEDIA_SERVER_KEY).ok().flatten()
}

fn server_of(url: &str) -> Option<String> {
    let origin = Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use yapp_domain::UserId;
    use yapp_protocol::http::MediaEngine;

    use super::super::{
        AudioDeviceLists, BoxFuture, CallControls, CallError, CallEvents, Connected,
        DeviceSelection, MediaPass, PersonVolumes,
    };
    use super::*;
    use crate::ClientHandle;

    #[derive(Debug, Default)]
    struct Engine {
        got_ready: Arc<AtomicU32>,
    }

    impl CallEngine for Engine {
        fn kind(&self) -> MediaEngine {
            MediaEngine::LiveKit
        }

        fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
            unreachable!("getting ready lists nothing")
        }

        fn get_ready(&self) -> BoxFuture<'static, ()> {
            let got_ready = self.got_ready.clone();
            Box::pin(async move {
                got_ready.fetch_add(1, Ordering::SeqCst);
            })
        }

        fn connect(
            &self,
            _: MediaPass,
            _: CallControls,
            _: PersonVolumes,
            _: DeviceSelection,
            _: CallEvents,
        ) -> BoxFuture<'_, Result<Connected, CallError>> {
            unreachable!("nobody joined")
        }
    }

    #[tokio::test]
    async fn it_waits_until_you_have_been_online_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let origin = Url::parse("http://127.0.0.1:9").unwrap();
        let path = dir.path().join("c.sqlite3");
        let c = ClientHandle::without_tasks(&path, UserId::new(), origin).unwrap();
        c.shared.state.send_replace(ConnectionState::Connecting);
        tokio::time::pause();
        let engine = Arc::new(Engine::default());
        let got_ready = || engine.got_ready.load(Ordering::SeqCst);
        let task = tokio::spawn(when_calm(c.shared.clone(), engine.clone()));
        tokio::time::sleep(CALM * 3).await;
        assert_eq!(got_ready(), 0, "not online yet");
        c.shared.state.send_replace(ConnectionState::Online);
        tokio::time::sleep(CALM / 2).await;
        assert_eq!(got_ready(), 0, "still drawing the lists");
        tokio::time::sleep(CALM).await;
        assert_eq!(got_ready(), 1);
        task.await.unwrap();
    }

    #[test]
    fn only_where_the_server_is_is_remembered() {
        let of = |url| server_of(url);
        let there = Some("wss://media.example.org".to_owned());
        assert_eq!(of("wss://media.example.org"), there);
        assert_eq!(of("wss://me:secret@media.example.org:443/a?token=b"), there);
        let near = Some("ws://127.0.0.1:7880".to_owned());
        assert_eq!(of("ws://127.0.0.1:7880/"), near);
        assert_eq!(of("not an address"), None);
        assert_eq!(of("data:text/plain,a"), None);
    }
}
