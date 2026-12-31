//! For tests: small programs of their own, in the place of real ones.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

/// `path` is a program from now on, which does what `script` says.
///
/// Another program writes it. If we had it open for writing, a test beside this one could start a
/// program just then, which has it open too for a moment, and Linux won't run it ("Text file busy").
pub(crate) fn makes_program(path: &Path, script: &str) {
    let mut writes = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("sh");
    let mut words = writes.stdin.take().expect("its input");
    words.write_all(script.as_bytes()).expect("written");
    drop(words);
    assert!(writes.wait().expect("sh").success(), "{}", path.display());
}
