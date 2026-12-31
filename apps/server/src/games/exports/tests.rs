#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::GzEncoder;
use yapp_web_game::package::Package;
use yapp_web_game::page::RULES;

use super::*;

const PAGE: (&str, &[u8]) = ("index.html", b"<p>hello");

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut to = GzEncoder::new(Vec::new(), Compression::fast());
    to.write_all(bytes).unwrap();
    to.finish().unwrap()
}

fn folder(files: &[(&str, &[u8])]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    dir
}

fn packs(files: &[(&str, &[u8])]) -> Package {
    let packed = pack(folder(files).path(), &RULES, NoUse::Refuse).unwrap();
    Package::read(packed.bytes, &RULES).unwrap()
}

/// Why a game with these files, and a page, isn't taken.
fn refuses(files: &[(&str, &[u8])]) -> String {
    let files = [&[PAGE], files].concat();
    match pack(folder(&files).path(), &RULES, NoUse::Refuse) {
        Ok(_) => panic!("taken: {:?}", files.iter().map(|f| f.0).collect::<Vec<_>>()),
        Err(e) => format!("{e:#}"),
    }
}

#[test]
fn unitys_default_is_unpacked_and_keeps_its_names() {
    let game = packs(&[
        PAGE,
        ("Build/a.loader.js", b"load"),
        ("Build/a.framework.js.gz", &gz(b"frame")),
        ("Build/a.data.gz", &gz(b"")),
        ("Build/a.wasm.GZ", &gz(b"\0asm")),
    ]);
    for (name, bytes) in [
        ("Build/a.loader.js", &b"load"[..]),
        ("Build/a.framework.js.gz", b"frame"),
        ("Build/a.data.gz", b""),
        ("Build/a.wasm.GZ", b"\0asm"),
    ] {
        assert_eq!(game.file(name), Some(bytes), "{name}");
    }
    assert_eq!(game.file("Build/a.framework.js"), None);
}

#[test]
fn several_gzip_files_in_one_are_all_unpacked() {
    let two = [gz(b"one "), gz(b"two")].concat();
    assert_eq!(
        packs(&[PAGE, ("a.js.gz", &two)]).file("a.js.gz"),
        Some(&b"one two"[..])
    );
}

#[test]
fn unitys_fallback_files_are_taken_as_they_are() {
    let packed = gz(b"frame");
    let game = packs(&[PAGE, ("Build/a.js.unityweb", &packed)]);
    assert_eq!(game.file("Build/a.js.unityweb"), Some(&packed[..]));
}

#[test]
fn brotli_is_refused_with_the_setting_to_change() {
    let why = refuses(&[("Build/a.wasm.br", b"x"), ("Build/a.exe", b"x")]);
    assert!(why.starts_with("Build/a.wasm.br is packed"), "{why}");
    assert!(why.contains("Compression Format: Gzip"), "{why}");
}

#[test]
fn a_file_of_no_use_stops_the_adding_with_its_name() {
    let files = [
        PAGE,
        (".DS_Store", b"x"),
        (NOTE, b"x"),
        ("tool.exe", b"x"),
        ("b.psd", b"x"),
    ];
    let why = refuses(&files[1..]);
    assert!(why.contains("can't use b.psd, tool.exe: "), "{why}");
    let packed = pack(folder(&files).path(), &RULES, NoUse::LeaveOut).unwrap();
    assert_eq!(packed.files, 1);
    assert_eq!(packed.left_out, [".DS_Store", "b.psd", "tool.exe"]);

    let many: Vec<_> = (0..NAMED + 3).map(|i| format!("{i:02}.exe")).collect();
    let many: Vec<(&str, &[u8])> = many.iter().map(|f| (f.as_str(), &b"x"[..])).collect();
    let why = refuses(&many);
    assert!(why.contains("09.exe, 3 more: "), "{why}");
}

#[test]
fn unpacking_stops_at_the_limit() {
    const MB: usize = 1024 * 1024;
    let rules = Rules {
        max_bytes: MB as u64,
        ..RULES
    };
    let too_large = |files: &[(&str, &[u8])]| {
        let files = [&[PAGE], files].concat();
        let e = pack(folder(&files).path(), &rules, NoUse::Refuse).err();
        let why = e.unwrap().to_string();
        assert!(why.contains("at most 1 MB, counted unpacked"), "{why}");
    };
    // It breaks off long after the limit: whoever read on would say that instead.
    let mut bomb = gz(&vec![0; 8 * MB]);
    bomb.truncate(bomb.len() - 1000);
    assert!(bomb.len() < MB / 8, "small as it is: {}", bomb.len());
    too_large(&[("a.data.gz", &bomb)]);
    // All together, and not each by itself.
    let half = gz(&vec![0; MB / 2]);
    too_large(&[("a.data.gz", &half), ("b.data.gz", &half)]);
    too_large(&[("a.data.gz", &[&half[..], &half, &half].concat())]);
    // What unpacks to nothing counts as it's read, all together too.
    let nothing = gz(b"");
    let nothings = nothing.repeat(MB * 2 / 3 / nothing.len());
    let one = folder(&[PAGE, ("a.data.gz", &nothings)]);
    assert!(pack(one.path(), &rules, NoUse::Refuse).is_ok());
    too_large(&[("a.data.gz", &nothings), ("b.data.gz", &nothings)]);
}

#[test]
fn a_broken_gzip_file_is_refused_by_name() {
    let whole = gz(b"a page's own words");
    let mut says_less = whole.clone();
    let size = says_less.len() - 4;
    says_less[size] -= 1;
    let mut changed = whole.clone();
    changed[size - 4] ^= 1;
    let and_more = [&whole[..], b"more"].concat();
    let mut broken = vec![b"no gzip".to_vec(), says_less, changed, and_more];
    broken.extend((0..whole.len()).map(|cut| whole[..cut].to_vec()));
    for bytes in broken {
        let why = refuses(&[("js/a.js.gz", &bytes)]);
        assert!(
            why.starts_with("js/a.js.gz is broken"),
            "{why}, of {bytes:?}"
        );
    }
}

#[test]
fn a_packed_file_in_a_packed_one_is_refused() {
    let twice = gz(&gz(b"x"));
    for name in ["a.js.gz", "a.js.gz.gz"] {
        let why = refuses(&[(name, &twice)]);
        assert_eq!(
            why,
            format!("{name} is packed twice: pack it only once, or not at all")
        );
    }
}

#[test]
fn two_files_with_one_name_once_unpacked_are_refused() {
    let packed = gz(b"other");
    let why = refuses(&[("a.js", b"x"), ("a.js.gz", &packed)]);
    assert!(why.starts_with("a.js and a.js.gz differ only"), "{why}");
    let why = refuses(&[("js/A.js", b"x"), ("js/a.JS.gz", &packed)]);
    assert!(why.starts_with("js/A.js and js/a.JS.gz"), "{why}");
    // Not every disk keeps these two apart, so by their names alone.
    let two = ["A.js", "a.js"].map(str::to_owned);
    assert!(no_two_alike(&two).is_err());
    let apart = ["a.js", "a.json.gz", "b/a.js"].map(str::to_owned);
    assert!(no_two_alike(&apart).is_ok());
}

#[test]
fn many_small_files_are_refused() {
    let names: Vec<_> = (0..RULES.max_files).map(|i| format!("{i}.js.gz")).collect();
    let packed = gz(b"");
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &packed[..])).collect();
    let why = refuses(&files);
    assert!(why.contains("at most 2000 files"), "{why}");
}

#[cfg(unix)]
#[test]
fn a_link_to_a_packed_file_isnt_followed() {
    let secret = folder(&[("a.js.gz", &gz(b"secret"))]);
    let game = folder(&[PAGE]);
    let link = game.path().join("a.js.gz");
    std::os::unix::fs::symlink(secret.path().join("a.js.gz"), link).unwrap();
    let packed = pack(game.path(), &RULES, NoUse::Refuse).unwrap();
    assert_eq!((packed.files, packed.left_out.len()), (1, 1));
    assert!(!packed.bytes.windows(6).any(|w| w == b"secret"));
}

/// A gzip file may name the file that was packed in it. Nobody asks it.
#[test]
fn the_name_inside_a_gzip_file_counts_for_nothing() {
    let mut to = flate2::GzBuilder::new()
        .filename("../../etc/passwd")
        .write(Vec::new(), Compression::fast());
    to.write_all(b"x").unwrap();
    let packed = to.finish().unwrap();
    let game = packs(&[PAGE, ("a.js.gz", &packed)]);
    assert_eq!(game.file("a.js.gz"), Some(&b"x"[..]));
    assert_eq!(game.file("../../etc/passwd"), None);
}

#[test]
fn a_name_unity_took_from_a_folder_says_so() {
    let why = refuses(&[("Build/my game.loader.js", b"x")]);
    assert!(why.contains("after the folder you build into"), "{why}");
}

#[test]
fn a_folder_without_a_page_says_what_to_name() {
    let none = folder(&[("game.html", b"x")]);
    let e = pack(none.path(), &RULES, NoUse::Refuse).err().unwrap();
    assert!(e.to_string().starts_with("there is no index.html in "));
}

#[test]
fn a_godot_game_with_threads_is_refused_with_the_setting() {
    let page = |threads| format!("<script>\nconst GODOT_THREADS_ENABLED = {threads};\n");
    let with = folder(&[("index.html", page(true).as_bytes())]);
    let e = pack(with.path(), &RULES, NoUse::Refuse).err().unwrap();
    assert!(e.to_string().contains("Thread Support: off"), "{e}");
    packs(&[("index.html", page(false).as_bytes()), ("index.pck", b"x")]);
}
