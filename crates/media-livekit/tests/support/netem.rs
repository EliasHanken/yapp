//! A worse network between LiveKit and everyone in its calls, made with Linux's `tc
//! netem` (tests/impaired.rs).
//!
//! `tc` runs in a helper container that shares the LiveKit container's network
//! namespace, so it only changes what LiveKit sends out of its own interface (to every
//! participant: audio, signalling, and answers to their round-trip checks). What they
//! send to LiveKit, and the rest of the machine's network, stay as they were. It works
//! wherever Docker runs Linux containers (CI's runner, Docker Desktop on a Mac), without
//! sudo. Starting the helper is at the top of tests/impaired.rs.

use std::process::Command;

/// The LiveKit container's interface (Docker's bridge network names it so).
const INTERFACE: &str = "eth0";

/// The helper container `tc` runs in.
pub struct Netem {
    container: String,
}

/// The network as `netem` makes it, until this is dropped (also when a test fails).
#[must_use = "the network is back to normal once this is dropped"]
pub struct Impaired<'a> {
    netem: &'a Netem,
}

impl Netem {
    /// The helper named by `YAPP_TEST_NETEM_CONTAINER`, if any; says so when there's none.
    pub fn from_env() -> Option<Netem> {
        let container = std::env::var("YAPP_TEST_NETEM_CONTAINER")
            .ok()
            .filter(|v| !v.is_empty());
        let Some(container) = container else {
            eprintln!(
                "skipped: set YAPP_TEST_NETEM_CONTAINER to a container with `tc` in \
                 LiveKit's network namespace (see tests/impaired.rs's header)"
            );
            return None;
        };
        let netem = Netem { container };
        // Left over from a run that was killed before it could clean up.
        netem.restore();
        Some(netem)
    }

    /// Makes LiveKit's outgoing traffic as `netem` says (`tc-netem(8)` arguments, such
    /// as `["loss", "5%"]`).
    pub fn impair(&self, netem: &[&str]) -> Impaired<'_> {
        let mut args = vec!["qdisc", "replace", "dev", INTERFACE, "root", "netem"];
        args.extend_from_slice(netem);
        if let Err(why) = self.tc(&args) {
            panic!("couldn't impair the network ({}): {why}", netem.join(" "));
        }
        Impaired { netem: self }
    }

    fn restore(&self) {
        // Fails when nothing is set ("Cannot delete qdisc with handle of zero"), which
        // is what we want.
        let _ = self.tc(&["qdisc", "del", "dev", INTERFACE, "root"]);
    }

    fn tc(&self, args: &[&str]) -> Result<(), String> {
        let out = Command::new("docker")
            .args(["exec", &self.container, "tc"])
            .args(args)
            .output()
            .map_err(|e| format!("running docker: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }
}

impl Drop for Impaired<'_> {
    fn drop(&mut self) {
        self.netem.restore();
    }
}
