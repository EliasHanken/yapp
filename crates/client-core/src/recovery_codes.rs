//! Recovery codes as the app holds them (beta slice 4): handed over once, in a value that
//! can't be copied (no `Clone`) or printed (`Debug` redacts), so they live only as long
//! as the screen that shows them. Dropping it overwrites the text before the memory is
//! freed, as far as safe Rust can.

/// An account's recovery codes, as people read them (`yapp_r_7KQ2-M9XD-…`).
pub struct RecoveryCodes(Vec<String>);

impl RecoveryCodes {
    /// The codes as the server sent them.
    pub fn new(codes: Vec<String>) -> RecoveryCodes {
        RecoveryCodes(codes)
    }

    /// The codes, to show.
    pub fn shown(&self) -> &[String] {
        &self.0
    }

    /// The codes one per line, to copy or save.
    pub fn as_text(&self) -> String {
        let mut text = self.0.join("\n");
        text.push('\n');
        text
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for RecoveryCodes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RecoveryCodes(<{} redacted>)", self.0.len())
    }
}

impl Drop for RecoveryCodes {
    fn drop(&mut self) {
        for code in &mut self.0 {
            // Same length, so it's written over in place.
            let blank = "0".repeat(code.len());
            code.replace_range(.., &blank);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_never_printed() {
        let codes = RecoveryCodes::new(vec!["yapp_r_AAAA-BBBB-CCCC-DDDD".into()]);
        assert_eq!(format!("{codes:?}"), "RecoveryCodes(<1 redacted>)");
        assert_eq!(codes.as_text(), "yapp_r_AAAA-BBBB-CCCC-DDDD\n");
    }
}
