//! Instant join, tiers 0 and 1 (docs/plans/2026-12-20-fast-voice.md, "Instant join").
//!
//! **Tier 0, ahead of a join.** When a join looks likely
//! ([`crate::ClientHandle::prepare_voice`]: the pointer on a voice room or its Join
//! button), the engine gets ready on this device ([`CallEngine::prepare`]: its audio
//! system started, Strong's model loaded), and the media server's address is looked up
//! so the system has it at hand. Nothing is opened: no microphone, no capture, no
//! permission asked, nothing sent to our server or the media server. What was got ready
//! is kept [`KEEP_WARM`] after the last ask, then let go (Strong's model alone is about
//! 50 MB), and let go at once when a connect is over or a join fails.
//!
//! **Tier 1, during a join.** A join gets ready the same way, and lists the devices,
//! while its request is on its way to our server, instead of after the answer. The call
//! then connects with that list ([`fresh_devices`]). Opening the devices stays inside
//! the engine's connect, so a device that won't open fails the connect as before
//! (`CallState::NoDevices`); what tier 0 took off it is starting the audio system.
//!
//! A warm-up can't be in the way of a call: the engine shares what it started with the
//! call, and holding it never holds a device open (see `CallEngine::prepare`).

use std::net::ToSocketAddrs as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::Instant;
use url::{Host, Url};

use super::{CallEngine, NoiseSuppression, Warm, devices, noise};
use crate::engine::Shared;

/// How long what was got ready is kept after the last ask, unless a call takes it
/// first. The plan's 15 s, as for the warm room it would add later.
pub(crate) const KEEP_WARM: Duration = Duration::from_secs(15);
/// A device listing a join started is used by the connect that follows within this;
/// later, the devices are listed again (one may have been plugged in or out).
const LISTING_FRESH: Duration = Duration::from_secs(10);
/// Looking up the media server's address is given up on after this.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);
/// The media server last connected to, kept on this device so that the first join of a
/// run can look it up ahead too. Not a secret: the pass that goes with it is never kept.
const MEDIA_URL_PREF: &str = "voice.media_url";

/// What was got ready for a join, and the device listing a join started.
#[derive(Debug, Default)]
pub(crate) struct Prewarm(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// Counts warm-ups let go, so one that finishes or expires late can tell it's no
    /// longer wanted.
    generation: u64,
    warmth: Warmth,
    /// Kept until then; each ask moves it on.
    until: Option<Instant>,
    /// The device listing a join started, and when.
    listing: Option<(Instant, JoinHandle<()>)>,
}

#[derive(Debug, Default)]
enum Warmth {
    #[default]
    Cold,
    Warming,
    /// Held for what it keeps ready; dropping it lets that go.
    Warm(#[allow(dead_code)] Warm),
}

impl Prewarm {
    /// Get `engine` ready for a call with `noise`, and look `media_url` up, unless that is
    /// under way or done already; either way it's kept [`KEEP_WARM`] from now. Returns
    /// once ready.
    pub(crate) async fn prepare(
        self: &Arc<Self>,
        engine: &dyn CallEngine,
        noise: NoiseSuppression,
        media_url: Option<String>,
    ) {
        if let Some(generation) = self.begin() {
            self.warm_up(generation, engine, noise, media_url).await;
        }
    }

    /// Asked for: kept [`KEEP_WARM`] from now. Returns the warm-up's generation if it's
    /// for the caller to start ([`Self::warm_up`]): nothing is under way or ready.
    fn begin(&self) -> Option<u64> {
        let mut state = self.lock();
        state.until = Some(Instant::now() + KEEP_WARM);
        if !matches!(state.warmth, Warmth::Cold) {
            return None;
        }
        state.warmth = Warmth::Warming;
        Some(state.generation)
    }

    /// Gets ready for the warm-up `generation` began, and keeps it until it expires,
    /// unless it was let go of meanwhile.
    async fn warm_up(
        self: &Arc<Self>,
        generation: u64,
        engine: &dyn CallEngine,
        noise: NoiseSuppression,
        media_url: Option<String>,
    ) {
        let (warm, ()) = tokio::join!(engine.prepare(noise), look_up(media_url));
        let late = {
            let mut state = self.lock();
            if state.generation == generation && matches!(state.warmth, Warmth::Warming) {
                state.warmth = Warmth::Warm(warm);
                None
            } else {
                Some(warm)
            }
        };
        // Let go meanwhile (a call connected, or a join failed): not wanted any more.
        if let Some(late) = late {
            release(late);
            return;
        }
        let prewarm = self.clone();
        tokio::spawn(async move { prewarm.expire(generation).await });
    }

    /// Lets the warm-up of `generation` go once [`State::until`] has passed.
    async fn expire(&self, generation: u64) {
        loop {
            let until = {
                let state = self.lock();
                if state.generation != generation {
                    return;
                }
                match state.until {
                    Some(until) => until,
                    None => return,
                }
            };
            tokio::time::sleep_until(until).await;
            let gone = {
                let mut state = self.lock();
                if state.generation != generation {
                    return;
                }
                if state.until.is_some_and(|until| until > Instant::now()) {
                    // Asked for again meanwhile.
                    continue;
                }
                state.let_go()
            };
            release_warmth(gone);
            tracing::debug!("let go of what was got ready for a join");
            return;
        }
    }

    /// Let go of what was got ready, now.
    pub(crate) fn let_go(&self) {
        let gone = self.lock().let_go();
        release_warmth(gone);
    }

    fn start_listing(&self, listing: JoinHandle<()>) {
        // An earlier join's listing, if still running, finishes by itself: its list is
        // kept like any other.
        self.lock().listing = Some((Instant::now(), listing));
    }

    /// The listing a join started, unless it's stale.
    fn take_listing(&self) -> Option<JoinHandle<()>> {
        let (started, listing) = self.lock().listing.take()?;
        (started.elapsed() < LISTING_FRESH).then_some(listing)
    }

    #[cfg(test)]
    fn is_warm(&self) -> bool {
        matches!(self.lock().warmth, Warmth::Warm(_))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl State {
    /// Forget the warm-up (a late one finds itself unwanted) and any listing a join
    /// started (the next connect lists afresh), and hand back what it held.
    fn let_go(&mut self) -> Warmth {
        self.generation += 1;
        self.until = None;
        self.listing = None;
        std::mem::take(&mut self.warmth)
    }
}

/// Lets go of `warm` off the async workers, outside any lock: an engine may stop threads
/// and wait for them (libwebrtc's, DFN3's), as a hang-up does.
fn release(warm: Warm) {
    match tokio::runtime::Handle::try_current() {
        Ok(runtime) => drop(runtime.spawn_blocking(move || drop(warm))),
        Err(_) => drop(warm),
    }
}

fn release_warmth(gone: Warmth) {
    if let Warmth::Warm(warm) = gone {
        release(warm);
    }
}

/// Tier 0: see [`crate::ClientHandle::prepare_voice`].
pub(crate) async fn prepare(sh: &Shared) {
    let Some(engine) = sh.calls.engine().cloned() else {
        return;
    };
    let media_url = sh.cache.pref(MEDIA_URL_PREF).ok().flatten();
    sh.calls
        .prewarm
        .prepare(engine.as_ref(), noise::chosen(sh), media_url)
        .await;
}

/// Tier 1: a join's request is about to go. Gets ready, and lists the devices, while
/// it's on its way. Begun before this returns, so a join that fails at once lets go of
/// it too.
pub(crate) fn joining(sh: &Arc<Shared>) {
    let Some(engine) = sh.calls.engine().cloned() else {
        return;
    };
    let prewarm = sh.calls.prewarm.clone();
    if let Some(generation) = prewarm.begin() {
        let noise = noise::chosen(sh);
        let media_url = sh.cache.pref(MEDIA_URL_PREF).ok().flatten();
        let engine = engine.clone();
        tokio::spawn(async move {
            prewarm
                .warm_up(generation, engine.as_ref(), noise, media_url)
                .await
        });
    }
    let listing = {
        let sh = sh.clone();
        tokio::spawn(async move { devices::refresh(&sh, engine.as_ref()).await })
    };
    sh.calls.prewarm.start_listing(listing);
}

/// The devices there are, fresh for a connect: the listing a join started (waited for
/// if it's still running), or a new one.
pub(crate) async fn fresh_devices(sh: &Shared, engine: &dyn CallEngine) {
    let listed = match sh.calls.prewarm.take_listing() {
        Some(listing) => listing.await.is_ok(),
        None => false,
    };
    if !listed {
        devices::refresh(sh, engine).await;
    }
}

/// A connect is over, either way, or a join failed: what was got ready for it goes.
/// A call that came up holds what it needs itself.
pub(crate) fn let_go(sh: &Shared) {
    sh.calls.prewarm.let_go();
}

/// Keep `url` as the media server to look up ahead next time.
pub(crate) fn remember_media_url(sh: &Shared, url: &str) {
    if sh.cache.pref(MEDIA_URL_PREF).ok().flatten().as_deref() == Some(url) {
        return;
    }
    if let Err(e) = sh.cache.queue_pref(MEDIA_URL_PREF, url) {
        tracing::debug!(error = %e, "couldn't keep the media server's address");
    }
}

/// Look up the address of the media server at `url`, so that the system has it at hand
/// when the call connects (where the system keeps lookups: macOS, Windows, and Linux
/// with a caching resolver). Nothing is sent to the media server itself.
async fn look_up(url: Option<String>) {
    let Some((host, port)) = url.as_deref().and_then(host_to_look_up) else {
        return;
    };
    let started = Instant::now();
    let lookup = tokio::task::spawn_blocking(move || {
        (host.as_str(), port)
            .to_socket_addrs()
            .map(|addresses| addresses.count())
    });
    match tokio::time::timeout(LOOKUP_TIMEOUT, lookup).await {
        Ok(Ok(Ok(found))) => tracing::debug!(
            found,
            ms = started.elapsed().as_millis(),
            "looked up the media server"
        ),
        Ok(Ok(Err(e))) => tracing::debug!(error = %e, "couldn't look up the media server"),
        Ok(Err(_)) | Err(_) => tracing::debug!("looking up the media server took too long"),
    }
}

/// The host and port in `url` that need looking up: none for an address.
fn host_to_look_up(url: &str) -> Option<(String, u16)> {
    let url = Url::parse(url).ok()?;
    let port = url.port_or_known_default()?;
    match url.host()? {
        Host::Domain(name) => Some((name.to_owned(), port)),
        Host::Ipv4(_) | Host::Ipv6(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::super::{
        AudioDeviceLists, BoxFuture, CallControls, CallError, CallEvents, Connected,
        DeviceSelection, MediaPass,
    };
    use super::*;
    use yapp_protocol::http::MediaEngine;

    /// Counts warm-ups, and the [`Warm`]s still held.
    #[derive(Debug, Default)]
    struct Engine {
        prepared: AtomicU32,
        held: Arc<AtomicU32>,
        /// The noise suppression each warm-up was for.
        noise: Mutex<Vec<NoiseSuppression>>,
    }

    struct Held(Arc<AtomicU32>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl CallEngine for Engine {
        fn kind(&self) -> MediaEngine {
            MediaEngine::LiveKit
        }

        fn audio_devices(&self) -> BoxFuture<'_, Result<AudioDeviceLists, CallError>> {
            Box::pin(async { Ok(AudioDeviceLists::default()) })
        }

        fn prepare(&self, noise: NoiseSuppression) -> BoxFuture<'_, Warm> {
            self.prepared.fetch_add(1, Ordering::SeqCst);
            self.noise.lock().unwrap().push(noise);
            self.held.fetch_add(1, Ordering::SeqCst);
            let held = Held(self.held.clone());
            Box::pin(async move {
                // Takes a moment, as starting an audio system does.
                tokio::time::sleep(Duration::from_millis(100)).await;
                Warm::new(held)
            })
        }

        fn connect(
            &self,
            _: MediaPass,
            _: CallControls,
            _: DeviceSelection,
            _: CallEvents,
        ) -> BoxFuture<'_, Result<Connected, CallError>> {
            unreachable!("getting ready never connects")
        }
    }

    impl Engine {
        fn prepared(&self) -> u32 {
            self.prepared.load(Ordering::SeqCst)
        }

        fn held(&self) -> u32 {
            self.held.load(Ordering::SeqCst)
        }
    }

    async fn settle() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    /// Waits for what `engine` got ready to be let go (on a blocking thread).
    async fn released(engine: &Engine) -> bool {
        for _ in 0..1_000 {
            if engine.held() == 0 {
                return true;
            }
            tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(1)))
                .await
                .unwrap();
        }
        false
    }

    #[tokio::test(start_paused = true)]
    async fn asking_again_gets_ready_once_and_keeps_it_longer() {
        let (prewarm, engine) = (Arc::new(Prewarm::default()), Engine::default());
        prewarm
            .prepare(&engine, NoiseSuppression::Strong, None)
            .await;
        assert!(prewarm.is_warm());
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_secs(10)).await;
            prewarm
                .prepare(&engine, NoiseSuppression::Strong, None)
                .await;
        }
        assert_eq!(engine.prepared(), 1, "once, however often asked");
        assert_eq!(engine.held(), 1);
        assert_eq!(*engine.noise.lock().unwrap(), [NoiseSuppression::Strong]);

        tokio::time::sleep(KEEP_WARM - Duration::from_millis(10)).await;
        settle().await;
        assert!(prewarm.is_warm(), "kept from the last ask");
        tokio::time::sleep(Duration::from_millis(20)).await;
        settle().await;
        assert!(!prewarm.is_warm());
        assert!(released(&engine).await, "let go after a while");

        prewarm.prepare(&engine, NoiseSuppression::Off, None).await;
        assert_eq!(engine.prepared(), 2, "asked again after: got ready again");
    }

    #[tokio::test(start_paused = true)]
    async fn asks_while_getting_ready_wait_for_none_and_start_nothing() {
        let (prewarm, engine) = (Arc::new(Prewarm::default()), Arc::new(Engine::default()));
        let first = tokio::spawn({
            let (prewarm, engine) = (prewarm.clone(), engine.clone());
            async move {
                prewarm
                    .prepare(engine.as_ref(), NoiseSuppression::Strong, None)
                    .await
            }
        });
        settle().await;
        assert_eq!(engine.prepared(), 1);
        let started = Instant::now();
        prewarm
            .prepare(engine.as_ref(), NoiseSuppression::Strong, None)
            .await;
        assert_eq!(started.elapsed(), Duration::ZERO, "returns at once");
        first.await.unwrap();
        assert_eq!(engine.prepared(), 1);
        assert!(prewarm.is_warm());
    }

    #[tokio::test(start_paused = true)]
    async fn letting_go_drops_it_at_once_even_while_it_gets_ready() {
        let (prewarm, engine) = (Arc::new(Prewarm::default()), Arc::new(Engine::default()));
        prewarm
            .prepare(engine.as_ref(), NoiseSuppression::Strong, None)
            .await;
        prewarm.let_go();
        assert!(!prewarm.is_warm(), "let go at once");
        assert!(released(&engine).await);

        // Let go while getting ready: what comes is dropped as it comes.
        let getting_ready = tokio::spawn({
            let (prewarm, engine) = (prewarm.clone(), engine.clone());
            async move {
                prewarm
                    .prepare(engine.as_ref(), NoiseSuppression::Strong, None)
                    .await
            }
        });
        settle().await;
        prewarm.let_go();
        getting_ready.await.unwrap();
        assert!(!prewarm.is_warm());
        assert!(released(&engine).await);

        // An expiry from before doesn't let go of a later warm-up early.
        prewarm
            .prepare(engine.as_ref(), NoiseSuppression::Strong, None)
            .await;
        tokio::time::sleep(KEEP_WARM / 2).await;
        prewarm
            .prepare(engine.as_ref(), NoiseSuppression::Strong, None)
            .await;
        tokio::time::sleep(KEEP_WARM * 3 / 4).await;
        settle().await;
        assert!(prewarm.is_warm());
    }

    #[test]
    fn only_names_are_looked_up() {
        assert_eq!(
            host_to_look_up("wss://chat.example.test"),
            Some(("chat.example.test".into(), 443))
        );
        assert_eq!(
            host_to_look_up("ws://media.example.test:7880/rtc"),
            Some(("media.example.test".into(), 7880))
        );
        assert_eq!(host_to_look_up("ws://127.0.0.1:17890"), None);
        assert_eq!(host_to_look_up("ws://[::1]:17890"), None);
        assert_eq!(host_to_look_up("not a url"), None);
    }
}
