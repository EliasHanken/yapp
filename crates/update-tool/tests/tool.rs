//! The release side of updates (beta slice 3, step 7; ADR-0018): `yapp-update` makes the
//! keys, signs a manifest that the app's own verifier then reads, and refuses what would
//! make a bad release. Temporary files only: no real key, no upload.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const TOOL: &str = env!("CARGO_BIN_EXE_yapp-update");
const SOURCE: &str = "https://updates.example.org/desktop/";

fn run(args: &[&str]) -> Output {
    Command::new(TOOL).args(args).output().unwrap()
}

fn ok(args: &[&str]) -> String {
    let out = run(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn refused(args: &[&str]) -> String {
    let out = run(args);
    assert!(!out.status.success(), "{args:?} should be refused");
    String::from_utf8(out.stderr).unwrap()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// A key at `dir/name`, and its public key.
fn keygen(dir: &Path, name: &str) -> (PathBuf, String) {
    let key = dir.join(name);
    let public = ok(&["keygen", path(&key)]).trim().to_owned();
    (key, public)
}

/// A stand-in download, "test".
fn download(dir: &Path) -> PathBuf {
    let file = dir.join("YAPP-1.4.0-macos-aarch64.dmg");
    std::fs::write(&file, "test").unwrap();
    file
}

fn sign_args<'a>(key: &'a str, expect: &'a str, file: &'a str, out: &'a str) -> Vec<&'a str> {
    vec![
        "sign",
        "--key",
        key,
        "--expect-key",
        expect,
        "--source",
        SOURCE,
        "--channel",
        "beta",
        "--platform",
        "macos-aarch64",
        "--version",
        "1.4.0",
        "--file",
        file,
        "--out",
        out,
    ]
}

#[cfg(unix)]
fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_new_key_is_kept_for_its_owner_only_and_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path(), "current.key");
    assert_eq!(public.len(), 44, "32 bytes of base64: {public}");
    #[cfg(unix)]
    assert_eq!(mode(&key), 0o600);
    assert_eq!(ok(&["public-key", path(&key)]).trim(), public);
    let before = std::fs::read(&key).unwrap();
    assert!(refused(&["keygen", path(&key)]).contains("already exists"));
    assert_eq!(std::fs::read(&key).unwrap(), before, "untouched");
    let (_, next) = keygen(dir.path(), "next.key");
    assert_ne!(next, public, "each key is new");
}

#[test]
fn a_signed_manifest_reads_back_with_the_apps_verifier() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path(), "current.key");
    let file = download(dir.path());
    let out = dir.path().join("out");
    ok(&sign_args(path(&key), &public, path(&file), path(&out)));

    let manifest = out.join("beta/macos-aarch64.json");
    let sig = out.join("beta/macos-aarch64.json.sig");
    let fields: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(fields["channel"], "beta");
    assert_eq!(fields["platform"], "macos-aarch64");
    assert_eq!(fields["version"], "1.4.0");
    assert_eq!(fields["size"], 4);
    assert_eq!(
        fields["sha256"],
        "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
    );
    assert_eq!(
        fields["url"],
        "https://updates.example.org/desktop/downloads/YAPP-1.4.0-macos-aarch64.dmg"
    );
    assert!(
        fields["serial"].as_u64().unwrap() > 1_700_000_000,
        "the time it was signed"
    );

    ok(&[
        "verify",
        "--manifest",
        path(&manifest),
        "--sig",
        path(&sig),
        "--key",
        &public,
        "--source",
        SOURCE,
        "--file",
        path(&file),
    ]);
}

#[test]
fn verify_refuses_a_changed_byte_or_a_different_download() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path(), "current.key");
    let file = download(dir.path());
    let out = dir.path().join("out");
    ok(&sign_args(path(&key), &public, path(&file), path(&out)));
    let manifest = out.join("beta/macos-aarch64.json");
    let sig = out.join("beta/macos-aarch64.json.sig");
    let verify = |file: &Path| {
        refused(&[
            "verify",
            "--manifest",
            path(&manifest),
            "--sig",
            path(&sig),
            "--key",
            &public,
            "--source",
            SOURCE,
            "--file",
            path(file),
        ])
    };

    let other = dir.path().join("other.dmg");
    std::fs::write(&other, "tesT").unwrap();
    assert!(verify(&other).contains("SHA-256"));

    let mut bytes = std::fs::read(&manifest).unwrap();
    let at = bytes.iter().position(|b| *b == b'4').unwrap();
    bytes[at] = b'5';
    std::fs::write(&manifest, bytes).unwrap();
    assert!(verify(&file).contains("signed"));
}

#[test]
fn signing_with_a_key_the_app_doesnt_trust_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (key, _) = keygen(dir.path(), "current.key");
    let (_, other) = keygen(dir.path(), "next.key");
    let file = download(dir.path());
    let out = dir.path().join("out");
    let err = refused(&sign_args(path(&key), &other, path(&file), path(&out)));
    assert!(err.contains("isn't the key the app trusts"), "{err}");
    assert!(!out.exists());
}

#[cfg(unix)]
#[test]
fn a_key_others_can_read_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path(), "current.key");
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
    let file = download(dir.path());
    let out = dir.path().join("out");
    let err = refused(&sign_args(path(&key), &public, path(&file), path(&out)));
    assert!(err.contains("0600"), "{err}");
}

#[test]
fn the_key_can_come_from_a_password_manager_on_stdin() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path(), "current.key");
    let text = std::fs::read(&key).unwrap();
    let file = download(dir.path());
    let out = dir.path().join("out");
    let mut child = Command::new(TOOL)
        .args(sign_args("-", &public, path(&file), path(&out)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&text).unwrap();
    let done = child.wait_with_output().unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    assert!(out.join("beta/macos-aarch64.json.sig").exists());
}

#[test]
fn a_manifest_may_live_at_most_14_days() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path(), "current.key");
    let file = download(dir.path());
    let out = dir.path().join("out");
    let mut args = sign_args(path(&key), &public, path(&file), path(&out));
    args.extend(["--days", "15"]);
    assert!(refused(&args).contains("14 days"));
    assert!(!out.exists());
}

/// `scripts/publish-update.sh --dry-run` with this tool: it signs and checks, and prints
/// the uploads (download, then signature, then manifest) and the checks of what was
/// published, without running them.
#[cfg(unix)]
#[test]
fn publishing_uploads_the_download_then_the_signature_then_the_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let (key, public) = keygen(dir.path(), "current.key");
    let file = download(dir.path());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new("bash")
        .arg(root.join("scripts/publish-update.sh"))
        .args(["--dry-run", "beta", "macos-aarch64", path(&file)])
        .env("YAPP_UPDATE_TOOL", TOOL)
        .env("YAPP_UPDATE_SOURCE", SOURCE)
        .env("YAPP_UPDATE_KEY", &public)
        .env("YAPP_UPDATE_SIGNING_KEY", &key)
        .env(
            "YAPP_UPDATE_UPLOAD",
            "deploy@updates.example.org:/srv/updates/desktop/",
        )
        .env("YAPP_UPDATE_OUT", dir.path().join("publish"))
        .env("YAPP_UPDATE_VERSION", "1.4.0")
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{log}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let uploads: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("[dry run, not run] scp"))
        .collect();
    assert_eq!(uploads.len(), 3, "{log}");
    assert!(
        uploads[0].ends_with("/srv/updates/desktop/downloads/YAPP-1.4.0-macos-aarch64.dmg"),
        "{log}"
    );
    assert!(
        uploads[1].ends_with("/srv/updates/desktop/beta/macos-aarch64.json.sig"),
        "{log}"
    );
    assert!(
        uploads[2].ends_with("/srv/updates/desktop/beta/macos-aarch64.json"),
        "{log}"
    );
    assert!(
        log.contains("ok: Beta MacosAarch64 1.4.0"),
        "checked before upload: {log}"
    );
    assert!(
        log.contains("[dry run, not run] curl")
            && log.contains("https://updates.example.org/desktop/beta/macos-aarch64.json"),
        "and after: {log}"
    );
    assert!(dir.path().join("publish/beta/macos-aarch64.json").exists());
}

#[cfg(unix)]
#[test]
fn publishing_for_real_needs_every_setting() {
    let dir = tempfile::tempdir().unwrap();
    let file = download(dir.path());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new("bash")
        .arg(root.join("scripts/publish-update.sh"))
        .args(["beta", "macos-aarch64", path(&file)])
        .env("YAPP_UPDATE_TOOL", TOOL)
        .env_remove("YAPP_UPDATE_SOURCE")
        .env_remove("YAPP_UPDATE_KEY")
        .env_remove("YAPP_UPDATE_UPLOAD")
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("YAPP_UPDATE_SOURCE"), "{err}");
}

/// Runs `scripts/publish-update.sh --dry-run` on `file` with `env` on top of a good setup
/// (`key` signing, `public` trusted), and returns whether it went ahead, and its output.
#[cfg(unix)]
fn publish_dry_run(dir: &Path, file: &Path, env: &[(&str, &str)]) -> (bool, String) {
    let (key, public) = keygen(dir, "signing.key");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut cmd = Command::new("bash");
    cmd.arg(root.join("scripts/publish-update.sh"))
        .args(["--dry-run", "beta", "macos-aarch64", path(file)])
        .env("YAPP_UPDATE_TOOL", TOOL)
        .env("YAPP_UPDATE_SOURCE", SOURCE)
        .env("YAPP_UPDATE_KEY", &public)
        .env("YAPP_UPDATE_SIGNING_KEY", &key)
        .env("YAPP_UPDATE_OUT", dir.join("publish"))
        .env("YAPP_UPDATE_VERSION", "1.4.0")
        .env_remove("YAPP_UPDATE_NEXT_KEY");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), log)
}

#[cfg(unix)]
#[test]
fn after_a_key_rotation_the_next_key_signs_and_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let (_, current) = keygen(dir.path(), "current.key");
    let (next_key, next) = keygen(dir.path(), "next.key");
    let file = download(dir.path());
    // Signed with the next key; the apps trust the current one and the next one.
    let (ok, log) = publish_dry_run(
        dir.path(),
        &file,
        &[
            ("YAPP_UPDATE_KEY", current.as_str()),
            ("YAPP_UPDATE_NEXT_KEY", next.as_str()),
            ("YAPP_UPDATE_SIGNING_KEY", path(&next_key)),
        ],
    );
    assert!(ok, "{log}");
}

#[cfg(unix)]
#[test]
fn a_pre_release_download_isnt_taken_for_the_release() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "YAPP-1.4.0-rc.1-macos-aarch64.dmg",
        "Other-1.4.0-macos-aarch64.dmg",
        "YAPP-1.4.0-windows-x86_64.zip",
    ] {
        let file = dir.path().join(name);
        std::fs::write(&file, "test").unwrap();
        let (ok, log) = publish_dry_run(dir.path(), &file, &[]);
        assert!(!ok, "{name} was taken as 1.4.0 for macOS: {log}");
        assert!(
            log.contains("isn't version 1.4.0's macos download"),
            "{log}"
        );
        let _ = std::fs::remove_file(dir.path().join("signing.key"));
    }
}

#[cfg(unix)]
#[test]
fn the_output_folder_is_never_a_folder_with_files_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = download(dir.path());
    let keep = dir.path().join("keep");
    std::fs::create_dir(&keep).unwrap();
    std::fs::write(keep.join("precious"), "x").unwrap();
    let (ok, log) = publish_dry_run(dir.path(), &file, &[("YAPP_UPDATE_OUT", path(&keep))]);
    assert!(!ok, "{log}");
    assert!(log.contains("YAPP_UPDATE_OUT"), "{log}");
    assert!(keep.join("precious").exists(), "nothing removed");
}
