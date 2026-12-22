//! Names of files people send each other.

use crate::text::without_hidden_characters;

/// Longest stored file name, in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;

/// A file name safe to store and show: no directories, hidden characters (control,
/// direction and zero-width ones: [`has_hidden_characters`](crate::has_hidden_characters))
/// or surrounding spaces; at most [`MAX_FILE_NAME_BYTES`], cut before its extension;
/// "file" if nothing is left.
pub fn clean_file_name(input: &str) -> String {
    let last = input.rsplit(['/', '\\']).next().unwrap_or_default();
    let kept = without_hidden_characters(last);
    match shortened(kept.trim()).as_str() {
        "" | "." | ".." => "file".to_owned(),
        name => name.to_owned(),
    }
}

/// `name`, as a file from somebody else is called on this disk: [`clean_file_name`],
/// whichever server it came from, and nothing a system would read as something else than
/// it shows. The same everywhere, since files move between computers.
///
/// - Blanks are one space, so none push the extension out of sight.
/// - What Windows doesn't allow is `_`; after a `:` it would even be another file's
///   hidden part.
/// - No dots or spaces at the end, which Windows drops.
/// - Windows' device names (`CON`, `nul.txt`) get a `_` in front.
pub fn file_name_on_disk(name: &str) -> String {
    let mut on_disk = String::new();
    for c in clean_file_name(name).chars() {
        match c {
            c if is_blank(c) => {
                if !on_disk.ends_with(' ') {
                    on_disk.push(' ');
                }
            }
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => on_disk.push('_'),
            c => on_disk.push(c),
        }
    }
    if is_windows_device(&on_disk) {
        on_disk.insert(0, '_');
    }
    let shortened = shortened(&on_disk);
    match shortened.trim_start().trim_end_matches(['.', ' ']) {
        "" => "file".to_owned(),
        name => name.to_owned(),
    }
}

/// `name` in at most [`MAX_FILE_NAME_BYTES`], cut before its extension if it has one of
/// an ordinary length.
fn shortened(name: &str) -> String {
    const LONGEST_EXTENSION: usize = 32;
    if name.len() <= MAX_FILE_NAME_BYTES {
        return name.to_owned();
    }
    let extension = name
        .rfind('.')
        .map(|dot| &name[dot..])
        .filter(|extension| extension.len() <= LONGEST_EXTENSION)
        .unwrap_or_default();
    let cut = name.floor_char_boundary(MAX_FILE_NAME_BYTES - extension.len());
    format!("{}{extension}", name[..cut].trim_end())
}

/// White space, and the letters and symbols that show nothing.
fn is_blank(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\u{115F}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{FFA0}'
        )
}

/// Whether Windows takes `name` for a device, with any extension or none.
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim().to_ascii_uppercase();
    if let Some(port) = stem.strip_prefix("COM").or(stem.strip_prefix("LPT")) {
        let mut port = port.chars();
        return matches!(port.next(), Some('0'..='9' | '¹' | '²' | '³')) && port.next().is_none();
    }
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    )
}
