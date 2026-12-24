//! What this app writes to stderr: warnings and errors; `RUST_LOG=yapp_gpui=info` adds
//! startup and window visibility changes. Nothing logged carries a token or somebody's
//! network address.

use tracing::{Level, Subscriber};
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{EnvFilter, Layer};

/// What libwebrtc's own log comes as.
const LIBWEBRTC: &str = "libwebrtc";

pub fn start() {
    let said = EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into());
    writing(std::io::stderr, said).init();
}

/// Writes what was `said` to be, less what [`names_nobody`] keeps out.
fn writing<W>(to: W, said: EnvFilter) -> impl Subscriber + Send + Sync + 'static
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let log = tracing_subscriber::fmt().with_writer(to);
    log.with_env_filter(said).finish().with(names_nobody())
}

/// Below a warning libwebrtc writes down the addresses it connects to, which in a direct call
/// are the other person's: not even when asked for.
fn names_nobody<S: Subscriber + for<'a> LookupSpan<'a>>() -> impl Layer<S> {
    filter_fn(|of| of.target() != LIBWEBRTC || *of.level() <= Level::WARN)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl Write for Written {
        fn write(&mut self, some: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(some)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// What is written of the same few lines with `RUST_LOG` as `said`.
    fn written(said: &str) -> String {
        let all = Written::default();
        let to = all.clone();
        let log = writing(move || to.clone(), said.into());
        tracing::subscriber::with_default(log, || {
            tracing::trace!(target: LIBWEBRTC, "traced 192.0.2.7");
            tracing::debug!(target: LIBWEBRTC, "debugged 192.0.2.7");
            tracing::info!(target: LIBWEBRTC, "told 192.0.2.7");
            tracing::warn!(target: LIBWEBRTC, "warned");
            tracing::debug!("ours");
        });
        let all = all.0.lock().unwrap();
        String::from_utf8(all.clone()).unwrap()
    }

    #[test]
    fn libwebrtc_writes_no_address_whatever_is_asked_for() {
        for said in ["trace", "debug", "libwebrtc=trace,debug"] {
            let log = written(said);
            assert!(!log.contains("192.0.2.7"), "{said}: {log}");
            assert!(log.contains("warned") && log.contains("ours"), "{said}");
        }
        assert!(!written("error").contains("warned"), "it adds nothing");
    }
}
