//! Bench modes. The page runs the workload (requestAnimationFrame timing) and reports
//! through `bench_report`; this writes the JSON `yapp-bench` reads.

use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Scroll,
    Switch,
}

impl Mode {
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Option<Mode> {
        args.into_iter().find_map(|a| match a.as_str() {
            "--bench-scroll" => Some(Mode::Scroll),
            "--bench-switch" => Some(Mode::Switch),
            _ => None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Scroll => "scroll",
            Mode::Switch => "switch",
        }
    }
}

const MAX_FIELDS: usize = 64;

/// The result object: identifying fields first, then the page's fields that are
/// finite numbers with `[A-Za-z0-9_]{1,64}` keys. The page is untrusted input and
/// cannot override the identifying fields.
pub fn build(mode: Mode, report: &Map<String, Value>) -> Map<String, Value> {
    let mut obj = Map::new();
    obj.insert("schema".into(), 1.into());
    obj.insert("toolkit".into(), "tauri".into());
    obj.insert("mode".into(), mode.name().into());
    obj.insert(
        "profile".into(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .into(),
    );
    for (k, v) in report.iter().take(MAX_FIELDS) {
        let key_ok = !k.is_empty()
            && k.len() <= 64
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if key_ok && v.as_f64().is_some_and(f64::is_finite) && !obj.contains_key(k) {
            obj.insert(k.clone(), v.clone());
        }
    }
    obj
}

/// Write to `YAPP_BENCH_OUT` (stdout if unset).
pub fn write(mode: Mode, report: &Map<String, Value>) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(&Value::Object(build(mode, report)))?;
    match std::env::var_os("YAPP_BENCH_OUT") {
        Some(p) => std::fs::write(p, text),
        None => {
            println!("{text}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn report_keeps_only_finite_numbers_under_safe_keys() {
        let page: Map<String, Value> = serde_json::from_str(
            r#"{"frame_p95_ms": 8.3, "toolkit": 1, "note": "x", "bad key": 2, "n": null}"#,
        )
        .unwrap();
        let out = build(Mode::Scroll, &page);
        assert_eq!(out["frame_p95_ms"], 8.3);
        assert_eq!(
            out["toolkit"], "tauri",
            "the page cannot override identity fields"
        );
        assert_eq!(out["mode"], "scroll");
        for k in ["note", "bad key", "n"] {
            assert!(!out.contains_key(k), "{k}");
        }
    }

    #[test]
    fn modes_from_flags() {
        let a = |v: &[&str]| Mode::from_args(v.iter().map(|s| s.to_string()));
        assert_eq!(a(&["x", "--bench-scroll"]), Some(Mode::Scroll));
        assert_eq!(a(&["x", "--bench-switch"]), Some(Mode::Switch));
        assert_eq!(a(&["x"]), None);
    }
}
