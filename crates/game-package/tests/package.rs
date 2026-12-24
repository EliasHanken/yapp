//! Packing a folder, and reading a package that somebody may have tampered with.
#![allow(clippy::unwrap_used)]

use std::fs;

use yapp_game_package::{Error, Package, Rules, digest, pack};

/// A kind of game made up for these tests.
const RULES: Rules = Rules {
    start: "index.html",
    max_bytes: 1024 * 1024,
    max_files: 20,
    takes: |name| {
        name == "LICENSE"
            || [".html", ".js", ".bin"]
                .iter()
                .any(|end| name.ends_with(end))
    },
};

fn folder(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    dir
}

/// A package with this list, whatever it says, and these contents.
fn made_up(list: &str, contents: &[u8]) -> Vec<u8> {
    let length = u32::try_from(list.len()).unwrap().to_le_bytes();
    [b"YAPPGM1\n", &length[..], list.as_bytes(), contents].concat()
}

#[test]
fn a_game_gets_the_files_by_their_names() {
    let files: &[(&str, &[u8])] = &[
        ("index.html", b"<p>hello"),
        ("js/play.js", b"1"),
        ("empty.js", b""),
        ("LICENSE", b"MIT"),
    ];
    let packed = pack(folder(files).path(), &RULES).unwrap();
    assert_eq!((packed.files, packed.left_out), (4, vec![]));
    let package = Package::read(packed.bytes, &RULES).unwrap();
    for (name, bytes) in files {
        assert_eq!(package.file(name), Some(*bytes), "{name}");
    }
}

#[test]
fn no_other_name_leads_anywhere() {
    let game = folder(&[("index.html", b"x"), ("js/play.js", b"1")]);
    let package = Package::read(pack(game.path(), &RULES).unwrap().bytes, &RULES).unwrap();
    for name in [
        "",
        "/",
        "/index.html",
        "INDEX.HTML",
        "js",
        "js/",
        "js/../index.html",
        "./index.html",
        "js\\play.js",
        "js%2fplay.js",
        "/etc/hosts",
        "../../etc/hosts",
    ] {
        assert_eq!(package.file(name), None, "{name:?}");
    }
}

#[test]
fn what_a_game_has_no_use_for_stays_out_and_is_named() {
    let game = folder(&[
        ("index.html", b"x"),
        ("Rakefile", b"x"),
        (".git/config", b"x"),
        ("js/.hidden.js", b"x"),
        ("tool.exe", b"x"),
    ]);
    let packed = pack(game.path(), &RULES).unwrap();
    assert_eq!(packed.files, 1);
    assert_eq!(
        packed.left_out,
        [".git", "Rakefile", "js/.hidden.js", "tool.exe"]
    );
}

#[cfg(unix)]
#[test]
fn a_link_is_never_followed() {
    let secret = folder(&[("secret.txt", b"secret")]);
    let game = folder(&[("index.html", b"x")]);
    let to = |name: &str| game.path().join(name);
    std::os::unix::fs::symlink(secret.path().join("secret.txt"), to("one.txt")).unwrap();
    std::os::unix::fs::symlink(secret.path(), to("all")).unwrap();
    let packed = pack(game.path(), &RULES).unwrap();
    assert_eq!((packed.files, packed.left_out.len()), (1, 2));
    assert!(!packed.bytes.windows(6).any(|w| w == b"secret"));
}

#[test]
fn the_same_files_make_the_same_package() {
    let files: &[(&str, &[u8])] = &[("b.js", b"2"), ("index.html", b"x"), ("a/c.js", b"3")];
    let mut other = files.to_vec();
    other.reverse();
    let one = pack(folder(files).path(), &RULES).unwrap().bytes;
    let two = pack(folder(&other).path(), &RULES).unwrap().bytes;
    assert_eq!(digest(&one), digest(&two));
}

#[test]
fn a_folder_that_makes_no_game_is_refused() {
    let none = folder(&[("start.html", b"x")]);
    assert!(matches!(
        pack(none.path(), &RULES),
        Err(Error::NoStart("index.html"))
    ));
    let odd = folder(&[("index.html", b"x"), ("a b.js", b"x")]);
    assert!(matches!(pack(odd.path(), &RULES), Err(Error::Name(name)) if name == "a b.js"));
    let many = folder(&[("index.html", b"x")]);
    for i in 0..RULES.max_files {
        fs::write(many.path().join(format!("{i}.js")), "").unwrap();
    }
    assert!(matches!(
        pack(many.path(), &RULES),
        Err(Error::TooManyFiles(20))
    ));
    // Holes take no room on the disk, but count.
    let large = folder(&[("index.html", b"x"), ("large.bin", b"")]);
    let file = fs::File::options()
        .write(true)
        .open(large.path().join("large.bin"));
    file.unwrap().set_len(RULES.max_bytes).unwrap();
    assert!(matches!(
        pack(large.path(), &RULES),
        Err(Error::TooLarge(_))
    ));
}

#[test]
fn a_package_that_says_something_untrue_is_refused() {
    let start = r#"{"name":"index.html","size":1}"#;
    let list = |rest: &str| format!("[{start}{rest}]");
    assert!(Package::read(made_up(&list(""), b"x"), &RULES).is_ok());
    for (list, contents, why) in [
        (list(""), &b""[..], "less than it says"),
        (list(""), b"xy", "more than it says"),
        (
            list(r#",{"name":"a.js","size":18446744073709551615}"#),
            b"x",
            "a size that runs over",
        ),
        (list(&format!(",{start}")), b"xx", "a name twice"),
        ("[]".into(), b"", "no start"),
        ("{}".into(), b"", "no list"),
        (
            list(r#",{"name":"../a.js","size":0}"#),
            b"x",
            "a name that climbs out",
        ),
        (
            list(r#",{"name":"a.exe","size":0}"#),
            b"x",
            "a kind this game has no use for",
        ),
    ] {
        assert!(
            Package::read(made_up(&list, contents), &RULES).is_err(),
            "{why}"
        );
    }
    let whole = made_up(&list(""), b"x");
    for cut in 0..whole.len() {
        assert!(
            Package::read(whole[..cut].to_vec(), &RULES).is_err(),
            "cut at {cut}"
        );
    }
    let mut long = whole.clone();
    long[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Package::read(long, &RULES).is_err());
}

#[test]
fn only_the_approved_package_is_taken() {
    let game = folder(&[("index.html", b"x")]);
    let bytes = pack(game.path(), &RULES).unwrap().bytes;
    let (approved, size) = (digest(&bytes), bytes.len() as u64);
    // What comes after it is left for the next to read.
    let sent = [&bytes[..], b"show"].concat();
    let mut from = &sent[..];
    assert!(Package::receive(&mut from, size, &approved, &RULES).is_ok());
    assert_eq!(from, b"show");

    let receive = |bytes: &[u8], size| Package::receive(bytes, size, &approved, &RULES);
    let mut changed = bytes.clone();
    *changed.last_mut().unwrap() = b'y';
    assert!(matches!(receive(&changed, size), Err(Error::OtherDigest)));
    assert!(matches!(receive(&bytes[1..], size), Err(Error::Io(_))));
    let large = RULES.max_bytes + 1;
    assert!(matches!(receive(&bytes, large), Err(Error::TooLarge(_))));
}
