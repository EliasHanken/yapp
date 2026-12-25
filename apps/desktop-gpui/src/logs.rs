//! What this app writes to stderr: warnings and errors; `RUST_LOG=yapp_gpui=info` adds
//! startup and window visibility changes. Nothing logged carries a token or somebody's
//! network address.

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::{LevelFilter, filter_fn};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt;
use yapp_client_core::may_log;

/// What libwebrtc's own log comes as.
const LIBWEBRTC: &str = "libwebrtc";

/// Starts the log: with what `RUST_LOG` asks for, or else what `usually` does.
pub fn start(usually: &str) {
    let said = EnvFilter::try_from_default_env().unwrap_or_else(|_| usually.into());
    writing(std::io::stderr, said).init();
}

/// Writes what is `said` to be written, as far as an app may ([`may_log`]). Of libwebrtc's
/// log that's warnings and errors at most, even when more is asked for: below that it writes
/// down the addresses it connects to, which in a direct call are the other person's.
fn writing<W>(to: W, said: EnvFilter) -> impl SubscriberInitExt
where
    W: for<'w> MakeWriter<'w> + Send + Sync + 'static,
{
    let log = tracing_subscriber::fmt().with_writer(to);
    let log = log.with_env_filter(said).finish();
    log.with(filter_fn(may_log)).with(filter_fn(|line| {
        line.target() != LIBWEBRTC || *line.level() <= LevelFilter::WARN
    }))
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
        let _writing = writing(move || to.clone(), said.into()).set_default();
        // As libwebrtc's lines come: by way of `log`.
        log::trace!(target: LIBWEBRTC, "traced 192.0.2.7");
        log::debug!(target: LIBWEBRTC, "debugged 192.0.2.7");
        log::info!(target: LIBWEBRTC, "told 192.0.2.7");
        log::warn!(target: LIBWEBRTC, "warned");
        log::debug!("ours");
        log::trace!(target: "tungstenite::protocol", "a pass");
        log::debug!(target: "tungstenite::protocol", "a pong");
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

    #[test]
    fn what_no_app_may_log_isnt_written_either() {
        let log = written("trace");
        assert!(!log.contains("a pass"), "{log}");
        assert!(log.contains("a pong"), "{log}");
    }
}
