//! Channel views kept across switches, as the Tauri prototype does (`commands.rs`
//! `channel_open`): a revisited channel is refreshed, not rebuilt, so both prototypes pay
//! the same cost in the channel-switch benchmark (ADR-0008).

use std::collections::HashMap;
use std::hash::Hash;

/// The view for `key`: the cached one, refreshed, or a newly opened one. The view leaves
/// the cache (the list owns it while it is shown); put it back with `insert` on leaving.
/// A view whose refresh fails is dropped and the error returned.
pub fn take_or_open<K: Hash + Eq, V, E>(
    cache: &mut HashMap<K, V>,
    key: K,
    open: impl FnOnce() -> Result<V, E>,
    refresh: impl FnOnce(&mut V) -> Result<(), E>,
) -> Result<V, E> {
    match cache.remove(&key) {
        Some(mut view) => {
            refresh(&mut view)?;
            Ok(view)
        }
        None => open(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisited_views_are_refreshed_not_reopened() {
        let mut cache: HashMap<u8, Vec<&str>> = HashMap::new();
        let mut opened = 0;
        let open = |opened: &mut i32| {
            *opened += 1;
            Ok::<_, ()>(vec!["fresh"])
        };
        // First visit opens.
        let v = take_or_open(&mut cache, 1, || open(&mut opened), |_| Ok(())).unwrap();
        assert_eq!((v, opened), (vec!["fresh"], 1));
        // Put it back on leaving; the next visit refreshes the cached view.
        cache.insert(1, vec!["cached"]);
        let v = take_or_open(
            &mut cache,
            1,
            || open(&mut opened),
            |v| {
                v.push("refreshed");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!((v, opened), (vec!["cached", "refreshed"], 1));
        assert!(
            cache.is_empty(),
            "the active view is owned by the list, not the cache"
        );
        // A failed refresh drops the stale view and reports the error.
        cache.insert(2, vec!["stale"]);
        assert!(take_or_open(&mut cache, 2, || open(&mut opened), |_| Err(())).is_err());
        assert!(!cache.contains_key(&2));
    }
}
