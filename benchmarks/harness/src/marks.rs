//! `YAPP_MARK <name> <ns_since_process_start>` lines that apps print on stdout.

/// Parse one stdout line. Anything that is not exactly a mark returns `None`.
pub fn parse_mark(line: &str) -> Option<(String, u64)> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "YAPP_MARK" {
        return None;
    }
    let name = parts.next()?;
    let ns = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((name.to_owned(), ns))
}
