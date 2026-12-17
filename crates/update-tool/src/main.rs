//! `yapp-update`: the release side of the desktop app's updates (beta slice 3, step 7;
//! ADR-0018). Runs on the founder's Mac, never on a server or in CI.
//!
//! ```text
//! yapp-update keygen <key file>         a new ed25519 key, 0600; prints its public key
//! yapp-update public-key <key file|->   the public key of a key
//! yapp-update sign --key <file|-> --expect-key <base64> [--next-key <base64>]
//!     --source <https base> --channel <stable|beta> --platform <platform>
//!     --version <version> --file <download> --out <dir>
//!     [--days <1-14, default 7>] [--serial <n>] [--min-version <version>]
//! yapp-update verify --manifest <file> --sig <file> --key <base64> [--next-key <base64>]
//!     [--source <https base>] [--file <download>]
//! ```
//!
//! A key file is the PKCS#8 key in base64 under a comment line. `-` reads it from stdin
//! instead, so it can come straight from a password manager and never touch the disk.
//! `sign` checks what it wrote with the app's own verifier ([`yapp_updater::verify`])
//! before it writes anything.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};
use time::OffsetDateTime;
use yapp_updater::{
    Channel, MAX_DOWNLOAD_BYTES, MAX_LIFETIME, Manifest, Platform, PublicKey, Sha256, TrustedKeys,
    UpdateSource, Version, verify,
};

/// The first line of a key file.
const KEY_HEADER: &str = "# YAPP update signing key (ed25519, PKCS#8, base64). Keep it offline: never on a server, in CI or in the repository.";

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yapp-update: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<()> {
    match args.split_first() {
        Some((cmd, [file])) if cmd == "keygen" => keygen(Path::new(file)),
        Some((cmd, [file])) if cmd == "public-key" => {
            println!("{}", public_of(&read_key(file)?));
            Ok(())
        }
        Some((cmd, rest)) if cmd == "sign" => sign(&Flags::parse(rest, SIGN_FLAGS)?),
        Some((cmd, rest)) if cmd == "verify" => check(&Flags::parse(rest, VERIFY_FLAGS)?),
        _ => Err(
            "usage: yapp-update keygen|public-key|sign|verify … (see the source's header)".into(),
        ),
    }
}

const SIGN_FLAGS: &[&str] = &[
    "key",
    "expect-key",
    "next-key",
    "source",
    "channel",
    "platform",
    "version",
    "file",
    "out",
    "days",
    "serial",
    "min-version",
];
const VERIFY_FLAGS: &[&str] = &["manifest", "sig", "key", "next-key", "source", "file"];

/// `--name value` pairs, each name one of those allowed.
struct Flags(BTreeMap<String, String>);

impl Flags {
    fn parse(args: &[String], allowed: &[&str]) -> Result<Flags> {
        let mut flags = BTreeMap::new();
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            let name = flag
                .strip_prefix("--")
                .filter(|n| allowed.contains(n))
                .ok_or_else(|| format!("unknown argument {flag}"))?;
            let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
            if flags.insert(name.to_owned(), value.clone()).is_some() {
                return Err(format!("{flag} given twice"));
            }
        }
        Ok(Flags(flags))
    }

    fn get(&self, name: &str) -> Result<&str> {
        self.opt(name).ok_or_else(|| format!("--{name} is needed"))
    }

    fn opt(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }
}

fn keygen(file: &Path) -> Result<()> {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
        .map_err(|_| "the system's random source failed")?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| "a key it just made")?;
    let text = format!("{KEY_HEADER}\n{}\n", STANDARD.encode(pkcs8.as_ref()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(file).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} already exists", file.display()),
        _ => format!("{}: {e}", file.display()),
    })?;
    std::io::Write::write_all(&mut out, text.as_bytes())
        .and_then(|()| out.sync_all())
        .map_err(|e| format!("{}: {e}", file.display()))?;
    println!("{}", public_of(&pair));
    Ok(())
}

/// The key in `source`: a file only its owner can read, or `-` for stdin.
fn read_key(source: &str) -> Result<Ed25519KeyPair> {
    let mut text = String::new();
    if source == "-" {
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| format!("reading the key from stdin: {e}"))?;
    } else {
        let path = Path::new(source);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(path)
                .map_err(|e| format!("{source}: {e}"))?
                .permissions()
                .mode();
            if mode & 0o077 != 0 {
                return Err(format!(
                    "{source} can be read by others: it must be 0600 (chmod 600 {source})"
                ));
            }
        }
        text = std::fs::read_to_string(path).map_err(|e| format!("{source}: {e}"))?;
    }
    let encoded: String = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(str::trim)
        .collect();
    let pkcs8 = STANDARD
        .decode(encoded)
        .map_err(|_| "the key isn't base64".to_owned())?;
    Ed25519KeyPair::from_pkcs8(&pkcs8).map_err(|_| "the key isn't an ed25519 PKCS#8 key".into())
}

fn public_of(pair: &Ed25519KeyPair) -> String {
    STANDARD.encode(pair.public_key().as_ref())
}

/// The keys the app trusts: `--key` (or `--expect-key`) and `--next-key`.
fn trusted(current: &str, next: Option<&str>) -> Result<TrustedKeys> {
    let key =
        |text: &str| PublicKey::from_base64(text).map_err(|_| format!("{text} isn't a public key"));
    Ok(TrustedKeys::new(key(current)?, next.map(key).transpose()?))
}

fn source(text: &str) -> Result<UpdateSource> {
    if !text.ends_with('/') {
        return Err("--source must end with /".into());
    }
    UpdateSource::new(text).map_err(|e| format!("--source: {e}"))
}

/// A word the manifest spells as a JSON string (`beta`, `macos-aarch64`).
fn named<T: serde::de::DeserializeOwned>(flag: &str, text: &str) -> Result<T> {
    serde_json::from_value(Value::String(text.to_owned()))
        .map_err(|_| format!("--{flag}: {text} isn't one the app knows"))
}

/// The size and SHA-256 (hex) of `file`.
fn measure(file: &Path) -> Result<(u64, String)> {
    let mut f = std::fs::File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = vec![0; 1 << 16];
    let mut size = 0u64;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", file.display()))?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
        size += n as u64;
    }
    let hex = digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((size, hex))
}

fn sign(f: &Flags) -> Result<()> {
    let pair = read_key(f.get("key")?)?;
    let public = public_of(&pair);
    let expect = f.get("expect-key")?;
    let next = f.opt("next-key");
    if public != expect && Some(public.as_str()) != next {
        return Err(format!(
            "this key ({public}) isn't the key the app trusts (--expect-key, --next-key)"
        ));
    }
    let keys = trusted(expect, next)?;
    let base = f.get("source")?;
    let src = source(base)?;
    let channel: Channel = named("channel", f.get("channel")?)?;
    let platform: Platform = named("platform", f.get("platform")?)?;
    let version: Version = f
        .get("version")?
        .parse()
        .map_err(|e| format!("--version: {e}"))?;
    let min_version: Option<Version> = f
        .opt("min-version")
        .map(|v| v.parse().map_err(|e| format!("--min-version: {e}")))
        .transpose()?;
    let days: i64 = f
        .opt("days")
        .unwrap_or("7")
        .parse()
        .map_err(|_| "--days: a whole number".to_owned())?;
    if !(1..=MAX_LIFETIME.whole_days()).contains(&days) {
        return Err(format!(
            "--days {days}: a manifest may live at most {} days",
            MAX_LIFETIME.whole_days()
        ));
    }
    let file = PathBuf::from(f.get("file")?);
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| {
            n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
        .ok_or("--file: name it with letters, digits, '.', '_' and '-' only")?;
    let (size, sha256) = measure(&file)?;
    if size == 0 || size > MAX_DOWNLOAD_BYTES {
        return Err(format!("--file is {size} bytes: empty, or over the limit"));
    }
    let issued = OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .map_err(|e| e.to_string())?;
    let serial: u64 = match f.opt("serial") {
        Some(s) => s
            .parse()
            .map_err(|_| "--serial: a whole number".to_owned())?,
        // The time it's signed: higher than any before it, with nothing to remember.
        None => u64::try_from(issued.unix_timestamp()).map_err(|_| "the clock is before 1970")?,
    };
    let rfc = |t: OffsetDateTime| {
        t.format(&time::format_description::well_known::Rfc3339)
            .map_err(|e| e.to_string())
    };
    let url = format!("{base}downloads/{name}");
    let mut fields = json!({
        "channel": f.get("channel")?,
        "platform": f.get("platform")?,
        "version": version.to_string(),
        "serial": serial,
        "issued": rfc(issued)?,
        "expires": rfc(issued + time::Duration::days(days))?,
        "url": url,
        "size": size,
        "sha256": sha256,
    });
    if let Some(min) = &min_version {
        fields["min_version"] = Value::String(min.to_string());
    }
    let mut bytes = serde_json::to_vec_pretty(&fields).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    let sig = STANDARD.encode(pair.sign(&bytes).as_ref());

    // Read back as the app reads it, before anything is written.
    let manifest =
        verify(&bytes, &sig, &keys).map_err(|e| format!("the app wouldn't read it: {e}"))?;
    let expected = Sha256::from_hex(&sha256).ok_or("a SHA-256 it just made")?;
    if manifest.channel != channel
        || manifest.platform != platform
        || manifest.version != version
        || manifest.size != size
        || manifest.sha256 != expected
        || !src.contains(&manifest.url)
    {
        return Err("the manifest read back differs from what was signed".into());
    }

    let dir = Path::new(f.get("out")?).join(f.get("channel")?);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let json = dir.join(format!("{}.json", f.get("platform")?));
    let sig_file = dir.join(format!("{}.json.sig", f.get("platform")?));
    std::fs::write(&json, &bytes).map_err(|e| format!("{}: {e}", json.display()))?;
    std::fs::write(&sig_file, format!("{sig}\n"))
        .map_err(|e| format!("{}: {e}", sig_file.display()))?;
    println!(
        "signed {} {} {version}, serial {serial}",
        f.get("channel")?,
        f.get("platform")?
    );
    println!("  manifest  {}", json.display());
    println!("  signature {}", sig_file.display());
    println!("  download  {url}");
    Ok(())
}

/// `verify`: a manifest and its signature as the app would read them, and (given) that
/// its download is under the source and is `--file`.
fn check(f: &Flags) -> Result<()> {
    let keys = trusted(f.get("key")?, f.opt("next-key"))?;
    let path = f.get("manifest")?;
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let sig_path = f.get("sig")?;
    let sig = std::fs::read_to_string(sig_path).map_err(|e| format!("{sig_path}: {e}"))?;
    let manifest: Manifest = verify(&bytes, sig.trim_end(), &keys)
        .map_err(|e| format!("not signed by the app's key, or not well formed: {e}"))?;
    if OffsetDateTime::now_utc() >= manifest.expires {
        return Err(format!("it expired at {}", manifest.expires));
    }
    if let Some(base) = f.opt("source")
        && !source(base)?.contains(&manifest.url)
    {
        return Err(format!("its download {} isn't under {base}", manifest.url));
    }
    if let Some(file) = f.opt("file") {
        let (size, sha256) = measure(Path::new(file))?;
        if size != manifest.size {
            return Err(format!(
                "{file} is {size} bytes; the manifest says {}",
                manifest.size
            ));
        }
        if Sha256::from_hex(&sha256) != Some(manifest.sha256) {
            return Err(format!("{file}'s SHA-256 isn't the manifest's"));
        }
    }
    println!(
        "ok: {:?} {:?} {}, serial {}, expires {}",
        manifest.channel, manifest.platform, manifest.version, manifest.serial, manifest.expires
    );
    Ok(())
}
