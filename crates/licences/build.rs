//! Packs `built-in.txt` and the texts it names into one piece, for the system that's built for.
//! What it holds is at [`pack`]; `src/lib.rs` reads it.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

use flate2::{Compression, write::DeflateEncoder};

fn main() {
    let here = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it"));
    let system = env::var("CARGO_CFG_TARGET_OS").expect("cargo sets it");
    for path in ["build.rs", "built-in.txt", "by-hand", "texts"] {
        println!("cargo::rerun-if-changed={path}");
    }
    fs::write(out.join("licences.bin"), pack(&here, &system)).expect("OUT_DIR can be written to");
}

/// The lines of `built-in.txt` with something for `system`, each text in them a number from 0,
/// then an empty line, then the texts in that order, each ended by a zero byte.
fn pack(here: &Path, system: &str) -> Vec<u8> {
    let list = read(&here.join("built-in.txt"));
    let mut texts = BTreeMap::new();
    let mut rows = Vec::new();
    for line in list.lines().filter(|line| !line.starts_with('#')) {
        let mut fields: Vec<&str> = line.split('|').map(str::trim).collect();
        let [.., places, _, _, _, names] = fields[..] else {
            panic!("built-in.txt: {line}")
        };
        let places = places
            .split(' ')
            .filter_map(|place| place.strip_suffix(system)?.strip_suffix('-'));
        let places = places.collect::<Vec<_>>().join(" ");
        if places.is_empty() {
            continue;
        }
        let paths: Vec<PathBuf> = names.split(' ').map(|name| path_of(here, name)).collect();
        for path in &paths {
            texts.entry(path.clone()).or_insert_with(|| read(path));
        }
        let last = fields.len() - 1;
        fields[last - 4] = &places;
        fields.pop();
        rows.push((fields.join("|"), paths));
    }
    // Alike beside alike, which packs best: most differ only in a name or two.
    let mut order: Vec<(&PathBuf, &String)> = texts.iter().collect();
    order.sort_by_key(|(_, text)| (text.len(), *text));
    let number = |path: &PathBuf| order.iter().position(|(other, _)| *other == path);
    let mut whole = String::new();
    for (fields, paths) in &rows {
        let numbers: Vec<String> = paths
            .iter()
            .filter_map(number)
            .map(|number| number.to_string())
            .collect();
        whole.push_str(&format!("{fields}|{}\n", numbers.join(" ")));
    }
    whole.push('\n');
    for (_, text) in &order {
        whole.push_str(text);
        whole.push('\0');
    }
    let mut packed = DeflateEncoder::new(Vec::new(), Compression::best());
    packed
        .write_all(whole.as_bytes())
        .expect("memory can be written to");
    packed.finish().expect("memory can be written to")
}

/// A text is a file in `texts/`, or a path in the repository.
fn path_of(here: &Path, name: &str) -> PathBuf {
    if name.len() == 16 && name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return here.join("texts").join(format!("{name}.txt"));
    }
    let path = here.join("../..").join(name);
    println!("cargo::rerun-if-changed={}", path.display());
    path
}

/// A checkout on Windows may have other line ends.
fn read(path: &Path) -> String {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.replace("\r\n", "\n")
}
