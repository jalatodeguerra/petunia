//! Live reload plumbing: a pure debounce state machine and a thin `notify` wrapper.
//!
//! Editors save in different ways (truncate and write, write a temp file and rename it over the
//! original, delete and recreate). The watcher therefore watches the *parent folder* of each file
//! and reports every event whose path is the file, whatever its kind. The debouncer turns the burst
//! of events one save causes into one reload, [`DEBOUNCE_MS`] after the last event.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Quiet time after the last file event before a reload runs.
pub const DEBOUNCE_MS: u64 = 300;

/// Collapses bursts of events per key. Time is a caller-supplied millisecond counter, so the logic
/// is deterministic and testable without sleeping.
#[derive(Clone, Debug)]
pub struct Debouncer<K: Ord + Clone> {
    delay_ms: u64,
    last_event: BTreeMap<K, i64>,
}

impl<K: Ord + Clone> Debouncer<K> {
    pub fn new(delay_ms: u64) -> Self {
        Self {
            delay_ms,
            last_event: BTreeMap::new(),
        }
    }

    /// Note an event for `key` at `now_ms`. Later events push the deadline back.
    pub fn event(&mut self, key: K, now_ms: u64) {
        let now = now_ms as i64;
        let t = self.last_event.entry(key).or_insert(now);
        *t = (*t).max(now);
    }

    /// Make `key` due at `now_ms` or later (used by the focus re-scan, which must not wait).
    pub fn event_due_now(&mut self, key: K, now_ms: u64) {
        // May be negative early in the session; that is fine, it is only compared.
        self.last_event
            .insert(key, now_ms as i64 - self.delay_ms as i64);
    }

    /// Keys whose last event is at least `delay_ms` old. They are removed.
    pub fn due(&mut self, now_ms: u64) -> Vec<K> {
        let (now, delay) = (now_ms as i64, self.delay_ms as i64);
        let ready: Vec<K> = self
            .last_event
            .iter()
            .filter(|(_, t)| now - **t >= delay)
            .map(|(k, _)| k.clone())
            .collect();
        for k in &ready {
            self.last_event.remove(k);
        }
        ready
    }

    pub fn forget(&mut self, key: &K) {
        self.last_event.remove(key);
    }

    pub fn is_idle(&self) -> bool {
        self.last_event.is_empty()
    }
}

/// Which folders are watched and the stream of changed paths. Dropping it stops the watching.
pub struct SourceWatcher {
    watcher: RecommendedWatcher,
    rx: Receiver<PathBuf>,
    dirs: BTreeSet<PathBuf>,
}

impl std::fmt::Debug for SourceWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceWatcher")
            .field("dirs", &self.dirs)
            .finish()
    }
}

/// The canonical form used to match event paths: canonical parent plus the file name (the file
/// itself may be missing in the middle of a replace-style save).
pub fn watch_key(path: &Path) -> PathBuf {
    let name = path.file_name().map(PathBuf::from).unwrap_or_default();
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let parent = parent
        .and_then(|p| p.canonicalize().ok())
        .or_else(|| parent.map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    parent.join(name)
}

impl SourceWatcher {
    pub fn new() -> Result<Self, String> {
        let (tx, rx) = channel();
        let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(ev) = res else { return };
            // Reads and opens do not change content.
            if matches!(ev.kind, EventKind::Access(_)) {
                return;
            }
            for p in ev.paths {
                let _ = tx.send(p);
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(Self {
            watcher,
            rx,
            dirs: BTreeSet::new(),
        })
    }

    /// Watch the folder that holds `key` (a [`watch_key`] path).
    pub fn watch(&mut self, key: &Path) -> Result<(), String> {
        let Some(dir) = key.parent() else {
            return Ok(());
        };
        if self.dirs.contains(dir) {
            return Ok(());
        }
        self.watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .map_err(|e| format!("cannot watch {}: {e}", dir.display()))?;
        self.dirs.insert(dir.to_path_buf());
        Ok(())
    }

    /// Paths reported since the last call.
    pub fn drain(&self) -> Vec<PathBuf> {
        self.rx.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_of_events_fires_once_after_the_quiet_time() {
        let mut d = Debouncer::new(300);
        d.event("a", 1000);
        d.event("a", 1100);
        d.event("a", 1250);
        assert!(d.due(1400).is_empty(), "150 ms after the last event");
        assert!(d.due(1549).is_empty());
        assert_eq!(d.due(1550), vec!["a"]);
        assert!(d.due(5000).is_empty(), "fired once, then forgotten");
        assert!(d.is_idle());
    }

    #[test]
    fn keys_are_independent_and_ordered() {
        let mut d = Debouncer::new(300);
        d.event("b", 0);
        d.event("a", 200);
        assert_eq!(d.due(300), vec!["b"]);
        assert_eq!(d.due(500), vec!["a"]);
    }

    #[test]
    fn out_of_order_timestamps_never_move_the_deadline_earlier() {
        let mut d = Debouncer::new(100);
        d.event(1, 500);
        d.event(1, 400);
        assert!(d.due(550).is_empty());
        assert_eq!(d.due(600), vec![1]);
    }

    #[test]
    fn rescan_makes_a_key_due_immediately_and_forget_cancels() {
        let mut d = Debouncer::new(300);
        d.event_due_now("a", 10_000);
        assert_eq!(d.due(10_000), vec!["a"]);
        d.event("b", 10_000);
        d.forget(&"b");
        assert!(d.due(20_000).is_empty());
    }

    #[test]
    fn small_clock_values_do_not_underflow() {
        let mut d = Debouncer::new(300);
        d.event_due_now("a", 5);
        assert_eq!(d.due(5), vec!["a"]);
    }

    #[test]
    fn watcher_sees_create_and_rename_over_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hero.aseprite");
        std::fs::write(&file, b"one").unwrap();
        let key = watch_key(&file);
        let mut w = SourceWatcher::new().unwrap();
        w.watch(&key).unwrap();
        let tmp = dir.path().join("hero.aseprite.tmp");
        std::fs::write(&tmp, b"two").unwrap();
        std::fs::rename(&tmp, &file).unwrap();
        let mut seen = false;
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if w.drain().contains(&key) {
                seen = true;
                break;
            }
        }
        assert!(seen, "an event for the replaced file must arrive");
    }
}
